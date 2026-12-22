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
    pass_until_stack_empty(&mut state);
    check(&state, &lists, "original dealt damage", Next::Priority);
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
            Decision::ChooseSpellCopyPayment { .. } => Action::ChooseSpellCopyPayment(false),
            other => panic!("finishing Chain Lightning: {other:?}"),
        };
        act(&mut state, action).unwrap();
    }
    assert!(state.engine.event_history.iter().any(|e| matches!(e,
        CommittedEvent::Damage { source, .. } if *source == parent)));
    check(&state, &lists, "Chain copies departed", Next::Priority);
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

/// The next choice a checked position offers, and how to answer it. Only
/// Eternal builds have the cards for the last two.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(super) enum Next {
    Priority,
    Retarget,
    Target,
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
pub(super) fn check(native: &GameState, lists: &[Vec<u16>; 2], label: &str, next: Next) {
    let template = import_template();
    let mut original =
        FastActorSessionV1::import_infoset_with_surface_v1(&template, native.clone(), 0, None);
    play(&mut original, next, label);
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
                        objects.sort_unstable_by(|a, b| b.cmp(a));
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
