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
}

/// Spells cast by paying X life (#1532). The payment is public, but the game
/// records it just before the cast that shows the card.
#[cfg(feature = "eternal-fixtures")]
mod life_payment {
    use super::*;
    use crate::cast_identity_v1::PublicIdentityV1;
    use crate::state::Step;

    const DELUGE: &str = "Toxic Deluge";
    const DELUGE_MANA: [(ManaColor, u8); 2] = [(ManaColor::B, 1), (ManaColor::C, 2)];
    const THEIRS: [&str; 6] = [
        "Lightning Bolt",
        "Island",
        "Island",
        "Island",
        "Island",
        "Island",
    ];

    /// The decklists of a game in which `me` plays `mine`.
    fn decks(me: PlayerId, mine: &[&str], theirs: &[&str]) -> [Vec<u16>; 2] {
        let ids = |names: &[&str]| -> Vec<u16> {
            names
                .iter()
                .map(|name| card_id_by_name(name).unwrap())
                .collect()
        };
        let mut lists = [ids(mine), ids(theirs)];
        if me == PlayerId::P1 {
            lists.reverse();
        }
        lists
    }

    fn in_hand(state: &GameState, player: PlayerId, name: &str) -> ObjectId {
        hand_card(state, player, card_id_by_name(name).unwrap())
    }

    /// `me` casts `name` from their hand for `mana`, and it resolves.
    fn cast_and_resolve(
        state: &mut GameState,
        me: PlayerId,
        name: &str,
        mana: &[(ManaColor, u8)],
    ) -> ObjectId {
        float(state, me, mana);
        let card = in_hand(state, me, name);
        act(state, Action::CastSpell(card)).unwrap();
        pass_until_stack_empty(state);
        card
    }

    /// `me` casts `spell` for `mana` and `x` life, and has priority again.
    /// Fire Covenant deals all its damage to the only creature in play.
    fn pay_life(
        state: &mut GameState,
        me: PlayerId,
        spell: ObjectId,
        mana: &[(ManaColor, u8)],
        x: u16,
    ) {
        let life = state.players[me.index()].life;
        float(state, me, mana);
        act(state, Action::CastSpell(spell)).unwrap();
        let mut damage = 0;
        loop {
            let action = match advance_until_decision(state) {
                Decision::CastSpellOrPass { player, .. } => {
                    assert_eq!(player, me);
                    break;
                }
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(x),
                Decision::ChooseTargets { legal_targets, .. } if damage < x => {
                    damage += 1;
                    Action::ChooseTarget(legal_targets[0])
                }
                Decision::ChooseTargets { .. } => Action::FinishEffectSelection,
                other => panic!("announcing X = {x}: {other:?}"),
            };
            act(state, action).unwrap();
        }
        let row = state.stack.last().unwrap();
        assert_eq!((row.source, row.v4.x_value), (spell, x));
        assert_eq!(state.players[me.index()].life, life - i32::from(x));
        // The opponent keeps a response, so that no pass is forced.
        float(state, me.opponent(), &[(ManaColor::R, 1)]);
    }

    /// Both players only pass until the main phase of `me`'s next turn.
    fn pass_to_next_turn(state: &mut GameState, me: PlayerId) {
        let turn = state.turn;
        loop {
            let decision = advance_until_decision(state);
            if state.turn > turn && state.active_player == me && state.step == Step::Main1 {
                return;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                other => panic!("passing the turn: {other:?}"),
            };
            act(state, action).unwrap();
        }
    }

    /// `check`, and what each payment names in every export: the spell, while
    /// that cast waits on the stack. Later it names a placeholder, which
    /// shows the card only to the viewers in `knew`. The rest of the payment
    /// is unchanged, and the receipt of the same cast shows both players the
    /// card.
    fn check_payments(state: &GameState, lists: &[Vec<u16>; 2], label: &str, knew: &[PlayerId]) {
        let next = if state.stack.is_empty() {
            Next::Priority
        } else {
            Next::Settle
        };
        check(state, lists, label, next);
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(state, viewer, lists)).unwrap();
                let history = &out.state.engine.event_history;
                let mut payments = 0;
                for (index, event) in state.engine.event_history.iter().enumerate() {
                    let CommittedEvent::CastLifeXPaidV1 {
                        spell, stack_item, ..
                    } = event
                    else {
                        continue;
                    };
                    payments += 1;
                    let mut shown = history[index].clone();
                    let CommittedEvent::CastLifeXPaidV1 { spell: name, .. } = &mut shown else {
                        panic!("{at}: the payment moved");
                    };
                    let name = std::mem::replace(name, *spell);
                    assert_eq!(&shown, event, "{at}");
                    let waiting = out
                        .state
                        .stack
                        .iter()
                        .find(|row| row.v4.stack_item_id == *stack_item);
                    if let Some(row) = waiting {
                        assert_eq!(name, row.source, "{at}");
                    } else {
                        let handle = &out.handles[name.0 as usize];
                        assert!(
                            matches!(handle, HandleV1::H { e, named, .. }
                                if *e as usize == index && *named == knew.contains(&viewer)),
                            "{at}: {handle:?}"
                        );
                    }
                    let card = PublicIdentityV1::Known {
                        card_def: state.objects.get(*spell).card_def,
                    };
                    assert!(
                        history.iter().any(|event| matches!(event,
                            CommittedEvent::PublishedCastIdentityV1 { receipt }
                                if receipt.stack_item_id == *stack_item
                                    && receipt.public_identity == card)),
                        "{at}"
                    );
                }
                assert!(payments > 0, "{at}");
            }
        }
    }

    /// Each player casts `name` from a hand the other has not seen, for no
    /// life and for two. Both views export while the spell waits, once it has
    /// resolved and on the caster's next turn. The exported spell resolves
    /// with the same X as the real one.
    fn check_life_spell(name: &str, mana: &[(ManaColor, u8)]) {
        for me in [PlayerId::P0, PlayerId::P1] {
            for x in [0, 2] {
                let at = |when: &str| format!("{name}, {me:?}, X = {x}, {when}");
                let goblin = "Goblin Piledriver";
                let lists = decks(
                    me,
                    &[name, goblin, "Swamp", "Swamp", "Swamp", "Swamp"],
                    &THEIRS,
                );
                let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
                let red = [(ManaColor::R, 1), (ManaColor::C, 1)];
                let goblin = cast_and_resolve(&mut state, me, goblin, &red);
                let spell = in_hand(&state, me, name);
                pay_life(&mut state, me, spell, mana, x);
                check_payments(&state, &lists, &at("waiting"), &[me]);
                pass_until_stack_empty(&mut state);
                assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
                // Each of the three spells needs X = 2 to kill the Goblin.
                let died = state.objects.get(goblin).zone == Zone::Graveyard;
                assert_eq!(died, x == 2, "{}", at("resolved"));
                check_payments(&state, &lists, &at("resolved"), &[me]);
                pass_to_next_turn(&mut state, me);
                check_payments(&state, &lists, &at("two turns later"), &[me]);
            }
        }
    }

    #[test]
    fn issue1532_toxic_deluge_exports_from_its_cast_to_later_turns() {
        check_life_spell(DELUGE, &DELUGE_MANA);
    }

    #[test]
    fn issue1532_fire_covenant_exports_from_its_cast_to_later_turns() {
        let mana = [(ManaColor::B, 1), (ManaColor::R, 1), (ManaColor::C, 1)];
        check_life_spell("Fire Covenant", &mana);
    }

    #[test]
    fn issue1532_vicious_rivalry_exports_from_its_cast_to_later_turns() {
        let mana = [(ManaColor::B, 1), (ManaColor::G, 1), (ManaColor::C, 2)];
        check_life_spell("Vicious Rivalry", &mana);
    }

    /// While the spell waits, the exported payment names the spell itself, so
    /// a loaded game proves it as strictly as the original does. It refuses a
    /// payment that names a placeholder, another player, another amount or
    /// another cast.
    #[test]
    fn issue1532_an_altered_life_payment_is_refused() {
        type Change = fn(&mut GameState);
        fn payment(state: &mut GameState) -> &mut CommittedEvent {
            let mut events = state.engine.event_history.iter_mut();
            events
                .find(|event| matches!(event, CommittedEvent::CastLifeXPaidV1 { .. }))
                .unwrap()
        }
        let wrong = "spell X disagrees with its additional life payment";
        let changes: [(Change, &str); 4] = [
            (
                |state| {
                    let owner = state.objects.get(state.stack[0].source).owner;
                    let (placeholder, _) = state
                        .objects
                        .iter()
                        .find(|(_, card)| card.owner == owner && card.zone == Zone::Command)
                        .unwrap();
                    if let CommittedEvent::CastLifeXPaidV1 { spell, .. } = payment(state) {
                        *spell = placeholder;
                    }
                },
                wrong,
            ),
            (
                |state| {
                    if let CommittedEvent::CastLifeXPaidV1 { player, .. } = payment(state) {
                        *player = player.opponent();
                    }
                },
                wrong,
            ),
            (
                |state| {
                    if let CommittedEvent::CastLifeXPaidV1 { amount, .. } = payment(state) {
                        *amount += 1;
                    }
                },
                wrong,
            ),
            (
                |state| {
                    if let CommittedEvent::CastLifeXPaidV1 { stack_item, .. } = payment(state) {
                        stack_item.0 += 1;
                    }
                },
                "spell lost its additional life payment",
            ),
        ];
        let template = import_template();
        for me in [PlayerId::P0, PlayerId::P1] {
            let goblin = "Goblin Piledriver";
            let lists = decks(
                me,
                &[DELUGE, goblin, "Swamp", "Swamp", "Swamp", "Swamp"],
                &THEIRS,
            );
            let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
            let red = [(ManaColor::R, 1), (ManaColor::C, 1)];
            // The receipt of this older cast names a placeholder in an export.
            cast_and_resolve(&mut state, me, goblin, &red);
            let spell = in_hand(&state, me, DELUGE);
            pay_life(&mut state, me, spell, &DELUGE_MANA, 2);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("caster {me:?}, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload =
                        PayloadV1::new(&out, &template, viewer, 0).expect("fresh surface");
                    if let Err(error) = payload.import() {
                        panic!("{at}: {error}");
                    }
                    for (change, expected) in changes {
                        refuse_altered(payload.clone(), out.state.clone(), change, expected);
                    }
                }
            }
        }
    }

    /// Games that look the same to a viewer export the same bytes. The
    /// opponent does not learn which of two copies the life paid for, how
    /// often that copy had moved, or whether the caster holds the other. The
    /// caster learns nothing of the opponent's hand.
    #[test]
    fn issue1532_a_life_payment_shows_neither_player_a_hidden_card() {
        let two = [DELUGE, DELUGE, "Swamp", "Mountain", "Lotus Petal"];
        let one = ["Mountain", DELUGE, "Lotus Petal", "Swamp", DELUGE];
        let theirs = ["Lightning Bolt", "Island", "Forest", "Island", "Plains"];
        let others = ["Plains", "Island", "Lightning Bolt", "Forest", "Island"];
        for me in [PlayerId::P0, PlayerId::P1] {
            let lists = decks(me, &two, &theirs);
            // The first card goes back into the library and is drawn again.
            let world = |mine: &[&str], theirs: &[&str], cast_redrawn: bool| {
                let dealt = decks(me, mine, theirs);
                let mut state = copy_game_starting(&dealt, &ALTERNATE_THREE, me);
                let redrawn = state.players[me.index()].hand[0];
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(redrawn, Zone::Library),
                );
                propose_and_commit(&mut state, ProposedEvent::draw(me));
                assert_eq!(state.objects.get(redrawn).zone, Zone::Hand);
                let kept = in_hand(&state, me, DELUGE);
                assert_ne!(kept, redrawn);
                let spell = if cast_redrawn { redrawn } else { kept };
                pay_life(&mut state, me, spell, &DELUGE_MANA, 2);
                state
            };
            let same_to_opponent = vec![
                world(&two, &theirs, false),
                world(&two, &theirs, true),
                world(&one, &theirs, false),
            ];
            let same_to_caster = vec![world(&one, &theirs, false), world(&one, &others, false)];
            for (viewer, mut worlds) in [(me.opponent(), same_to_opponent), (me, same_to_caster)] {
                for when in ["waiting", "resolved", "two turns later"] {
                    for state in &mut worlds {
                        match when {
                            "resolved" => {
                                pass_until_stack_empty(state);
                            }
                            "two turns later" => pass_to_next_turn(state, me),
                            _ => {}
                        }
                    }
                    for (mode, export) in EXPORT_MODES {
                        let at = format!("{when}, {mode}, caster {me:?}, viewer {viewer:?}");
                        let bytes = |state: &GameState| {
                            export(&token_input(state, viewer, &lists))
                                .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                                .bytes
                        };
                        let first = bytes(&worlds[0]);
                        assert!(
                            worlds[1..].iter().all(|state| bytes(state) == first),
                            "{at} saw a hidden card"
                        );
                    }
                }
            }
        }
    }

    /// Reckless Impulse shows both players the card before it is cast. Its
    /// payment names the card to both of them once the spell has resolved, as
    /// it did before #1532. The spell also exports while it waits.
    #[test]
    fn issue1532_a_card_shown_before_its_cast_keeps_its_export() {
        let both = [PlayerId::P0, PlayerId::P1];
        for me in both {
            let impulse = "Reckless Impulse";
            let lists = decks(
                me,
                &[
                    impulse, "Swamp", "Swamp", DELUGE, "Mountain", "Swamp", "Swamp",
                ],
                &THEIRS,
            );
            let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
            let spell = state.players[me.index()].library[0];
            let red = [(ManaColor::R, 1), (ManaColor::C, 1)];
            cast_and_resolve(&mut state, me, impulse, &red);
            assert_eq!(state.objects.get(spell).zone, Zone::Exile);
            pay_life(&mut state, me, spell, &DELUGE_MANA, 2);
            let waiting = state.clone();
            // The later positions exported before #1532 as well, so they come
            // first.
            pass_until_stack_empty(&mut state);
            check_payments(&state, &lists, "shown, resolved", &both);
            pass_to_next_turn(&mut state, me);
            check_payments(&state, &lists, "shown, two turns later", &both);
            check_payments(&waiting, &lists, "shown, waiting", &both);
        }
    }

    /// Krosan Reclamation shuffles the resolved spell away, so that nobody
    /// can follow the card. Its payment does not point at it in the library,
    /// or in the hand once it is drawn. When the card is cast again, only the
    /// new payment names the spell.
    #[test]
    fn issue1532_a_payment_does_not_follow_its_card_into_a_hidden_zone() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let reclamation = "Krosan Reclamation";
            let lists = decks(
                me,
                &[DELUGE, reclamation, "Swamp", "Swamp", "Swamp", "Swamp"],
                &THEIRS,
            );
            let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
            let spell = in_hand(&state, me, DELUGE);
            pay_life(&mut state, me, spell, &DELUGE_MANA, 2);
            pass_until_stack_empty(&mut state);
            float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            let reclamation = in_hand(&state, me, reclamation);
            act(&mut state, Action::CastSpell(reclamation)).unwrap();
            for target in [Target::Player(me), Target::Object(spell)] {
                act(&mut state, Action::ChooseTarget(target)).unwrap();
            }
            if matches!(
                advance_until_decision(&mut state),
                Decision::ChooseTargets {
                    can_finish: true,
                    ..
                }
            ) {
                act(&mut state, Action::FinishEffectSelection).unwrap();
            }
            pass_until_stack_empty(&mut state);
            assert_eq!(state.objects.get(spell).zone, Zone::Library);
            check_payments(&state, &lists, "shuffled away", &[me]);
            while state.objects.get(spell).zone == Zone::Library {
                propose_and_commit(&mut state, ProposedEvent::draw(me));
            }
            assert_eq!(state.objects.get(spell).zone, Zone::Hand);
            check_payments(&state, &lists, "drawn again", &[me]);
            pay_life(&mut state, me, spell, &DELUGE_MANA, 1);
            check_payments(&state, &lists, "cast again", &[me]);
            pass_until_stack_empty(&mut state);
            check_payments(&state, &lists, "resolved again", &[me]);
        }
    }

    /// Two games differ only in which creature the caster has face down. The
    /// opponent may not look at it. Every export after v1 refuses both games
    /// in the same words, before the life payment, while the spell waits and
    /// after it has resolved.
    #[test]
    fn issue1532_a_face_down_creature_keeps_the_newer_exports_closed() {
        let morphs = ["Exalted Angel", "Birchlore Rangers"];
        for me in [PlayerId::P0, PlayerId::P1] {
            let lists = decks(
                me,
                &[DELUGE, morphs[0], morphs[1], "Swamp", "Swamp", "Swamp"],
                &THEIRS,
            );
            let mut worlds = morphs.map(|name| {
                let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
                let creature = in_hand(&state, me, name);
                // Three colorless mana pay for no other way to cast it.
                float(&mut state, me, &[(ManaColor::C, 3)]);
                act(&mut state, Action::CastSpell(creature)).unwrap();
                pass_until_stack_empty(&mut state);
                let creature = state.objects.get(creature);
                assert_eq!(creature.zone, Zone::Battlefield, "{name}");
                assert!(creature.v4.face_down_v1.is_some(), "{name}");
                state
            });
            for when in ["before the cast", "waiting", "resolved"] {
                for state in &mut worlds {
                    if when == "waiting" {
                        let spell = in_hand(state, me, DELUGE);
                        pay_life(state, me, spell, &DELUGE_MANA, 0);
                    } else {
                        pass_until_stack_empty(state);
                    }
                    for (mode, export) in &EXPORT_MODES[1..] {
                        assert_export_refused(
                            export(&token_input(state, me.opponent(), &lists)),
                            RefusalCodeV1::R2,
                            "active face-down object is not representable in infoset v2",
                            &format!("{when}, {mode}, caster {me:?}"),
                        );
                    }
                }
            }
        }
    }
}
