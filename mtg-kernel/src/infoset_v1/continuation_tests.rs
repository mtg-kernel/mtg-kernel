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
/// passes until the stack is empty. `Through` also answers every other choice,
/// after it uses the card of the given name. `PassTurn` passes until the other
/// player's first main phase. Only Eternal builds have the cards for the last
/// six.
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
    UntapLand,
    Through(Option<&'static str>),
    PassTurn,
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
        Next::UntapLand => {
            answer(
                session,
                |a| matches!(a, Semantic::ChooseEffectTarget { .. }),
                at,
            );
            let done = |a: &Semantic| matches!(a, Semantic::FinishEffectSelection { .. });
            let menu = session.diagnostic_current_action_semantics().unwrap();
            if menu.iter().any(done) {
                answer(session, done, at);
            }
            let state = session.game_state();
            assert!(state.stack.iter().all(|row| !row.is_copy), "{at}");
            let mut cards = state.players.iter().flat_map(|p| &p.battlefield);
            assert!(cards.all(|&id| !state.objects.get(id).tapped), "{at}");
            play(session, Next::Settle, at);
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
        Next::Through(card) => {
            if let Some(name) = card {
                let id = card_id_by_name(name).unwrap();
                answer(
                    session,
                    |a| {
                        matches!(a, Semantic::CastSpell { source, .. }
                            | Semantic::ActivateAbility { source, .. } if source.card_db_id == id)
                    },
                    at,
                );
            }
            for _ in 0..64 {
                let menu = session
                    .diagnostic_current_action_semantics()
                    .unwrap_or_else(|| panic!("{at}: {:?}", session.current_response()));
                let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
                if pass.is_some() && session.game_state().stack.is_empty() {
                    return;
                }
                let index = pass.unwrap_or(menu.len() - 1) as u32;
                resume_with(session, index).unwrap_or_else(|error| panic!("{at}: {error}"));
            }
            panic!("{at}: the stack never emptied");
        }
        Next::PassTurn => {
            let player = session.game_state().active_player;
            for _ in 0..64 {
                let state = session.game_state();
                let there = state.active_player != player
                    && state.step == crate::state::Step::Main1
                    && state.stack.is_empty();
                let menu = session
                    .diagnostic_current_action_semantics()
                    .unwrap_or_else(|| panic!("{at}: {:?}", session.current_response()));
                let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
                if there && pass.is_some() {
                    return;
                }
                let index = pass.unwrap_or(menu.len() - 1) as u32;
                resume_with(session, index).unwrap_or_else(|error| panic!("{at}: {error}"));
            }
            panic!("{at}: the next turn never came");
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
    check_views(native, lists, label, next, &[PlayerId::P0, PlayerId::P1]);
}

/// `check` for the exports of these viewers only.
fn check_views(
    native: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    next: Next,
    viewers: &[PlayerId],
) {
    let template = import_template();
    let mut original =
        FastActorSessionV1::import_infoset_with_surface_v1(&template, native.clone(), 0, None);
    play(&mut original, next, label);
    let expected = public_outcome(original.game_state());
    for (mode, export) in EXPORT_MODES {
        for &viewer in viewers {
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
                    crate::eternal_cards_v1::owned_draws_v1::row_hashes::rebuild_v1(
                        &out.state,
                        &mut rebuilt,
                    )
                    .unwrap();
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
    use crate::state::{StackItemKind, Step};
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
            // Only a token needs the receipt of its original's cast, so this
            // export holds none.
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, {me:?}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists));
                    let out = out.unwrap_or_else(|e| panic!("{at}: {e:?}")).state;
                    let waiting = out.stack.last().unwrap().source;
                    let origin = out.objects.get(waiting).spell_copy_origin.unwrap();
                    let kept = |event: &CommittedEvent| {
                        matches!(event, CommittedEvent::PublishedCastIdentityV1 { receipt }
                            if receipt.spell == origin.parent)
                    };
                    assert!(!out.engine.event_history.iter().any(kept), "{at}");
                }
            }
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
            assert!(!ceased_copy_v1(&state, token), "{zone:?}");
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

    /// `me` has Chandra in play and casts `name`, and she copies it. Stops at
    /// the choice the copy asks for while it resolves, and returns the
    /// original spell. The other player holds a Lightning Bolt and its mana.
    fn resolving_copy(
        state: &mut GameState,
        me: PlayerId,
        name: &str,
        mana: &[(ManaColor, u8)],
        target: Option<Target>,
    ) -> ObjectId {
        let card = |state: &GameState, name| hand_card(state, me, card_id_by_name(name).unwrap());
        float(state, me.opponent(), &[(ManaColor::R, 1)]);
        float(state, me, &[(ManaColor::R, 2), (ManaColor::C, 4)]);
        let chandra = card(state, "Chandra, Hope's Beacon");
        act(state, Action::CastSpell(chandra)).unwrap();
        pass_until_stack_empty(state);
        float(state, me, mana);
        let spell = card(state, name);
        act(state, Action::CastSpell(spell)).unwrap();
        if let Some(target) = target {
            act(state, Action::ChooseTarget(target)).unwrap();
        }
        loop {
            let decision = advance_until_decision(state);
            let engine = &state.engine;
            let effect = engine.pending_effect.as_ref();
            if engine.pending_optional_cost.is_some()
                || effect.is_some_and(|effect| effect.resolving_item.is_copy)
            {
                return spell;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
                Decision::ChooseEffectTargets {
                    can_finish: true, ..
                } => Action::FinishEffectSelection,
                other => panic!("{name}: {other:?}"),
            };
            act(state, action).unwrap();
        }
    }

    /// The copy waits on the stack during its own choice, above `original`.
    /// Every export keeps the link between the two.
    fn check_resolving_copy(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        original: ObjectId,
        label: &str,
        next: Next,
    ) {
        assert_eq!(state.stack.len(), 2, "{label}");
        assert_eq!(state.stack[0].source, original, "{label}");
        assert!(state.stack[1].is_copy, "{label}");
        assert!(!ceased_copy_v1(state, state.stack[1].source), "{label}");
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(state, viewer, lists))
                    .unwrap_or_else(|e| panic!("{at}: {e:?}"));
                let [spell, copy] = out.state.stack.as_slice() else {
                    panic!("{at}: {:?}", out.state.stack);
                };
                assert!(copy.is_copy, "{at}");
                let object = out.state.objects.get(copy.source);
                let origin = object.spell_copy_origin.unwrap();
                assert_eq!(origin.parent, spell.source, "{at}");
                let native = state.objects.get(state.stack[1].source);
                assert_eq!(object.owner, native.owner, "{at}");
                let parent_owner = native.spell_copy_origin.unwrap().parent_owner;
                assert_eq!(origin.parent_owner, parent_owner, "{at}");
            }
        }
        check(state, lists, label, next);
    }

    /// A copy of Snap has returned a token and asks which lands to untap. It
    /// is back on the stack for that choice, so it hasn't ceased.
    #[test]
    fn issue1585_a_resolving_snap_copy_keeps_its_original() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(
                me,
                &["Chandra, Hope's Beacon", "Snap", "Island"],
                &["Lightning Bolt", "Island", "Island"],
            );
            let land = hand_card(&state, me, card_id_by_name("Island").unwrap());
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change_to_battlefield_tapped(land),
            );
            let token = create_token(&mut state, me.opponent());
            let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
            let aim = Some(Target::Object(token));
            let snap = resolving_copy(&mut state, me, "Snap", &mana, aim);
            assert_eq!(state.objects.get(token).zone, Zone::Hand);
            let label = format!("{me:?}, a copy of Snap");
            check_resolving_copy(&state, &lists, snap, &label, Next::UntapLand);
        }
    }

    /// The engine can't finish a copy that waits at an optional cost, so it
    /// halts the game there. Once it can, this position needs
    /// `check_resolving_copy` too.
    #[test]
    fn issue1585_a_copy_with_an_optional_cost_halts_the_game() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, _) = game(
                me,
                &["Chandra, Hope's Beacon", "Highway Robbery", "Mountain"],
                &["Lightning Bolt", "Island", "Island"],
            );
            let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
            assert!(state.engine.halted.is_none());
            resolving_copy(&mut state, me, "Highway Robbery", &mana, None);
            assert!(state.engine.halted.is_some());
        }
    }

    /// Talon Gates of Madara phases the Sage token out. It is on no list
    /// while it is away, but it still exists and still names its original.
    #[test]
    fn issue1585_a_phased_out_sage_token_exports_and_resumes() {
        const GATES: &str = "Talon Gates of Madara";
        let (mut state, lists, [_, token]) = sage_game(
            &["Lightning Bolt", SAGE, GATES],
            &["Lightning Bolt", "Island", "Island"],
        );
        let gates = hand_card(&state, PlayerId::P0, card_id_by_name(GATES).unwrap());
        act(&mut state, Action::PlayLand(gates)).unwrap();
        advance_until_decision(&mut state);
        act(&mut state, Action::ChooseTarget(Target::Object(token))).unwrap();
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(token).zone, Zone::Command);
        assert!(!ceased_copy_v1(&state, token));
        check(&state, &lists, "the token phased out", Next::Priority);
        // Its creation and its original's cast went along: the engine still
        // knows the token once it is back.
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{mode}, {viewer:?}");
                let out = export(&token_input(&state, viewer, &lists));
                let mut back = out.unwrap_or_else(|e| panic!("{at}: {e:?}")).state;
                crate::eternal_e5a_v1::phasing::phase_in(&mut back, PlayerId::P0);
                let token = sage_token(&back);
                assert_eq!(back.objects.get(token).zone, Zone::Battlefield, "{at}");
                engine::validate_resolved_permanent_copies_v1(&back)
                    .unwrap_or_else(|e| panic!("{at}: {e}"));
            }
        }
    }

    /// Snap returns the Sage token and asks which lands to untap. The token
    /// is in its owner's hand, in plain sight, until that choice is made.
    #[test]
    fn issue1585_a_returned_sage_token_exports_before_it_ceases() {
        for caster in [PlayerId::P0, PlayerId::P1] {
            let mine = ["Lightning Bolt", SAGE, "Snap", "Island"];
            let theirs = ["Snap", "Lightning Bolt", "Island"];
            let (mut state, lists, [_, token]) = sage_game(&mine, &theirs);
            let land = hand_card(&state, caster, card_id_by_name("Island").unwrap());
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change_to_battlefield_tapped(land),
            );
            pass(&mut state, caster.index());
            let blue = [(ManaColor::U, 1), (ManaColor::C, 1)];
            cast(&mut state, caster, "Snap", &blue, Target::Object(token));
            float(&mut state, PlayerId::P1, &[(ManaColor::R, 1)]);
            pass(&mut state, 2);
            assert!(state.players[0].hand.contains(&token));
            assert!(!ceased_copy_v1(&state, token));
            let label = format!("{caster:?} returned the token");
            check(&state, &lists, &label, Next::UntapLand);
        }
    }

    /// A shorter `check`, for these viewers only and with their decisions at
    /// `marks`, that passes priority once.
    fn check_viewers(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        viewers: &[PlayerId],
        marks: Option<&[(usize, usize)]>,
        label: &str,
    ) {
        let template = import_template();
        let mut original =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, state.clone(), 0, None);
        play(&mut original, Next::Priority, label);
        for (mode, export) in EXPORT_MODES {
            for &viewer in viewers {
                let at = format!("{label}, {mode}, {viewer:?}");
                let mut input = token_input(state, viewer, lists);
                input.marks = marks;
                let out = export(&input).unwrap_or_else(|e| panic!("{at}: {e:?}"));
                let payload = PayloadV1::new(&out, &template, viewer, 0).expect("fresh surface");
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                play(&mut imported, Next::Priority, &at);
                assert_eq!(
                    public_outcome(imported.game_state()),
                    public_outcome(original.game_state()),
                    "{at}"
                );
            }
        }
    }

    /// The original Sage dies, and Yawgmoth's Will lets its owner cast it
    /// again while the first token lives on. Everyone saw the card all the
    /// time. If it was in a hand in between, nothing is exported.
    #[test]
    fn issue1585_a_sage_token_outlives_a_second_cast_of_its_original() {
        let (mut state, lists, [sage, token]) = sage_game(
            &["Lightning Bolt", SAGE, "Yawgmoth's Will"],
            &["Lightning Bolt", "Lightning Bolt", "Island"],
        );
        let cast_again = |state: &mut GameState| {
            float(state, PlayerId::P0, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
            act(state, Action::CastSpell(sage)).unwrap();
            advance_until_decision(state);
            assert_eq!(state.stack.len(), 2, "Sage and its trigger");
            let first = state.objects.get(token).spell_copy_origin.unwrap();
            let now = state.objects.get(sage).zone_change_count;
            assert!(first.parent == sage && first.parent_stack_zone_change_count < now);
        };
        pass(&mut state, 1);
        let red = [(ManaColor::R, 1)];
        let aim = Target::Object(sage);
        cast(&mut state, PlayerId::P1, "Lightning Bolt", &red, aim);
        pass_until_stack_empty(&mut state);
        float(&mut state, PlayerId::P1, &red);
        let mut hidden = state.clone();
        put(&mut hidden, sage, Zone::Hand);
        cast_again(&mut hidden);
        refused(&hidden, &lists, "the second cast was from a hand");

        float(
            &mut state,
            PlayerId::P0,
            &[(ManaColor::B, 1), (ManaColor::C, 2)],
        );
        let will = card_id_by_name("Yawgmoth's Will").unwrap();
        let will = hand_card(&state, PlayerId::P0, will);
        act(&mut state, Action::CastSpell(will)).unwrap();
        pass_until_stack_empty(&mut state);
        cast_again(&mut state);
        check(&state, &lists, "the Sage was cast again", Next::Settle);
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(sage).zone, Zone::Battlefield);
        // Two casts of one card and two copies left the stack. Only a viewer
        // who made a decision in between can tell their moves apart.
        let marks = every_event_marks(&state, state.observation_journal.notes());
        let both = [PlayerId::P0, PlayerId::P1];
        let label = "the Sage resolved again";
        check_viewers(&state, &lists, &both, Some(&marks), label);
    }

    /// Snapcaster Mage lets a countered Brain Freeze be cast again while a
    /// Storm copy of the first cast still waits below it.
    #[test]
    fn issue1585_a_storm_copy_outlives_a_second_cast_of_its_original() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(
                me,
                &["Lotus Petal", "Brain Freeze", "Snapcaster Mage"],
                &["Counterspell", "Lightning Bolt", "Island"],
            );
            let card =
                |state: &GameState, name| hand_card(state, me, card_id_by_name(name).unwrap());
            let petal = card(&state, "Lotus Petal");
            act(&mut state, Action::CastSpell(petal)).unwrap();
            pass_until_stack_empty(&mut state);
            let face = Target::Player(opponent);
            let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
            let freeze = cast(&mut state, me, "Brain Freeze", &mana, face);
            pass(&mut state, 1);
            let blue = [(ManaColor::U, 2)];
            let aim = Target::Object(freeze);
            cast(&mut state, opponent, "Counterspell", &blue, aim);
            float(&mut state, opponent, &[(ManaColor::R, 1)]);
            // Brain Freeze is countered, then Storm makes its one copy.
            pass(&mut state, 4);
            let copy = keep_target(&mut state, freeze);
            float(&mut state, me, &mana);
            let mage = card(&state, "Snapcaster Mage");
            act(&mut state, Action::CastSpell(mage)).unwrap();
            pass(&mut state, 2);
            act(&mut state, Action::ChooseTarget(aim)).unwrap();
            pass(&mut state, 2);
            float(&mut state, me, &mana);
            act(&mut state, Action::CastSpell(freeze)).unwrap();
            act(&mut state, Action::ChooseTarget(face)).unwrap();
            advance_until_decision(&mut state);
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [copy, freeze, freeze], "the copy is at the bottom");
            check(&state, &lists, "the spell was cast again", Next::Priority);
        }
    }

    /// Ragavan exiles the opponent's Grapeshot, and `me` casts it. The Storm
    /// copy belongs to `me`, and the card it was made of to the opponent.
    #[test]
    fn issue1585_a_storm_copy_of_an_opponents_card_exports_and_resumes() {
        const RAGAVAN: &str = "Ragavan, Nimble Pilferer";
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(
                me,
                &[RAGAVAN, "Mountain", "Island"],
                &["Lightning Bolt", "Island", "Island", "Grapeshot"],
            );
            let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
            float(&mut state, me, &mana);
            let ragavan = hand_card(&state, me, card_id_by_name(RAGAVAN).unwrap());
            act(&mut state, Action::CastSpell(ragavan)).unwrap();
            // Dash gives it haste.
            act(
                &mut state,
                Action::ChooseCastMode(engine::CastMode::Alternative),
            )
            .unwrap();
            pass_until_stack_empty(&mut state);
            loop {
                let decision = advance_until_decision(&mut state);
                if state.step == Step::Main2 {
                    break;
                }
                let action = match decision {
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![ragavan]),
                    Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
                    other => panic!("{other:?}"),
                };
                act(&mut state, action).unwrap();
            }
            let [shot] = state.exile[..] else {
                panic!("{:?}", state.exile);
            };
            assert_eq!(state.objects.get(shot).owner, opponent);
            float(&mut state, me, &mana);
            float(&mut state, opponent, &[(ManaColor::R, 1)]);
            act(&mut state, Action::CastSpell(shot)).unwrap();
            act(&mut state, Action::ChooseTarget(Target::Player(opponent))).unwrap();
            pass(&mut state, 2);
            check(&state, &lists, "Storm retarget", Next::KeepTargets);
            let copy = keep_target(&mut state, shot);
            let object = state.objects.get(copy);
            let parent_owner = object.spell_copy_origin.unwrap().parent_owner;
            assert_eq!((object.owner, parent_owner), (me, opponent));
            check_resolving_copy(&state, &lists, shot, "the Storm copy waits", Next::Settle);
            pass(&mut state, 2);
            assert!(ceased_copy_v1(&state, copy));
            check(&state, &lists, "the Storm copy is gone", Next::Settle);
            copies_are_gone(&state, &lists, &[copy], "the Storm copy is gone");
            pass_until_stack_empty(&mut state);
            assert_eq!(state.players[opponent.index()].life, 16);
            assert!(state.players[opponent.index()].graveyard.contains(&shot));
            check(&state, &lists, "Grapeshot resolved", Next::Priority);
        }
    }

    /// One Sage makes two tokens, and Snap returns one of them. Once that one
    /// is gone, no Sage is in the hand, so nothing there can be mistaken for
    /// the original that the other token names.
    #[test]
    fn issue1585_a_returned_token_reveals_no_card_in_hand() {
        let lists = [
            ids(&["Lightning Bolt", SAGE, "Lightning Bolt"]),
            ids(&["Snap", "Lightning Bolt", "Island"]),
        ];
        let mut state = response_game(&lists, &ALTERNATE_THREE);
        let sage = hand_card(&state, PlayerId::P0, card_id_by_name(SAGE).unwrap());
        cast_sage_until_its_token_enters(&mut state, PlayerId::P0, sage);
        let token = sage_token(&state);
        let (_, row) = engine::copy_spell_for(&mut state, sage, PlayerId::P0).unwrap();
        engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
        pass_until_stack_empty(&mut state);
        assert_eq!(state.players[0].battlefield.len(), 3);
        pass(&mut state, 1);
        let blue = [(ManaColor::U, 1), (ManaColor::C, 1)];
        let aim = Target::Object(token);
        cast(&mut state, PlayerId::P1, "Snap", &blue, aim);
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(token).zone, Zone::Hand);
        assert!(ceased_copy_v1(&state, token));
        for player in [PlayerId::P0, PlayerId::P1] {
            float(&mut state, player, &[(ManaColor::R, 1)]);
        }
        check(&state, &lists, "one token was returned", Next::BoltToken);
    }

    /// `me` starts and has cast Lightning Bolt and Sage of the Skies: the
    /// game with an empty stack, the decklists, the original Sage and its
    /// token, both in play. `me` holds `card`. The opponent holds `theirs`
    /// and has priority.
    fn sage_answered(
        me: PlayerId,
        card: &str,
        theirs: &[&str],
    ) -> (GameState, [Vec<u16>; 2], [ObjectId; 2]) {
        let mine = ["Lightning Bolt", SAGE, card, "Mountain", "Island"];
        let (mut state, lists) = game(me, &mine, theirs);
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        let sage = hand_card(&state, me, card_id_by_name(SAGE).unwrap());
        cast_sage_until_its_token_enters(&mut state, me, sage);
        pass_until_stack_empty(&mut state);
        let token = sage_token(&state);
        pass(&mut state, 1);
        (state, lists, [sage, token])
    }

    /// The opponent aims Lightning Bolt at the Sage token and then answers it:
    /// Snap returns the token to a hand, or Unexpectedly Absent puts it into
    /// a library. It ceases there, and the Bolt still names it until it finds
    /// its target gone. Returns the original Sage and the Bolt.
    fn departed_target(
        me: PlayerId,
        card: &str,
        zone: Zone,
    ) -> (GameState, [Vec<u16>; 2], [ObjectId; 2]) {
        let (response, mana) = match zone {
            Zone::Hand => ("Snap", vec![(ManaColor::U, 1), (ManaColor::C, 1)]),
            _ => ("Unexpectedly Absent", vec![(ManaColor::W, 2)]),
        };
        let opponent = me.opponent();
        let theirs = ["Lightning Bolt", response, "Counterspell"];
        let (mut state, lists, [sage, token]) = sage_answered(me, card, &theirs);
        let aim = Target::Object(token);
        let red = [(ManaColor::R, 1)];
        let bolt = cast(&mut state, opponent, "Lightning Bolt", &red, aim);
        cast(&mut state, opponent, response, &mana, aim);
        if state.engine.pending_cast.is_some() {
            // Unexpectedly Absent asks for X.
            act(&mut state, Action::ChooseEffectOption(0)).unwrap();
            advance_until_decision(&mut state);
        }
        assert_eq!(state.stack.len(), 2, "{response}");
        // The opponent keeps a response, so that no pass is forced later.
        float(&mut state, opponent, &[(ManaColor::U, 2)]);
        pass(&mut state, 2);
        assert_eq!(state.objects.get(token).zone, zone);
        assert!(ceased_copy_v1(&state, token));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, bolt);
        assert_eq!(state.stack[0].targets, [aim]);
        (state, lists, [sage, bolt])
    }

    /// The position right after the token ceased, and after the Bolt.
    fn check_departed_target(zone: Zone) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, [sage, bolt]) = departed_target(me, "Island", zone);
            let label = format!("{zone:?}, {me:?}");
            check(&state, &lists, &label, Next::Settle);
            let mut hidden = state.clone();
            put(&mut hidden, sage, Zone::Hand);
            refused(&hidden, &lists, &label);
            pass_until_stack_empty(&mut state);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            check(&state, &lists, &label, Next::Priority);
            copies_are_gone(&state, &lists, &[], &label);
        }
    }

    #[test]
    fn issue1585_a_waiting_spell_still_names_a_token_that_ceased_in_a_hand() {
        check_departed_target(Zone::Hand);
    }

    #[test]
    fn issue1585_a_waiting_spell_still_names_a_token_that_ceased_in_a_library() {
        check_departed_target(Zone::Library);
    }

    /// The game goes on above the Bolt after the token ceased: its owner
    /// casts Union of the Third Path and draws a card from the library.
    fn check_departed_target_later(zone: Zone) {
        const UNION: &str = "Union of the Third Path";
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, [_, bolt]) = departed_target(me, UNION, zone);
            let waiting = |state: &GameState| -> Vec<ObjectId> {
                state.stack.iter().map(|row| row.source).collect()
            };
            float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
            let union = hand_card(&state, me, card_id_by_name(UNION).unwrap());
            act(&mut state, Action::CastSpell(union)).unwrap();
            advance_until_decision(&mut state);
            assert_eq!(waiting(&state), [bolt, union]);
            let label = format!("{zone:?}, {me:?}, a spell was cast");
            check(&state, &lists, &label, Next::Settle);
            pass(&mut state, 2);
            assert_eq!(waiting(&state), [bolt]);
            assert_eq!(state.players[me.index()].hand.len(), 1);
            assert_eq!(state.players[me.index()].library.len(), 1);
            let label = format!("{zone:?}, {me:?}, a card was drawn");
            check(&state, &lists, &label, Next::Settle);
            pass_until_stack_empty(&mut state);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            check(&state, &lists, &label, Next::Priority);
            copies_are_gone(&state, &lists, &[], &label);
        }
    }

    #[test]
    fn issue1585_a_token_that_ceased_in_a_hand_stays_named_while_play_goes_on() {
        check_departed_target_later(Zone::Hand);
    }

    #[test]
    fn issue1585_a_token_that_ceased_in_a_library_stays_named_while_play_goes_on() {
        check_departed_target_later(Zone::Library);
    }

    /// The projection an export of `state` reads.
    fn read_for_export(
        state: &GameState,
        notes: &[crate::state::ObservationNoteV1],
        viewer: PlayerId,
        visibility_v2: bool,
    ) -> crate::infoset_v1::projection::ProjectionV1 {
        let tagged = crate::infoset_v1::rewrite::tagged_value(state);
        let kept = crate::infoset_v1::export::named_gone_objects_v1(state, &tagged);
        crate::infoset_v1::projection::project_for_export(state, notes, viewer, visibility_v2, kept)
    }

    /// Both players pass, attack only with their own `attackers` and never
    /// block, until the game is where `until` says.
    fn play_until(
        state: &mut GameState,
        attackers: &[ObjectId],
        until: &dyn Fn(&GameState) -> bool,
    ) {
        loop {
            let decision = advance_until_decision(state);
            if until(state) {
                return;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => {
                    let mut attackers = attackers.to_vec();
                    attackers.retain(|id| state.objects.get(*id).controller == state.active_player);
                    Action::DeclareAttackers(attackers)
                }
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
                other => panic!("{other:?}"),
            };
            act(state, action).unwrap();
        }
    }

    /// The Sage token takes the monarchy from the opponent in combat, so it is
    /// the source of the draw at the end of that turn. The opponent answers
    /// that ability: the token goes to `zone` and ceases there while its
    /// ability waits. A second Sage is still in its owner's library. Returns
    /// the game and the decklists.
    /// With `draw`, the owner then draws a card with Union of the Third Path
    /// while the ability still waits.
    fn monarch_token_left(me: PlayerId, zone: Zone, draw: bool) -> (GameState, [Vec<u16>; 2]) {
        const UNION: &str = "Union of the Third Path";
        const THORN: &str = "Thorn of the Black Rose";
        let (response, mana) = match zone {
            Zone::Hand => ("Snap", vec![(ManaColor::U, 1), (ManaColor::C, 1)]),
            _ => ("Unexpectedly Absent", vec![(ManaColor::W, 2)]),
        };
        let opponent = me.opponent();
        let mut mine = vec!["Lightning Bolt", SAGE, UNION];
        mine.extend(["Mountain", "Island", "Mountain", SAGE]);
        let mut theirs = vec![THORN, response, "Lightning Bolt"];
        theirs.extend(["Mountain"; 4]);
        let (mut state, lists) = game(me, &mine, &theirs);
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        let sage = hand_card(&state, me, card_id_by_name(SAGE).unwrap());
        cast_sage_until_its_token_enters(&mut state, me, sage);
        pass_until_stack_empty(&mut state);
        let token = sage_token(&state);
        // Both players' turns in one round share this number.
        let first = state.turn;
        play_until(&mut state, &[], &|state| {
            state.active_player == opponent && state.step == Step::Main1
        });
        float(
            &mut state,
            opponent,
            &[(ManaColor::B, 1), (ManaColor::C, 3)],
        );
        let thorn = hand_card(&state, opponent, card_id_by_name(THORN).unwrap());
        act(&mut state, Action::CastSpell(thorn)).unwrap();
        pass_until_stack_empty(&mut state);
        assert_eq!(state.monarch, Some(opponent));
        play_until(&mut state, &[token], &|state| {
            state.turn == first + 1 && state.step == Step::End && !state.stack.is_empty()
        });
        assert_eq!(state.monarch, Some(me));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, token);
        pass(&mut state, 1);
        cast(&mut state, opponent, response, &mana, Target::Object(token));
        if state.engine.pending_cast.is_some() {
            // Unexpectedly Absent asks for X.
            act(&mut state, Action::ChooseEffectOption(0)).unwrap();
            advance_until_decision(&mut state);
        }
        // The opponent keeps a response, so that no pass is forced later.
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        pass(&mut state, 2);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, token);
        assert_eq!(state.objects.get(token).zone, zone);
        assert!(ceased_copy_v1(&state, token));
        if draw {
            float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
            let union = hand_card(&state, me, card_id_by_name(UNION).unwrap());
            act(&mut state, Action::CastSpell(union)).unwrap();
            pass(&mut state, 2);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, token);
        }
        (state, lists)
    }

    /// The same without any copied spell. Fractured Identity exiles the
    /// opponent's Thorn of the Black Rose and creates a token that copies it.
    /// The opponent answers the token's own entry ability, and the token goes to
    /// `zone`. Its controller has a real Thorn in the library. With `draw`, they
    /// then draw a card while the ability still waits.
    fn copied_permanent_left(me: PlayerId, zone: Zone, draw: bool) -> (GameState, [Vec<u16>; 2]) {
        const UNION: &str = "Union of the Third Path";
        const THORN: &str = "Thorn of the Black Rose";
        const IDENTITY: &str = "Fractured Identity";
        let opponent = me.opponent();
        let (response, answer) = match zone {
            Zone::Hand => ("Snap", vec![(ManaColor::U, 1), (ManaColor::C, 1)]),
            _ => ("Unexpectedly Absent", vec![(ManaColor::W, 2)]),
        };
        let mut mine = vec![IDENTITY, UNION, "Mountain"];
        mine.extend(["Mountain", "Island", "Mountain", THORN]);
        let mut theirs = vec![THORN, response, "Lightning Bolt"];
        theirs.extend(["Mountain"; 4]);
        let (mut state, lists) = game(me, &mine, &theirs);
        // Both players' turns in one round share this number.
        let first = state.turn;
        play_until(&mut state, &[], &|state| {
            state.active_player == opponent && state.step == Step::Main1
        });
        float(
            &mut state,
            opponent,
            &[(ManaColor::B, 1), (ManaColor::C, 3)],
        );
        let thorn = hand_card(&state, opponent, card_id_by_name(THORN).unwrap());
        act(&mut state, Action::CastSpell(thorn)).unwrap();
        pass_until_stack_empty(&mut state);
        play_until(&mut state, &[], &|state| {
            state.turn == first + 1 && state.step == Step::Main1
        });
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)];
        cast(&mut state, me, IDENTITY, &mana, Target::Object(thorn));
        pass(&mut state, 2);
        assert_eq!(state.stack.len(), 1);
        let token = state.stack[0].source;
        assert!(state.objects.get(token).v4.is_token);
        assert!(state.objects.get(token).spell_copy_origin.is_none());
        pass(&mut state, 1);
        cast(
            &mut state,
            opponent,
            response,
            &answer,
            Target::Object(token),
        );
        if state.engine.pending_cast.is_some() {
            // Unexpectedly Absent asks for X.
            act(&mut state, Action::ChooseEffectOption(0)).unwrap();
            advance_until_decision(&mut state);
        }
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        pass(&mut state, 2);
        assert_eq!(state.objects.get(token).zone, zone);
        assert!(ceased_copy_v1(&state, token));
        if draw {
            float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
            let union = hand_card(&state, me, card_id_by_name(UNION).unwrap());
            act(&mut state, Action::CastSpell(union)).unwrap();
            pass(&mut state, 2);
        }
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, token);
        (state, lists)
    }

    /// Every export shows the gone token as the source of its waiting ability,
    /// as a token in no hand and no library (#1692).
    fn check_gone_source(state: &GameState, lists: &[Vec<u16>; 2], label: &str) {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(state, viewer, lists));
                let out = out.unwrap_or_else(|e| panic!("{at}: {e:?}")).state;
                let source = out.stack[0].source;
                assert!(out.objects.get(source).v4.is_token, "{at}");
                for player in &out.players {
                    assert!(!player.hand.contains(&source), "{at}");
                    assert!(!player.library.contains(&source), "{at}");
                }
            }
        }
    }

    #[test]
    fn issue1692_a_gone_token_stays_the_source_of_the_monarchs_draw() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for (zone, draw) in [
                (Zone::Hand, false),
                (Zone::Hand, true),
                (Zone::Library, false),
                (Zone::Library, true),
            ] {
                let (state, lists) = monarch_token_left(me, zone, draw);
                let label = format!("{me:?}, {zone:?}, {draw}");
                check_gone_source(&state, &lists, &label);
                check(&state, &lists, &label, Next::Settle);
            }
        }
    }

    fn check_copied_permanent(zone: Zone, draw: bool) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = copied_permanent_left(me, zone, draw);
            let label = format!("{me:?}, {zone:?}, {draw}");
            check_gone_source(&state, &lists, &label);
            check(&state, &lists, &label, Next::Settle);
            pass_until_stack_empty(&mut state);
            assert_eq!(state.monarch, Some(me));
            check(&state, &lists, &label, Next::Priority);
        }
    }

    #[test]
    fn issue1692_a_copy_of_a_permanent_that_ceased_in_a_hand_exports_and_resumes() {
        check_copied_permanent(Zone::Hand, false);
        check_copied_permanent(Zone::Hand, true);
    }

    #[test]
    fn issue1692_a_copy_of_a_permanent_that_ceased_in_a_library_exports_and_resumes() {
        check_copied_permanent(Zone::Library, false);
        check_copied_permanent(Zone::Library, true);
    }

    /// Snap returns a Sage of the Skies token: the one the copied spell
    /// became, or one that was never a spell. Once it is gone, an export
    /// counts no Sage in that hand. The other readers of the same game still
    /// count it as a revealed card, as before.
    #[test]
    fn issue1585_only_an_export_forgets_a_returned_token_that_is_gone() {
        use crate::infoset_v1::projection::{project_v1, project_v2};
        let sage_def = card_id_by_name(SAGE).unwrap();
        for me in [PlayerId::P0, PlayerId::P1] {
            for was_a_spell in [true, false] {
                let opponent = me.opponent();
                let theirs = ["Snap", "Lightning Bolt", "Island"];
                let (mut state, lists, [_, copied]) = sage_answered(me, "Island", &theirs);
                let token = if was_a_spell {
                    copied
                } else {
                    propose_and_commit(&mut state, ProposedEvent::create_token(sage_def, me));
                    *state.players[me.index()].battlefield.last().unwrap()
                };
                let object = state.objects.get(token);
                assert!(object.v4.is_token);
                assert_eq!(object.spell_copy_origin.is_some(), was_a_spell);
                let blue = [(ManaColor::U, 1), (ManaColor::C, 1)];
                cast(&mut state, opponent, "Snap", &blue, Target::Object(token));
                pass_until_stack_empty(&mut state);
                float(&mut state, opponent, &[(ManaColor::R, 1)]);
                assert_eq!(state.objects.get(token).zone, Zone::Hand);
                assert!(!state.players[me.index()].hand.contains(&token));
                let notes = state.observation_journal.notes();
                let at = format!("{me:?}, was a spell: {was_a_spell}");
                for read in [
                    project_v1(&state, notes, opponent),
                    project_v2(&state, notes, opponent),
                ] {
                    assert_eq!(read.revealed, [sage_def], "{at}");
                    assert!(!read.hand_facts.is_empty(), "{at}");
                }
                for visibility_v2 in [false, true] {
                    let read = read_for_export(&state, notes, opponent, visibility_v2);
                    assert!(read.revealed.is_empty(), "{at}");
                    assert!(read.hand_facts.is_empty(), "{at}");
                }
                check(&state, &lists, &at, Next::Priority);
            }
        }
    }

    /// A copy of Prismatic Strands resolved and is gone, but its shield lasts
    /// for the turn and still names it as its source. That record holds no
    /// generation, so the opponent, who saw a card of this name leave the
    /// hand, gets no export, as with the shield of a card.
    #[test]
    fn issue1585_a_ceased_copy_whose_shield_lasts_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(
                me,
                &["Prismatic Strands", "Island", "Island"],
                &["Lightning Bolt", "Island", "Island"],
            );
            float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
            float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
            let strands = card_id_by_name("Prismatic Strands").unwrap();
            let strands = hand_card(&state, me, strands);
            act(&mut state, Action::CastSpell(strands)).unwrap();
            advance_until_decision(&mut state);
            let (copy, row) = engine::copy_spell_for(&mut state, strands, me).unwrap();
            engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
            pass(&mut state, 2);
            act(&mut state, Action::ChooseEffectOption(3)).unwrap();
            advance_until_decision(&mut state);
            assert!(ceased_copy_v1(&state, copy));
            assert_eq!(state.stack.len(), 1);
            let shields = &state.engine.active_replacements;
            assert!(shields.len() == 1 && shields[0].source == copy);
            check_viewers(&state, &lists, &[me], None, "the copy's shield lasts");
            for (mode, export) in EXPORT_MODES {
                assert_export_refused(
                    export(&token_input(&state, me.opponent(), &lists)),
                    RefusalCodeV1::R1,
                    crate::infoset_v1::export::R1_SAME_NAME_HAND_DETAIL,
                    mode,
                );
            }
        }
    }

    /// A copy of a copy is countered while Remand still targets it. The copy
    /// it was made of is gone too, and stays readable as its parent.
    #[test]
    fn issue1585_a_ceased_copy_of_a_ceased_copy_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let theirs = ["Counterspell", "Counterspell", "Remand", "Lightning Bolt"];
            let (mut state, lists) = game(me, &["Lightning Bolt", "Mountain", "Island"], &theirs);
            let opponent = me.opponent();
            propose_and_commit(&mut state, ProposedEvent::draw(opponent));
            let red = [(ManaColor::R, 1)];
            let blue = [(ManaColor::U, 2)];
            let bolt = cast(
                &mut state,
                me,
                "Lightning Bolt",
                &red,
                Target::Player(opponent),
            );
            let mut copies = Vec::new();
            for _ in 0..2 {
                let of = copies.last().copied().unwrap_or(bolt);
                let (copy, row) = engine::copy_spell_for(&mut state, of, me).unwrap();
                engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
                copies.push(copy);
            }
            let [parent, child] = [copies[0], copies[1]].map(Target::Object);
            pass(&mut state, 1);
            cast(&mut state, opponent, "Counterspell", &blue, parent);
            pass(&mut state, 3);
            let remand = cast(&mut state, opponent, "Remand", &blue, child);
            cast(&mut state, opponent, "Counterspell", &blue, child);
            pass(&mut state, 3);
            let face = Target::Player(me);
            let response = cast(&mut state, opponent, "Lightning Bolt", &red, face);
            assert!(copies.iter().all(|&copy| ceased_copy_v1(&state, copy)));
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [bolt, remand, response]);
            assert_eq!(state.stack[1].targets, [child]);
            check(&state, &lists, "both copies are gone", Next::Settle);
        }
    }

    /// What the export's reading of a game says about copies, and what the
    /// other readers of the same game still see.
    #[test]
    fn issue1585_only_an_export_follows_a_copy_of_a_departed_spell() {
        use crate::infoset_v1::projection::project_v1;
        for me in [PlayerId::P0, PlayerId::P1] {
            for response in ["Counterspell", "Remand"] {
                let (mut state, _, shot) = storm_without_its_original(me, response);
                let copy = keep_target(&mut state, shot);
                let notes = state.observation_journal.notes();
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{response}, {me:?}, {viewer:?}");
                    let read = read_for_export(&state, notes, viewer, true);
                    assert!(read.tracked(copy), "{at}");
                    assert!(!project_v1(&state, notes, viewer).tracked(copy), "{at}");
                }
                // An ability of the same object is not the copy itself.
                assert!(!ceased_copy_v1(&state, copy));
                let mut other = state.clone();
                other.stack.last_mut().unwrap().kind = StackItemKind::TriggeredAbility;
                assert!(ceased_copy_v1(&other, copy));
            }
            // Only a copy that is gone has to be kept for a spell that aims
            // at it.
            let theirs = ["Counterspell", "Lightning Bolt", "Island"];
            let (mut state, _, [_, copy]) = copied_bolt(me, &theirs);
            let (blue, aim) = ([(ManaColor::U, 2)], Target::Object(copy));
            cast(&mut state, me.opponent(), "Counterspell", &blue, aim);
            let notes = state.observation_journal.notes();
            let read = read_for_export(&state, notes, me, true);
            assert!(read.kept_copies.is_empty());
        }
    }

    /// The path of an original away from the stack is followed only while
    /// everyone sees every step of it.
    #[test]
    fn issue1585_a_path_with_an_unseen_step_is_not_followed() {
        let (mut state, _, [sage, token]) = sage_game(
            &["Lightning Bolt", SAGE, "Lightning Bolt"],
            &["Lightning Bolt", "Island", "Island"],
        );
        let first = state.objects.get(token).spell_copy_origin.unwrap();
        let followed = |state: &GameState| {
            [PlayerId::P0, PlayerId::P1].map(|viewer| {
                let notes = state.observation_journal.notes();
                let read = read_for_export(state, notes, viewer, true);
                let span = read.tracked_at(sage, first.parent_stack_zone_change_count);
                span.is_some_and(|span| read.public_path_from_stack(state, sage, span).is_some())
            })
        };
        put(&mut state, sage, Zone::Graveyard);
        assert_eq!(followed(&state), [true; 2]);
        // An aborted cast from the graveyard moves the card there and back
        // without a record.
        let mut aborted = state.clone();
        aborted.objects.get_mut(sage).zone_change_count += 2;
        assert_eq!(followed(&aborted), [false; 2]);
        for hidden_then_public in [Zone::Hand, Zone::Graveyard] {
            put(&mut state, sage, hidden_then_public);
            assert_eq!(followed(&state), [false; 2]);
        }
    }
}

/// An entry in a map with objects as keys lends its generation to its key
/// only if it names that same object.
#[test]
fn issue1585_a_map_key_takes_no_generation_from_another_object() {
    use crate::infoset_v1::rewrite::{tagged_value, ClassV1, RefV1, ResolvedV1, WalkerV1};
    use crate::state::ObjectLinkV4;
    #[derive(serde::Serialize)]
    struct Entry {
        permanent: ObjectLinkV4,
    }
    let entry = |id| Entry {
        permanent: ObjectLinkV4 {
            object: ObjectId(id),
            zone_change_count: 3,
        },
    };
    let entries =
        std::collections::BTreeMap::from([(ObjectId(7), entry(7)), (ObjectId(8), entry(9))]);
    let mut seen = Vec::new();
    let mut resolve = |r: RefV1| -> Result<ResolvedV1, ExportErrorV1> {
        seen.push((r.object.0, r.generations));
        Ok(None)
    };
    let mut walker = WalkerV1 {
        resolve: &mut resolve,
        timestamp: &mut |_| None,
        slot: 0,
        check_pairs: true,
        self_object: None,
        item_self_paid: None,
        container: None,
        container_seq: None,
        seq_next: 0,
        membership: false,
        turn_scoped: false,
        announcing: false,
        in_cast_origin_route: false,
    };
    let mut value = tagged_value(&entries);
    walker.walk(&mut value, ClassV1::Live, "loyalty").unwrap();
    seen.sort_unstable();
    let expected = [(7, vec![3]), (7, vec![3]), (8, vec![]), (9, vec![3])];
    assert_eq!(seen, expected);
}

/// Ordinary tokens, from no spell copy, that ceased while a spell or ability
/// on the stack still names them.
mod gone_tokens {
    use super::*;
    use crate::infoset_v1::projection::ceased_copy_v1;

    const RALLY: &str = "Rally at the Hornburg";
    const OFFERING: &str = "Fanatical Offering";
    const BOLT: &str = "Lightning Bolt";

    /// The first main phase of `me`. Each player holds the first three cards
    /// of their list, and the opponent has red mana for a response.
    pub(super) fn game(me: PlayerId, mine: &[&str], theirs: &[&str]) -> (GameState, [Vec<u16>; 2]) {
        let ids = |names: &[&str]| -> Vec<u16> {
            let id = |name: &&str| card_id_by_name(name).unwrap();
            names.iter().map(id).collect()
        };
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = ids(mine);
        lists[me.opponent().index()] = ids(theirs);
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        (state, lists)
    }

    fn cast(state: &mut GameState, player: PlayerId, name: &str, mana: &[(ManaColor, u8)]) {
        float(state, player, mana);
        let card = hand_card(state, player, card_id_by_name(name).unwrap());
        act(state, Action::CastSpell(card)).unwrap();
        advance_until_decision(state);
    }

    fn aim(state: &mut GameState, target: ObjectId) {
        act(state, Action::ChooseTarget(Target::Object(target))).unwrap();
        advance_until_decision(state);
    }

    pub(super) fn pass(state: &mut GameState, times: usize) {
        for _ in 0..times {
            act(state, Action::Pass).unwrap();
            advance_until_decision(state);
        }
    }

    fn token(state: &GameState, owner: PlayerId) -> ObjectId {
        let mut permanents = state.players[owner.index()].battlefield.iter();
        *permanents
            .find(|&&id| state.objects.get(id).v4.is_token)
            .unwrap()
    }

    /// The opponent aims Lightning Bolt at one of two Human Soldier tokens.
    fn bolted_soldier(
        me: PlayerId,
        mine: &[&str],
        theirs: &[&str],
    ) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let (mut state, lists) = game(me, mine, theirs);
        let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
        cast(&mut state, me, RALLY, &mana);
        pass_until_stack_empty(&mut state);
        let soldier = token(&state, me);
        pass(&mut state, 1);
        cast(&mut state, me.opponent(), BOLT, &[(ManaColor::R, 1)]);
        aim(&mut state, soldier);
        assert_eq!(state.stack.len(), 1);
        (state, lists, soldier)
    }

    #[test]
    fn issue1692_a_waiting_spell_names_a_returned_token() {
        let mine = [RALLY, "Island", "Mountain", "Island", "Mountain", "Island"];
        let theirs = [BOLT, "Snap", BOLT, "Island", "Mountain"];
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists, soldier) = bolted_soldier(me, &mine, &theirs);
            let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
            cast(&mut state, opponent, "Snap", &mana);
            aim(&mut state, soldier);
            // The opponent keeps a response, so that no pass is forced later.
            float(&mut state, opponent, &[(ManaColor::R, 1)]);
            pass(&mut state, 2);
            assert_eq!(state.objects.get(soldier).zone, Zone::Hand);
            assert!(ceased_copy_v1(&state, soldier));
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].targets, [Target::Object(soldier)]);
            check(&state, &lists, &format!("{me:?}"), Next::Settle);
            pass_until_stack_empty(&mut state);
            check(&state, &lists, &format!("{me:?}, later"), Next::Priority);
        }
    }

    #[test]
    fn issue1692_a_spell_names_a_token_that_paid_for_another() {
        let mine = [RALLY, OFFERING, "Mountain", "Swamp", "Island", "Swamp"];
        let theirs = [BOLT, BOLT, "Island", "Island", "Mountain"];
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, soldier) = bolted_soldier(me, &mine, &theirs);
            float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
            pass(&mut state, 1);
            let mana = [(ManaColor::B, 1), (ManaColor::C, 1)];
            cast(&mut state, me, OFFERING, &mana);
            act(&mut state, Action::ChooseCostTarget(soldier)).unwrap();
            advance_until_decision(&mut state);
            assert_eq!(state.stack.len(), 2);
            assert_eq!(state.stack[1].v4.paid_cost_refs[0].object, soldier);
            assert!(ceased_copy_v1(&state, soldier));
            check(&state, &lists, &format!("{me:?}, both wait"), Next::Settle);
            pass(&mut state, 2);
            assert_eq!(state.stack.len(), 1);
            check(&state, &lists, &format!("{me:?}, Bolt waits"), Next::Settle);
            pass_until_stack_empty(&mut state);
            check(&state, &lists, &format!("{me:?}, later"), Next::Priority);
        }
    }

    #[test]
    fn issue1692_a_blood_token_is_the_source_of_its_waiting_ability() {
        const EPICURE: &str = "Voldaren Epicure";
        let mine = [EPICURE, "Island", "Mountain", "Swamp", "Island", "Swamp"];
        let theirs = [BOLT, BOLT, "Island", "Island", "Mountain"];
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(me, &mine, &theirs);
            cast(&mut state, me, EPICURE, &[(ManaColor::R, 1)]);
            pass_until_stack_empty(&mut state);
            let blood = token(&state, me);
            float(&mut state, me, &[(ManaColor::C, 1)]);
            act(&mut state, Action::ActivateAbility(blood, 0)).unwrap();
            let decision = advance_until_decision(&mut state);
            assert!(matches!(decision, Decision::Discard { .. }), "{decision:?}");
            let island = hand_card(&state, me, card_id_by_name("Island").unwrap());
            act(&mut state, Action::Discard(vec![island])).unwrap();
            advance_until_decision(&mut state);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, blood);
            assert!(ceased_copy_v1(&state, blood));
            check(&state, &lists, &format!("{me:?}"), Next::Settle);
            pass_until_stack_empty(&mut state);
            check(&state, &lists, &format!("{me:?}, later"), Next::Priority);
        }
    }
}

/// The monarch's draw waits on the stack, and what made its player the monarch
/// is a real card (#1713). No token or copy is in these games, and every build that
/// exports has the cards.
mod monarch_draw {
    use super::*;
    use crate::state::Step;

    const ADMIRAL: &str = "Azure Fleet Admiral";
    const MINE: [&str; 6] = [
        ADMIRAL, "Island", "Mountain", "Mountain", "Island", "Island",
    ];

    /// What became of the Admiral that made its controller the monarch.
    #[derive(Clone, Copy, Debug)]
    enum Source {
        Stays,
        DiedBeforeTheDraw,
        DiedWhileTheDrawWaits,
        ReturnedWhileTheDrawWaits,
    }

    fn pass(state: &mut GameState, times: usize) {
        for _ in 0..times {
            act(state, Action::Pass).unwrap();
            advance_until_decision(state);
        }
    }

    /// `me` is the monarch, and their draw at the end of the turn waits. The
    /// opponent has a response left, so that no pass is forced.
    fn waiting_draw(me: PlayerId, source: Source) -> (GameState, [Vec<u16>; 2]) {
        waiting_draw_from(me, source, MINE, 0)
    }

    /// As above, from the library `mine`. `which` of the Admirals in hand is
    /// cast.
    fn waiting_draw_from(
        me: PlayerId,
        source: Source,
        mine: [&str; 6],
        which: usize,
    ) -> (GameState, [Vec<u16>; 2]) {
        let id = |name: &str| card_id_by_name(name).unwrap();
        let opponent = me.opponent();
        let (response, mana, zone) = match source {
            Source::ReturnedWhileTheDrawWaits => {
                let mana = vec![(ManaColor::U, 1), (ManaColor::C, 1)];
                ("Snap", mana, Zone::Hand)
            }
            _ => ("Lightning Bolt", vec![(ManaColor::R, 1)], Zone::Graveyard),
        };
        let theirs = [response, "Lightning Bolt", "Island", "Mountain", "Mountain"];
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = mine.map(id).to_vec();
        lists[opponent.index()] = theirs.map(id).to_vec();
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        float(&mut state, me, &[(ManaColor::U, 1), (ManaColor::C, 3)]);
        let hand = state.players[me.index()].hand.iter().copied();
        let admiral = hand
            .filter(|&card| state.objects.get(card).card_def == id(ADMIRAL))
            .nth(which)
            .unwrap();
        act(&mut state, Action::CastSpell(admiral)).unwrap();
        pass_until_stack_empty(&mut state);
        assert_eq!(state.monarch, Some(me));
        let answer = |state: &mut GameState| {
            pass(state, 1);
            float(state, opponent, &mana);
            let spell = hand_card(state, opponent, id(response));
            act(state, Action::CastSpell(spell)).unwrap();
            act(state, Action::ChooseTarget(Target::Object(admiral))).unwrap();
            advance_until_decision(state);
            // For Snap's choice of lands there are none.
            pass(state, 2);
            assert_eq!(state.objects.get(admiral).zone, zone);
        };
        if matches!(source, Source::DiedBeforeTheDraw) {
            answer(&mut state);
        }
        while state.step != Step::End || state.stack.is_empty() {
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
                other => panic!("{other:?}"),
            };
            act(&mut state, action).unwrap();
            advance_until_decision(&mut state);
        }
        if matches!(
            source,
            Source::DiedWhileTheDrawWaits | Source::ReturnedWhileTheDrawWaits
        ) {
            answer(&mut state);
        }
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].source, admiral);
        (state, lists)
    }

    /// The source of a waiting trigger is back in the hand of `me`. Their view
    /// plays on. The opponent's is refused: such a view may not say whether a
    /// card in the hand is the one that left.
    fn check_returned(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        me: PlayerId,
        label: &str,
        next: Next,
    ) {
        check_views(state, lists, label, next, &[me]);
        for (mode, export) in EXPORT_MODES {
            let (code, detail) = if mode == "reveal_v4" {
                (
                    RefusalCodeV1::R7,
                    "reveal-name bound overlaps an unresolved physical pin",
                )
            } else {
                (
                    RefusalCodeV1::R1,
                    crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL,
                )
            };
            assert_export_refused(
                export(&token_input(state, me.opponent(), lists)),
                code,
                detail,
                &format!("{label}, {mode}"),
            );
        }
    }

    fn check_waiting_draw(source: Source) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (state, lists) = waiting_draw(me, source);
            check(&state, &lists, &format!("{me:?}, {source:?}"), Next::Settle);
        }
    }

    #[test]
    fn issue1713_the_monarchs_draw_resumes_while_its_source_stays() {
        check_waiting_draw(Source::Stays);
    }

    #[test]
    fn issue1713_the_monarchs_draw_resumes_after_its_source_died_earlier() {
        check_waiting_draw(Source::DiedBeforeTheDraw);
    }

    #[test]
    fn issue1713_the_monarchs_draw_resumes_after_its_source_died() {
        check_waiting_draw(Source::DiedWhileTheDrawWaits);
    }

    #[test]
    fn issue1713_the_monarchs_draw_resumes_after_its_source_returned_to_a_hand() {
        let source = Source::ReturnedWhileTheDrawWaits;
        for me in [PlayerId::P0, PlayerId::P1] {
            let (state, lists) = waiting_draw(me, source);
            check_returned(&state, &lists, me, &format!("{me:?}"), Next::Settle);
        }
    }

    /// The Admiral is back in a hand. The opponent's view is refused the same way
    /// whether it is one or the other of two Admirals there, and whatever else is
    /// there.
    #[test]
    fn issue1713_the_monarchs_draw_does_not_show_which_card_returned() {
        let source = Source::ReturnedWhileTheDrawWaits;
        let two = [ADMIRAL, ADMIRAL, "Island", "Mountain", "Island", "Island"];
        let mut other = MINE;
        other.swap(1, 3);
        for me in [PlayerId::P0, PlayerId::P1] {
            for (mine, which) in [(two, 0), (two, 1), (MINE, 0), (other, 0)] {
                let (state, lists) = waiting_draw_from(me, source, mine, which);
                let label = format!("{me:?}, {mine:?}, {which}");
                check_returned(&state, &lists, me, &label, Next::Settle);
            }
        }
    }

    /// The history row of an exported draw names the same source as the draw.
    /// While the source stays, the row had this link already, and its bytes are
    /// the same as before the link was kept for sources that left.
    #[test]
    fn issue1713_the_monarchs_draw_and_its_history_row_agree_while_its_source_stays() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (state, lists) = waiting_draw(me, Source::Stays);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let out = export(&token_input(&state, viewer, &lists)).unwrap().state;
                    let Some(crate::effect::EffectOp::ResolveMonarchTrigger { binding }) =
                        &out.stack[0].inline_effect
                    else {
                        panic!("{me:?}, {mode}, {viewer:?}");
                    };
                    assert_eq!(binding.source.source, out.stack[0].source);
                    assert_eq!(
                        out.engine.event_history[binding.history_index as usize],
                        CommittedEvent::MonarchTrigger { binding: *binding },
                        "{me:?}, {mode}, {viewer:?}"
                    );
                }
            }
        }
    }

    /// The initiative's trigger waits, and the opponent destroys or returns the
    /// Hunter that gave it. The next pass resolves the trigger.
    #[test]
    fn issue1713_the_initiatives_trigger_resumes_after_its_source_left() {
        const HUNTER: &str = "Avenging Hunter";
        let id = |name: &str| card_id_by_name(name).unwrap();
        let mine = [HUNTER, "Forest", "Mountain", "Forest", "Island", "Island"];
        for (response, mana, zone) in [
            (
                "Snuff Out",
                [(ManaColor::B, 1), (ManaColor::C, 3)],
                Zone::Graveyard,
            ),
            ("Snap", [(ManaColor::U, 1), (ManaColor::C, 1)], Zone::Hand),
        ] {
            let theirs = [response, "Lightning Bolt", "Island", "Mountain", "Mountain"];
            for me in [PlayerId::P0, PlayerId::P1] {
                let opponent = me.opponent();
                let mut lists = [Vec::new(), Vec::new()];
                lists[me.index()] = mine.map(id).to_vec();
                lists[opponent.index()] = theirs.map(id).to_vec();
                let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
                float(&mut state, opponent, &[(ManaColor::R, 1)]);
                float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 4)]);
                let hunter = hand_card(&state, me, id(HUNTER));
                act(&mut state, Action::CastSpell(hunter)).unwrap();
                advance_until_decision(&mut state);
                // The Hunter enters, and then its own ability resolves.
                let started = |state: &GameState| {
                    let mut events = state.engine.event_history.iter();
                    events.any(|e| matches!(e, CommittedEvent::InitiativeTrigger { .. }))
                };
                while !started(&state) {
                    pass(&mut state, 1);
                }
                assert_eq!(state.stack.len(), 1);
                let label = format!("{me:?}, {response}");
                check(&state, &lists, &format!("{label} waits"), Next::Priority);
                pass(&mut state, 1);
                float(&mut state, opponent, &mana);
                let spell = hand_card(&state, opponent, id(response));
                act(&mut state, Action::CastSpell(spell)).unwrap();
                act(&mut state, Action::ChooseTarget(Target::Object(hunter))).unwrap();
                advance_until_decision(&mut state);
                float(&mut state, opponent, &[(ManaColor::R, 1)]);
                pass(&mut state, 2);
                assert_eq!(state.objects.get(hunter).zone, zone);
                assert_eq!(state.stack.len(), 1);
                pass(&mut state, 1);
                if zone == Zone::Hand {
                    check_returned(&state, &lists, me, &label, Next::Priority);
                } else {
                    check(&state, &lists, &label, Next::Priority);
                }
            }
        }
    }

    /// An ordinary save changes no object number, so each of these games loads
    /// and plays on like the original.
    #[test]
    fn issue1713_the_monarchs_draw_resumes_from_an_ordinary_save() {
        let template = import_template();
        for me in [PlayerId::P0, PlayerId::P1] {
            for source in [
                Source::Stays,
                Source::DiedBeforeTheDraw,
                Source::DiedWhileTheDrawWaits,
                Source::ReturnedWhileTheDrawWaits,
            ] {
                let (state, _) = waiting_draw(me, source);
                let at = format!("{me:?}, {source:?}");
                let saved = serde_json::to_string(&state).unwrap();
                let loaded: GameState = serde_json::from_str(&saved).unwrap();
                let [original, resumed] = [state, loaded].map(|state| {
                    let mut session = FastActorSessionV1::import_infoset_with_surface_v1(
                        &template, state, 0, None,
                    );
                    play(&mut session, Next::Settle, &at);
                    let state = session.game_state();
                    let cards = state.players[me.index()].library.len();
                    (public_outcome(state), cards)
                });
                assert_eq!(original, resumed, "{at}");
                assert_eq!(original.1, 2, "{at}");
            }
        }
    }
}

/// Five cards keep a hash of a stack row in the history, object numbers
/// included (#1691).
#[cfg(feature = "eternal-fixtures")]
mod row_hashes {
    use super::gone_tokens::{game, pass};
    use super::*;
    use crate::eternal_cards_v1::owned_draws_v1::row_hashes::rebuild_v1;
    use crate::eternal_cards_v1::owned_draws_v1::{knowledge, JournalV1};
    use crate::flat_policy_v6::tests::action_coverage::{relabeled_state_v1, renumbering_v1};
    use crate::infoset_v1::export::{delayed_trigger_rows_v1, R1_DELAYED_TRIGGER_DETAIL};
    use crate::state::{ObservationNoteKindV1 as Note, ObservationNoteV1, Step};
    use std::collections::BTreeMap;

    const KNOWLEDGE: &str = "Accumulated Knowledge";
    const PORTENT: &str = "Portent";
    const DENIAL: &str = "Arcane Denial";
    const STANDSTILL: &str = "Standstill";
    const ORNAMENT: &str = "Bonder's Ornament";
    const BOLT: &str = "Lightning Bolt";
    /// Returns an instant or sorcery card from the graveyard to the hand.
    const RETURNS: &str = "Archaeomancer";

    /// A position of a game, how to play on from it, and what the opponent's
    /// view does.
    type Shot = (&'static str, GameState, Next, Other);

    #[derive(Clone, Copy, PartialEq)]
    enum Other {
        Same,
        /// The next card comes from a hand that this view doesn't know, so it
        /// only passes.
        Passes,
        /// Portent's caster looked at hidden cards, and the history names them.
        Refused,
    }

    /// Any decision but a pass gets its last answer.
    fn step(state: &mut GameState) {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectOption { option_count, .. } => {
                Action::ChooseEffectOption(option_count - 1)
            }
            Decision::ChooseEffectTargets { legal_targets, .. } if !legal_targets.is_empty() => {
                Action::ChooseEffectTarget(legal_targets[legal_targets.len() - 1])
            }
            Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
            Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
            Decision::Discard { count, choices, .. } => {
                Action::Discard(choices[..count as usize].to_vec())
            }
            other => panic!("{other:?}"),
        };
        act(state, action).unwrap();
        advance_until_decision(state);
    }

    fn step_until(state: &mut GameState, until: impl Fn(&GameState) -> bool) {
        for _ in 0..200 {
            if until(state) && state.engine.pending_effect.is_none() {
                return;
            }
            step(state);
        }
        panic!("the game never got there");
    }

    fn settle(state: &mut GameState) {
        step_until(state, |state| state.stack.is_empty());
    }

    /// `player` casts the card number `which` of this name in their hand.
    fn cast(
        state: &mut GameState,
        player: PlayerId,
        (name, which): (&str, usize),
        mana: &[(ManaColor, u8)],
        target: Option<Target>,
    ) -> ObjectId {
        float(state, player, mana);
        let hand = state.players[player.index()].hand.iter().copied();
        let named =
            |id: &ObjectId| state.objects.get(*id).card_def == card_id_by_name(name).unwrap();
        let card = hand.filter(named).nth(which).unwrap();
        act(state, Action::CastSpell(card)).unwrap();
        let mut decision = advance_until_decision(state);
        if let Some(target) = target {
            act(state, Action::ChooseTarget(target)).unwrap();
            decision = advance_until_decision(state);
        }
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{name}: {decision:?}"
        );
        card
    }

    const BLUE_AND_ONE: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 1)];
    const RED: [(ManaColor, u8); 1] = [(ManaColor::R, 1)];

    /// The opponent keeps a response, so that no pass is forced.
    fn shot(name: &'static str, state: &GameState, me: PlayerId, next: Next) -> Shot {
        let mut state = state.clone();
        float(&mut state, me.opponent(), &RED);
        let other = match next {
            Next::Through(Some(_)) => Other::Passes,
            _ => Other::Same,
        };
        (name, state, next, other)
    }

    /// The opponent casts the Lightning Bolt number `which` in their hand at
    /// `me` and passes.
    fn bolt_me(state: &mut GameState, me: PlayerId, which: usize) -> ObjectId {
        let aim = Some(Target::Player(me));
        let bolt = cast(state, me.opponent(), (BOLT, which), &RED, aim);
        pass(state, 1);
        bolt
    }

    /// Positions while a hash is in use and after its row is gone. From the
    /// last one a second card of the name is used. `which` of the two in hand
    /// comes first. Against Arcane Denial and Standstill, `which / 2` is the
    /// Bolt that the opponent casts.
    fn knowledge_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            KNOWLEDGE, KNOWLEDGE, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = [BOLT, BOLT, "Island", "Island", "Mountain"];
        let (mut state, lists) = game(me, &mine, &theirs);
        cast(&mut state, me, (KNOWLEDGE, which), &BLUE_AND_ONE, None);
        let waits = shot("waits", &state, me, Next::Through(None));
        settle(&mut state);
        float(&mut state, me, &BLUE_AND_ONE);
        let again = shot("again", &state, me, Next::Through(Some(KNOWLEDGE)));
        (vec![waits, again], lists)
    }

    fn portent_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            PORTENT, PORTENT, RETURNS, "Mountain", "Island", "Mountain", "Island", "Mountain",
        ];
        let theirs = [
            BOLT, BOLT, "Island", "Island", "Mountain", "Island", "Mountain",
        ];
        let (mut state, lists) = game(me, &mine, &theirs);
        let blue = [(ManaColor::U, 1)];
        let aim = Some(Target::Player(me));
        cast(&mut state, me, (PORTENT, which), &blue, aim);
        let waits = shot("waits", &state, me, Next::Through(None));
        settle(&mut state);
        let mut scheduled = shot("before the upkeep", &state, me, Next::PassTurn);
        let mut mana = state.clone();
        float(&mut mana, me, &blue);
        let mut again = shot("again", &mana, me, Next::Through(Some(PORTENT)));
        step_until(&mut state, |state| !state.stack.is_empty());
        let mut trigger = shot("the trigger waits", &state, me, Next::Through(None));
        for shot in [&mut scheduled, &mut again, &mut trigger] {
            shot.3 = Other::Refused;
        }
        (vec![waits, scheduled, again, trigger], lists)
    }

    /// Once the caster drew a card that Portent showed them, their own view is
    /// refused too: the history still names all three.
    #[test]
    fn issue1691_portent_is_refused_after_its_draw() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = portent_shots(me, 0);
            let mut state = shots.last().unwrap().1.clone();
            settle(&mut state);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    assert_export_refused(
                        export(&token_input(&state, viewer, &lists)),
                        RefusalCodeV1::R2,
                        "a EternalOwnedDrawV1 event names a hidden object",
                        &format!("{me:?}, {mode}, {viewer:?}"),
                    );
                }
            }
        }
    }

    fn denial_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            DENIAL, DENIAL, RETURNS, "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = [
            BOLT, BOLT, BOLT, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let (mut state, lists) = game(me, &mine, &theirs);
        pass(&mut state, 1);
        let bolt = Some(Target::Object(bolt_me(&mut state, me, which / 2)));
        cast(&mut state, me, (DENIAL, which % 2), &BLUE_AND_ONE, bolt);
        let waits = shot("waits", &state, me, Next::Through(None));
        settle(&mut state);
        let scheduled = shot("before the upkeep", &state, me, Next::PassTurn);
        step_until(&mut state, |state| !state.stack.is_empty());
        assert_eq!(state.stack.len(), 2);
        let triggers = shot("the triggers wait", &state, me, Next::Through(None));
        settle(&mut state);
        step_until(&mut state, |state| {
            state.priority_player == me.opponent() && state.step == Step::Main1
        });
        bolt_me(&mut state, me, 0);
        float(&mut state, me, &BLUE_AND_ONE);
        let again = shot("again", &state, me, Next::Through(Some(DENIAL)));
        (vec![waits, scheduled, triggers, again], lists)
    }

    fn standstill_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            STANDSTILL, STANDSTILL, "Remand", BOLT, BOLT, "Mountain", "Island", "Mountain",
        ];
        let theirs = [
            BOLT, BOLT, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let (mut state, lists) = game(me, &mine, &theirs);
        cast(&mut state, me, (STANDSTILL, which % 2), &BLUE_AND_ONE, None);
        settle(&mut state);
        pass(&mut state, 1);
        cast(
            &mut state,
            me.opponent(),
            (BOLT, which / 2),
            &RED,
            Some(Target::Player(me)),
        );
        assert_eq!(state.stack.len(), 2);
        let waits = shot("waits", &state, me, Next::Through(None));
        settle(&mut state);
        assert_eq!(state.active_player, me);
        cast(&mut state, me, (STANDSTILL, 0), &BLUE_AND_ONE, None);
        settle(&mut state);
        float(&mut state, me, &RED);
        let again = shot("again", &state, me, Next::Through(Some(BOLT)));
        (vec![waits, again], lists)
    }

    fn activate(state: &mut GameState, me: PlayerId, ornament: ObjectId) {
        float(state, me, &[(ManaColor::C, 4)]);
        act(state, Action::ActivateAbility(ornament, 0)).unwrap();
        advance_until_decision(state);
        assert_eq!(state.stack.last().unwrap().source, ornament);
    }

    /// The second Ornament enters after the first one's ability is done. A Bolt
    /// follows, or its payment would still name one of two Ornaments that this
    /// view can't tell apart.
    fn ornament_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            ORNAMENT, ORNAMENT, BOLT, "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = [BOLT, BOLT, "Island", "Island", "Mountain"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let three = [(ManaColor::C, 3)];
        let ornament = cast(&mut state, me, (ORNAMENT, which), &three, None);
        settle(&mut state);
        activate(&mut state, me, ornament);
        let waits = shot("waits", &state, me, Next::Through(None));
        settle(&mut state);
        cast(&mut state, me, (ORNAMENT, 0), &three, None);
        settle(&mut state);
        let aim = Some(Target::Player(me.opponent()));
        cast(&mut state, me, (BOLT, 0), &RED, aim);
        settle(&mut state);
        float(&mut state, me, &[(ManaColor::C, 4)]);
        let mut again = shot("again", &state, me, Next::Through(Some(ORNAMENT)));
        again.3 = Other::Same;
        (vec![waits, again], lists)
    }

    /// Phyrexian Metamorph is a copy of the Ornament. The opponent destroys it
    /// while its ability waits.
    fn metamorph_shots(me: PlayerId, _: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        const METAMORPH: &str = "Phyrexian Metamorph";
        let mine = [
            ORNAMENT, METAMORPH, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = ["Disenchant", BOLT, "Island", "Island", "Mountain"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let three = [(ManaColor::C, 3)];
        cast(&mut state, me, (ORNAMENT, 0), &three, None);
        settle(&mut state);
        let mana = [(ManaColor::U, 1), (ManaColor::C, 3)];
        let metamorph = cast(&mut state, me, (METAMORPH, 0), &mana, None);
        settle(&mut state);
        let ornament = card_id_by_name(ORNAMENT).unwrap();
        assert_eq!(state.objects.get(metamorph).card_def, ornament);
        activate(&mut state, me, metamorph);
        let stays = shot("the copy stays", &state, me, Next::Through(None));
        pass(&mut state, 1);
        let mana = [(ManaColor::W, 1), (ManaColor::C, 1)];
        let aim = Some(Target::Object(metamorph));
        cast(&mut state, me.opponent(), ("Disenchant", 0), &mana, aim);
        float(&mut state, me.opponent(), &RED);
        pass(&mut state, 2);
        assert_eq!(state.objects.get(metamorph).zone, Zone::Graveyard);
        assert_eq!(state.stack.len(), 1);
        let left = shot("the copy left", &state, me, Next::Through(None));
        settle(&mut state);
        float(&mut state, me, &[(ManaColor::C, 4)]);
        let mut again = shot("again", &state, me, Next::Through(Some(ORNAMENT)));
        again.3 = Other::Same;
        (vec![stays, left, again], lists)
    }

    /// The opponent changes the control or the target of a waiting spell.
    fn changed_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let card = [KNOWLEDGE, DENIAL, PORTENT][which];
        let change = ["Commandeer", "Commandeer", "Misdirection"][which];
        let mine = [
            card, "Island", "Mountain", "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = [
            BOLT, BOLT, change, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let (mut state, lists) = game(me, &mine, &theirs);
        let mut aim = None;
        if card == DENIAL {
            pass(&mut state, 1);
            aim = Some(Target::Object(bolt_me(&mut state, me, 0)));
        } else if card == PORTENT {
            aim = Some(Target::Player(me));
        }
        let spell = cast(&mut state, me, (card, 0), &BLUE_AND_ONE, aim);
        pass(&mut state, 1);
        let mana = [(ManaColor::U, 2), (ManaColor::C, 5)];
        let aim = Some(Target::Object(spell));
        let opponent = me.opponent();
        let changer = cast(&mut state, opponent, (change, 0), &mana, aim);
        step_until(&mut state, |state| {
            state.objects.get(changer).zone != Zone::Stack
        });
        let row = state.stack.last().unwrap();
        assert_eq!(row.source, spell);
        if card == PORTENT {
            assert_eq!(row.targets, [Target::Player(opponent)]);
        } else {
            assert_eq!(row.controller, opponent);
        }
        let waits = shot("changed", &state, me, Next::Through(None));
        settle(&mut state);
        let mut done = shot("finished", &state, me, Next::PassTurn);
        if card == PORTENT {
            done.3 = Other::Refused;
        }
        (vec![waits, done], lists)
    }

    type Game = fn(PlayerId, usize) -> (Vec<Shot>, [Vec<u16>; 2]);

    /// Every position exports, imports and plays on, and no export holds a
    /// hash from the original game.
    fn check_shots(play: Game, which: usize) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = play(me, which);
            for (name, state, next, other) in shots {
                let at = format!("{me:?}, {name}");
                check_views(&state, &lists, &at, next, &[me]);
                let opponent = &[me.opponent()];
                match other {
                    Other::Same => check_views(&state, &lists, &at, next, opponent),
                    Other::Passes => check_views(&state, &lists, &at, Next::Priority, opponent),
                    Other::Refused => {
                        for (mode, export) in EXPORT_MODES {
                            assert_export_refused(
                                export(&token_input(&state, me.opponent(), &lists)),
                                RefusalCodeV1::R2,
                                "a EternalOwnedDrawV1 event names a hidden object",
                                &format!("{at}, {mode}"),
                            );
                        }
                    }
                }
                let hashes = stored_hashes(&state);
                assert!(!hashes.is_empty(), "{at}");
                for (mode, export) in EXPORT_MODES {
                    for viewer in [PlayerId::P0, PlayerId::P1] {
                        if viewer != me && other == Other::Refused {
                            continue;
                        }
                        let out = export(&token_input(&state, viewer, &lists)).unwrap();
                        let text = String::from_utf8(out.bytes).unwrap();
                        for hash in &hashes {
                            assert!(!text.contains(hash), "{at}, {mode}, {viewer:?}");
                        }
                    }
                }
            }
        }
    }

    /// The hashes in the history of `state`, as its JSON writes them.
    fn stored_hashes(state: &GameState) -> Vec<String> {
        fn walk(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, value) in map {
                        if key == "stack_sha256" || key == "copy_sha256" {
                            out.push(value.to_string());
                        }
                        walk(value, out);
                    }
                }
                serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for event in state.engine.event_history.iter() {
            walk(&serde_json::to_value(event).unwrap(), &mut out);
        }
        out
    }

    /// The same game with other object numbers, and its journal.
    fn renumbered(native: &GameState, seed: u64) -> (GameState, Vec<ObservationNoteV1>) {
        let (objects, _) = renumbering_v1(native, seed);
        let moved = |id: ObjectId| ObjectId(objects[id.0 as usize]);
        let all = |ids: &[ObjectId]| ids.iter().map(|&id| moved(id)).collect::<Vec<_>>();
        let mut state = relabeled_state_v1(native, &objects, &BTreeMap::new());
        rebuild_v1(native, &mut state).unwrap();
        state.reveal_meaning_v3 = native.reveal_meaning_v3.clone();
        for event in 0..native.engine.event_history.len() {
            for (id, _) in native.objects.iter() {
                let old = &native.observation_journal;
                if let Some(mask) = old.visibility_v2(event, id) {
                    let new = &mut state.observation_journal;
                    new.record_visibility_v2(event, moved(id), mask);
                }
                if let Some(owner) = old.damage_public_owner_v3(event, id) {
                    let new = &mut state.observation_journal;
                    new.record_damage_public_owner_v3(event, moved(id), owner);
                }
            }
        }
        let mut notes = native.observation_journal.notes().to_vec();
        for note in &mut notes {
            match &mut note.kind {
                Note::LibraryLooked { positions, .. } => {
                    for (_, id) in positions {
                        *id = moved(*id);
                    }
                }
                Note::LibraryReordered { ordered, .. } => *ordered = all(ordered),
                Note::LibraryScried {
                    retained_top,
                    ordered_bottom,
                    ..
                } => {
                    *retained_top = all(retained_top);
                    *ordered_bottom = all(ordered_bottom);
                }
                Note::HandCardRevealed { object, .. } => *object = moved(*object),
                Note::LibraryRandomized { .. }
                | Note::LibraryRemoval { .. }
                | Note::LibraryInsertion { .. } => {}
            }
        }
        (state, notes)
    }

    /// An export doesn't depend on the original object numbers.
    fn check_numbers(play: Game, which: usize) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = play(me, which);
            for (name, state, _, other_view) in shots {
                for seed in 0..=3 {
                    let (other, journal) = renumbered(&state, seed);
                    for (mode, export) in EXPORT_MODES {
                        for viewer in [PlayerId::P0, PlayerId::P1] {
                            if viewer != me && other_view == Other::Refused {
                                continue;
                            }
                            let at = format!("{me:?}, {name}, {seed}, {mode}, {viewer:?}");
                            let input = token_input(&state, viewer, &lists);
                            let one = export(&input).unwrap_or_else(|e| panic!("{at}: {e:?}"));
                            let input = ExportInputV1 {
                                state: &other,
                                journal: &journal,
                                ..input
                            };
                            let two = export(&input).unwrap_or_else(|e| panic!("{at}: {e:?}"));
                            assert!(one.bytes == two.bytes, "{at}");
                        }
                    }
                }
            }
        }
    }

    /// The opponent can't see which of two cards of the same name came first.
    fn check_two_cards(play: Game) {
        check_hidden_choice(play, 1, PlayerId::opponent);
    }

    /// The first card and the card `which` lead to the same exports for the
    /// player who can't see the choice.
    fn check_hidden_choice(play: Game, which: usize, viewer: fn(PlayerId) -> PlayerId) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (first, lists) = play(me, 0);
            let (second, _) = play(me, which);
            let viewer = viewer(me);
            for ((name, one, _, other), (_, two, ..)) in first.iter().zip(&second) {
                if viewer != me && *other == Other::Refused {
                    continue;
                }
                for (mode, export) in EXPORT_MODES {
                    let bytes = |state: &GameState| {
                        let input = token_input(state, viewer, &lists);
                        export(&input).unwrap().bytes
                    };
                    assert!(bytes(one) == bytes(two), "{me:?}, {name}, {mode}");
                }
            }
        }
    }

    /// A row of a delayed trigger names a spell that the opponent cast while
    /// they held an equal card. The view of `me` doesn't say which one it was.
    #[test]
    fn issue1691_a_trigger_does_not_say_which_equal_card_was_cast() {
        check_hidden_choice(denial_shots, 2, |me| me);
        check_hidden_choice(standstill_shots, 2, |me| me);
    }

    /// The rows are linked only while a trigger is due or waits. Every other
    /// export stays as it was.
    #[test]
    fn issue1691_only_a_due_trigger_links_its_rows() {
        let games: [(Game, &[bool]); 5] = [
            (knowledge_shots, &[false, false]),
            (portent_shots, &[false, true, true, true]),
            (denial_shots, &[false, true, true, false]),
            (standstill_shots, &[true, false]),
            (ornament_shots, &[false, false]),
        ];
        for me in [PlayerId::P0, PlayerId::P1] {
            for (play, linked) in games {
                let (shots, _) = play(me, 0);
                assert_eq!(shots.len(), linked.len());
                for ((name, state, ..), linked) in shots.iter().zip(linked) {
                    let rows = delayed_trigger_rows_v1(state).unwrap();
                    assert_eq!(!rows.is_empty(), *linked, "{me:?}, {name}");
                }
            }
        }
    }

    /// Plays on without a panic: the last choice of a menu without a pass, and
    /// otherwise only passes. Says what the players see once the stack is empty.
    fn probe_outcome(session: &mut FastActorSessionV1) -> String {
        for _ in 0..64 {
            let Some(menu) = session.diagnostic_current_action_semantics() else {
                let text = format!("{:?}", session.current_response());
                return format!("STOPS {}", text.chars().take(300).collect::<String>());
            };
            let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
            let state = session.game_state();
            if pass.is_some() && state.stack.is_empty() {
                let seats = state.players.iter().flat_map(|p| &p.battlefield).copied();
                let creature = crate::card_def::CardType::Creature;
                let power: Vec<_> = seats
                    .filter(|&id| engine::object_has_type(state, id, creature))
                    .map(|id| engine::effective_power(state, id))
                    .collect();
                return format!("{:?}, power {power:?}", public_outcome(state));
            }
            let index = pass.unwrap_or(menu.len() - 1) as u32;
            if let Err(error) = resume_with(session, index) {
                return format!("STOPS {error}");
            }
        }
        "the stack never emptied".into()
    }

    fn until_trigger(state: &mut GameState) {
        step_until(state, |state| {
            matches!(&state.stack[..], [row] if row.targets.len() == 1
                && row.kind == crate::state::StackItemKind::TriggeredAbility)
        });
    }

    const MINSC: &str = "Minsc & Boo, Timeless Heroes";
    const FOUR: [(ManaColor, u8); 3] = [(ManaColor::R, 1), (ManaColor::G, 1), (ManaColor::C, 2)];

    /// The opponent's Bolt or Disenchant removes the source. The trigger or
    /// ability of `me` still waits below it.
    fn remove_source(state: &mut GameState, me: PlayerId, source: ObjectId, with: &str) {
        pass(state, 1);
        let mana: &[_] = if with == BOLT {
            &RED
        } else {
            &[(ManaColor::W, 1), (ManaColor::C, 1)]
        };
        let aim = Some(Target::Object(source));
        cast(state, me.opponent(), (with, 0), mana, aim);
        pass(state, 2);
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
    }

    fn minsc_position(me: PlayerId, leaves: bool) -> (GameState, [Vec<u16>; 2]) {
        let mine = [
            MINSC, "Island", "Mountain", "Island", "Mountain", "Island", "Mountain",
        ];
        let theirs = [BOLT, BOLT, "Island", "Mountain", "Island", "Mountain"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let minsc = cast(&mut state, me, (MINSC, 0), &FOUR, None);
        settle(&mut state);
        assert_eq!(state.players[me.index()].battlefield.len(), 2);
        act(&mut state, Action::ActivateAbility(minsc, 1)).unwrap();
        advance_until_decision(&mut state);
        until_trigger(&mut state);
        if leaves {
            remove_source(&mut state, me, minsc, BOLT);
        }
        assert_eq!(state.stack.len(), 1);
        (state, lists)
    }

    fn bombardment_position(me: PlayerId, leaves: bool) -> (GameState, [Vec<u16>; 2]) {
        const BOMBARDMENT: &str = "Goblin Bombardment";
        let mine = [
            BOMBARDMENT,
            "Llanowar Elves",
            "Island",
            "Mountain",
            "Island",
        ];
        let theirs = ["Disenchant", BOLT, "Island", "Mountain", "Island"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let green = [(ManaColor::G, 1)];
        cast(&mut state, me, ("Llanowar Elves", 0), &green, None);
        settle(&mut state);
        let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
        let source = cast(&mut state, me, (BOMBARDMENT, 0), &mana, None);
        settle(&mut state);
        act(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        loop {
            let action = match advance_until_decision(&mut state) {
                Decision::ChooseTargets { .. } => {
                    Action::ChooseTarget(Target::Player(me.opponent()))
                }
                Decision::ChooseCostTargets { candidates, .. } => {
                    Action::ChooseCostTarget(candidates[0])
                }
                _ => break,
            };
            act(&mut state, action).unwrap();
        }
        if leaves {
            remove_source(&mut state, me, source, "Disenchant");
        }
        assert_eq!(state.stack.len(), 1);
        (state, lists)
    }

    fn halana_position(me: PlayerId, leaves: bool) -> (GameState, [Vec<u16>; 2]) {
        const HALANA: &str = "Halana and Alena, Partners";
        let mine = [HALANA, "Llanowar Elves", "Island", "Mountain", "Island"];
        let theirs = [BOLT, BOLT, "Island", "Mountain", "Island"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let green = [(ManaColor::G, 1)];
        cast(&mut state, me, ("Llanowar Elves", 0), &green, None);
        settle(&mut state);
        let halana = cast(&mut state, me, (HALANA, 0), &FOUR, None);
        settle(&mut state);
        until_trigger(&mut state);
        if leaves {
            remove_source(&mut state, me, halana, BOLT);
        }
        assert_eq!(state.stack.len(), 1);
        (state, lists)
    }

    /// Prints what each export of these positions does. It asserts nothing
    /// about the result.
    #[test]
    fn probe_sacrificed_and_departed_cards_in_history_rows() {
        use std::io::Write;
        type Position = fn(PlayerId, bool) -> (GameState, [Vec<u16>; 2]);
        let positions: [(&str, Position); 3] = [
            ("Minsc", minsc_position),
            ("Bombardment", bombardment_position),
            ("Halana", halana_position),
        ];
        let template = import_template();
        let mut out = String::new();
        for (name, position) in positions {
            for (me, leaves) in [
                (PlayerId::P0, false),
                (PlayerId::P0, true),
                (PlayerId::P1, false),
                (PlayerId::P1, true),
            ] {
                let at = format!("PROBE {name}, {me:?}, source left: {leaves}");
                let Ok((mut state, lists)) = std::panic::catch_unwind(|| position(me, leaves))
                else {
                    out += &format!("{at}: the position was not reached\n");
                    continue;
                };
                float(&mut state, me.opponent(), &RED);
                let mut original = FastActorSessionV1::import_infoset_with_surface_v1(
                    &template,
                    state.clone(),
                    0,
                    None,
                );
                let expected = probe_outcome(&mut original);
                out += &format!("{at}: original {expected}\n");
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    for (mode, export) in EXPORT_MODES {
                        let result = match export(&token_input(&state, viewer, &lists)) {
                            Err(error) => format!("REFUSED {error:?}"),
                            Ok(export) => {
                                let payload =
                                    PayloadV1::new(&export, &template, viewer, 0).unwrap();
                                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                                match payload.import() {
                                    Err(error) => format!("NOT LOADED {error}"),
                                    Ok(mut session) => match probe_outcome(&mut session) {
                                        seen if seen == expected => "same".into(),
                                        seen => format!("DIFFERENT {seen}"),
                                    },
                                }
                            }
                        };
                        out += &format!("{at}, {viewer:?}, {mode}: {result}\n");
                    }
                }
            }
        }
        std::io::stderr().write_all(out.as_bytes()).unwrap();
    }

    /// Both views are refused in every version.
    fn check_hidden_spell(state: &GameState, lists: &[Vec<u16>; 2], label: &str) {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                assert_export_refused(
                    export(&token_input(state, viewer, lists)),
                    RefusalCodeV1::R1,
                    R1_DELAYED_TRIGGER_DETAIL,
                    &format!("{label}, {mode}, {viewer:?}"),
                );
            }
        }
    }

    /// Portent or Arcane Denial goes back to the hand before its trigger. A
    /// link to it would name a card in a hidden zone.
    #[test]
    fn issue1691_a_returned_spell_with_a_due_trigger_is_refused() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for (play, name) in [
                (portent_shots as Game, PORTENT),
                (denial_shots as Game, DENIAL),
            ] {
                let (shots, lists) = play(me, 0);
                let mut state = shots[1].1.clone();
                assert_eq!(shots[1].0, "before the upkeep");
                let def = card_id_by_name(name).unwrap();
                let grave = &state.players[me.index()].graveyard;
                let mut spells = grave.iter().copied();
                let spell = spells
                    .find(|&id| state.objects.get(id).card_def == def)
                    .unwrap();
                let mana = [(ManaColor::U, 2), (ManaColor::C, 2)];
                cast(&mut state, me, (RETURNS, 0), &mana, None);
                step_until(&mut state, |state| {
                    state.objects.get(spell).zone == Zone::Hand
                });
                check_hidden_spell(&state, &lists, &format!("{me:?}, {name}"));
            }
        }
    }

    /// Remand triggers Standstill again and returns the first spell to its
    /// owner's hand. The first trigger still waits below it.
    #[test]
    fn issue1691_a_returned_spell_with_a_waiting_standstill_is_refused() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = standstill_shots(me, 0);
            let mut state = shots[0].1.clone();
            let bolt = state.stack[0].source;
            pass(&mut state, 1);
            let aim = Some(Target::Object(bolt));
            cast(&mut state, me, ("Remand", 0), &BLUE_AND_ONE, aim);
            assert_eq!(state.stack.len(), 4);
            step_until(&mut state, |state| {
                state.objects.get(bolt).zone == Zone::Hand
            });
            assert_eq!(state.stack.len(), 1);
            check_hidden_spell(&state, &lists, &format!("{me:?}"));
        }
    }

    #[test]
    fn issue1691_accumulated_knowledge_exports_and_resumes() {
        check_shots(knowledge_shots, 0);
        check_two_cards(knowledge_shots);
    }

    #[test]
    fn issue1691_portent_exports_and_resumes() {
        check_shots(portent_shots, 0);
        check_two_cards(portent_shots);
    }

    #[test]
    fn issue1691_arcane_denial_exports_and_resumes() {
        check_shots(denial_shots, 0);
        check_two_cards(denial_shots);
    }

    #[test]
    fn issue1691_standstill_exports_and_resumes() {
        check_shots(standstill_shots, 0);
        check_two_cards(standstill_shots);
    }

    #[test]
    fn issue1691_bonders_ornament_exports_and_resumes() {
        check_shots(ornament_shots, 0);
        check_two_cards(ornament_shots);
    }

    #[test]
    fn issue1691_a_copied_ornament_exports_and_resumes() {
        check_shots(metamorph_shots, 0);
    }

    #[test]
    fn issue1691_a_stolen_knowledge_exports_and_resumes() {
        check_shots(changed_shots, 0);
    }

    #[test]
    fn issue1691_a_stolen_denial_exports_and_resumes() {
        check_shots(changed_shots, 1);
    }

    #[test]
    fn issue1691_a_redirected_portent_exports_and_resumes() {
        check_shots(changed_shots, 2);
    }

    #[test]
    fn issue1691_no_export_depends_on_the_original_numbers() {
        check_numbers(knowledge_shots, 0);
        check_numbers(portent_shots, 0);
        check_numbers(denial_shots, 0);
        check_numbers(standstill_shots, 0);
        check_numbers(ornament_shots, 0);
        check_numbers(metamorph_shots, 0);
        for which in 0..3 {
            check_numbers(changed_shots, which);
        }
    }

    /// An export must not repair a game whose waiting row lost its hash.
    #[test]
    fn issue1691_a_row_that_does_not_fit_its_hash_is_refused() {
        let (shots, lists) = knowledge_shots(PlayerId::P0, 0);
        let mut state = shots[0].1.clone();
        for event in state.engine.event_history.iter_mut() {
            let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
                continue;
            };
            if let JournalV1::KnowledgeV1(knowledge::JournalV1::Paid { stack_sha256, .. }) =
                &mut **journal
            {
                stack_sha256[0] ^= 1;
            }
        }
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                assert_export_refused(
                    export(&token_input(&state, viewer, &lists)),
                    RefusalCodeV1::R2,
                    "a waiting stack row no longer fits its stored hash",
                    &format!("{mode}, {viewer:?}"),
                );
            }
        }
    }
}
