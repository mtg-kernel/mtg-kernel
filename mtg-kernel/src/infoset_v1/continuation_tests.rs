//! Export, payload import, restore and actual play for spell copies that wait
//! or deal damage (#1127) and tokens made by copied permanent spells (#1128).
use super::*;
use crate::card_def::card_id_by_name;
use crate::engine::{self, advance_until_decision, issue_and_step_for_test as act};
use crate::engine::{Action, Decision};
use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::rl::{ActionSemanticV1 as Semantic, TargetRefV1};
use crate::state::{GameState, Target, Zone};

// Give the opponent a genuine response. Otherwise HarnessV2 can force
// both passes and skip the exact decision being checked.
fn response_game(lists: &[Vec<u16>; 2], draws: &[PlayerId]) -> GameState {
    let mut state = copy_game(lists, draws);
    float(&mut state, PlayerId::P1, &[(ManaColor::R, 1)]);
    state
}

/// Sets how much mana of each listed color `player` has floating.
fn float(state: &mut GameState, player: PlayerId, mana: &[(ManaColor, u8)]) {
    for (color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = *amount;
    }
}

#[test]
fn live_and_damage_dealing_spell_copies_export_and_resume() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![id("Lightning Bolt"), id("Mountain"), id("Island")],
        vec![id("Lightning Bolt"), id("Island"), id("Island")],
    ];
    let make_copies = |libraries: &[Vec<u16>; 2]| {
        let mut state = response_game(libraries, &ALTERNATE_THREE);
        let bolt = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
        float(&mut state, PlayerId::P0, &[(ManaColor::R, 1)]);
        act(&mut state, Action::CastSpell(bolt)).unwrap();
        act(
            &mut state,
            Action::ChooseTarget(Target::Player(PlayerId::P1)),
        )
        .unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        let copies: Vec<ObjectId> = (0..2)
            .map(|_| {
                let (copy, row) = engine::copy_spell_for(&mut state, bolt, PlayerId::P0).unwrap();
                engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
                copy
            })
            .collect();
        (state, bolt, copies)
    };
    let (mut state, bolt, copies) = make_copies(&lists);
    check(&state, &lists, "two Bolt copies", Next::Priority);
    // Hold the public decklists and all actions fixed. Only the opponent's
    // hidden draws change order, including a same-name physical Bolt.
    for viewer in [PlayerId::P0, PlayerId::P1] {
        let mut other = lists.clone();
        let deck = &mut other[viewer.opponent().index()];
        if viewer == PlayerId::P0 {
            deck.swap(0, 1);
        } else {
            deck.swap(1, 2);
        }
        let (world, ..) = make_copies(&other);
        for (mode, export) in EXPORT_MODES {
            let bytes =
                |game: &GameState| export(&token_input(game, viewer, &lists)).unwrap().bytes;
            assert!(
                bytes(&state) == bytes(&world),
                "{mode}, {viewer:?} leaked hidden draws"
            );
        }
    }
    // No viewer can use a second row's creation to authenticate this one.
    fn wrong_creation(game: &mut GameState) {
        let top = game.stack.last().unwrap().source;
        let other = game.stack[1].v4.stack_item_id;
        for event in game.engine.event_history.iter_mut() {
            if let CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                ..
            } = event
            {
                if *copy == top {
                    *stack_item_id = other;
                    return;
                }
            }
        }
        panic!("missing copy creation");
    }
    let mut altered = state.clone();
    wrong_creation(&mut altered);
    let template = import_template();
    for (_, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let out = export(&token_input(&state, viewer, &lists)).unwrap();
            let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
            assert!(matches!(
                export(&token_input(&altered, viewer, &lists)),
                Err(ExportErrorV1::Refused {
                    code: RefusalCodeV1::R2,
                    ..
                })
            ));
            refuse_altered(payload, out.state, wrong_creation, "payload stack spell");
        }
    }
    while state.stack.iter().any(|row| copies.contains(&row.source)) {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass).unwrap(),
            other => panic!("unexpected decision while the copies resolve: {other:?}"),
        }
    }
    assert_eq!(state.stack.last().unwrap().source, bolt);
    check(&state, &lists, "copies dealt damage", Next::Priority);
    copies_are_gone(&state, &lists, &copies, "copies dealt damage");
    pass_until_stack_empty(&mut state);
    check(&state, &lists, "original dealt damage", Next::Priority);
    copies_are_gone(&state, &lists, &copies, "original dealt damage");
}

#[test]
fn chain_lightning_copy_positions_export_and_resume() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Chain Lightning"),
            id("Island"),
            id("Mountain"),
            id("Mountain"),
            id("Mountain"),
            id("Mountain"),
        ],
        vec![id("Lightning Bolt"), id("Island"), id("Island")],
    ];
    let draws = [&[PlayerId::P0; 6][..], &[PlayerId::P1; 3][..]].concat();
    let mut state = response_game(&lists, &draws);
    let chain = hand_card(&state, PlayerId::P0, id("Chain Lightning"));
    for land in state.players[0].hand.clone() {
        if state.objects.get(land).card_def == id("Mountain") {
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(land, Zone::Battlefield),
            );
        }
    }
    float(&mut state, PlayerId::P0, &[(ManaColor::R, 1)]);
    act(&mut state, Action::CastSpell(chain)).unwrap();
    act(
        &mut state,
        Action::ChooseTarget(Target::Player(PlayerId::P0)),
    )
    .unwrap();
    let mut parent = chain;
    let mut copies = Vec::new();
    for copy_number in ["the first copy", "the second copy"] {
        let mut decision = advance_until_decision(&mut state);
        while matches!(decision, Decision::CastSpellOrPass { .. }) {
            act(&mut state, Action::Pass).unwrap();
            decision = advance_until_decision(&mut state);
        }
        assert!(
            matches!(decision, Decision::ChooseSpellCopyPayment { player: PlayerId::P0, spell } if spell == parent),
            "{copy_number}: {decision:?}"
        );
        act(&mut state, Action::ChooseSpellCopyPayment(true)).unwrap();
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::ChooseEffectOption { .. }),
            "{copy_number}: {decision:?}"
        );
        act(&mut state, Action::ChooseEffectOption(1)).unwrap();
        let decision = advance_until_decision(&mut state);
        let Decision::ChooseSpellCopyRetarget { copy, .. } = decision else {
            panic!("{copy_number}: {decision:?}");
        };
        assert_eq!(
            state
                .objects
                .get(copy)
                .spell_copy_origin
                .map(|origin| origin.parent),
            Some(parent)
        );
        check(&state, &lists, copy_number, Next::Retarget);
        let mut targeting = state.clone();
        act(&mut targeting, Action::ChooseSpellCopyRetarget(true)).unwrap();
        assert!(matches!(advance_until_decision(&mut targeting),
            Decision::ChooseTargets { spell, .. } if spell == copy));
        check(&targeting, &lists, copy_number, Next::Target);
        act(&mut state, Action::ChooseSpellCopyRetarget(false)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().unwrap().source, copy);
        check(&state, &lists, copy_number, Next::Priority);
        parent = copy;
        copies.push(copy);
    }
    // The second copy also deals damage, then no live descendant needs
    // either virtual parent.
    while !state.stack.is_empty() {
        let decision = advance_until_decision(&mut state);
        if state.stack.is_empty() {
            break;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseSpellCopyPayment { spell, .. } => {
                // The second copy waits in the middle of its resolution, and
                // the first copy, which it copied, has ceased.
                assert_eq!(spell, parent);
                check(&state, &lists, "the second copy asks", Next::Payment);
                Action::ChooseSpellCopyPayment(false)
            }
            other => panic!("finishing Chain Lightning: {other:?}"),
        };
        act(&mut state, action).unwrap();
    }
    assert!(state.engine.event_history.iter().any(|e| matches!(e,
        CommittedEvent::Damage { source, .. } if *source == parent)));
    check(&state, &lists, "Chain copies departed", Next::Priority);
    copies_are_gone(&state, &lists, &copies, "Chain copies departed");
}

/// No export for either viewer shows a spell copy that ceased, or keeps a
/// link from anything to the spell it copied.
fn copies_are_gone(state: &GameState, lists: &[Vec<u16>; 2], copies: &[ObjectId], label: &str) {
    for (mode, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            for copy in copies {
                assert!(
                    !out.tracked_natives.contains(copy),
                    "{at}: {copy:?} is still shown"
                );
            }
            for (_, object) in out.state.objects.iter() {
                assert_eq!(object.spell_copy_origin, None, "{at}");
            }
        }
    }
}

/// The token a resolved Sage of the Skies copy became.
fn sage_token(state: &GameState) -> ObjectId {
    state
        .players
        .iter()
        .flat_map(|player| player.battlefield.iter().copied())
        .find(|&id| state.objects.get(id).spell_copy_origin.is_some())
        .expect("the copied Sage is on the battlefield")
}

/// Casts Lightning Bolt at the other player and lets it resolve, then casts
/// `sage` and passes until its copy is a token. The original still waits.
#[cfg(feature = "eternal-fixtures")]
fn cast_sage_until_its_token_enters(state: &mut GameState, caster: PlayerId, sage: ObjectId) {
    let bolt = hand_card(state, caster, card_id_by_name("Lightning Bolt").unwrap());
    float(state, caster, &[(ManaColor::R, 1)]);
    act(state, Action::CastSpell(bolt)).unwrap();
    act(
        state,
        Action::ChooseTarget(Target::Player(caster.opponent())),
    )
    .unwrap();
    let decision = pass_until_stack_empty(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player, .. } if player == caster),
        "{decision:?}"
    );
    float(state, caster, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
    act(state, Action::CastSpell(sage)).unwrap();
    loop {
        let decision = advance_until_decision(state);
        let Decision::CastSpellOrPass { player, .. } = decision else {
            panic!("unexpected decision while the copy resolves: {decision:?}");
        };
        if state.players[caster.index()]
            .battlefield
            .iter()
            .any(|id| state.objects.get(*id).spell_copy_origin.is_some())
        {
            assert_eq!(player, caster);
            break;
        }
        act(state, Action::Pass).unwrap();
    }
    assert_eq!(state.stack.last().map(|item| item.source), Some(sage));
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn sage_token_positions_export_only_payloads_that_resume() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Lightning Bolt"),
            id("Sage of the Skies"),
            id("Lightning Bolt"),
            id("Sage of the Skies"),
        ],
        vec![id("Lightning Bolt"), id("Island"), id("Island")],
    ];
    let mut state = response_game(&lists, &[&ALTERNATE_THREE[..], &[PlayerId::P0]].concat());
    let sage = hand_card(&state, PlayerId::P0, id("Sage of the Skies"));
    cast_sage_until_its_token_enters(&mut state, PlayerId::P0, sage);
    float(&mut state, PlayerId::P0, &[(ManaColor::R, 1)]);
    check(&state, &lists, "Sage waits", Next::BoltToken);
    pass_until_stack_empty(&mut state);
    check(&state, &lists, "Sage resolved", Next::BoltToken);

    // Two actual casts leave Stack with the same owner and name. With
    // marks absent their departures are still ambiguous, unlike the
    // physical and virtual departures of a single Sage.
    let second = hand_card(&state, PlayerId::P0, id("Sage of the Skies"));
    float(
        &mut state,
        PlayerId::P0,
        &[(ManaColor::W, 1), (ManaColor::C, 2), (ManaColor::R, 0)],
    );
    act(&mut state, Action::CastSpell(second)).unwrap();
    pass_until_stack_empty(&mut state);
    for (mode, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            assert_export_refused(
                export(&token_input(&state, viewer, &lists)),
                RefusalCodeV1::R1,
                crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                mode,
            );
        }
    }
}

/// The game of the two tests below: `caster` starts and holds two Bolts and
/// two Sages, one of which went back into the empty library and was drawn
/// again. Casts that redrawn Sage, or the other one, and returns it.
#[cfg(feature = "eternal-fixtures")]
fn two_sage_game(caster: PlayerId, cast_redrawn: bool) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let mut lists = [Vec::new(), Vec::new()];
    lists[caster.index()] = vec![
        id("Lightning Bolt"),
        id("Sage of the Skies"),
        id("Lightning Bolt"),
        id("Sage of the Skies"),
    ];
    lists[caster.opponent().index()] = vec![id("Lightning Bolt"), id("Island"), id("Island")];
    let draws = [&ALTERNATE_THREE[..], &[caster]].concat();
    let mut state = copy_game_starting(&lists, &draws, caster);
    let sages: Vec<ObjectId> = state.players[caster.index()]
        .hand
        .iter()
        .copied()
        .filter(|&card| state.objects.get(card).card_def == id("Sage of the Skies"))
        .collect();
    let [redrawn, kept] = sages[..] else {
        panic!("both Sages are in hand: {sages:?}");
    };
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(redrawn, Zone::Library),
    );
    assert_eq!(state.players[caster.index()].library, [redrawn]);
    propose_and_commit(&mut state, ProposedEvent::draw(caster));
    assert_eq!(state.objects.get(redrawn).zone, Zone::Hand);
    let sage = if cast_redrawn { redrawn } else { kept };
    cast_sage_until_its_token_enters(&mut state, caster, sage);
    (state, lists, sage)
}

/// The token's link to its parent's cast must not show the opponent which of
/// two hidden Sages was cast, or how often that card had moved before.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1128_a_sage_token_does_not_show_which_hidden_sage_was_cast() {
    for caster in [PlayerId::P0, PlayerId::P1] {
        let viewer = caster.opponent();
        let (mut redrawn, lists, redrawn_sage) = two_sage_game(caster, true);
        let (mut kept, _, kept_sage) = two_sage_game(caster, false);
        assert_ne!(redrawn_sage, kept_sage);
        assert_eq!(
            redrawn.objects.get(redrawn_sage).zone_change_count,
            kept.objects.get(kept_sage).zone_change_count + 2
        );
        for at in ["the original waits", "the original resolved"] {
            for (mode, export) in EXPORT_MODES {
                let bytes = |game: &GameState| {
                    export(&token_input(game, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}, {mode}, {viewer:?}: {error:?}"))
                        .bytes
                };
                assert!(
                    bytes(&redrawn) == bytes(&kept),
                    "{at}, {mode}, {viewer:?} learned which Sage was cast"
                );
            }
            pass_until_stack_empty(&mut redrawn);
            pass_until_stack_empty(&mut kept);
        }
    }
}

/// The cast receipt of the spell the resolved Sage copy names as its parent.
#[cfg(feature = "eternal-fixtures")]
fn parent_receipt(state: &mut GameState) -> &mut crate::cast_identity_v1::ReceiptV1 {
    let token = sage_token(state);
    let origin = state.objects.get(token).spell_copy_origin.unwrap();
    state
        .engine
        .event_history
        .iter_mut()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.spell == origin.parent
                    && receipt.stack_zone_change_count == origin.parent_stack_zone_change_count =>
            {
                Some(receipt)
            }
            _ => None,
        })
        .expect("the parent's cast receipt is in the history")
}

/// A token whose parent receipt shows another card, or another caster, is
/// refused to both viewers, and an altered payload does not import either.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1128_a_sage_token_with_an_altered_parent_receipt_is_refused() {
    fn other_card(state: &mut GameState) {
        parent_receipt(state).public_identity = crate::cast_identity_v1::PublicIdentityV1::Known {
            card_def: card_id_by_name("Lightning Bolt").unwrap(),
        };
    }
    fn other_caster(state: &mut GameState) {
        let receipt = parent_receipt(state);
        receipt.controller = receipt.controller.opponent();
    }
    const LOST: &str = "resolved permanent spell copy lost its exact ancestry";
    let template = import_template();
    for caster in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists, _) = two_sage_game(caster, false);
        pass_until_stack_empty(&mut state);
        for change in [other_card as fn(&mut GameState), other_caster] {
            let mut altered = state.clone();
            change(&mut altered);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, caster {caster:?}, viewer {viewer:?}");
                    match export(&token_input(&altered, viewer, &lists)) {
                        Err(ExportErrorV1::Refused {
                            code: RefusalCodeV1::R2,
                            detail,
                        }) if detail.contains(LOST) => {}
                        other => panic!("{at}: {:?}", other.map(|exported| exported.sha256)),
                    }
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                    refuse_altered(payload, out.state, change, LOST);
                }
            }
        }
    }
}

/// A copy that ceased is not one of two cards the viewer could confuse. Each
/// player casts Weather the Storm, and the first player also controls a copy
/// of the other player's. That copy and the first player's own card have one
/// name and one owner and both leave the stack, but only the card moves.
#[test]
fn issue1127_a_ceased_copy_is_not_confused_with_an_unrelated_spell() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    for me in [PlayerId::P0, PlayerId::P1] {
        let opponent = me.opponent();
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = vec![
            id("Lightning Bolt"),
            id("Weather the Storm"),
            id("Mountain"),
        ];
        lists[opponent.index()] = vec![
            id("Weather the Storm"),
            id("Lightning Bolt"),
            id("Mountain"),
        ];
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        let bolt = hand_card(&state, me, id("Lightning Bolt"));
        let mine = hand_card(&state, me, id("Weather the Storm"));
        let theirs = hand_card(&state, opponent, id("Weather the Storm"));
        let weather_mana = [(ManaColor::G, 1), (ManaColor::C, 1)];
        float(&mut state, me, &[(ManaColor::R, 1)]);
        act(&mut state, Action::CastSpell(bolt)).unwrap();
        act(&mut state, Action::ChooseTarget(Target::Player(opponent))).unwrap();
        assert!(matches!(advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == me));
        act(&mut state, Action::Pass).unwrap();
        assert!(matches!(advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == opponent));
        float(&mut state, opponent, &weather_mana);
        act(&mut state, Action::CastSpell(theirs)).unwrap();
        // The opponent keeps a response, so that no pass below is forced.
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        // The opponent's Storm trigger resolves and makes its one copy.
        loop {
            let decision = advance_until_decision(&mut state);
            let Decision::CastSpellOrPass { player, .. } = decision else {
                panic!("resolving the first Storm trigger: {decision:?}");
            };
            if state.stack.last().unwrap().is_copy {
                assert_eq!(player, me);
                break;
            }
            act(&mut state, Action::Pass).unwrap();
        }
        let (copy, row) = engine::copy_spell_for(&mut state, theirs, me).unwrap();
        engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
        float(&mut state, me, &weather_mana);
        act(&mut state, Action::CastSpell(mine)).unwrap();
        // Everything above the opponent's Weather the Storm resolves.
        while state.stack.len() > 2 {
            match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass).unwrap(),
                other => panic!("resolving the copies: {other:?}"),
            }
        }
        advance_until_decision(&mut state);
        let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
        assert_eq!(waiting, [bolt, theirs]);
        assert_eq!(state.objects.get(mine).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(copy).owner, me);
        assert_eq!(state.objects.get(copy).zone, Zone::Stack);
        check(&state, &lists, "a ceased foreign copy", Next::Priority);
    }
}

/// The next choice a checked position offers, and how to answer it. `Settle`
/// passes until the stack is empty. Only Eternal builds have the cards for the
/// last three.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(super) enum Next {
    Priority,
    Payment,
    Retarget,
    Target,
    Settle,
    KeepTargets,
    BoltToken,
}

fn answer(session: &mut FastActorSessionV1, wanted: impl Fn(&Semantic) -> bool, at: &str) {
    let menu = session.diagnostic_current_action_semantics().unwrap();
    let index = menu
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("{at}: {menu:?}"));
    resume_with(session, index as u32).unwrap_or_else(|error| panic!("{at}: {error}"));
}

fn play(session: &mut FastActorSessionV1, next: Next, at: &str) {
    match next {
        Next::Priority => {
            answer(session, |a| matches!(a, Semantic::Pass { .. }), at);
        }
        Next::Settle => {
            for _ in 0..16 {
                if session.game_state().stack.is_empty() {
                    return;
                }
                answer(session, |a| matches!(a, Semantic::Pass { .. }), at);
            }
            panic!("{at}: the stack never emptied");
        }
        Next::Payment => {
            answer(
                session,
                |a| matches!(a, Semantic::ChooseSpellCopyPayment { pay: false, .. }),
                at,
            );
        }
        Next::KeepTargets => {
            let copy = session
                .game_state()
                .stack
                .iter()
                .find(|row| row.is_copy)
                .unwrap();
            let source = copy.source;
            let targets = copy.targets.clone();
            answer(
                session,
                |a| matches!(a, Semantic::FinishEffectSelection { .. }),
                at,
            );
            let top = session.game_state().stack.last().unwrap();
            assert_eq!((top.source, &top.targets), (source, &targets), "{at}");
        }
        Next::Retarget | Next::Target => {
            let copy = session
                .game_state()
                .engine
                .pending_spell_copy
                .as_ref()
                .unwrap()
                .copy_source
                .unwrap();
            assert_eq!(session.game_state().objects.get(copy).zone_change_count, 0);
            if matches!(next, Next::Retarget) {
                answer(
                    session,
                    |a| {
                        matches!(a, Semantic::ChooseSpellCopyRetarget { source, change_target: true, .. }
                            if source.arena_id == copy.0)
                    },
                    at,
                );
            }
            answer(
                session,
                |a| {
                    matches!(a, Semantic::ChooseTarget { target: TargetRefV1::Player { player }, .. }
                        if *player == PlayerSeatV1::from(PlayerId::P1))
                },
                at,
            );
            let state = session.game_state();
            assert!(state.engine.pending_spell_copy.is_none(), "{at}");
            assert_eq!(state.stack.last().unwrap().source, copy, "{at}");
            assert_eq!(
                state.stack.last().unwrap().targets,
                [Target::Player(PlayerId::P1)],
                "{at}"
            );
        }
        Next::BoltToken => {
            let state = session.game_state();
            let token = sage_token(state);
            let bolt = hand_card(
                state,
                PlayerId::P0,
                card_id_by_name("Lightning Bolt").unwrap(),
            );
            answer(
                session,
                |a| matches!(a, Semantic::CastSpell { source, .. } if source.arena_id == bolt.0),
                at,
            );
            answer(
                session,
                |a| {
                    matches!(a, Semantic::ChooseTarget { target: TargetRefV1::Object { object }, .. }
                        if object.arena_id == token.0)
                },
                at,
            );
            assert_eq!(
                session.game_state().stack.last().unwrap().targets,
                [Target::Object(token)],
                "{at}"
            );
        }
    }
}

/// What both players see after a step: the stack from the bottom up, each
/// life total, and the names on each battlefield and in each graveyard.
fn public_outcome(state: &GameState) -> Vec<Vec<String>> {
    let names = |ids: &[ObjectId]| -> Vec<String> {
        ids.iter()
            .map(|&id| usize::from(state.objects.get(id).card_def))
            .map(|def| crate::card_def::CARD_DEFS[def].name.to_string())
            .collect()
    };
    let stack: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
    let mut seen = vec![names(&stack)];
    for player in &state.players {
        seen.push(vec![player.life.to_string()]);
        for zone in [&player.battlefield, &player.graveyard] {
            let mut cards = names(zone);
            cards.sort_unstable();
            seen.push(cards);
        }
    }
    seen
}

fn change_retarget(state: &mut GameState) {
    let pending = state.engine.pending_spell_copy.as_mut().unwrap();
    pending.copy_stack_item = Some(pending.resolving_stack_item);
}

// Recompute the test envelope so import exercises the game invariant, not
// the byte-integrity guard.
fn refuse_altered(
    mut payload: PayloadV1,
    mut state: GameState,
    change: fn(&mut GameState),
    expected: &str,
) {
    change(&mut state);
    payload.state = serde_json::to_value(&state).unwrap();
    payload.state_sha256 = crate::infoset_v1::export::canonical_digest_with_schema(
        &state,
        &payload.handles,
        &payload.schema,
    );
    payload.sha256 = payload.envelope_digest();
    let error = payload
        .import()
        .err()
        .expect("altered continuation imported");
    assert!(error.contains(expected), "{error}");
}

/// Plays `next` from `native`, then from every export of it for both viewers
/// after a payload round trip, and in Eternal builds from renumbered exports.
/// Each time both players must see the same result.
pub(super) fn check(native: &GameState, lists: &[Vec<u16>; 2], label: &str, next: Next) {
    let template = import_template();
    let mut original =
        FastActorSessionV1::import_infoset_with_surface_v1(&template, native.clone(), 0, None);
    play(&mut original, next, label);
    let expected = public_outcome(original.game_state());
    for (mode, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(native, viewer, lists))
                .unwrap_or_else(|e| panic!("{at}: {e:?}"));
            // Package the engine decision before the payer opens a private
            // surface reshape, as in reckless_impulse_optional_cost_offer_exports_and_resumes.
            let payload = PayloadV1::new(&out, &template, viewer, 0).expect("fresh surface");
            let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
            let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
            play(&mut imported, next, &at);
            assert_eq!(public_outcome(imported.game_state()), expected, "{at}");
            if matches!(next, Next::Retarget | Next::Target) {
                let mut altered = native.clone();
                change_retarget(&mut altered);
                let error = "the spell-copy stack incarnation is invalid";
                assert_export_refused(
                    export(&token_input(&altered, viewer, lists)),
                    RefusalCodeV1::R2,
                    &format!("the export's stack continuation does not authenticate: {error}"),
                    &at,
                );
                refuse_altered(payload.clone(), out.state.clone(), change_retarget, error);
            }
            if matches!(next, Next::BoltToken) {
                refuse_altered(
                    payload,
                    out.state.clone(),
                    |state| {
                        let token = sage_token(state);
                        state
                            .objects
                            .get_mut(token)
                            .spell_copy_origin
                            .as_mut()
                            .unwrap()
                            .parent_stack_zone_change_count = 0;
                    },
                    "payload stack spell",
                );
            }
            // The native observation journal is serde-skipped. Rebuild the
            // canonical game after export, with all archived references.
            #[cfg(feature = "eternal-fixtures")]
            if mode == "v1" {
                use crate::flat_policy_v6::tests::action_coverage::{
                    relabeled_state_v1, renumbering_v1,
                };
                for seed in 0..=4 {
                    let (mut objects, mut rows) = renumbering_v1(&out.state, seed);
                    if seed == 4 {
                        objects.sort_unstable();
                        objects.reverse();
                        let ids: Vec<_> = rows.keys().copied().collect();
                        rows = ids.iter().copied().zip(ids.iter().rev().copied()).collect();
                    }
                    let mut rebuilt = relabeled_state_v1(&out.state, &objects, &rows);
                    if seed == 0 {
                        assert_eq!(rebuilt, out.state);
                    }
                    engine::validate_storm_cast_receipts_v1(&rebuilt).unwrap();
                    engine::validate_restored_cast_receipts_v1(&mut rebuilt).unwrap();
                    engine::validate_resolved_permanent_copies_v1(&rebuilt).unwrap();
                    let mut session = FastActorSessionV1::import_infoset_with_surface_v1(
                        &template, rebuilt, 0, None,
                    );
                    play(&mut session, next, &format!("{at}, B21 {seed}"));
                    assert_eq!(
                        public_outcome(session.game_state()),
                        expected,
                        "{at}, B21 {seed}"
                    );
                }
            }
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn producer_copies_export_through_damage() {
    let id = |name| card_id_by_name(name).unwrap();
    for producer in [
        "Chandra, Hope's Beacon",
        "Lutri, the Spellchaser",
        "Grapeshot",
    ] {
        let lists = [
            vec![id(producer), id("Lightning Bolt"), id("Mountain")],
            vec![id("Lightning Bolt"), id("Island"), id("Island")],
        ];
        let mut state = response_game(&lists, &ALTERNATE_THREE);
        let card = hand_card(&state, PlayerId::P0, id(producer));
        let bolt = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
        let storm = producer == "Grapeshot";
        // Each pool holds exactly the next spell's cost.
        if producer.starts_with("Chandra") {
            float(
                &mut state,
                PlayerId::P0,
                &[(ManaColor::R, 2), (ManaColor::C, 4)],
            );
            act(&mut state, Action::CastSpell(card)).unwrap();
            pass_until_stack_empty(&mut state);
        }
        float(&mut state, PlayerId::P0, &[(ManaColor::R, 1)]);
        act(&mut state, Action::CastSpell(bolt)).unwrap();
        act(
            &mut state,
            Action::ChooseTarget(Target::Player(PlayerId::P1)),
        )
        .unwrap();
        // Pays for the Bolt before the pool is set for the next spell.
        advance_until_decision(&mut state);
        if storm {
            pass_until_stack_empty(&mut state);
        }
        if !producer.starts_with("Chandra") {
            let red = if storm { 1 } else { 2 };
            float(
                &mut state,
                PlayerId::P0,
                &[(ManaColor::R, red), (ManaColor::C, 1)],
            );
            act(&mut state, Action::CastSpell(card)).unwrap();
            if storm {
                act(
                    &mut state,
                    Action::ChooseTarget(Target::Player(PlayerId::P1)),
                )
                .unwrap();
            }
        }
        let parent = if storm { card } else { bolt };
        let copy = loop {
            let decision = advance_until_decision(&mut state);
            let action = match decision {
                Decision::CastSpellOrPass { .. }
                    if state.stack.last().is_some_and(|r| r.is_copy) =>
                {
                    break state.stack.last().unwrap().source;
                }
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(bolt)),
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
                Decision::ChooseEffectTargets {
                    can_finish: true, ..
                } => {
                    if storm {
                        check(&state, &lists, "Grapeshot retarget", Next::KeepTargets);
                    }
                    Action::FinishEffectSelection
                }
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(Target::Player(PlayerId::P1))
                }
                other => panic!("{producer}: {other:?}"),
            };
            act(&mut state, action).unwrap();
        };
        assert_eq!(
            state.objects.get(copy).spell_copy_origin.unwrap().parent,
            parent
        );
        check(&state, &lists, producer, Next::Priority);
        while state.stack.last().is_some_and(|r| r.source == copy) {
            act(&mut state, Action::Pass).unwrap();
            advance_until_decision(&mut state);
        }
        assert_eq!(state.stack.last().unwrap().source, parent);
        assert!(state
            .engine
            .event_history
            .iter()
            .any(|e| matches!(e, CommittedEvent::Damage { source, .. } if *source == copy)));
        check(&state, &lists, producer, Next::Priority);
        pass_until_stack_empty(&mut state);
        check(&state, &lists, producer, Next::Priority);
    }
}

/// #1646: `me` sacrifices a token copy of Mishra's Foundry for Troublemaker
/// Ouphe's bargain. The token was only a land and left the game. An export
/// links the record of its creation to a placeholder, and the Ouphe still
/// resolves. In the eternal catalog bargain asks for no proof.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1646_a_token_land_paid_for_bargain_exports_and_resumes() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    for me in [PlayerId::P0, PlayerId::P1] {
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = ["Mishra's Foundry", "Troublemaker Ouphe", "Island"]
            .map(id)
            .to_vec();
        lists[me.opponent().index()] = ["Lightning Bolt", "Burst Lightning", "Island"]
            .map(id)
            .to_vec();
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        let foundry = hand_card(&state, me, id("Mishra's Foundry"));
        let entry = ProposedEvent::zone_change(foundry, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
        let token = crate::standard_cards_v1::create_token_copy(&mut state, foundry, me).unwrap();
        float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        advance_until_decision(&mut state);
        // The menu lists what can pay, so the token must still be known here.
        check(&state, &lists, "the token waits", Next::Priority);
        let ouphe = hand_card(&state, me, id("Troublemaker Ouphe"));
        act(&mut state, Action::CastSpell(ouphe)).unwrap();
        loop {
            let action = match advance_until_decision(&mut state) {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert_eq!(candidates, [token]);
                    Action::ChooseCostTarget(token)
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected decision: {other:?}"),
            };
            act(&mut state, action).unwrap();
        }
        assert!(!state.players[me.index()].graveyard.contains(&token));
        assert_eq!(state.stack[0].v4.paid_cost_refs[0].object, token);
        // The opponent keeps a response, so that their pass isn't forced.
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        act(&mut state, Action::Pass).unwrap();
        advance_until_decision(&mut state);
        assert_eq!(state.priority_player, me.opponent());
        assert_eq!(state.stack.len(), 1);
        check(&state, &lists, "the Ouphe resolves", Next::Priority);
    }
}

/// #1664: `me`'s Monastery Swiftspear died as a copy of Enduring Innocence
/// and came back as an enchantment. Returns the game before and after `me`
/// sacrifices it for Troublemaker Ouphe's bargain, and the card.
#[cfg(feature = "standard-magezero-fixtures")]
fn enduring_bargain(me: PlayerId) -> ([GameState; 2], [Vec<u16>; 2], ObjectId) {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let mut lists = [Vec::new(), Vec::new()];
    lists[me.index()] = [
        "Assimilation Aegis",
        "Monastery Swiftspear",
        "Troublemaker Ouphe",
    ]
    .map(id)
    .to_vec();
    lists[me.opponent().index()] = ["Enduring Innocence", "Lightning Bolt", "Burst Lightning"]
        .map(id)
        .to_vec();
    let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
    let swiftspear = hand_card(&state, me, id("Monastery Swiftspear"));
    let innocence = hand_card(&state, me.opponent(), id("Enduring Innocence"));
    let aegis = hand_card(&state, me, id("Assimilation Aegis"));
    for creature in [swiftspear, innocence] {
        let entry = ProposedEvent::zone_change(creature, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
    }
    // Resolves the stack and chooses `target` once.
    let resolve = |state: &mut GameState, target: Option<ObjectId>| {
        let mut target = target.map(Target::Object);
        for _ in 0..40 {
            let action = match advance_until_decision(state) {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseTargets { .. } => target
                    .take()
                    .map_or(Action::FinishEffectSelection, Action::ChooseTarget),
                other => panic!("unexpected decision: {other:?}"),
            };
            act(state, action).unwrap();
        }
        panic!("the stack never emptied");
    };
    resolve(&mut state, None);
    let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 1)];
    float(&mut state, me, &mana);
    act(&mut state, Action::CastSpell(aegis)).unwrap();
    resolve(&mut state, Some(innocence));
    float(&mut state, me, &[(ManaColor::C, 2)]);
    act(&mut state, Action::ActivateAbility(aegis, 0)).unwrap();
    resolve(&mut state, Some(swiftspear));
    let copied = state.objects.get(swiftspear).card_def;
    assert_eq!(copied, id("Enduring Innocence"));
    let death = ProposedEvent::zone_change(swiftspear, Zone::Graveyard);
    propose_and_commit(&mut state, death);
    resolve(&mut state, None);
    let live = state.objects.get(swiftspear);
    assert_eq!(live.zone, Zone::Battlefield);
    assert!(live.v4.enduring_enchantment_v1);
    float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    // The opponent keeps a response, so that no pass is forced.
    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
    advance_until_decision(&mut state);
    let before = state.clone();
    let ouphe = hand_card(&state, me, id("Troublemaker Ouphe"));
    act(&mut state, Action::CastSpell(ouphe)).unwrap();
    loop {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&swiftspear));
                Action::ChooseCostTarget(swiftspear)
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected decision: {other:?}"),
        };
        act(&mut state, action).unwrap();
    }
    assert_eq!(state.objects.get(swiftspear).zone, Zone::Graveyard);
    assert_eq!(state.stack.len(), 1);
    ([before, state], lists, swiftspear)
}

/// The paid Ouphe resolves in the game itself, in a saved copy and in every
/// export mode that supports the game.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1664_a_returned_enchantment_paid_for_bargain_exports_and_resumes() {
    // An Assimilation Aegis copy leaves a record that no mode can export, also
    // after the copy has ended (#1560). A mode that learns it comes off this
    // list and must then export and resume both games.
    const UNSUPPORTED: [&str; 4] = ["v1", "v2", "v3", "reveal_v4"];
    let template = import_template();
    for me in [PlayerId::P0, PlayerId::P1] {
        let ([before, waiting], lists, _) = enduring_bargain(me);
        let resolves = |session: &mut FastActorSessionV1, at: &str| {
            play(session, Next::Settle, at);
            let state = session.game_state();
            let ouphe = card_id_by_name("Troublemaker Ouphe").unwrap();
            let battlefield = &state.players[me.index()].battlefield;
            assert!(
                battlefield
                    .iter()
                    .any(|&id| state.objects.get(id).card_def == ouphe),
                "{at}"
            );
            public_outcome(state)
        };
        let saved = serde_json::from_slice(&serde_json::to_vec(&waiting).unwrap()).unwrap();
        let [live, saved] = [(waiting.clone(), "live"), (saved, "saved")].map(|(game, at)| {
            let mut session =
                FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
            resolves(&mut session, &format!("{me:?}, {at}"))
        });
        assert_eq!(live, saved);
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let exports =
                    [&before, &waiting].map(|game| export(&token_input(game, viewer, &lists)));
                if UNSUPPORTED.contains(&mode) {
                    for result in exports {
                        let Err(refusal) = result else {
                            panic!("{at}: this mode is supported now");
                        };
                        assert!(
                            matches!(
                                &refusal,
                                ExportErrorV1::Refused {
                                    code: RefusalCodeV1::R2,
                                    detail,
                                } if detail.contains("copied_card_defs")
                            ),
                            "{at}: {refusal:?}"
                        );
                    }
                    continue;
                }
                let [_, out] = exports.map(|out| out.unwrap_or_else(|e| panic!("{at}: {e:?}")));
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                assert_eq!(resolves(&mut imported, &at), live, "{at}");
            }
        }
    }
}

/// The history proves the payment step by step: the card died as a copy of an
/// Enduring creature that had its abilities, came back from the graveyard, and
/// was then sacrificed. If one step is missing or belongs to another card or
/// stay, the payment is refused. The eternal catalog asks for no proof.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1664_every_step_of_the_return_is_needed_to_prove_the_payment() {
    type Edit<'a> = (&'a str, &'a dyn Fn(&mut GameState));
    fn rows(game: &mut GameState) -> &mut [CommittedEvent] {
        game.engine.event_history.iter_mut().into_slice()
    }
    // The position of the one row that `is_it` accepts.
    fn only(game: &GameState, is_it: impl Fn(&CommittedEvent) -> bool) -> usize {
        let history = game.engine.event_history.iter().enumerate();
        let mut found = history.filter(|(_, row)| is_it(row));
        let (at, _) = found.next().unwrap();
        assert!(found.next().is_none());
        at
    }
    for me in [PlayerId::P0, PlayerId::P1] {
        let ([_, mut waiting], _, card) = enduring_bargain(me);
        let printed = waiting.objects.get(card).card_def;
        let ouphe = waiting.stack[0].source;
        // An export names an earlier stay of a card by such a placeholder.
        let mut stand_in = waiting.objects.get(card).clone();
        stand_in.zone = Zone::Command;
        stand_in.zone_change_count = 0;
        let stand_in = waiting.objects.push(stand_in);
        let creature = only(&waiting, |row| {
            matches!(row, CommittedEvent::WasCreatureBeforeLeavingBattlefield { object, .. }
                if *object == card)
        });
        let copy = only(&waiting, |row| {
            matches!(row, CommittedEvent::LeftBattlefieldCopyV1 { source, .. }
                if source.source == card)
        });
        let sacrifice = only(
            &waiting,
            |row| matches!(row, CommittedEvent::Sacrificed { object, .. } if *object == card),
        );
        let returned = only(&waiting, |row| {
            matches!(row, CommittedEvent::ZoneChange {
                object,
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            } if *object == card)
        });
        let creature_later = |game: &mut GameState, by: u32| {
            let CommittedEvent::WasCreatureBeforeLeavingBattlefield {
                zone_change_count, ..
            } = &mut rows(game)[creature]
            else {
                unreachable!()
            };
            *zone_change_count += by;
        };
        let edits: [Edit; 10] = [
            ("nothing", &|_| {}),
            ("a creature one stay later", &|game| creature_later(game, 1)),
            ("a creature two stays later", &|game| {
                creature_later(game, 2)
            }),
            ("a placeholder was the creature", &|game| {
                rows(game)[creature] = CommittedEvent::WasCreatureBeforeLeavingBattlefield {
                    object: stand_in,
                    zone_change_count: 0,
                };
            }),
            ("a placeholder was the copy", &|game| {
                if let CommittedEvent::LeftBattlefieldCopyV1 { source, .. } = &mut rows(game)[copy]
                {
                    source.source = stand_in;
                    source.zone_change_count = 0;
                }
            }),
            ("a copy of another card", &|game| {
                if let CommittedEvent::LeftBattlefieldCopyV1 { source, .. } = &mut rows(game)[copy]
                {
                    source.card_def = printed;
                }
            }),
            ("no abilities", &|game| {
                let CommittedEvent::WasCreatureBeforeLeavingBattlefield {
                    object,
                    zone_change_count,
                } = rows(game)[creature]
                else {
                    unreachable!()
                };
                let lost = CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                    object,
                    zone_change_count,
                };
                let history = &mut game.engine.event_history;
                history.insert(creature + 1, lost).unwrap();
            }),
            ("exiled instead of dead", &|game| {
                let death = rows(game)[creature..returned].iter_mut();
                let mut death = death.filter_map(|row| match row {
                    CommittedEvent::ZoneChange { object, to, .. } if *object == card => Some(to),
                    _ => None,
                });
                *death.next().unwrap() = Zone::Exile;
            }),
            ("back from exile", &|game| {
                if let CommittedEvent::ZoneChange { from, .. } = &mut rows(game)[returned] {
                    *from = Zone::Exile;
                }
            }),
            // The payer owns the card, and still the sacrifice must be this one.
            ("another card's sacrifice", &|game| {
                if let CommittedEvent::Sacrificed { object, .. } = &mut rows(game)[sacrifice] {
                    *object = ouphe;
                }
            }),
        ];
        for (label, edit) in edits {
            let mut game = waiting.clone();
            edit(&mut game);
            let stops = loop {
                match advance_until_decision(&mut game) {
                    Decision::Halted { .. } => break true,
                    Decision::CastSpellOrPass { .. } if game.stack.is_empty() => break false,
                    Decision::CastSpellOrPass { .. } => {}
                    other => panic!("unexpected decision: {other:?}"),
                }
                if act(&mut game, Action::Pass).is_err() {
                    break true;
                }
            };
            let expected = label != "nothing" && !cfg!(feature = "eternal-fixtures");
            assert_eq!(stops, expected, "{me:?}, {label}");
        }
    }
}

/// Copies and tokens whose original has moved on, or that are gone
/// themselves.
#[cfg(feature = "eternal-fixtures")]
mod departed {
    use super::*;
    use crate::infoset_v1::projection::ceased_copy_v1;
    use crate::trigger::sba_fixed_point;

    const SAGE: &str = "Sage of the Skies";

    fn ids(names: &[&str]) -> Vec<u16> {
        names
            .iter()
            .map(|name| card_id_by_name(name).unwrap())
            .collect()
    }

    /// `me` starts with `mine` in hand, the other player with `theirs`. Only
    /// the fourth card and later stay in a library.
    fn game(me: PlayerId, mine: &[&str], theirs: &[&str]) -> (GameState, [Vec<u16>; 2]) {
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = ids(mine);
        lists[me.opponent().index()] = ids(theirs);
        let state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        (state, lists)
    }

    fn cast(
        state: &mut GameState,
        player: PlayerId,
        name: &str,
        mana: &[(ManaColor, u8)],
        target: Target,
    ) -> ObjectId {
        float(state, player, mana);
        let spell = hand_card(state, player, card_id_by_name(name).unwrap());
        act(state, Action::CastSpell(spell)).unwrap();
        act(state, Action::ChooseTarget(target)).unwrap();
        advance_until_decision(state);
        spell
    }

    fn pass(state: &mut GameState, times: usize) {
        for _ in 0..times {
            assert!(matches!(
                advance_until_decision(state),
                Decision::CastSpellOrPass { .. }
            ));
            act(state, Action::Pass).unwrap();
        }
        advance_until_decision(state);
    }

    fn put(state: &mut GameState, object: ObjectId, zone: Zone) {
        propose_and_commit(state, ProposedEvent::zone_change(object, zone));
        assert_eq!(state.objects.get(object).zone, zone);
    }

    /// Neither viewer gets an export in any mode.
    fn refused(state: &GameState, lists: &[Vec<u16>; 2], label: &str) {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let result = export(&token_input(state, viewer, lists));
                assert!(
                    matches!(result, Err(ExportErrorV1::Refused { .. })),
                    "{label}, {mode}, {viewer:?} was exported"
                );
            }
        }
    }

    /// `me` casts Grapeshot as the second spell of the turn. The opponent
    /// removes it with `response` before the Storm trigger resolves, so the
    /// one copy is made of a spell that already left. Stops where `me` may
    /// choose a new target for the copy.
    fn storm_without_its_original(
        me: PlayerId,
        response: &str,
    ) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let opponent = me.opponent();
        let mut theirs = vec![response, "Lightning Bolt", "Island"];
        if response == "Remand" {
            theirs.push("Island");
        }
        let (mut state, lists) = game(me, &["Lightning Bolt", "Grapeshot", "Lotus Petal"], &theirs);
        let face = Target::Player(opponent);
        cast(&mut state, me, "Lightning Bolt", &[(ManaColor::R, 1)], face);
        pass_until_stack_empty(&mut state);
        let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
        let shot = cast(&mut state, me, "Grapeshot", &mana, face);
        pass(&mut state, 1);
        let blue = [(ManaColor::U, 2)];
        cast(&mut state, opponent, response, &blue, Target::Object(shot));
        // The opponent keeps a response, so that no pass is forced later.
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        pass(&mut state, 2);
        assert_eq!(state.stack.len(), 1, "only the Storm trigger is left");
        assert!(!state.stack[0].is_copy);
        pass(&mut state, 2);
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::ChooseEffectTargets { player, can_finish: true, .. }
                if player == me),
            "{decision:?}"
        );
        (state, lists, shot)
    }

    /// Keeps the Storm copy's target and returns the copy, on the stack.
    fn keep_target(state: &mut GameState, original: ObjectId) -> ObjectId {
        act(state, Action::FinishEffectSelection).unwrap();
        advance_until_decision(state);
        let row = state.stack.last().unwrap();
        assert!(row.is_copy);
        let origin = state.objects.get(row.source).spell_copy_origin.unwrap();
        assert_eq!(origin.parent, original);
        row.source
    }

    /// Storm still copies a spell that was countered in response. Everyone
    /// saw that spell on the stack and knows where it went, so the position
    /// exports while the copy waits, also after the original moves on to
    /// exile. Once the original is in a hand its owner alone knows, or comes
    /// back from there, the waiting copy keeps the refusal.
    #[test]
    fn issue1127_a_storm_copy_of_a_countered_spell_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, shot) = storm_without_its_original(me, "Counterspell");
            assert_eq!(state.objects.get(shot).zone, Zone::Graveyard);
            check(&state, &lists, "Storm retarget", Next::KeepTargets);
            let copy = keep_target(&mut state, shot);
            check(&state, &lists, "the Storm copy waits", Next::Settle);
            let mut moved = state.clone();
            put(&mut moved, shot, Zone::Exile);
            check(&moved, &lists, "its original was exiled", Next::Settle);
            for hidden_then_public in [Zone::Hand, Zone::Graveyard] {
                put(&mut moved, shot, hidden_then_public);
                refused(&moved, &lists, "the original was in a hand");
            }
            pass(&mut state, 2);
            assert!(state.stack.is_empty());
            assert_eq!(state.players[me.opponent().index()].life, 16);
            check(&state, &lists, "the Storm copy is gone", Next::Priority);
            copies_are_gone(&state, &lists, &[copy], "the Storm copy is gone");
        }
    }

    /// Remand returns the original to its owner's hand before Storm copies
    /// it. The refusal lasts only as long as the copy.
    #[test]
    fn issue1127_a_storm_copy_of_a_returned_spell_blocks_no_later_export() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, shot) = storm_without_its_original(me, "Remand");
            assert_eq!(state.objects.get(shot).zone, Zone::Hand);
            refused(&state, &lists, "Storm retarget");
            let copy = keep_target(&mut state, shot);
            refused(&state, &lists, "the Storm copy waits");
            pass(&mut state, 2);
            assert!(state.stack.is_empty());
            // The game keeps the mana spent on Grapeshot until the next cast,
            // and that alone still names the card in hand.
            let petal = hand_card(&state, me, card_id_by_name("Lotus Petal").unwrap());
            act(&mut state, Action::CastSpell(petal)).unwrap();
            pass_until_stack_empty(&mut state);
            check(&state, &lists, "the Storm copy is gone", Next::Priority);
            copies_are_gone(&state, &lists, &[copy], "the Storm copy is gone");
        }
    }

    /// `me` casts Lightning Bolt and controls one copy of it above it. The
    /// opponent has priority.
    fn copied_bolt(me: PlayerId, theirs: &[&str]) -> (GameState, [Vec<u16>; 2], [ObjectId; 2]) {
        let (mut state, lists) = game(me, &["Lightning Bolt", "Mountain", "Island"], theirs);
        let face = Target::Player(me.opponent());
        let bolt = cast(&mut state, me, "Lightning Bolt", &[(ManaColor::R, 1)], face);
        let (copy, row) = engine::copy_spell_for(&mut state, bolt, me).unwrap();
        engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
        pass(&mut state, 1);
        (state, lists, [bolt, copy])
    }

    /// A copy that Remand or Memory Lapse moved to a hand or library ceases
    /// there. It is no card of that zone, and nothing is left of it.
    #[test]
    fn issue1127_a_copy_that_ceased_off_the_stack_leaves_nothing_behind() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for response in ["Remand", "Memory Lapse"] {
                let mut theirs = vec![response, "Lightning Bolt", "Island"];
                if response == "Remand" {
                    theirs.push("Island");
                }
                let (mut state, lists, [bolt, copy]) = copied_bolt(me, &theirs);
                let opponent = me.opponent();
                let blue = [(ManaColor::U, 2)];
                cast(&mut state, opponent, response, &blue, Target::Object(copy));
                float(&mut state, opponent, &[(ManaColor::R, 1)]);
                pass(&mut state, 2);
                assert!(ceased_copy_v1(&state, copy));
                assert_eq!(state.stack.len(), 1);
                assert_eq!(state.stack[0].source, bolt);
                check(&state, &lists, response, Next::Settle);
                copies_are_gone(&state, &lists, &[copy], response);
                pass_until_stack_empty(&mut state);
                check(&state, &lists, response, Next::Priority);
                copies_are_gone(&state, &lists, &[copy], response);
            }
        }
    }

    /// Two spells aim at one copy. The first counters it, and the second
    /// still names it until it finds its target gone.
    #[test]
    fn issue1127_a_ceased_copy_that_a_waiting_spell_targets_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let theirs = ["Remand", "Counterspell", "Lightning Bolt"];
            let (mut state, lists, [bolt, copy]) = copied_bolt(me, &theirs);
            let opponent = me.opponent();
            let blue = [(ManaColor::U, 2)];
            let aim = Target::Object(copy);
            let remand = cast(&mut state, opponent, "Remand", &blue, aim);
            cast(&mut state, opponent, "Counterspell", &blue, aim);
            float(&mut state, opponent, &[(ManaColor::R, 1)]);
            pass(&mut state, 2);
            assert!(ceased_copy_v1(&state, copy));
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [bolt, remand]);
            assert_eq!(state.stack[1].targets, [aim]);
            check(&state, &lists, "the target ceased", Next::Settle);
            pass_until_stack_empty(&mut state);
            assert_eq!(state.players[opponent.index()].life, 17);
            check(&state, &lists, "nothing names the copy", Next::Priority);
            copies_are_gone(&state, &lists, &[copy], "nothing names the copy");
        }
    }

    /// P0 has cast `mine`'s Lightning Bolt and Sage of the Skies: the game,
    /// the decklists, the original Sage and its token, both in play.
    fn sage_game(mine: &[&str], theirs: &[&str]) -> (GameState, [Vec<u16>; 2], [ObjectId; 2]) {
        let lists = [ids(mine), ids(theirs)];
        let more = vec![PlayerId::P0; mine.len() - 3];
        let mut state = response_game(&lists, &[&ALTERNATE_THREE[..], &more].concat());
        let sage = hand_card(&state, PlayerId::P0, card_id_by_name(SAGE).unwrap());
        cast_sage_until_its_token_enters(&mut state, PlayerId::P0, sage);
        pass_until_stack_empty(&mut state);
        let token = sage_token(&state);
        (state, lists, [sage, token])
    }

    /// The original Sage dies and is then exiled while its token lives on.
    /// Both viewers saw every move, so the token can still be played with.
    /// After a hidden zone, or back from one, the original is not followed.
    #[test]
    fn issue1128_a_sage_token_outlives_its_original() {
        let (mut state, lists, [sage, token]) = sage_game(
            &["Lightning Bolt", SAGE, "Lightning Bolt"],
            &["Lightning Bolt", "Lightning Bolt", "Island"],
        );
        // P1 kills the original on P0's turn.
        pass(&mut state, 1);
        let red = [(ManaColor::R, 1)];
        cast(
            &mut state,
            PlayerId::P1,
            "Lightning Bolt",
            &red,
            Target::Object(sage),
        );
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(sage).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(token).zone, Zone::Battlefield);
        for player in [PlayerId::P0, PlayerId::P1] {
            float(&mut state, player, &red);
        }
        check(&state, &lists, "the original Sage died", Next::BoltToken);
        put(&mut state, sage, Zone::Exile);
        check(
            &state,
            &lists,
            "the original Sage was exiled",
            Next::BoltToken,
        );
        for hidden_then_public in [Zone::Hand, Zone::Graveyard] {
            put(&mut state, sage, hidden_then_public);
            refused(&state, &lists, "the original Sage was in a hand");
        }
    }

    /// A token that is gone keeps no link to its original, wherever it was
    /// last. The original can go back to a hand and the game still exports.
    #[test]
    fn issue1128_a_sage_token_that_ceased_blocks_no_later_export() {
        for zone in [Zone::Graveyard, Zone::Exile, Zone::Hand, Zone::Library] {
            let (mut state, lists, [sage, token]) = sage_game(
                &["Lightning Bolt", SAGE, "Lotus Petal"],
                &["Lightning Bolt", "Island", "Island"],
            );
            put(&mut state, token, zone);
            sba_fixed_point(&mut state);
            assert!(ceased_copy_v1(&state, token), "{zone:?}");
            put(&mut state, sage, Zone::Hand);
            // The next cast ends the game's record of the mana spent on Sage.
            let petal = hand_card(
                &state,
                PlayerId::P0,
                card_id_by_name("Lotus Petal").unwrap(),
            );
            act(&mut state, Action::CastSpell(petal)).unwrap();
            pass_until_stack_empty(&mut state);
            let label = format!("the token ceased in {zone:?}");
            check(&state, &lists, &label, Next::Priority);
            copies_are_gone(&state, &lists, &[], &label);
        }
    }

    /// The token dies while Snap still targets it. That spell names the
    /// token, which names its original, until it leaves. (A second Lightning
    /// Bolt would be refused: its hand card could be either of two.)
    #[test]
    fn issue1128_a_dead_sage_token_that_a_waiting_spell_targets_exports_and_resumes() {
        let (mut state, lists, [sage, token]) = sage_game(
            &["Lightning Bolt", SAGE, "Snap", "Lotus Petal"],
            &["Lightning Bolt", "Lightning Bolt", "Island"],
        );
        let red = [(ManaColor::R, 1)];
        let aim = Target::Object(token);
        let blue = [(ManaColor::U, 1), (ManaColor::C, 1)];
        cast(&mut state, PlayerId::P0, "Snap", &blue, aim);
        pass(&mut state, 1);
        cast(&mut state, PlayerId::P1, "Lightning Bolt", &red, aim);
        float(&mut state, PlayerId::P1, &red);
        pass(&mut state, 2);
        assert!(ceased_copy_v1(&state, token));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].targets, [aim]);
        check(&state, &lists, "the target died", Next::Settle);
        let mut hidden = state.clone();
        put(&mut hidden, sage, Zone::Hand);
        refused(&hidden, &lists, "a dead token's original is in a hand");
        pass_until_stack_empty(&mut state);
        let petal = hand_card(
            &state,
            PlayerId::P0,
            card_id_by_name("Lotus Petal").unwrap(),
        );
        act(&mut state, Action::CastSpell(petal)).unwrap();
        pass_until_stack_empty(&mut state);
        check(&state, &lists, "nothing names the token", Next::Priority);
        copies_are_gone(&state, &lists, &[], "nothing names the token");
    }

    /// An exported game can't link the last stats of a sacrificed creature to
    /// its card any more. A land that was a creature as it paid for casualty
    /// is still accepted there.
    #[test]
    fn issue1621_an_animated_land_paid_for_casualty_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(
                me,
                &["Mishra's Foundry", "Make Disappear", "Island"],
                &["Lightning Bolt", "Burst Lightning", "Island"],
            );
            let id = |name| card_id_by_name(name).unwrap();
            let foundry = hand_card(&state, me, id("Mishra's Foundry"));
            put(&mut state, foundry, Zone::Battlefield);
            float(&mut state, me, &[(ManaColor::C, 2)]);
            advance_until_decision(&mut state);
            act(&mut state, Action::ActivateAbility(foundry, 0)).unwrap();
            pass_until_stack_empty(&mut state);
            let red = [(ManaColor::R, 1)];
            float(&mut state, me, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
            float(&mut state, me.opponent(), &red);
            pass(&mut state, 1);
            let face = Target::Player(me);
            let bolt = cast(&mut state, me.opponent(), "Lightning Bolt", &red, face);
            // The opponent keeps a response, so that no pass is forced later.
            float(&mut state, me.opponent(), &red);
            pass(&mut state, 1);
            let counter = hand_card(&state, me, id("Make Disappear"));
            act(&mut state, Action::CastSpell(counter)).unwrap();
            loop {
                let action = match advance_until_decision(&mut state) {
                    Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                    Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(bolt)),
                    Decision::CastSpellOrPass { .. } => break,
                    other => panic!("unexpected decision: {other:?}"),
                };
                act(&mut state, action).unwrap();
            }
            assert_eq!(state.objects.get(foundry).zone, Zone::Graveyard);
            assert_eq!(state.stack.len(), 3);
            pass(&mut state, 2);
            keep_target(&mut state, counter);
            pass(&mut state, 1);
            check(&state, &lists, "the casualty copy waits", Next::Priority);
        }
    }

    /// `me` steals Gingerbrute, an artifact creature, with Dominate and
    /// sacrifices it for Troublemaker Ouphe's bargain. Stops where `me` has
    /// priority with the Ouphe on the stack.
    fn stolen_bargain(me: PlayerId) -> (GameState, [Vec<u16>; 2]) {
        let opponent = me.opponent();
        let (mut state, lists) = game(
            me,
            &["Dominate", "Troublemaker Ouphe", "Island"],
            &["Gingerbrute", "Lightning Bolt", "Burst Lightning"],
        );
        let id = |name| card_id_by_name(name).unwrap();
        let stolen = hand_card(&state, opponent, id("Gingerbrute"));
        put(&mut state, stolen, Zone::Battlefield);
        let mana = [(ManaColor::U, 2), (ManaColor::C, 2)];
        cast(&mut state, me, "Dominate", &mana, Target::Object(stolen));
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(stolen).controller, me);
        bargained_ouphe(&mut state, me, stolen);
        assert!(state.players[opponent.index()].graveyard.contains(&stolen));
        (state, lists)
    }

    /// `me` casts Troublemaker Ouphe and sacrifices `paid` for its bargain.
    fn bargained_ouphe(state: &mut GameState, me: PlayerId, paid: ObjectId) {
        float(state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        let ouphe = card_id_by_name("Troublemaker Ouphe").unwrap();
        let ouphe = hand_card(state, me, ouphe);
        act(state, Action::CastSpell(ouphe)).unwrap();
        loop {
            let action = match advance_until_decision(state) {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(candidates.contains(&paid));
                    Action::ChooseCostTarget(paid)
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected decision: {other:?}"),
            };
            act(state, action).unwrap();
        }
        // The opponent keeps a response, so that no pass is forced.
        float(state, me.opponent(), &[(ManaColor::R, 1)]);
    }

    /// Blightsteel Colossus pays and is shuffled into its owner's library
    /// (#1654). Nobody may know where it is, so the waiting spell can't be
    /// exported, as before.
    #[test]
    fn issue1654_a_payment_in_a_library_is_not_exported() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(
                me,
                &["Blightsteel Colossus", "Troublemaker Ouphe", "Island"],
                &["Llanowar Elves", "Lightning Bolt", "Burst Lightning"],
            );
            let colossus = card_id_by_name("Blightsteel Colossus").unwrap();
            let colossus = hand_card(&state, me, colossus);
            put(&mut state, colossus, Zone::Battlefield);
            bargained_ouphe(&mut state, me, colossus);
            assert_eq!(state.objects.get(colossus).zone, Zone::Library);
            assert!(!halts(state.clone()));
            refused(&state, &lists, "a payment in a library");
        }
    }

    /// An export still names the stolen card in the move that paid, but not in
    /// the sacrifice before it (#1645). The paid spell resolves there as well.
    #[test]
    fn issue1645_a_stolen_payment_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = stolen_bargain(me);
            check(&state, &lists, "the Ouphe waits", Next::Priority);
            pass(&mut state, 1);
            assert_eq!(state.priority_player, me.opponent());
            check(&state, &lists, "the Ouphe resolves", Next::Priority);
        }
    }

    /// Whether the game stops before the stack is empty.
    fn halts(mut state: GameState) -> bool {
        for _ in 0..16 {
            match advance_until_decision(&mut state) {
                Decision::Halted { .. } => return true,
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return false,
                Decision::CastSpellOrPass { .. } => {}
                other => panic!("unexpected decision: {other:?}"),
            }
            if act(&mut state, Action::Pass).is_err() {
                return true;
            }
        }
        panic!("the stack never emptied");
    }

    /// The history rows of the one sacrifice and of the move after it, each
    /// with the object it names.
    fn payment_rows(state: &GameState) -> [(usize, ObjectId); 2] {
        let mut rows = Vec::new();
        for (at, event) in state.engine.event_history.iter().enumerate() {
            match event {
                CommittedEvent::Sacrificed { object, .. } => {
                    assert!(rows.is_empty());
                    rows.push((at, *object));
                }
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Battlefield,
                    ..
                } => rows.push((at, *object)),
                _ => {}
            }
        }
        rows.try_into().unwrap()
    }

    /// Makes `player` the one who controlled the permanent in `row`.
    fn blame(state: &mut GameState, row: usize, player: PlayerId) {
        match state.engine.event_history.get_mut(row) {
            Some(
                CommittedEvent::Sacrificed {
                    controller_before, ..
                }
                | CommittedEvent::ZoneChange {
                    controller_before, ..
                },
            ) => *controller_before = player,
            other => panic!("unexpected row: {other:?}"),
        }
    }

    /// In an export a placeholder stands for the sacrificed permanent. It
    /// proves nothing for another player, card, owner or generation.
    #[test]
    fn issue1645_an_exported_payment_needs_its_own_sacrifice() {
        let island = card_id_by_name("Island").unwrap();
        for me in [PlayerId::P0, PlayerId::P1] {
            let owner = me.opponent();
            let (state, lists) = stolen_bargain(me);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|e| panic!("{at}: {e:?}"));
                    let game = out.state;
                    let paid = game.stack[0].v4.paid_cost_refs[0];
                    assert_eq!((paid.owner, paid.controller), (owner, owner));
                    let [(sacrifice, stand_in), (left, moved)] = payment_rows(&game);
                    assert_eq!(moved, paid.object, "{at}");
                    assert_ne!(stand_in, paid.object, "{at}");
                    assert!(!halts(game.clone()), "{at}");
                    let edits: [&dyn Fn(&mut GameState); 6] = [
                        &|s| blame(s, sacrifice, owner),
                        &|s| blame(s, left, owner),
                        &|s| s.objects.get_mut(stand_in).card_def = island,
                        &|s| s.objects.get_mut(stand_in).owner = me,
                        &|s| s.objects.get_mut(stand_in).zone_change_count = 1,
                        &|s| s.stack[0].v4.paid_cost_refs[0].zone_change_count += 1,
                    ];
                    for (index, edit) in edits.into_iter().enumerate() {
                        let mut altered = game.clone();
                        edit(&mut altered);
                        assert!(halts(altered), "{at}, edit {index}");
                    }
                }
            }
        }
    }
}
