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
/// passes until the stack is empty, and `Turns` until the main phase that many
/// turns later. `Copy` takes the first copy offered and stops at the next
/// priority. Only Eternal builds have the cards for the last five.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(super) enum Next {
    Priority,
    Payment,
    Retarget,
    Target,
    Settle,
    Turns(u32),
    Decline,
    Copy,
    KeepTargets,
    BoltToken,
}

/// Counts the turns of both players. `turn` counts rounds.
fn turns_begun(state: &GameState) -> u32 {
    2 * state.turn + u32::from(state.active_player != state.starting_player)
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
        Next::Turns(turns) => {
            let goal = turns_begun(session.game_state()) + turns;
            for _ in 0..200 {
                let state = session.game_state();
                let there = turns_begun(state) >= goal
                    && state.step == crate::state::Step::Main1
                    && state.stack.is_empty();
                let menu = session.diagnostic_current_action_semantics().unwrap();
                if there && menu.iter().any(|a| matches!(a, Semantic::Pass { .. })) {
                    return;
                }
                // Nobody attacks, nothing optional is targeted, a creature
                // enters as a copy of the first one offered, and triggers
                // keep their order.
                answer(
                    session,
                    |a| match a {
                        Semantic::Pass { .. } | Semantic::FinishTargetSelection { .. } => true,
                        Semantic::ChooseEffectOption { option_index, .. } => *option_index == 1,
                        Semantic::OrderTriggers { order, .. } => order.is_sorted(),
                        Semantic::DeclareAttackers { attackers, .. } => attackers.is_empty(),
                        Semantic::ChooseAttackerInclusion { include, .. } => !include,
                        _ => false,
                    },
                    at,
                );
            }
            panic!("{at}: turn {goal} never came");
        }
        Next::Decline => {
            answer(
                session,
                |a| matches!(a, Semantic::FinishEffectSelection { .. }),
                at,
            );
            play(session, Next::Settle, at);
        }
        Next::Copy => {
            let first = |a: &Semantic| match a {
                Semantic::ChooseEffectOption { option_index, .. } => *option_index == 1,
                Semantic::OrderTriggers { order, .. } => order.is_sorted(),
                _ => false,
            };
            answer(session, first, at);
            let menu = session.diagnostic_current_action_semantics().unwrap();
            if !menu.iter().any(|a| matches!(a, Semantic::Pass { .. })) {
                answer(session, first, at);
            }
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
    check_in(&EXPORT_MODES, native, lists, label, next);
}

/// As [`check`], for some of the exports.
fn check_in(
    modes: &[(&str, ExportModeV1)],
    native: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    next: Next,
) {
    let template = import_template();
    let mut original =
        FastActorSessionV1::import_infoset_with_surface_v1(&template, native.clone(), 0, None);
    play(&mut original, next, label);
    let expected = public_outcome(original.game_state());
    for &(mode, export) in modes {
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
    pub(super) fn decks(me: PlayerId, mine: &[&str], theirs: &[&str]) -> [Vec<u16>; 2] {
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

    pub(super) fn in_hand(state: &GameState, player: PlayerId, name: &str) -> ObjectId {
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

/// Permanents that became a copy of another card (#1560). Such a permanent
/// shows the other card, but it still counts as its own card in its owner's
/// decklist, and it is that card again once it leaves.
#[cfg(feature = "eternal-fixtures")]
mod copied_permanent {
    use super::life_payment::{decks, in_hand};
    use super::*;
    use crate::card_def::CARD_DEFS;
    use crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL;
    use crate::infoset_v1::rewrite::{tagged_value, ClassV1, RefV1, ResolvedV1, WalkerV1};
    use crate::state::Step;

    const AEGIS: &str = "Assimilation Aegis";
    const SAHEELI: &str = "Saheeli, Sublime Artificer";
    const BOTH: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
    const BLUE: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 1)];
    const TWO: [(ManaColor, u8); 1] = [(ManaColor::C, 2)];
    const THREE: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 2)];

    /// What makes the copy.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum By {
        Woodland,
        Stage,
        Curie,
        Saheeli,
        AbsorbingMan,
        Aegis,
        Image,
        SpiderMan,
        Metamorph,
    }

    impl By {
        /// The card that becomes a copy, and the card it then shows.
        fn cards(self) -> [&'static str; 2] {
            match self {
                By::Woodland => ["Shifting Woodland", "Baleful Strix"],
                By::Stage => ["Thespian's Stage", "Great Furnace"],
                By::Curie => ["Curie, Emergent Intelligence", "Myr Enforcer"],
                By::Saheeli => ["Sol Ring", "Llanowar Elves"],
                By::AbsorbingMan => ["Absorbing Man", "Sol Ring"],
                By::Aegis => ["Tolarian Terror", "Llanowar Elves"],
                By::Image => ["Phantasmal Image", "Llanowar Elves"],
                By::SpiderMan => ["Superior Spider-Man", "Llanowar Elves"],
                By::Metamorph => ["Phyrexian Metamorph", "Sol Ring"],
            }
        }
    }

    fn def(name: &str) -> u16 {
        card_id_by_name(name).unwrap()
    }

    fn shown(state: &GameState, id: ObjectId) -> &'static str {
        CARD_DEFS[usize::from(state.objects.get(id).card_def)].name
    }

    /// Each player holds the first five cards of their list, and basic lands
    /// fill both lists up. `me` starts. With Absorbing Man the opponent does,
    /// because he has to enter before a main phase of `me` begins.
    fn deal(me: PlayerId, mine: &[&str], theirs: &[&str]) -> (GameState, [Vec<u16>; 2]) {
        fn fill<'a>(names: &[&'a str], land: &'a str) -> Vec<&'a str> {
            let mut names = names.to_vec();
            names.resize(12, land);
            names
        }
        let lists = decks(me, &fill(mine, "Forest"), &fill(theirs, "Island"));
        let draws = [&ALTERNATE_THREE[..], &ALTERNATE_THREE[..4]].concat();
        let starting = if mine.contains(&"Absorbing Man") {
            me.opponent()
        } else {
            me
        };
        (copy_game_starting(&lists, &draws, starting), lists)
    }

    fn put(state: &mut GameState, object: ObjectId, zone: Zone) {
        propose_and_commit(state, ProposedEvent::zone_change(object, zone));
        assert_eq!(state.objects.get(object).zone, zone);
    }

    /// Passes, never attacks, keeps triggers in their order, and takes the
    /// first of `picks` that a choice offers, or nothing.
    fn reply(decision: &Decision, picks: &[ObjectId]) -> Action {
        let pick = |legal: &[Target]| {
            picks
                .iter()
                .map(|&id| Target::Object(id))
                .find(|target| legal.contains(target))
        };
        match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            // The first creature that Phantasmal Image or Superior Spider-Man
            // can copy.
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            Decision::ChooseTargets { legal_targets, .. } => {
                pick(legal_targets).map_or(Action::FinishEffectSelection, Action::ChooseTarget)
            }
            Decision::ChooseEffectTargets { legal_targets, .. } => pick(legal_targets)
                .map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget),
            other => panic!("no answer for {other:?}"),
        }
    }

    /// Replies until a player has priority and `done` holds.
    fn reply_until(state: &mut GameState, picks: &[ObjectId], done: impl Fn(&GameState) -> bool) {
        for _ in 0..200 {
            let decision = advance_until_decision(state);
            if matches!(decision, Decision::CastSpellOrPass { .. }) && done(state) {
                return;
            }
            act(state, reply(&decision, picks)).unwrap();
        }
        panic!("the game never got there");
    }

    fn settle(state: &mut GameState, picks: &[ObjectId]) {
        reply_until(state, picks, |state| state.stack.is_empty());
    }

    /// Casts `spell` and replies until a player has to choose what a creature
    /// that has entered copies.
    fn cast_to_copy_choice(
        state: &mut GameState,
        me: PlayerId,
        spell: ObjectId,
        mana: &[(ManaColor, u8)],
        picks: &[ObjectId],
    ) {
        float(state, me, mana);
        act(state, Action::CastSpell(spell)).unwrap();
        loop {
            let decision = advance_until_decision(state);
            if matches!(decision, Decision::ChooseEffectOption { .. }) {
                return;
            }
            act(state, reply(&decision, picks)).unwrap();
        }
    }

    /// Plays on to the main phase `turns` turns later.
    fn pass_turns(state: &mut GameState, turns: u32, picks: &[ObjectId]) {
        let goal = turns_begun(state) + turns;
        reply_until(state, picks, |state| {
            turns_begun(state) >= goal && state.step == Step::Main1 && state.stack.is_empty()
        });
    }

    fn cast(
        state: &mut GameState,
        me: PlayerId,
        spell: ObjectId,
        mana: &[(ManaColor, u8)],
        picks: &[ObjectId],
    ) {
        float(state, me, mana);
        act(state, Action::CastSpell(spell)).unwrap();
        settle(state, picks);
    }

    /// Uses the first ability of `source`.
    fn activate(
        state: &mut GameState,
        me: PlayerId,
        source: ObjectId,
        mana: &[(ManaColor, u8)],
        picks: &[ObjectId],
    ) {
        float(state, me, mana);
        act(state, Action::ActivateAbility(source, 0)).unwrap();
        settle(state, picks);
    }

    /// `me` plays `card` from their hand, and it becomes a copy of `donor`.
    fn play_copy(state: &mut GameState, me: PlayerId, card: ObjectId, donor: ObjectId) {
        match shown(state, card) {
            "Thespian's Stage" => {
                act(state, Action::PlayLand(card)).unwrap();
                activate(state, me, card, &TWO, &[donor]);
            }
            "Phantasmal Image" => cast(state, me, card, &BLUE, &[]),
            "Superior Spider-Man" => {
                let mana = [(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
                cast(state, me, card, &mana, &[]);
            }
            "Phyrexian Metamorph" => {
                let mana = [(ManaColor::U, 1), (ManaColor::C, 3)];
                cast(state, me, card, &mana, &[donor]);
            }
            other => panic!("{other} makes no copy of its own"),
        }
        assert_eq!(shown(state, card), shown(state, donor));
    }

    /// `me` casts `name`, which is free. The game keeps the payment for the
    /// last spell that was cast. While that names a card that went back to the
    /// hand, the opponent's exports refuse, copy or not.
    fn cast_free(state: &mut GameState, me: PlayerId, name: &str) {
        let spell = in_hand(state, me, name);
        cast(state, me, spell, &[], &[]);
    }

    /// `me` exiles `donor` with Assimilation Aegis and equips `host`, which
    /// becomes a copy of it. Returns the Aegis.
    fn equip_aegis(
        state: &mut GameState,
        me: PlayerId,
        host: ObjectId,
        donor: ObjectId,
    ) -> ObjectId {
        let aegis = in_hand(state, me, AEGIS);
        let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 1)];
        cast(state, me, aegis, &mana, &[donor]);
        activate(state, me, aegis, &TWO, &[host, donor]);
        assert_eq!(shown(state, host), shown(state, donor));
        aegis
    }

    /// One permanent, `copy`, just after it became a copy, after the copy has
    /// ended, and after the permanent went to a graveyard or a hand instead.
    struct Positions {
        games: Vec<(&'static str, GameState)>,
        lists: [Vec<u16>; 2],
        copy: ObjectId,
    }

    /// The positions of a copy by `by`. The deck of Shifting Woodland has
    /// `strixes` Baleful Strixes.
    fn copy_positions(by: By, me: PlayerId, strixes: usize) -> Positions {
        let [own, other] = by.cards();
        let mut mine = vec![own];
        let mut theirs = vec!["Lightning Bolt"];
        match by {
            By::Woodland => {
                mine.extend([other, "Lightning Bolt", "Island", "Forest"]);
                mine.resize(4 + strixes, other);
            }
            By::Curie => mine.push(other),
            By::Saheeli => mine.extend([other, SAHEELI]),
            By::Aegis => {
                mine.push(AEGIS);
                theirs.push(other);
            }
            By::Stage | By::AbsorbingMan => theirs.push(other),
            By::Image | By::SpiderMan | By::Metamorph => {
                mine.push("Lotus Petal");
                theirs.push(other);
            }
        }
        let (mut state, lists) = deal(me, &mine, &theirs);
        let holder = if mine.contains(&other) {
            me
        } else {
            me.opponent()
        };
        let copy = in_hand(&state, me, own);
        let donor = in_hand(&state, holder, other);
        if by == By::Woodland {
            for name in [other, "Lightning Bolt", "Island"] {
                let card = in_hand(&state, me, name);
                put(&mut state, card, Zone::Graveyard);
            }
        } else if by == By::SpiderMan {
            put(&mut state, donor, Zone::Graveyard);
        } else {
            put(&mut state, donor, Zone::Battlefield);
        }
        let played = matches!(by, By::Stage | By::Image | By::SpiderMan | By::Metamorph);
        if !played {
            put(&mut state, copy, Zone::Battlefield);
        }
        let mut aegis = None;
        match by {
            By::Stage => play_copy(&mut state, me, copy, donor),
            By::Image | By::SpiderMan | By::Metamorph => {
                play_copy(&mut state, me, copy, donor);
                cast_free(&mut state, me, "Lotus Petal");
            }
            By::Woodland => {
                let mana = [(ManaColor::G, 2), (ManaColor::C, 2)];
                activate(&mut state, me, copy, &mana, &[donor]);
            }
            By::Curie => activate(&mut state, me, copy, &BLUE, &[donor]),
            By::Saheeli => {
                let saheeli = in_hand(&state, me, SAHEELI);
                let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
                cast(&mut state, me, saheeli, &mana, &[]);
                activate(&mut state, me, saheeli, &[], &[copy, donor]);
            }
            By::AbsorbingMan => pass_turns(&mut state, 1, &[donor]),
            By::Aegis => aegis = Some(equip_aegis(&mut state, me, copy, donor)),
        }
        assert_eq!(shown(&state, copy), other);

        let mut games = vec![("copied", state.clone())];
        let mut ended = state.clone();
        match by {
            By::Woodland | By::Saheeli => pass_turns(&mut ended, 1, &[]),
            By::AbsorbingMan => pass_turns(&mut ended, 2, &[]),
            By::Aegis => put(&mut ended, aegis.unwrap(), Zone::Graveyard),
            _ => {}
        }
        // The other copies last as long as the permanent.
        if !played && by != By::Curie {
            games.push(("ended", ended));
        }
        for (label, zone) in [
            ("in a graveyard", Zone::Graveyard),
            ("in a hand", Zone::Hand),
        ] {
            let mut left = state.clone();
            put(&mut left, copy, zone);
            games.push((label, left));
        }
        for (label, game) in &mut games {
            settle(game, &[]);
            let now = if *label == "copied" { other } else { own };
            assert_eq!(shown(game, copy), now, "{by:?}, {label}");
            // The opponent keeps a response, so that no pass is forced.
            float(game, me.opponent(), &[(ManaColor::R, 1)]);
        }
        Positions { games, lists, copy }
    }

    /// The number that an export gives `object`, if it shows it.
    fn number(out: &InfosetV1, object: ObjectId) -> Option<ObjectId> {
        let n = out.tracked_natives.iter().position(|&id| id == object)? as u32;
        let at = out.handles.iter().position(|h| *h == HandleV1::C { n })?;
        Some(ObjectId(at as u32))
    }

    /// The saved rows of `copied_card_defs`: a permanent, its incarnation and
    /// a card it was in that incarnation.
    fn copied_cards(state: &GameState) -> Vec<(ObjectId, u32, u16)> {
        let saved = serde_json::to_value(state).unwrap();
        serde_json::from_value(saved["standard_v1"]["copied_card_defs"].clone()).unwrap()
    }

    /// What each export says about `copy`, a permanent that is or was a copy,
    /// while nothing on the stack names it:
    /// - A saved and reloaded game exports the same bytes.
    /// - Each player's cards are exactly their decklist, if the copy counts
    ///   as its own card.
    /// - The records of what the permanent was name it as long as it is the
    ///   same permanent. After that they name an unnamed placeholder.
    /// - A placeholder for its cast or an earlier move shows its own card.
    fn check_records(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
        copy: ObjectId,
        own: u16,
    ) {
        let saved = serde_json::to_vec(state).unwrap();
        let mut reloaded: GameState = serde_json::from_slice(&saved).unwrap();
        reloaded.observation_journal = state.observation_journal.clone();
        reloaded.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
        let rows = copied_cards(state);
        assert!(!rows.is_empty(), "{label}");
        for (mode, export) in EXPORT_MODES {
            for viewer in BOTH {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(state, viewer, lists)).unwrap();
                let again = export(&token_input(&reloaded, viewer, lists)).unwrap();
                assert!(out.bytes == again.bytes, "{at}: the reloaded game differs");
                let handle = |id: ObjectId| &out.handles[id.0 as usize];

                let new_copy = number(&out, copy);
                for owner in BOTH {
                    let mut cards: Vec<u16> = Vec::new();
                    for (id, card) in out.state.objects.iter() {
                        let placeholder = matches!(handle(id), HandleV1::H { .. });
                        if card.owner == owner && !card.v4.is_token && !placeholder {
                            let is_copy = Some(id) == new_copy;
                            cards.push(if is_copy { own } else { card.card_def });
                        }
                    }
                    let mut deck = lists[owner.index()].clone();
                    cards.sort_unstable();
                    deck.sort_unstable();
                    assert_eq!(cards, deck, "{at}: the cards of {owner:?}");
                }

                let new_rows = copied_cards(&out.state);
                assert_eq!(rows.len(), new_rows.len(), "{at}");
                for (&(object, incarnation, card), &new) in rows.iter().zip(&new_rows) {
                    let live = state.objects.get(object);
                    if live.zone == Zone::Battlefield && live.zone_change_count == incarnation {
                        let object = number(&out, object).unwrap();
                        let incarnation = out.state.objects.get(object).zone_change_count;
                        assert_eq!(new, (object, incarnation, card), "{at}");
                    } else {
                        let (object, incarnation, new_card) = new;
                        assert_eq!((incarnation, new_card), (0, card), "{at}");
                        let handle = handle(object);
                        let unnamed = matches!(handle, HandleV1::H { named: false, .. });
                        assert!(unnamed, "{at}: {handle:?}");
                    }
                }

                let history = &state.engine.event_history;
                for (old, new) in history.iter().zip(&out.state.engine.event_history) {
                    let (old, new) = match (old, new) {
                        (
                            CommittedEvent::SpellCast { spell: old, .. },
                            CommittedEvent::SpellCast { spell: new, .. },
                        ) => (*old, *new),
                        (
                            CommittedEvent::ZoneChange { object: old, .. },
                            CommittedEvent::ZoneChange { object: new, .. },
                        ) => (*old, *new),
                        _ => continue,
                    };
                    if old == copy && matches!(handle(new), HandleV1::H { named: true, .. }) {
                        assert_eq!(out.state.objects.get(new).card_def, own, "{at}");
                    }
                }
            }
        }
    }

    /// Both players get every export of every position, and each export plays
    /// on like the original game. A failure lists every refusal.
    fn check_copy(by: By, strixes: usize) {
        for me in BOTH {
            let Positions { games, lists, copy } = copy_positions(by, me, strixes);
            let mut refused = Vec::new();
            for (label, state) in &games {
                for (mode, export) in EXPORT_MODES {
                    for viewer in BOTH {
                        if let Err(error) = export(&token_input(state, viewer, &lists)) {
                            refused.push(format!("{label}, {mode}, {viewer:?}: {error:?}"));
                        }
                    }
                }
            }
            assert!(
                refused.is_empty(),
                "{by:?}, {me:?}, {strixes} in the deck:\n{}",
                refused.join("\n")
            );
            for (label, state) in &games {
                let at = format!("{by:?}, {me:?}, {label}");
                // Until #1534 is fixed, Absorbing Man triggers in every zone in
                // his controller's main phase, also as a placeholder. So the
                // check of his copy stops before that phase.
                let turns = if by == By::AbsorbingMan { 1 } else { 2 };
                check(state, &lists, &at, Next::Turns(turns));
                check_records(state, &lists, &at, copy, def(by.cards()[0]));
            }
        }
    }

    #[test]
    fn issue1560_shifting_woodland_as_baleful_strix_exports_and_resumes() {
        check_copy(By::Woodland, 1);
        check_copy(By::Woodland, 2);
    }

    #[test]
    fn issue1560_a_copy_by_thespians_stage_exports_and_resumes() {
        check_copy(By::Stage, 1);
    }

    #[test]
    fn issue1560_a_copy_by_curie_exports_and_resumes() {
        check_copy(By::Curie, 1);
    }

    #[test]
    fn issue1560_a_copy_by_saheeli_exports_and_resumes() {
        check_copy(By::Saheeli, 1);
    }

    #[test]
    fn issue1560_a_copy_by_absorbing_man_exports_and_resumes() {
        check_copy(By::AbsorbingMan, 1);
    }

    #[test]
    fn issue1560_a_copy_by_assimilation_aegis_exports_and_resumes() {
        check_copy(By::Aegis, 1);
    }

    #[test]
    fn issue1560_a_copy_by_phantasmal_image_exports_and_resumes() {
        check_copy(By::Image, 1);
    }

    #[test]
    fn issue1560_a_copy_by_superior_spider_man_exports_and_resumes() {
        check_copy(By::SpiderMan, 1);
    }

    #[test]
    fn issue1560_a_copy_by_phyrexian_metamorph_exports_and_resumes() {
        check_copy(By::Metamorph, 1);
    }

    /// As [`check`], for a waiting ability whose source went back to the hand
    /// of `me`. The opponent's exports refuse that for every card, copy or not.
    fn check_source_in_hand(state: &GameState, lists: &[Vec<u16>; 2], label: &str, me: PlayerId) {
        let template = import_template();
        let mut original =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, state.clone(), 0, None);
        play(&mut original, Next::Settle, label);
        for (mode, export) in EXPORT_MODES {
            for viewer in BOTH {
                let at = format!("{label}, {mode}, {viewer:?}");
                let result = export(&token_input(state, viewer, lists));
                if viewer != me {
                    let (code, detail) = if mode == "reveal_v4" {
                        let detail = "reveal-name bound overlaps an unresolved physical pin";
                        (RefusalCodeV1::R7, detail)
                    } else {
                        (RefusalCodeV1::R1, R1_SAME_NAME_HAND_REVEAL_DETAIL)
                    };
                    assert_export_refused(result, code, detail, &at);
                    continue;
                }
                let out = result.unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let payload = PayloadV1::new(&out, &template, viewer, 0).expect("fresh surface");
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                play(&mut imported, Next::Settle, &at);
                assert_eq!(
                    public_outcome(imported.game_state()),
                    public_outcome(original.game_state()),
                    "{at}"
                );
            }
        }
    }

    /// `state` has one ability of `source` on the stack. It exports, and in
    /// every export the ability resolves as in the original game. Returns the
    /// original game after that.
    fn check_waiting(
        mut state: GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
        me: PlayerId,
        source: ObjectId,
    ) -> GameState {
        advance_until_decision(&mut state);
        let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
        assert_eq!(waiting, [source], "{label}");
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        if state.objects.get(source).zone == Zone::Hand {
            check_source_in_hand(&state, lists, label, me);
        } else {
            check(&state, lists, label, Next::Settle);
        }
        settle(&mut state, &[]);
        state
    }

    /// Tolarian Terror deals combat damage as a copy of Cecil, Dark Knight.
    /// Cecil's trigger still costs its controller life after the copy ended.
    #[test]
    fn issue1560_a_trigger_of_an_ended_copy_exports_and_resolves() {
        for me in BOTH {
            let [own, cecil] = ["Tolarian Terror", "Cecil, Dark Knight"];
            let (mut state, lists) = deal(me, &[own, AEGIS], &["Lightning Bolt", cecil]);
            let terror = in_hand(&state, me, own);
            let cecil = in_hand(&state, me.opponent(), cecil);
            for creature in [terror, cecil] {
                put(&mut state, creature, Zone::Battlefield);
            }
            // The Terror can attack two turns later.
            pass_turns(&mut state, 2, &[]);
            let aegis = equip_aegis(&mut state, me, terror, cecil);
            loop {
                let decision = advance_until_decision(&mut state);
                let action = match &decision {
                    Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![terror]),
                    _ if !state.stack.is_empty() => break,
                    _ => reply(&decision, &[]),
                };
                act(&mut state, action).unwrap();
            }
            let dealt = 20 - state.players[me.opponent().index()].life;
            assert!(dealt > 0);
            put(&mut state, aegis, Zone::Graveyard);
            advance_until_decision(&mut state);
            assert_eq!(shown(&state, terror), own);
            let after = check_waiting(state, &lists, "Cecil's trigger waits", me, terror);
            assert_eq!(after.players[me.index()].life, 20 - dealt);
        }
    }

    /// Phantasmal Image enters as Thraben Inspector and leaves again before
    /// the Inspector's trigger resolves. Its controller still gets the Clue,
    /// as from an ordinary Inspector.
    #[test]
    fn issue1560_a_trigger_of_a_departed_copy_exports_and_resolves() {
        let inspector = "Thraben Inspector";
        let white: &[(ManaColor, u8)] = &[(ManaColor::W, 1)];
        for (own, mana) in [("Phantasmal Image", &BLUE[..]), (inspector, white)] {
            for me in BOTH {
                let (mut state, lists) = deal(me, &[own], &["Lightning Bolt", inspector]);
                let donor = in_hand(&state, me.opponent(), inspector);
                put(&mut state, donor, Zone::Battlefield);
                settle(&mut state, &[]);
                let card = in_hand(&state, me, own);
                float(&mut state, me, mana);
                act(&mut state, Action::CastSpell(card)).unwrap();
                reply_until(&mut state, &[], |state| {
                    state.objects.get(card).zone == Zone::Battlefield
                });
                assert_eq!(shown(&state, card), inspector);
                for zone in [Zone::Graveyard, Zone::Hand] {
                    let mut left = state.clone();
                    put(&mut left, card, zone);
                    let label = format!("{own}'s trigger waits, {zone:?}");
                    let after = check_waiting(left, &lists, &label, me, card);
                    let mine = &after.players[me.index()].battlefield;
                    assert_eq!(mine.len(), 1, "{label}: one Clue");
                }
            }
        }
    }

    /// Thespian's Stage is a copy of Great Furnace and uses the ability it
    /// kept. That ability stays valid after the Stage went back to its hand.
    #[test]
    fn issue1560_the_kept_ability_of_a_departed_stage_exports_and_resolves() {
        for me in BOTH {
            let [own, furnace] = By::Stage.cards();
            let (mut state, lists) = deal(me, &[own], &["Lightning Bolt", furnace]);
            let furnace = in_hand(&state, me.opponent(), furnace);
            put(&mut state, furnace, Zone::Battlefield);
            let stage = in_hand(&state, me, own);
            play_copy(&mut state, me, stage, furnace);
            pass_turns(&mut state, 2, &[]);
            float(&mut state, me, &TWO);
            act(&mut state, Action::ActivateAbility(stage, 0)).unwrap();
            act(&mut state, Action::ChooseTarget(Target::Object(furnace))).unwrap();
            advance_until_decision(&mut state);
            for zone in [Zone::Battlefield, Zone::Graveyard, Zone::Hand] {
                let mut left = state.clone();
                if zone != Zone::Battlefield {
                    put(&mut left, stage, zone);
                }
                let label = format!("the kept ability waits, {zone:?}");
                let after = check_waiting(left, &lists, &label, me, stage);
                assert_eq!(after.objects.get(stage).zone, zone);
            }
        }
    }

    /// Absorbing Man is a copy of Seal of Fire and pays for its ability with
    /// himself. The ability still deals its damage.
    #[test]
    fn issue1560_a_copy_that_pays_for_its_own_ability_exports_and_resolves() {
        for me in BOTH {
            let [man, seal] = ["Absorbing Man", "Seal of Fire"];
            let (mut state, lists) = deal(me, &[man, seal], &["Lightning Bolt"]);
            let [man, seal] = [man, seal].map(|name| in_hand(&state, me, name));
            for card in [man, seal] {
                put(&mut state, card, Zone::Battlefield);
            }
            pass_turns(&mut state, 1, &[seal]);
            assert_eq!(shown(&state, man), "Seal of Fire");
            let face = Target::Player(me.opponent());
            act(&mut state, Action::ActivateAbility(man, 0)).unwrap();
            act(&mut state, Action::ChooseTarget(face)).unwrap();
            advance_until_decision(&mut state);
            assert_eq!(state.objects.get(man).zone, Zone::Graveyard);
            let after = check_waiting(state, &lists, "the damage waits", me, man);
            assert_eq!(after.players[me.opponent().index()].life, 18);
        }
    }

    /// Phyrexian Metamorph enters as a copy of Engineered Explosives, and the
    /// game counts the one color of mana spent on it. The count still works
    /// for an ability that waits after the copy was sacrificed for it. It
    /// does not follow the card back to the hand.
    #[test]
    fn issue1560_a_copy_of_engineered_explosives_exports_and_resumes() {
        let [own, _] = By::Metamorph.cards();
        for me in BOTH {
            let theirs = ["Lightning Bolt", "Engineered Explosives", "Llanowar Elves"];
            let (mut state, lists) = deal(me, &[own, "Lotus Petal"], &theirs);
            let copy = in_hand(&state, me, own);
            let [donor, elves] =
                [theirs[1], theirs[2]].map(|name| in_hand(&state, me.opponent(), name));
            for card in [donor, elves] {
                put(&mut state, card, Zone::Battlefield);
            }
            play_copy(&mut state, me, copy, donor);
            assert_eq!(state.objects.get(copy).counters.charge, 1);
            cast_free(&mut state, me, "Lotus Petal");

            let mut left = state.clone();
            put(&mut left, copy, Zone::Hand);
            settle(&mut left, &[]);
            float(&mut left, me.opponent(), &[(ManaColor::R, 1)]);
            let label = "a former Explosives in a hand";
            check(&left, &lists, label, Next::Turns(2));
            check_records(&left, &lists, label, copy, def(own));

            float(&mut state, me, &TWO);
            act(&mut state, Action::ActivateAbility(copy, 0)).unwrap();
            advance_until_decision(&mut state);
            assert_eq!(state.objects.get(copy).zone, Zone::Graveyard);
            let after = check_waiting(state, &lists, "the Explosives wait", me, copy);
            let zones = [donor, elves].map(|id| after.objects.get(id).zone);
            assert_eq!(zones, [Zone::Battlefield, Zone::Graveyard]);
        }
    }

    /// After a first copy, Phantasmal Image or Superior Spider-Man enters, and
    /// its controller has to choose what it copies. The engine finds this
    /// choice, and what triggers on an entry, in the events it hasn't read
    /// yet. Show and Tell puts the opponent's Inspector in at the same time.
    #[test]
    fn issue1560_a_later_copy_still_chooses_and_triggers_in_every_export() {
        let [stage, furnace] = By::Stage.cards();
        let [inspector, clue] = ["Thraben Inspector", "Clue Token"];
        let [image, show, man] = ["Phantasmal Image", "Show and Tell", "Superior Spider-Man"];
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        for me in BOTH {
            for (own, spell, mana, from) in [
                (image, image, &BLUE[..], Zone::Battlefield),
                (image, show, &THREE[..], Zone::Hand),
                (man, man, four, Zone::Graveyard),
            ] {
                let theirs = ["Lightning Bolt", furnace, inspector];
                let (mut state, lists) = deal(me, &[stage, own, show], &theirs);
                let [first, copy, spell] =
                    [stage, own, spell].map(|name| in_hand(&state, me, name));
                let [furnace, donor] =
                    [furnace, inspector].map(|name| in_hand(&state, me.opponent(), name));
                put(&mut state, furnace, Zone::Battlefield);
                play_copy(&mut state, me, first, furnace);
                if from != Zone::Hand {
                    put(&mut state, donor, from);
                    settle(&mut state, &[]);
                }
                cast_to_copy_choice(&mut state, me, spell, mana, &[copy, donor]);
                assert_eq!(state.objects.get(copy).zone, Zone::Battlefield);
                let label = format!("{own} waits for its choice, Inspector from {from:?}");
                check(&state, &lists, &label, Next::Turns(2));
                settle(&mut state, &[]);
                assert_eq!(shown(&state, copy), inspector, "{label}");
                let mine = state.players[me.index()].battlefield.iter();
                let clues = mine.filter(|&&id| shown(&state, id) == clue).count();
                assert_eq!(clues, 1, "{label}");
            }
        }
    }

    /// `own` has entered as the first copy of the game, and `me` has to choose
    /// what it copies. The first choice is `donor`: their own card in `from`,
    /// or a creature that the opponent puts in with it by Show and Tell. Their
    /// `others` were in play before.
    fn first_copy_choice(
        me: PlayerId,
        own: &str,
        donor: &str,
        from: Zone,
        others: &[&str],
    ) -> (GameState, [Vec<u16>; 2]) {
        let show = "Show and Tell";
        let together = from == Zone::Hand;
        let mut hands = [[&[own, show][..], others].concat(), vec!["Lightning Bolt"]];
        hands[usize::from(together)].push(donor);
        let (mut state, lists) = deal(me, &hands[0], &hands[1]);
        let holder = if together { me.opponent() } else { me };
        let donor = in_hand(&state, holder, donor);
        if !together {
            put(&mut state, donor, from);
        }
        for name in others {
            let other = in_hand(&state, me, name);
            put(&mut state, other, Zone::Battlefield);
        }
        settle(&mut state, &[]);
        let copy = in_hand(&state, me, own);
        if own == "Echoing Deeps" {
            act(&mut state, Action::PlayLand(copy)).unwrap();
            let decision = advance_until_decision(&mut state);
            assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
            return (state, lists);
        }
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        let (spell, mana) = if together {
            (in_hand(&state, me, show), &THREE[..])
        } else if own == "Phantasmal Image" {
            (copy, &BLUE[..])
        } else {
            (copy, four)
        };
        cast_to_copy_choice(&mut state, me, spell, mana, &[copy, donor]);
        (state, lists)
    }

    /// The engine finds that choice, and what `triggers` on the entry, in the
    /// events it hasn't read yet. The newer exports have to keep both.
    fn check_first_copy(own: &str, donor: &str, from: Zone, others: &[&str], triggers: &[&str]) {
        for me in BOTH {
            let (state, lists) = first_copy_choice(me, own, donor, from, others);
            let label = format!("{own} waits for its choice, {me:?}");
            let mut played = state.clone();
            act(&mut played, Action::ChooseEffectOption(1)).unwrap();
            reply_until(&mut played, &[], |_| true);
            let stack = played.stack.iter();
            let mut stack: Vec<&str> = stack.map(|row| shown(&played, row.source)).collect();
            stack.sort_unstable();
            assert_eq!(stack, triggers, "{label}");
            for next in [Next::Copy, Next::Turns(1)] {
                check_in(&EXPORT_MODES[1..], &state, &lists, &label, next);
            }
        }
    }

    #[test]
    fn issue1560_a_first_phantasmal_image_still_chooses_and_triggers() {
        let strix = "Baleful Strix";
        check_first_copy("Phantasmal Image", strix, Zone::Battlefield, &[], &[strix]);
    }

    /// The other trigger exiles the card that was copied.
    #[test]
    fn issue1560_a_first_superior_spider_man_still_chooses_and_triggers() {
        let [man, strix] = ["Superior Spider-Man", "Baleful Strix"];
        check_first_copy(man, strix, Zone::Graveyard, &[], &[strix, strix]);
    }

    #[test]
    fn issue1560_a_first_echoing_deeps_still_chooses_and_triggers() {
        let fountain = "Radiant Fountain";
        check_first_copy("Echoing Deeps", fountain, Zone::Graveyard, &[], &[fountain]);
    }

    #[test]
    fn issue1560_a_creature_in_play_still_triggers_on_a_first_copy() {
        let [image, strix, guide] = ["Phantasmal Image", "Baleful Strix", "Guide of Souls"];
        check_first_copy(image, strix, Zone::Battlefield, &[guide], &[strix, guide]);
    }

    #[test]
    fn issue1560_a_creature_that_enters_with_a_first_copy_still_triggers() {
        let [image, inspector] = ["Phantasmal Image", "Thraben Inspector"];
        check_first_copy(image, inspector, Zone::Hand, &[], &[inspector, inspector]);
    }

    /// Two games that look the same to a viewer export the same bytes. The
    /// opponent does not learn which of two cards in hand became the copy, how
    /// often it had moved, or whether the one that went back to the hand is
    /// the one played next. The owner learns nothing of the opponent's cards.
    #[test]
    fn issue1560_a_copy_shows_neither_player_a_hidden_card() {
        for by in [By::Stage, By::Image] {
            for me in BOTH {
                let [own, other] = by.cards();
                let [petal, mox, show] = ["Lotus Petal", "Mox Emerald", "Show and Tell"];
                let both = [own, own, petal, mox, show];
                let one = [own, show, petal, "Forest", mox, own];
                let theirs = ["Lightning Bolt", other, "Swamp", "Mountain", "Plains"];
                let others = [
                    "Island",
                    other,
                    "Mountain",
                    "Island",
                    "Swamp",
                    "Lightning Bolt",
                    "Plains",
                ];
                let lists = deal(me, &both, &theirs).1;
                // The first card goes back into the library and is drawn
                // again. `first` and `second` say whether that card is the
                // one that becomes a copy, and later becomes a copy again.
                let world = |mine: &[&str], theirs: &[&str], first: bool, second: bool| {
                    let (mut state, _) = deal(me, mine, theirs);
                    let redrawn = state.players[me.index()].hand[0];
                    put(&mut state, redrawn, Zone::Library);
                    propose_and_commit(&mut state, ProposedEvent::draw(me));
                    assert_eq!(state.objects.get(redrawn).zone, Zone::Hand);
                    let card = |state: &GameState, is_redrawn: bool| -> ObjectId {
                        *state.players[me.index()]
                            .hand
                            .iter()
                            .find(|&&id| shown(state, id) == own && (id == redrawn) == is_redrawn)
                            .unwrap()
                    };
                    let donor = in_hand(&state, me.opponent(), other);
                    put(&mut state, donor, Zone::Battlefield);
                    let copy = card(&state, first);
                    play_copy(&mut state, me, copy, donor);
                    let mut seen = vec![("copied", state.clone())];
                    put(&mut state, copy, Zone::Hand);
                    settle(&mut state, &[]);
                    cast_free(&mut state, me, petal);
                    seen.push(("back in hand", state.clone()));
                    pass_turns(&mut state, 2, &[]);
                    let copy = card(&state, second);
                    if by == By::Image {
                        // Show and Tell is the last spell here: see `cast_free`.
                        let mut choice = state.clone();
                        let show = in_hand(&choice, me, show);
                        cast_to_copy_choice(&mut choice, me, show, &THREE, &[copy]);
                        seen.push(("chooses again", choice));
                    }
                    play_copy(&mut state, me, copy, donor);
                    cast_free(&mut state, me, mox);
                    seen.push(("copied again", state));
                    seen
                };
                let same_to_opponent = vec![
                    world(&both, &theirs, false, false),
                    world(&both, &theirs, false, true),
                    world(&both, &theirs, true, false),
                    world(&both, &theirs, true, true),
                    world(&one, &theirs, true, true),
                ];
                let same_to_me = vec![
                    world(&both, &theirs, false, false),
                    world(&both, &others, false, false),
                ];
                for (viewer, worlds) in [(me.opponent(), same_to_opponent), (me, same_to_me)] {
                    for (position, (when, first)) in worlds[0].iter().enumerate() {
                        for (mode, export) in EXPORT_MODES {
                            let at = format!("{by:?}, {when}, {mode}, owner {me:?}, {viewer:?}");
                            let bytes = |state: &GameState| {
                                export(&token_input(state, viewer, &lists))
                                    .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                                    .bytes
                            };
                            let first = bytes(first);
                            for (index, world) in worlds.iter().enumerate() {
                                assert!(
                                    bytes(&world[position].1) == first,
                                    "{at} can tell game {index} from game 0"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// An ability of the first of two Thespian's Stages waits, and that Stage
    /// went to the hand where the second one is, or both went to a graveyard.
    /// Or the first one, a copy of Forest, went to the hand to pay for the
    /// ability of Quirion Ranger. Then one of the two enters and becomes a
    /// copy. The viewer can't tell which one did, so every export refuses
    /// both games in the same way.
    #[test]
    fn issue1560_a_waiting_ability_does_not_tell_which_card_is_the_copy() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Left {
            ToTheHand,
            ToPay,
            BothToTheGraveyard,
        }
        let [stage, ranger] = ["Thespian's Stage", "Quirion Ranger"];
        for me in BOTH {
            for left in [Left::ToTheHand, Left::ToPay, Left::BothToTheGraveyard] {
                let mine = [stage, stage, ranger];
                let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", "Forest"]);
                let mut stages = state.players[me.index()].hand.clone();
                stages.retain(|&id| shown(&state, id) == stage);
                let ranger = in_hand(&state, me, ranger);
                let forest = in_hand(&state, me.opponent(), "Forest");
                for card in [ranger, forest] {
                    put(&mut state, card, Zone::Battlefield);
                }
                let copy_forest = |state: &mut GameState, stage: ObjectId| {
                    float(state, me, &TWO);
                    act(state, Action::ActivateAbility(stage, 0)).unwrap();
                    act(state, Action::ChooseTarget(Target::Object(forest))).unwrap();
                    advance_until_decision(state);
                };
                if left == Left::ToPay {
                    play_copy(&mut state, me, stages[0], forest);
                    act(&mut state, Action::ActivateAbility(ranger, 0)).unwrap();
                    act(&mut state, Action::ChooseTarget(Target::Object(ranger))).unwrap();
                    advance_until_decision(&mut state);
                } else {
                    put(&mut state, stages[0], Zone::Battlefield);
                    if left == Left::BothToTheGraveyard {
                        put(&mut state, stages[1], Zone::Battlefield);
                    }
                    copy_forest(&mut state, stages[0]);
                    if left == Left::BothToTheGraveyard {
                        put(&mut state, stages[0], Zone::Graveyard);
                        put(&mut state, stages[1], Zone::Graveyard);
                    } else {
                        put(&mut state, stages[0], Zone::Hand);
                    }
                }
                let zones = [stages[0], stages[1]].map(|id| state.objects.get(id).zone);
                let gone = if left == Left::BothToTheGraveyard {
                    Zone::Graveyard
                } else {
                    Zone::Hand
                };
                assert_eq!((zones, state.stack.len()), ([gone; 2], 1), "{left:?}");
                let games = [stages[0], stages[1]].map(|copy| {
                    let mut game = state.clone();
                    put(&mut game, copy, Zone::Battlefield);
                    copy_forest(&mut game, copy);
                    reply_until(&mut game, &[], |game| game.stack.len() == 1);
                    assert_eq!(shown(&game, copy), "Forest");
                    game
                });
                let viewers = if left == Left::BothToTheGraveyard {
                    BOTH.to_vec()
                } else {
                    vec![me.opponent()]
                };
                for viewer in viewers {
                    for (mode, export) in EXPORT_MODES {
                        let at = format!("{left:?}, {mode}, owner {me:?}, {viewer:?}");
                        let [first, second] = games.each_ref().map(|game| {
                            let out = export(&token_input(game, viewer, &lists));
                            out.map(|out| out.sha256)
                        });
                        assert_eq!(first, second, "{at}");
                        let code = first.unwrap_err();
                        assert!(["R1", "R1b"].contains(&code.code_name()), "{at}: {code:?}");
                    }
                }
            }
        }
    }

    /// Krosan Reclamation shuffles a former copy into its owner's library.
    /// The records of the old copy don't follow the card there, into the hand
    /// that draws it, or onto the battlefield when it is a copy again.
    #[test]
    fn issue1560_old_copy_records_do_not_follow_their_card() {
        for me in BOTH {
            let [own, other] = By::Image.cards();
            let reclamation = "Krosan Reclamation";
            let (mut state, lists) = deal(me, &[own, reclamation], &["Lightning Bolt", other]);
            let image = in_hand(&state, me, own);
            let donor = in_hand(&state, me.opponent(), other);
            let reclamation = in_hand(&state, me, reclamation);
            put(&mut state, donor, Zone::Battlefield);
            play_copy(&mut state, me, image, donor);
            put(&mut state, image, Zone::Graveyard);
            float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            act(&mut state, Action::CastSpell(reclamation)).unwrap();
            act(&mut state, Action::ChooseTarget(Target::Player(me))).unwrap();
            settle(&mut state, &[image]);
            let check_now = |state: &GameState, when: &str| {
                let mut state = state.clone();
                float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                check(&state, &lists, when, Next::Priority);
                check_records(&state, &lists, when, image, def(own));
            };
            assert_eq!(state.objects.get(image).zone, Zone::Library);
            check_now(&state, "shuffled away");
            while state.objects.get(image).zone == Zone::Library {
                propose_and_commit(&mut state, ProposedEvent::draw(me));
            }
            check_now(&state, "drawn again");
            play_copy(&mut state, me, image, donor);
            check_now(&state, "copied again");
        }
    }

    /// A copy uses up its own card, not the one it shows. If the owner's
    /// decklist has no Shifting Woodland, the export names that card.
    #[test]
    fn issue1560_a_copy_needs_its_own_card_in_the_decklist() {
        for me in BOTH {
            for strixes in [1, 2] {
                let Positions {
                    games, mut lists, ..
                } = copy_positions(By::Woodland, me, strixes);
                for card in &mut lists[me.index()] {
                    if *card == def("Shifting Woodland") {
                        *card = def("Forest");
                    }
                }
                let expected = ExportErrorV1::Fault {
                    code: FaultCodeV1::I4,
                    detail: format!(
                        "{} copies of Shifting Woodland observed exceed the decklist",
                        me.0
                    ),
                };
                for (mode, export) in EXPORT_MODES {
                    for viewer in BOTH {
                        let result = export(&token_input(&games[0].1, viewer, &lists));
                        let error = result.map(|out| out.sha256).unwrap_err();
                        assert_eq!(error, expected, "{mode}, {viewer:?}, {strixes} Strixes");
                    }
                }
            }
        }
    }

    /// The export knows the tuples of the copy records by their names, and
    /// what each position means. It still refuses the same tuple under
    /// another name, and another shape under theirs.
    #[test]
    fn issue1560_only_the_named_copy_records_hold_tuples() {
        let walk = |mut value: serde_json::Value, parent: &str| {
            let mut resolve = |found: RefV1| -> Result<ResolvedV1, ExportErrorV1> {
                assert_eq!(found.object, ObjectId(7));
                assert_eq!(found.generations, [3]);
                Ok(Some((1, vec![5])))
            };
            let mut timestamp = |_: u64| -> Option<u64> { None };
            let walked = WalkerV1 {
                resolve: &mut resolve,
                timestamp: &mut timestamp,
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
            }
            .walk(&mut value, ClassV1::Live, parent);
            walked.map(|()| value)
        };
        let object = ObjectId(7);
        for parent in ["crewed_creatures", "copied_card_defs"] {
            let pair = tagged_value(&[(object, 3_u32)]);
            assert!(walk(pair, parent).is_err(), "{parent}");
        }
        for parent in ["aegis", "host"] {
            let triple = tagged_value(&(object, 3_u32, 9_u16));
            assert!(walk(triple, parent).is_err(), "{parent}");
            let turned = tagged_value(&(3_u32, object));
            assert!(walk(turned, parent).is_err(), "{parent}");
        }
        let row = tagged_value(&[(object, 3_u32, 9_u16)]);
        let walked = walk(row, "copied_card_defs");
        assert_eq!(walked, Ok(serde_json::json!([[1, 5, 9]])));
        for parent in ["aegis", "host"] {
            let walked = walk(tagged_value(&(object, 3_u32)), parent);
            assert_eq!(walked, Ok(serde_json::json!([1, 5])), "{parent}");
        }
    }

    /// For hosted runs only, not for a pull request: which line of the repair
    /// each test needs.
    mod matrix {
        use super::*;
        use crate::infoset_v1::projection::off1560;
        use std::panic::catch_unwind;

        const LINES: [&str; 19] = [
            "own card in the count of observed cards",
            "own card in the pool for hidden cards",
            "tuples known by name",
            "incarnation follows its object",
            "copied_card_defs is history",
            "stage_hosts is history",
            "live link of a copy record",
            "own card of a named placeholder",
            "own card in the projection",
            "own card in the reveal rule",
            "own card in the seam rule",
            "own card in R1b",
            "own card in the batch rule, the card itself",
            "own card in the batch rule, the other card",
            "refusal of several copies",
            "colors_spent is history",
            "explosives is history",
            "unread entries name their permanent",
            "unread entries of every permanent, not only the waiting one",
        ];

        const TESTS: [(&str, fn()); 20] = [
            (
                "woodland",
                issue1560_shifting_woodland_as_baleful_strix_exports_and_resumes,
            ),
            (
                "stage",
                issue1560_a_copy_by_thespians_stage_exports_and_resumes,
            ),
            ("curie", issue1560_a_copy_by_curie_exports_and_resumes),
            ("saheeli", issue1560_a_copy_by_saheeli_exports_and_resumes),
            ("man", issue1560_a_copy_by_absorbing_man_exports_and_resumes),
            (
                "aegis",
                issue1560_a_copy_by_assimilation_aegis_exports_and_resumes,
            ),
            (
                "image",
                issue1560_a_copy_by_phantasmal_image_exports_and_resumes,
            ),
            (
                "metamorph",
                issue1560_a_copy_by_phyrexian_metamorph_exports_and_resumes,
            ),
            (
                "spider_man",
                issue1560_a_copy_by_superior_spider_man_exports_and_resumes,
            ),
            (
                "ended_copy",
                issue1560_a_trigger_of_an_ended_copy_exports_and_resolves,
            ),
            (
                "departed_copy",
                issue1560_a_trigger_of_a_departed_copy_exports_and_resolves,
            ),
            (
                "departed_stage",
                issue1560_the_kept_ability_of_a_departed_stage_exports_and_resolves,
            ),
            (
                "pays_for_itself",
                issue1560_a_copy_that_pays_for_its_own_ability_exports_and_resolves,
            ),
            (
                "explosives",
                issue1560_a_copy_of_engineered_explosives_exports_and_resumes,
            ),
            (
                "later_copy",
                issue1560_a_later_copy_still_chooses_and_triggers_in_every_export,
            ),
            (
                "hidden_card",
                issue1560_a_copy_shows_neither_player_a_hidden_card,
            ),
            (
                "which_card",
                issue1560_a_waiting_ability_does_not_tell_which_card_is_the_copy,
            ),
            (
                "old_records",
                issue1560_old_copy_records_do_not_follow_their_card,
            ),
            (
                "decklist",
                issue1560_a_copy_needs_its_own_card_in_the_decklist,
            ),
            (
                "named_tuples",
                issue1560_only_the_named_copy_records_hold_tuples,
            ),
        ];

        /// Always fails, to print its rows.
        fn report(part: usize) {
            let mut rows = Vec::new();
            for line in (part..21).step_by(4) {
                let (name, mask): (&str, u32) = match line {
                    19 => ("every line", (1 << 19) - 1),
                    20 => ("nothing", 0),
                    line => (LINES[line], 1 << line),
                };
                let mut failed = 0;
                for (test, run) in TESTS {
                    off1560::set(mask);
                    let result = catch_unwind(run);
                    off1560::set(0);
                    let Err(message) = result else { continue };
                    failed += 1;
                    let text = match message.downcast_ref::<String>() {
                        Some(text) => text.as_str(),
                        None => message.downcast_ref::<&str>().copied().unwrap_or("?"),
                    };
                    let text: String = text.chars().take(420).collect();
                    let text = text.replace('\n', " | ");
                    rows.push(format!("ROW without [{name}] {test} fails: {text}"));
                }
                rows.push(format!("ROW without [{name}] {failed} of 20 fail"));
            }
            panic!("\n{}", rows.join("\n"));
        }

        #[test]
        fn matrix1560_part_0() {
            report(0);
        }

        #[test]
        fn matrix1560_part_1() {
            report(1);
        }

        #[test]
        fn matrix1560_part_2() {
            report(2);
        }

        #[test]
        fn matrix1560_part_3() {
            report(3);
        }
    }

    /// For hosted runs only, not for a pull request: does one row of each
    /// other record with an object and a number stop the export?
    #[test]
    fn rows1560_of_other_records() {
        use serde_json::json;
        let me = PlayerId::P0;
        let (mut state, lists) = deal(me, &["Sol Ring"], &["Lightning Bolt"]);
        let ring = in_hand(&state, me, "Sol Ring");
        put(&mut state, ring, Zone::Battlefield);
        settle(&mut state, &[]);
        let id = ring.0;
        let incarnation = state.objects.get(ring).zone_change_count;
        let pair = json!([id, incarnation]);
        let contract = crate::state::AbilitySourceContractV4::capture(&state, ring);
        let turn = crate::eternal_legacy_e9a_v1::TurnV1::now(&state);
        let binding = crate::effect::EffectObjectBinding {
            object: ring,
            expected_zone: Zone::Battlefield,
            expected_zone_change_count: incarnation,
        };
        let records = [
            ("standard_v1", "", "solved_cases", json!([pair])),
            (
                "standard_v1",
                "",
                "class_levels",
                json!([[id, incarnation, 2]]),
            ),
            (
                "standard_v1",
                "",
                "graveyard_casts",
                json!([[id, incarnation, 0, state.turn]]),
            ),
            ("standard_v1", "", "phyrexians", json!([pair])),
            ("standard_v1", "", "hasty_copies", json!([pair])),
            (
                "standard_v1",
                "",
                "end_step_sacrifices",
                json!([[id, incarnation, contract]]),
            ),
            ("standard_v1", "", "everflames", json!([pair])),
            ("standard_v1", "", "net_locks", json!([pair])),
            (
                "standard_v1",
                "",
                "exile_cast_groups",
                json!([[[pair], false]]),
            ),
            ("standard_v1", "", "crewed_creatures", json!([pair])),
            (
                "standard_v1",
                "",
                "crew_members",
                json!([[pair, [binding]]]),
            ),
            (
                "standard_v1",
                "",
                "last_charge",
                json!([[id, incarnation, 3]]),
            ),
            (
                "eternal_v1",
                "c6b",
                "graveyard_entries",
                json!([[id, incarnation, turn]]),
            ),
            (
                "eternal_v1",
                "c6b",
                "six_casts",
                json!([[id, incarnation, 0]]),
            ),
            ("eternal_v1", "p1a", "cycled", json!([[id, 0]])),
            (
                "eternal_v1",
                "s1b",
                "resolution_effect_discards",
                json!([[0, 0, id]]),
            ),
            // Two controls: no row at all, and the same number in a link.
            ("standard_v1", "", "", json!(null)),
            (
                "standard_v1",
                "",
                "last_mana_sources",
                json!([{"object": id, "zone_change_count": incarnation}]),
            ),
        ];
        let saved = serde_json::to_value(&state).unwrap();
        let mut rows = Vec::new();
        for (part, module, field, value) in records {
            let name = format!("{part} {module} {field}");
            let mut changed = saved.clone();
            if !field.is_empty() {
                let mut at = &mut changed[part];
                if !module.is_empty() {
                    if at.is_null() {
                        *at = json!({});
                    }
                    at = &mut at[module];
                }
                if at.is_null() {
                    *at = json!({});
                }
                at[field] = value;
            }
            let mut game: GameState = match serde_json::from_value(changed) {
                Ok(game) => game,
                Err(error) => {
                    rows.push(format!("ROW {name}: does not load: {error}"));
                    continue;
                }
            };
            game.observation_journal = state.observation_journal.clone();
            game.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
            let mut results = std::collections::BTreeSet::new();
            for (mode, export) in EXPORT_MODES {
                for viewer in BOTH {
                    results.insert(match export(&token_input(&game, viewer, &lists)) {
                        Ok(_) => "exports".to_string(),
                        Err(ExportErrorV1::Refused { detail, .. }) => detail,
                        Err(error) => format!("{mode}: {error:?}"),
                    });
                }
            }
            rows.push(format!("ROW {name}: {results:?}"));
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// Adds the rows of one case, or why it failed.
    fn add_rows(rows: &mut Vec<String>, label: &str, run: impl FnOnce(&mut Vec<String>)) {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let Err(message) = catch_unwind(AssertUnwindSafe(|| run(rows))) else {
            return;
        };
        let text = message
            .downcast_ref::<String>()
            .map_or("?", |text| text.as_str());
        let text: String = text.chars().take(600).collect();
        rows.push(format!("ROW {label} fails: {}", text.replace('\n', " | ")));
    }

    /// For hosted runs only, not for a pull request: other records with an
    /// object and a number, in games that get there by legal plays.
    #[test]
    fn rows1560_of_other_records_in_play() {
        let me = PlayerId::P0;
        let elves = "Llanowar Elves";
        let note = |rows: &mut Vec<String>, at: &str, state: &GameState, lists: &[Vec<u16>; 2]| {
            let mut results = std::collections::BTreeSet::new();
            for viewer in BOTH {
                let input = token_input(state, viewer, lists);
                for (_, export) in EXPORT_MODES {
                    results.insert(match export(&input) {
                        Ok(_) => "exports".to_string(),
                        Err(error) => random::refusal(&error, &input),
                    });
                }
            }
            rows.push(format!("ROW {at}: {results:?}"));
        };
        let mut rows = Vec::new();
        add_rows(&mut rows, "Night Nurse", |rows| {
            // The first five cards are drawn. Night Nurse stays in the library.
            let nurse = "Night Nurse, Healer of Heroes";
            let mine = [elves, "Forest", "Forest", "Forest", "Forest", nurse];
            let (mut state, lists) = deal(me, &mine, &["Lightning Bolt"]);
            let target = in_hand(&state, me, elves);
            put(&mut state, target, Zone::Battlefield);
            settle(&mut state, &[]);
            note(rows, "Night Nurse in the library", &state, &lists);
            reply_until(&mut state, &[], |state| {
                state.priority_player == me.opponent()
            });
            let bolt = in_hand(&state, me.opponent(), "Lightning Bolt");
            let red = [(ManaColor::R, 1)];
            cast(&mut state, me.opponent(), bolt, &red, &[target]);
            assert_eq!(state.objects.get(target).zone, Zone::Graveyard);
            note(rows, "the same, a creature died", &state, &lists);
            pass_turns(&mut state, 2, &[]);
            note(rows, "the same, two turns later", &state, &lists);
        });
        add_rows(&mut rows, "Stormchaser's Talent", |rows| {
            let talent = "Stormchaser's Talent";
            let (mut state, lists) = deal(me, &[talent], &["Lightning Bolt"]);
            let talent = in_hand(&state, me, talent);
            cast(&mut state, me, talent, &[(ManaColor::U, 1)], &[]);
            note(rows, "Stormchaser's Talent, level 1", &state, &lists);
            let level = [(ManaColor::U, 1), (ManaColor::C, 3)];
            activate(&mut state, me, talent, &level, &[]);
            note(rows, "Stormchaser's Talent, level 2", &state, &lists);
            put(&mut state, talent, Zone::Graveyard);
            pass_turns(&mut state, 2, &[]);
            note(rows, "the same, two turns after it left", &state, &lists);
        });
        add_rows(&mut rows, "Smuggler's Copter", |rows| {
            let copter = "Smuggler's Copter";
            let (mut state, lists) = deal(me, &[copter, elves], &["Lightning Bolt"]);
            let cards = [copter, elves].map(|name| in_hand(&state, me, name));
            for card in cards {
                put(&mut state, card, Zone::Battlefield);
            }
            settle(&mut state, &[]);
            note(rows, "Smuggler's Copter", &state, &lists);
            activate(&mut state, me, cards[0], &[], &cards[1..]);
            note(rows, "Smuggler's Copter, crewed", &state, &lists);
            pass_turns(&mut state, 1, &[]);
            note(rows, "the same, one turn later", &state, &lists);
        });
        add_rows(&mut rows, "Urza's Saga", |rows| {
            let (mut state, lists) = deal(me, &["Urza's Saga"], &["Lightning Bolt"]);
            let saga = in_hand(&state, me, "Urza's Saga");
            act(&mut state, Action::PlayLand(saga)).unwrap();
            advance_until_decision(&mut state);
            note(rows, "Urza's Saga, chapter I waits", &state, &lists);
            settle(&mut state, &[]);
            note(rows, "Urza's Saga, chapter I has resolved", &state, &lists);
            put(&mut state, saga, Zone::Graveyard);
            pass_turns(&mut state, 2, &[]);
            note(rows, "the same, two turns after it left", &state, &lists);
        });
        add_rows(&mut rows, "Six", |rows| {
            let (mut state, lists) = deal(me, &["Six", elves], &["Lightning Bolt"]);
            let [six, card, land] = ["Six", elves, "Forest"].map(|name| in_hand(&state, me, name));
            put(&mut state, six, Zone::Battlefield);
            put(&mut state, card, Zone::Graveyard);
            settle(&mut state, &[]);
            note(rows, "Six", &state, &lists);
            float(&mut state, me, &[(ManaColor::G, 1)]);
            act(&mut state, Action::CastSpell(card)).unwrap();
            advance_until_decision(&mut state);
            act(&mut state, Action::ChooseCostTarget(land)).unwrap();
            settle(&mut state, &[]);
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
            note(rows, "Six, a card was cast with retrace", &state, &lists);
            pass_turns(&mut state, 2, &[]);
            note(rows, "the same, two turns later", &state, &lists);
        });
        add_rows(&mut rows, "Unearth", |rows| {
            let (mut state, lists) = deal(me, &["Unearth"], &["Lightning Bolt"]);
            let unearth = in_hand(&state, me, "Unearth");
            activate(&mut state, me, unearth, &TWO, &[]);
            assert_eq!(state.objects.get(unearth).zone, Zone::Graveyard);
            note(rows, "Unearth was cycled", &state, &lists);
            pass_turns(&mut state, 1, &[]);
            note(rows, "the same, one turn later", &state, &lists);
        });
        add_rows(&mut rows, "Brainstorm", |rows| {
            let (mut state, lists) = deal(me, &["Brainstorm"], &["Lightning Bolt"]);
            let brainstorm = in_hand(&state, me, "Brainstorm");
            let hand = state.players[me.index()].hand.clone();
            cast(&mut state, me, brainstorm, &[(ManaColor::U, 1)], &hand[1..]);
            note(rows, "Brainstorm has resolved", &state, &lists);
            pass_turns(&mut state, 1, &[]);
            note(rows, "the same, one turn later", &state, &lists);
        });
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: a card waits for a
    /// choice of its controller as it enters. Does the loaded game still ask?
    #[test]
    fn rows1560_of_waiting_entry_choices() {
        fn asked(decision: &Decision) -> String {
            match decision {
                Decision::ChooseEffectOption { option_count, .. } => {
                    format!("a choice of {option_count}")
                }
                other => format!("{other:?}").chars().take(24).collect(),
            }
        }
        let me = PlayerId::P0;
        let elves = "Llanowar Elves";
        let image = "Phantasmal Image";
        let free: &[(ManaColor, u8)] = &[];
        let generic: &[(ManaColor, u8)] = &[(ManaColor::C, 3)];
        let blue: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::C, 3)];
        let spider: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        let mut rows = Vec::new();
        for (name, mana, copies) in [
            (image, blue, 0),
            (image, blue, 1),
            ("Superior Spider-Man", spider, 0),
            ("Superior Spider-Man", spider, 1),
            ("Phyrexian Metamorph", blue, 0),
            ("Phyrexian Metamorph", blue, 1),
            ("Mox Diamond", free, 0),
            ("Mox Diamond", free, 1),
            ("Painter's Servant", generic, 0),
            ("Pithing Needle", generic, 0),
            ("Steam Vents", free, 0),
            ("Multiversal Passage", free, 0),
        ] {
            add_rows(&mut rows, &format!("{name}, {copies} copies"), |rows| {
                let (mut state, lists) = deal(me, &[name, image], &[elves, elves]);
                let theirs = in_hand(&state, me.opponent(), elves);
                put(&mut state, theirs, Zone::Battlefield);
                settle(&mut state, &[]);
                if copies > 0 {
                    let first = state.players[me.index()].hand[1];
                    play_copy(&mut state, me, first, theirs);
                }
                if name == "Superior Spider-Man" {
                    let dead = in_hand(&state, me.opponent(), elves);
                    put(&mut state, dead, Zone::Graveyard);
                    settle(&mut state, &[]);
                }
                let card = in_hand(&state, me, name);
                float(&mut state, me, mana);
                let land = matches!(name, "Steam Vents" | "Multiversal Passage");
                let play = if land {
                    Action::PlayLand(card)
                } else {
                    Action::CastSpell(card)
                };
                act(&mut state, play).unwrap();
                let decision = loop {
                    match advance_until_decision(&mut state) {
                        Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                            act(&mut state, Action::Pass).unwrap();
                        }
                        other => break other,
                    }
                };
                let mut results = std::collections::BTreeSet::new();
                for viewer in BOTH {
                    let input = token_input(&state, viewer, &lists);
                    for (_, export) in EXPORT_MODES {
                        results.insert(match export(&input) {
                            Ok(mut out) => {
                                let loaded = asked(&advance_until_decision(&mut out.state));
                                format!("{viewer:?} loads {loaded}")
                            }
                            Err(error) => {
                                format!("{viewer:?} {}", random::refusal(&error, &input))
                            }
                        });
                    }
                }
                let decision = asked(&decision);
                rows.push(format!(
                    "ROW {name}, {copies} copies before, waits for {decision}: {results:?}"
                ));
            });
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: the first Phantasmal
    /// Image or Superior Spider-Man of a game waits for its choice. Does the
    /// loaded game play on like the original, as it is and if the export named
    /// unread entries in every game?
    #[test]
    fn rows1560_of_first_copy_choices() {
        use crate::infoset_v1::projection::off1560;
        let elves = "Llanowar Elves";
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        let mut rows = Vec::new();
        for (name, mana, zone) in [
            ("Phantasmal Image", &BLUE[..], Zone::Battlefield),
            ("Superior Spider-Man", four, Zone::Graveyard),
        ] {
            for (named, mask) in [("as it is", 0), ("named in every game", 1 << 20)] {
                for me in BOTH {
                    let label = format!("{name}, {me:?}, {named}");
                    off1560::set(mask);
                    add_rows(&mut rows, &label, |rows| {
                        let (mut state, lists) = deal(me, &[name], &["Lightning Bolt", elves]);
                        let card = in_hand(&state, me, name);
                        let donor = in_hand(&state, me.opponent(), elves);
                        put(&mut state, donor, zone);
                        settle(&mut state, &[]);
                        cast_to_copy_choice(&mut state, me, card, mana, &[]);
                        check(&state, &lists, "the choice", Next::Turns(1));
                        rows.push(format!("ROW {label}: plays on"));
                    });
                    off1560::set(0);
                }
            }
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// `out` as it would be if its waiting events came from the end of its own
    /// history, or why that isn't possible.
    fn from_history(native: &GameState, mut out: InfosetV1) -> Result<InfosetV1, String> {
        let log = &native.engine.event_log;
        let history = &native.engine.event_history;
        let start = history.len() - log.len();
        if log.is_empty() || !history.range_v2(start..).iter().eq(log) {
            return Err("the log is not the end of the history".into());
        }
        for handle in &out.handles {
            if let HandleV1::H { e, named, .. } = handle {
                if (start..history.len()).contains(&(*e as usize)) {
                    let event = serde_json::to_value(&history[*e as usize]).unwrap();
                    let kind = event.as_object().and_then(|row| row.keys().next().cloned());
                    return Err(format!(
                        "a waiting {} names a stand-in, named {named}",
                        kind.unwrap_or_default()
                    ));
                }
            }
        }
        let rows = out.state.engine.event_history.range_v2(start..);
        out.state.engine.event_log = rows.iter().cloned().collect();
        Ok(out)
    }

    /// For hosted runs only, not for a pull request: a game waits for the
    /// choice what a permanent copies, and the export's waiting events come
    /// from the end of its own history. Which exports play on then?
    #[test]
    fn rows1560_of_waiting_events_from_the_history() {
        use crate::infoset_v1::projection::off1560;
        let [stage, furnace] = By::Stage.cards();
        let [strix, inspector] = ["Baleful Strix", "Thraben Inspector"];
        let [image, man, deeps] = ["Phantasmal Image", "Superior Spider-Man", "Echoing Deeps"];
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        let none: &[&str] = &[];
        let guide: &[&str] = &["Guide of Souls"];
        let mut games: Vec<(String, GameState, [Vec<u16>; 2])> = Vec::new();
        for me in BOTH {
            for (own, donor, from, others) in [
                (image, strix, Zone::Battlefield, none),
                (image, strix, Zone::Battlefield, guide),
                (image, inspector, Zone::Hand, none),
                (man, strix, Zone::Graveyard, none),
                (deeps, "Radiant Fountain", Zone::Graveyard, none),
            ] {
                let (state, lists) = first_copy_choice(me, own, donor, from, others);
                let label = format!("first {own}, {donor} from {from:?}, {others:?}, {me:?}");
                games.push((label, state, lists));
            }
            let show = "Show and Tell";
            for (own, spell, mana, from) in [
                (image, image, &BLUE[..], Zone::Battlefield),
                (image, show, &THREE[..], Zone::Hand),
                (man, man, four, Zone::Graveyard),
            ] {
                let theirs = ["Lightning Bolt", furnace, inspector];
                let (mut state, lists) = deal(me, &[stage, own, show], &theirs);
                let [first, copy, spell] =
                    [stage, own, spell].map(|name| in_hand(&state, me, name));
                let [furnace, donor] =
                    [furnace, inspector].map(|name| in_hand(&state, me.opponent(), name));
                put(&mut state, furnace, Zone::Battlefield);
                play_copy(&mut state, me, first, furnace);
                if from != Zone::Hand {
                    put(&mut state, donor, from);
                    settle(&mut state, &[]);
                }
                cast_to_copy_choice(&mut state, me, spell, mana, &[copy, donor]);
                let label = format!("later {own}, {inspector} from {from:?}, {me:?}");
                games.push((label, state, lists));
            }
        }
        let template = import_template();
        let mut rows = Vec::new();
        for (label, native, lists) in &games {
            for next in [Next::Copy, Next::Turns(1)] {
                let start = native.clone();
                let mut original =
                    FastActorSessionV1::import_infoset_with_surface_v1(&template, start, 0, None);
                play(&mut original, next, label);
                let expected = public_outcome(original.game_state());
                for (mode, export) in EXPORT_MODES {
                    for viewer in BOTH {
                        let at = format!("{label}, {next:?}, {mode}, {viewer:?}");
                        add_rows(&mut rows, &at, |rows| {
                            // Without this branch's own reading of the log.
                            off1560::set(1 << 17);
                            let out = export(&token_input(native, viewer, lists));
                            off1560::set(0);
                            let told = match out.map(|out| from_history(native, out)) {
                                Err(error) => format!("{error:?}"),
                                Ok(Err(words)) => words,
                                Ok(Ok(out)) => {
                                    let state = out.state;
                                    let mut loaded =
                                        FastActorSessionV1::import_infoset_with_surface_v1(
                                            &template, state, 0, None,
                                        );
                                    play(&mut loaded, next, &at);
                                    assert_eq!(public_outcome(loaded.game_state()), expected);
                                    "plays on".into()
                                }
                            };
                            rows.push(format!("ROW {at}: {told}"));
                        });
                        off1560::set(0);
                    }
                }
            }
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: Echoing Deeps entered as
    /// a copy of a land in a graveyard.
    #[test]
    fn rows1560_of_echoing_deeps() {
        let [deeps, furnace] = ["Echoing Deeps", "Great Furnace"];
        let mut rows = Vec::new();
        for me in BOTH {
            add_rows(&mut rows, &format!("{deeps}, {me:?}"), |rows| {
                let (mut state, lists) = deal(me, &[deeps], &["Lightning Bolt", furnace]);
                let card = in_hand(&state, me, deeps);
                let donor = in_hand(&state, me.opponent(), furnace);
                put(&mut state, donor, Zone::Graveyard);
                settle(&mut state, &[]);
                act(&mut state, Action::PlayLand(card)).unwrap();
                settle(&mut state, &[]);
                assert_eq!(shown(&state, card), furnace);
                let mut games = vec![("copied", state.clone())];
                for (when, zone) in [
                    ("in a graveyard", Zone::Graveyard),
                    ("back in hand", Zone::Hand),
                ] {
                    let mut left = state.clone();
                    put(&mut left, card, zone);
                    settle(&mut left, &[]);
                    games.push((when, left));
                }
                for (when, state) in games {
                    check(&state, &lists, when, Next::Turns(2));
                    rows.push(format!("ROW {deeps}, {me:?}, {when}: plays on"));
                }
            });
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: a permanent left, and a
    /// player chooses before the spell has resolved. Does the trigger on that
    /// departure reach the loaded game? No permanent is a copy here.
    #[test]
    fn rows1560_of_unread_departures() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let [apparition, chain] = ["Skyclave Apparition", "Chain of Vapor"];
        let elves = "Llanowar Elves";
        let mut rows = Vec::new();
        for me in BOTH {
            add_rows(&mut rows, &format!("{chain}, {me:?}"), |rows| {
                let opponent = me.opponent();
                let (mut state, lists) = deal(me, &[apparition], &[chain, elves]);
                let card = in_hand(&state, me, apparition);
                let forest = in_hand(&state, me, "Forest");
                let elves = in_hand(&state, opponent, elves);
                let chain = in_hand(&state, opponent, chain);
                for id in [forest, elves] {
                    put(&mut state, id, Zone::Battlefield);
                }
                settle(&mut state, &[]);
                let mana = [(ManaColor::W, 2), (ManaColor::C, 1)];
                cast(&mut state, me, card, &mana, &[elves]);
                assert_eq!(state.objects.get(elves).zone, Zone::Exile);
                reply_until(&mut state, &[], |state| state.priority_player == opponent);
                float(&mut state, opponent, &[(ManaColor::U, 1)]);
                act(&mut state, Action::CastSpell(chain)).unwrap();
                let decision = loop {
                    let decision = advance_until_decision(&mut state);
                    match decision {
                        Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                            break decision;
                        }
                        Decision::CastSpellOrPass { .. } | Decision::ChooseTargets { .. } => {
                            act(&mut state, reply(&decision, &[card])).unwrap();
                        }
                        other => break other,
                    }
                };
                let played = catch_unwind(AssertUnwindSafe(|| {
                    check(&state, &lists, "unread", Next::Decline);
                }));
                let played = match &played {
                    Ok(()) => "plays on",
                    Err(message) => message
                        .downcast_ref::<String>()
                        .map_or("fails", |text| text.as_str()),
                };
                let played: String = played.chars().take(700).collect();
                let decision: String = format!("{decision:?}").chars().take(90).collect();
                rows.push(format!(
                    "ROW {apparition} in {:?}, {} unread events, {decision}: {}",
                    state.objects.get(card).zone,
                    state.engine.event_log.len(),
                    played.replace('\n', " | "),
                ));
            });
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: a spell from the Cube
    /// asks for a choice while the engine hasn't read its last events. No
    /// permanent is or was a copy. What triggers on them in a loaded game?
    #[test]
    fn rows1560_of_triggers_at_other_choices() {
        let elves = "Llanowar Elves";
        let mut rows = Vec::new();
        for me in BOTH {
            for (spell, color, donor) in [
                ("Flash", ManaColor::U, "Thraben Inspector"),
                ("Erode", ManaColor::W, "Skyclave Apparition"),
                ("Brainstorm", ManaColor::U, "Orcish Bowmasters"),
            ] {
                let label = format!("{spell}, {donor}, {me:?}");
                add_rows(&mut rows, &label, |rows| {
                    let own = spell == "Flash";
                    let mut hands = [vec![spell, elves], vec!["Lightning Bolt"]];
                    hands[usize::from(!own)].push(donor);
                    let (mut state, lists) = deal(me, &hands[0], &hands[1]);
                    let holder = if own { me } else { me.opponent() };
                    let donor = in_hand(&state, holder, donor);
                    let elves = in_hand(&state, me, elves);
                    put(&mut state, elves, Zone::Battlefield);
                    if !own {
                        // It exiles the Elves, or deals its damage to them.
                        put(&mut state, donor, Zone::Battlefield);
                        settle(&mut state, &[elves]);
                        assert_ne!(state.objects.get(elves).zone, Zone::Battlefield);
                    }
                    let card = in_hand(&state, me, spell);
                    float(&mut state, me, &[(color, 1), (ManaColor::C, 1)]);
                    act(&mut state, Action::CastSpell(card)).unwrap();
                    let decision = loop {
                        let decision = advance_until_decision(&mut state);
                        let priority = matches!(decision, Decision::CastSpellOrPass { .. });
                        let unread = state.engine.event_log.iter().any(|event| {
                            matches!(
                                event,
                                CommittedEvent::Draw { .. }
                                    | CommittedEvent::ZoneChange {
                                        from: Zone::Battlefield,
                                        ..
                                    }
                                    | CommittedEvent::ZoneChange {
                                        to: Zone::Battlefield,
                                        ..
                                    }
                            )
                        });
                        if unread && !priority {
                            break decision;
                        }
                        assert!(!priority || !state.stack.is_empty(), "no such choice");
                        act(&mut state, reply(&decision, &[donor])).unwrap();
                    };
                    let template = import_template();
                    let next = |state: GameState| {
                        let mut game = FastActorSessionV1::import_infoset_with_surface_v1(
                            &template, state, 0, None,
                        );
                        random::next_priority(&mut game)
                    };
                    let expected = next(state.clone());
                    let decision: String = format!("{decision:?}").chars().take(60).collect();
                    rows.push(format!("ROW {label}, {decision}: {expected:?}"));
                    for (mode, export) in EXPORT_MODES {
                        for viewer in BOTH {
                            let input = token_input(&state, viewer, &lists);
                            for history in [false, true] {
                                let out = export(&input).map_err(|error| format!("{error:?}"));
                                let out = out.and_then(|out| {
                                    if history {
                                        from_history(&state, out)
                                    } else {
                                        Ok(out)
                                    }
                                });
                                let result = out.and_then(|out| next(out.state));
                                let told = if result == expected {
                                    "the same".to_string()
                                } else {
                                    format!("{result:?}")
                                };
                                let told: String = told.chars().take(400).collect();
                                rows.push(format!(
                                    "ROW {label}, {mode}, {viewer:?}, history {history}: {told}"
                                ));
                            }
                        }
                    }
                });
            }
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: Curie deals combat damage
    /// and goes back to the hand, as a copy or never having been one.
    #[test]
    fn rows1560_of_curie_after_combat() {
        let mut rows = Vec::new();
        for me in BOTH {
            for copied in [false, true] {
                add_rows(&mut rows, &format!("Curie, {me:?}, {copied}"), |rows| {
                    let opponent = me.opponent();
                    let [curie, enforcer] = By::Curie.cards();
                    let (mut state, lists) = deal(me, &[curie, enforcer], &["Lightning Bolt"]);
                    let [card, donor] = [curie, enforcer].map(|name| in_hand(&state, me, name));
                    for id in [card, donor] {
                        put(&mut state, id, Zone::Battlefield);
                    }
                    settle(&mut state, &[]);
                    if copied {
                        activate(&mut state, me, card, &BLUE, &[donor]);
                        assert_eq!(shown(&state, card), enforcer);
                    }
                    pass_turns(&mut state, 2, &[]);
                    while state.players[opponent.index()].life == 20 {
                        let decision = advance_until_decision(&mut state);
                        let action = match &decision {
                            Decision::DeclareAttackers { .. } => {
                                Action::DeclareAttackers(vec![card])
                            }
                            _ => reply(&decision, &[]),
                        };
                        act(&mut state, action).unwrap();
                    }
                    settle(&mut state, &[]);
                    let mut left = state.clone();
                    put(&mut left, card, Zone::Hand);
                    settle(&mut left, &[]);
                    for (when, state) in [("after combat", state), ("back in hand", left)] {
                        for viewer in BOTH {
                            let input = token_input(&state, viewer, &lists);
                            let mut results = std::collections::BTreeSet::new();
                            for (_, export) in EXPORT_MODES {
                                results.insert(match export(&input) {
                                    Ok(_) => "exports".to_string(),
                                    Err(error) => random::refusal(&error, &input),
                                });
                            }
                            rows.push(format!(
                                "ROW Curie of {me:?}, copied {copied}, {when}, {viewer:?}: \
                                 {results:?}"
                            ));
                        }
                    }
                });
            }
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: which cards keep a
    /// record that names them in a hand, so that the opponent's exports
    /// refuse? In some rows the card was a copy.
    #[test]
    fn rows1560_of_cards_back_in_a_hand() {
        let me = PlayerId::P0;
        let inspector = "Thraben Inspector";
        let metamorph = "Phyrexian Metamorph";
        let [explosives, prism] = ["Engineered Explosives", "Pentad Prism"];
        let white: &[(ManaColor, u8)] = &[(ManaColor::W, 1)];
        let two_colors: &[(ManaColor, u8)] = &[(ManaColor::W, 1), (ManaColor::R, 1)];
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::C, 3)];
        let mut rows = Vec::new();
        for (name, mana, donor) in [
            (inspector, white, None),
            (prism, two_colors, None),
            (metamorph, four, None),
            (metamorph, four, Some("Sol Ring")),
            (metamorph, four, Some(explosives)),
            (metamorph, four, Some(prism)),
        ] {
            add_rows(&mut rows, &format!("{name} as {donor:?}"), |rows| {
                let theirs = ["Lightning Bolt", donor.unwrap_or("Island")];
                let (mut state, lists) = deal(me, &[name, "Lotus Petal"], &theirs);
                let mut picks = Vec::new();
                if let Some(donor) = donor {
                    let donor = in_hand(&state, me.opponent(), donor);
                    put(&mut state, donor, Zone::Battlefield);
                    picks.push(donor);
                }
                let spell = in_hand(&state, me, name);
                cast(&mut state, me, spell, mana, &picks);
                put(&mut state, spell, Zone::Hand);
                settle(&mut state, &[]);
                cast_free(&mut state, me, "Lotus Petal");
                float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                for viewer in BOTH {
                    let input = token_input(&state, viewer, &lists);
                    let mut results = std::collections::BTreeSet::new();
                    for (_, export) in EXPORT_MODES {
                        results.insert(match export(&input) {
                            Ok(_) => "exports".to_string(),
                            Err(error) => random::refusal(&error, &input),
                        });
                    }
                    let label = donor.map_or(String::new(), |donor| format!(" as {donor}"));
                    rows.push(format!("ROW {name}{label}, {viewer:?}: {results:?}"));
                }
            });
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: damage that is paid for
    /// with a permanent. Only Absorbing Man is a copy.
    #[test]
    fn rows1560_of_damage_paid_with_a_permanent() {
        let me = PlayerId::P0;
        let bombardment = "Goblin Bombardment";
        let mut rows = Vec::new();
        for mine in [
            &["Mogg Fanatic"][..],
            &["Seal of Fire"],
            &[bombardment, "Llanowar Elves"],
            &["Absorbing Man", bombardment],
        ] {
            add_rows(&mut rows, &mine.join(" with "), |rows| {
                let (mut state, lists) = deal(me, mine, &["Lightning Bolt"]);
                let cards: Vec<ObjectId> =
                    mine.iter().map(|name| in_hand(&state, me, name)).collect();
                for &card in &cards {
                    put(&mut state, card, Zone::Battlefield);
                }
                if mine[0] == "Absorbing Man" {
                    pass_turns(&mut state, 1, &cards[1..]);
                }
                let face = Target::Player(me.opponent());
                act(&mut state, Action::ActivateAbility(cards[0], 0)).unwrap();
                act(&mut state, Action::ChooseTarget(face)).unwrap();
                advance_until_decision(&mut state);
                let waiting = state.clone();
                settle(&mut state, &[]);
                for (when, mut state) in [("waits", waiting), ("has resolved", state)] {
                    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                    let mut results = std::collections::BTreeSet::new();
                    for viewer in BOTH {
                        let input = token_input(&state, viewer, &lists);
                        for (_, export) in EXPORT_MODES {
                            results.insert(match export(&input) {
                                Ok(_) => "exports".to_string(),
                                Err(error) => random::refusal(&error, &input),
                            });
                        }
                    }
                    let life = state.players[me.opponent().index()].life;
                    let cards = mine.join(" with ");
                    rows.push(format!("ROW {cards}, {when}, life {life}: {results:?}"));
                }
            });
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: a copy phases out, as
    /// Talon Gates of Madara makes it do, and phases in again.
    #[test]
    fn rows1560_of_phased_out_copies() {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let mut rows = Vec::new();
        for by in [
            By::Woodland,
            By::Stage,
            By::Curie,
            By::Saheeli,
            By::AbsorbingMan,
            By::Aegis,
            By::Image,
            By::SpiderMan,
            By::Metamorph,
        ] {
            for me in BOTH {
                add_rows(&mut rows, &format!("{by:?}, {me:?}"), |rows| {
                    let Positions { games, lists, copy } = copy_positions(by, me, 1);
                    let mut state = games[0].1.clone();
                    crate::eternal_e5a_v1::phasing::phase_out(&mut state, copy);
                    settle(&mut state, &[]);
                    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                    let now = state.objects.get(copy);
                    let mut results = std::collections::BTreeSet::new();
                    for viewer in BOTH {
                        let input = token_input(&state, viewer, &lists);
                        for (_, export) in EXPORT_MODES {
                            results.insert(match export(&input) {
                                Ok(out) => {
                                    let new =
                                        number(&out, copy).map(|id| out.state.objects.get(id));
                                    let same =
                                        new.map(|new| (new.zone, new.card_def == now.card_def));
                                    format!("exports, zone and card: {same:?}")
                                }
                                Err(error) => random::refusal(&error, &input),
                            });
                        }
                    }
                    let turns = if by == By::AbsorbingMan { 1 } else { 2 };
                    let played = catch_unwind(AssertUnwindSafe(|| {
                        check(&state, &lists, "phased out", Next::Turns(turns));
                    }));
                    let played = match &played {
                        Ok(()) => "plays on",
                        Err(message) => message
                            .downcast_ref::<String>()
                            .map_or("fails", |text| text.as_str()),
                    };
                    let played: String = played.chars().take(600).collect();
                    rows.push(format!(
                        "ROW {by:?}, {me:?}, {} in {:?}: {results:?}, {}",
                        shown(&state, copy),
                        now.zone,
                        played.replace('\n', " | "),
                    ));
                });
            }
        }
        panic!("\n{}", rows.join("\n"));
    }

    /// For hosted runs only, not for a pull request: random games in which
    /// permanents become copies. Cards that the viewer can't see change
    /// places, and the viewer's exports have to stay the same. The tests
    /// always fail, to print what they counted.
    mod random {
        use super::*;
        use crate::ids::OBJECT_ID_TAG_PREFIX_V1;
        use crate::infoset_v1::export::{contract_pins, refusal_diagnostics_v1, seam_refs_v1};
        use crate::infoset_v1::harness::{
            ac3_check, local_menu, move_objects, native_action, outcome, seat, swap_objects, view,
        };
        use crate::infoset_v1::projection::{own_card_v1, project_v1};
        use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
        use crate::state::SplitMix64;
        use std::collections::{BTreeMap, BTreeSet};
        use std::panic::{catch_unwind, AssertUnwindSafe};
        use std::time::{Duration, Instant};

        const BUDGET: Duration = Duration::from_secs(75);
        const DECISIONS: usize = 350;

        /// Copies, cards worth a copy, cheap mana, and cards that put
        /// permanents back into a hand or a library.
        const COPIES: &[(&str, usize)] = &[
            ("Thespian's Stage", 4),
            ("Shifting Woodland", 3),
            ("Phantasmal Image", 4),
            ("Phyrexian Metamorph", 4),
            ("Superior Spider-Man", 2),
            ("Curie, Emergent Intelligence", 2),
            ("Saheeli, Sublime Artificer", 2),
            ("Assimilation Aegis", 2),
            ("Black Lotus", 2),
            ("Mox Sapphire", 3),
            ("Mox Emerald", 1),
            ("Mox Pearl", 2),
            ("Sol Ring", 2),
            ("Mana Crypt", 2),
            ("Lotus Petal", 2),
            ("City of Brass", 3),
            ("Mana Confluence", 3),
            ("Tropical Island", 2),
            ("Tundra", 2),
            ("Llanowar Elves", 2),
            ("Baleful Strix", 2),
            ("Thraben Inspector", 2),
            ("Myr Enforcer", 1),
            ("Snap", 3),
            ("Chain of Vapor", 3),
            ("Kor Skyfisher", 3),
            ("Glint Hawk", 2),
            ("Timetwister", 3),
            ("Time Spiral", 1),
            ("Memory Lapse", 1),
            ("Engineered Explosives", 2),
            ("Pentad Prism", 1),
            ("Pithing Needle", 2),
            ("Meddling Mage", 1),
            ("Walking Ballista", 1),
            ("Mishra's Factory", 1),
            ("Urza's Saga", 1),
        ];

        /// Cards whose saved records hold an object and a number.
        const RECORDS: &[(&str, usize)] = &[
            ("Stormchaser's Talent", 2),
            ("Innkeeper's Talent", 3),
            ("Case of the Gateway Express", 3),
            ("Case of the Uneaten Feast", 3),
            ("Breach the Multiverse", 2),
            ("Fable of the Mirror-Breaker", 3),
            ("The Irencrag", 3),
            ("Thalia, Guardian of Thraben", 2),
            ("Braided Net", 3),
            ("Chandra, Hope's Beacon", 2),
            ("Smuggler's Copter", 3),
            ("Esika's Chariot", 2),
            ("Subterranean Schooner", 2),
            ("Reckoner Bankbuster", 3),
            ("Six", 3),
            ("Gempalm Incinerator", 2),
            ("Faithless Looting", 3),
            ("Force of Will", 2),
            ("Mosswood Dreadknight", 3),
            ("Night Nurse, Healer of Heroes", 1),
            ("Black Lotus", 3),
            ("Mox Ruby", 2),
            ("Mox Emerald", 2),
            ("Mox Sapphire", 1),
            ("Mox Pearl", 2),
            ("Mox Jet", 1),
            ("Sol Ring", 2),
            ("Mana Crypt", 2),
            ("Lotus Petal", 2),
            ("City of Brass", 4),
            ("Mana Confluence", 4),
            ("Taiga", 4),
        ];

        const FIELDS: [(&str, &str, &str); 16] = [
            ("standard_v1", "", "solved_cases"),
            ("standard_v1", "", "class_levels"),
            ("standard_v1", "", "graveyard_casts"),
            ("standard_v1", "", "phyrexians"),
            ("standard_v1", "", "hasty_copies"),
            ("standard_v1", "", "end_step_sacrifices"),
            ("standard_v1", "", "everflames"),
            ("standard_v1", "", "net_locks"),
            ("standard_v1", "", "exile_cast_groups"),
            ("standard_v1", "", "crewed_creatures"),
            ("standard_v1", "", "crew_members"),
            ("standard_v1", "", "last_charge"),
            ("eternal_v1", "c6b", "graveyard_entries"),
            ("eternal_v1", "c6b", "six_casts"),
            ("eternal_v1", "p1a", "cycled"),
            ("eternal_v1", "s1b", "resolution_effect_discards"),
        ];

        #[derive(Default)]
        struct Tally {
            counts: BTreeMap<String, u64>,
            notes: Vec<String>,
            firsts: BTreeMap<String, String>,
        }

        impl Tally {
            fn add(&mut self, row: impl Into<String>) {
                *self.counts.entry(row.into()).or_default() += 1;
            }

            fn note(&mut self, text: String) {
                self.add("notes");
                if self.notes.len() < 14 {
                    self.notes.push(text.chars().take(4_000).collect());
                }
            }

            fn print(&self) -> ! {
                let mut text = String::from("\n");
                for (row, count) in self.counts.iter().take(260) {
                    text += &format!("ROW {count:>7}  {row}\n");
                }
                for note in &self.notes {
                    text += &format!("NOTE {}\n", note.replace('\n', " | "));
                }
                for (row, at) in &self.firsts {
                    text += &format!("FIRST {at}: {row}\n");
                }
                panic!("{text}");
            }
        }

        fn short(error: &ExportErrorV1) -> String {
            let text = match error {
                ExportErrorV1::Refused { detail, .. } => format!("refused: {detail}"),
                other => format!("{other:?}"),
            };
            text.chars().take(130).collect()
        }

        /// As [`short`]. If live records name objects that the viewer can't
        /// see, also where the saved game does that.
        pub(super) fn refusal(error: &ExportErrorV1, input: &ExportInputV1<'_>) -> String {
            fn places(value: &serde_json::Value, tag: &str, at: &str, out: &mut BTreeSet<String>) {
                const SKIPPED: [&str; 7] = [
                    "/objects",
                    "/players",
                    "/library_knowledge",
                    "/hand_knowledge",
                    "/engine/event_history",
                    "/engine/event_log",
                    "/standard_v1/copied_card_defs",
                ];
                if SKIPPED.contains(&at) {
                    return;
                }
                match value {
                    serde_json::Value::String(text) if text == tag => {
                        out.insert(at.to_string());
                    }
                    serde_json::Value::Array(items) => {
                        for item in items {
                            places(item, tag, at, out);
                        }
                    }
                    serde_json::Value::Object(map) => {
                        for (key, item) in map {
                            places(item, tag, &format!("{at}/{key}"), out);
                        }
                    }
                    _ => {}
                }
            }
            let text = short(error);
            if !matches!(error.code_name(), "R1" | "R7") {
                return text;
            }
            let saved = tagged_value(input.state);
            let found = refusal_diagnostics_v1(input);
            let mut at = BTreeSet::new();
            if text.contains("reveal rule only") {
                let refs = seam_refs_v1(input.state, input.viewer);
                let first = refs.first().cloned().unwrap_or_default();
                let number = first.split("object ").nth(1);
                let number = number.and_then(|rest| rest.split(' ').next());
                let tag = format!("{OBJECT_ID_TAG_PREFIX_V1}{}", number.unwrap_or("?"));
                places(&saved, &tag, "", &mut at);
                let first: String = first.chars().filter(|c| !c.is_ascii_digit()).collect();
                return format!("{text} {first} {at:?}");
            }
            for row in found["untracked_live_refs"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let tag = format!("{OBJECT_ID_TAG_PREFIX_V1}{}", row["object"]);
                places(&saved, &tag, "", &mut at);
            }
            format!("{text} {at:?}")
        }

        /// A game at its first decision, from two shuffled decks.
        fn begin(deck: &[(&str, usize)], seed: u64) -> (FastActorSessionV1, [Vec<u16>; 2]) {
            let mut rng = SplitMix64::seed(seed ^ 0x1560);
            let lists = [(); 2].map(|()| {
                let mut list: Vec<u16> = deck
                    .iter()
                    .flat_map(|&(name, n)| vec![def(name); n])
                    .collect();
                for i in (1..list.len()).rev() {
                    list.swap(i, (rng.next_u64() % (i as u64 + 1)) as usize);
                }
                list
            });
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &lists[0],
                &lists[1],
                |id| CARD_DEFS[usize::from(id)].name.to_string(),
                seed,
                BOTH[(seed % 2) as usize],
            );
            state.reveal_meaning_v3.enable();
            for _ in 0..7 {
                for player in BOTH {
                    propose_and_commit(&mut state, ProposedEvent::draw(player));
                }
            }
            let template = import_template();
            let session =
                FastActorSessionV1::import_infoset_with_surface_v1(&template, state, 0, None);
            (session, lists)
        }

        /// Any row, and rarely a pass if there is another one.
        fn choose(rows: &[Semantic], rng: &mut SplitMix64) -> usize {
            let other: Vec<usize> = (0..rows.len())
                .filter(|&i| !matches!(rows[i], Semantic::Pass { .. }))
                .collect();
            let roll = rng.next_u64();
            let pick = (rng.next_u64() >> 8) as usize;
            if other.is_empty() || roll.is_multiple_of(8) {
                pick % rows.len()
            } else {
                other[pick % other.len()]
            }
        }

        /// Permanents that show another card than their own.
        fn live_copies(state: &GameState) -> usize {
            BOTH.iter()
                .flat_map(|player| &state.players[player.index()].battlefield)
                .filter(|&&id| own_card_v1(state, id) != state.objects.get(id).card_def)
                .count()
        }

        /// Every object that was a copy in this game.
        fn copied(state: &GameState) -> BTreeSet<ObjectId> {
            let saved = serde_json::to_value(&state.standard_v1).unwrap();
            let rows: Vec<(ObjectId, u32, u16)> =
                serde_json::from_value(saved["copied_card_defs"].clone()).unwrap_or_default();
            rows.into_iter().map(|(id, ..)| id).collect()
        }

        /// Counts the moves that the engine hasn't read yet while a player
        /// makes a choice.
        fn unread(tally: &mut Tally, state: &GameState, rows: &[Semantic]) {
            tally.add("decisions played");
            let mut moves = BTreeSet::new();
            for event in &state.engine.event_log {
                match event {
                    CommittedEvent::ZoneChange { from, to, .. } => {
                        moves.insert(format!("{from:?} to {to:?}"));
                    }
                    CommittedEvent::CreateToken { .. } => {
                        moves.insert("a new token".into());
                    }
                    _ => {}
                }
            }
            if moves.is_empty() {
                return;
            }
            let row = serde_json::to_value(rows.first()).unwrap();
            let source = row["source"]["arena_id"].as_u64().map(|id| {
                let card = own_card_v1(state, ObjectId(id as u32));
                CARD_DEFS[usize::from(card)].name
            });
            let earlier = !copied(state).is_empty();
            tally.add(format!(
                "unread at {} of {source:?}, earlier copy {earlier}: {moves:?}",
                row["action_kind"]
            ));
        }

        /// Cards of `owner` in a hand or library that `viewer` can't follow.
        fn hidden(state: &GameState, viewer: PlayerId, owner: PlayerId) -> Vec<ObjectId> {
            let seen = project_v1(state, state.observation_journal.notes(), viewer);
            let pinned = contract_pins(state);
            let player = &state.players[owner.index()];
            player
                .hand
                .iter()
                .chain(&player.library)
                .copied()
                .filter(|id| !seen.tracked(*id) && !pinned.contains(id))
                .collect()
        }

        fn export_now(
            game: &FastActorSessionV1,
            viewer: PlayerId,
            lists: &[Vec<u16>; 2],
            export: ExportModeV1,
        ) -> Result<InfosetV1, ExportErrorV1> {
            let marks = game.infoset_marks_v1(viewer);
            export(&ExportInputV1 {
                marks: Some(&marks),
                ..token_input(game.game_state(), viewer, lists)
            })
        }

        /// Where two exports differ: the labels first, then the states.
        fn places(x: &InfosetV1, y: &InfosetV1) -> Vec<String> {
            let parts = |out: &InfosetV1| -> Vec<serde_json::Value> {
                out.bytes
                    .splitn(3, |&byte| byte == b'\n')
                    .skip(1)
                    .map(|part| serde_json::from_slice(part).unwrap())
                    .collect()
            };
            let (x, y) = (parts(x), parts(y));
            let mut out = diffs(&x[0], &y[0], "labels".into(), 6);
            out.extend(diffs(&x[1], &y[1], "state".into(), 12));
            out
        }

        /// The history as `viewer` saw it: every object that they could see
        /// then has its name and a number in the order of its first event.
        /// Every other object is hidden.
        fn public_history(state: &GameState, viewer: PlayerId) -> Vec<String> {
            fn plain(
                value: &mut serde_json::Value,
                state: &GameState,
                seen: &dyn Fn(ObjectId) -> bool,
                numbers: &mut BTreeMap<ObjectId, usize>,
            ) {
                match value {
                    serde_json::Value::String(text) => {
                        let id = text.strip_prefix(OBJECT_ID_TAG_PREFIX_V1);
                        let Some(id) = id.and_then(|id| id.parse().ok()).map(ObjectId) else {
                            return;
                        };
                        *text = if seen(id) {
                            let next = numbers.len();
                            let number = *numbers.entry(id).or_insert(next);
                            let card = own_card_v1(state, id);
                            format!("{} {number}", CARD_DEFS[usize::from(card)].name)
                        } else {
                            "hidden".into()
                        };
                    }
                    serde_json::Value::Object(map) => {
                        map.retain(|key, _| {
                            !key.contains("zone_change")
                                && !key.contains("generation")
                                && !key.contains("timestamp")
                        });
                        map.values_mut()
                            .for_each(|value| plain(value, state, seen, numbers));
                    }
                    serde_json::Value::Array(values) => values
                        .iter_mut()
                        .for_each(|value| plain(value, state, seen, numbers)),
                    _ => {}
                }
            }
            let projection = project_v1(state, state.observation_journal.notes(), viewer);
            let mut saved = tagged_value(state);
            let events = saved["engine"]["event_history"].take();
            let mut numbers = BTreeMap::new();
            events
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(e, event)| {
                    let item = projection.event_items[e];
                    let seen = |id: ObjectId| {
                        projection.tracked_after(id, item)
                            || (item > 0 && projection.tracked_after(id, item - 1))
                            || projection.event_observed[e].contains(&id)
                    };
                    let mut event = event.clone();
                    plain(&mut event, state, &seen, &mut numbers);
                    event.to_string()
                })
                .collect()
        }

        /// The card names that players chose for Pithing Needle. Everyone
        /// hears them, but neither the view nor the history holds them, and
        /// the same choice can mean another name if the hands differ.
        fn chosen_names(game: &FastActorSessionV1) -> Vec<u16> {
            let eternal = game.game_state().eternal_v1.as_ref();
            eternal.map_or(Vec::new(), |eternal| {
                let rows = &eternal.lurrus.needle_names;
                rows.iter().map(|(_, name)| *name).collect()
            })
        }

        /// What an export gives, in words.
        fn told(
            result: &Result<InfosetV1, ExportErrorV1>,
            game: &FastActorSessionV1,
            viewer: PlayerId,
            lists: &[Vec<u16>; 2],
        ) -> String {
            match result {
                Ok(_) => "exports".to_string(),
                Err(error) => refusal(error, &token_input(game.game_state(), viewer, lists)),
            }
        }

        /// The menu without incarnation numbers. With `swap`, those two
        /// objects change places.
        fn plain_menu(
            game: &FastActorSessionV1,
            swap: Option<[ObjectId; 2]>,
        ) -> Vec<serde_json::Value> {
            fn plain(value: &mut serde_json::Value, swap: Option<[ObjectId; 2]>) {
                match value {
                    serde_json::Value::Object(map) => {
                        map.remove("zone_change_count");
                        if let (Some([a, b]), Some(id)) =
                            (swap, map.get("arena_id").and_then(|id| id.as_u64()))
                        {
                            let other = if id == u64::from(a.0) {
                                b
                            } else if id == u64::from(b.0) {
                                a
                            } else {
                                ObjectId(id as u32)
                            };
                            map.insert("arena_id".into(), serde_json::json!(other.0));
                        }
                        map.values_mut().for_each(|value| plain(value, swap));
                    }
                    serde_json::Value::Array(values) => {
                        values.iter_mut().for_each(|value| plain(value, swap));
                    }
                    _ => {}
                }
            }
            game.diagnostic_current_action_semantics()
                .unwrap_or_default()
                .iter()
                .map(|row| {
                    let mut row = serde_json::to_value(row).unwrap();
                    plain(&mut row, swap);
                    row
                })
                .collect()
        }

        /// Two hidden cards at one decision of the viewer, one of them a
        /// former copy.
        struct Slot {
            at: usize,
            game: FastActorSessionV1,
            cards: [ObjectId; 2],
        }

        /// Two cards of one name in the opponent's hand, one of them a former
        /// copy, of which the opponent plays the first.
        struct Cast {
            at: usize,
            game: FastActorSessionV1,
            cards: [ObjectId; 2],
            rows: [usize; 2],
        }

        struct Game {
            start: FastActorSessionV1,
            end: FastActorSessionV1,
            rows: Vec<Vec<u8>>,
            slots: Vec<Slot>,
            casts: Vec<Cast>,
        }

        /// The card that a row plays from `player`'s hand.
        fn from_hand(row: &Semantic, state: &GameState, player: PlayerId) -> Option<ObjectId> {
            let (Semantic::CastSpell { source, .. } | Semantic::PlayLand { source, .. }) = row
            else {
                return None;
            };
            let id = ObjectId(source.arena_id);
            state.players[player.index()]
                .hand
                .contains(&id)
                .then_some(id)
        }

        /// Plays one random game, and loads and plays on some of its exports.
        fn play(
            tally: &mut Tally,
            start: &FastActorSessionV1,
            lists: &[Vec<u16>; 2],
            viewer: PlayerId,
            seed: u64,
        ) -> Game {
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            let mut game = start.clone();
            let mut played = Game {
                start: start.clone(),
                end: start.clone(),
                rows: Vec::new(),
                slots: Vec::new(),
                casts: Vec::new(),
            };
            let mut loaded = 0;
            for at in 0..DECISIONS {
                let decision = match game.current_response() {
                    FastActorResponseV1::Decision(decision) => decision,
                    FastActorResponseV1::Terminal(end) => {
                        tally.add(format!("game ends: {:?}", end.terminal_classification));
                        break;
                    }
                };
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let row = choose(&rows, &mut rng);
                let state = game.game_state();
                unread(tally, state, &rows);
                let actor = seat(decision.acting_player);
                if actor == viewer && rows.len() >= 2 {
                    let old = copied(state);
                    let owner = BOTH[(rng.next_u64() % 2) as usize];
                    let cards = hidden(state, viewer, owner);
                    let pick = |rng: &mut SplitMix64, from: &[ObjectId]| {
                        (!from.is_empty())
                            .then(|| from[(rng.next_u64() >> 8) as usize % from.len()])
                    };
                    let former: Vec<ObjectId> = cards
                        .iter()
                        .copied()
                        .filter(|id| old.contains(id))
                        .collect();
                    if let Some(a) = pick(&mut rng, &former) {
                        let others: Vec<ObjectId> =
                            cards.iter().copied().filter(|&id| id != a).collect();
                        if let Some(b) = pick(&mut rng, &others) {
                            let slot = Slot {
                                at,
                                game: game.clone(),
                                cards: [a, b],
                            };
                            tally.add("a former copy is hidden at a decision");
                            if played.slots.len() < 4 {
                                played.slots.push(slot);
                            } else if rng.next_u64().is_multiple_of(8) {
                                let n = (rng.next_u64() % 4) as usize;
                                played.slots[n] = slot;
                            }
                        }
                    }
                    let load =
                        live_copies(state) > 0 && loaded < 3 && rng.next_u64().is_multiple_of(5);
                    loaded += usize::from(load);
                    let waits = !old.is_empty()
                        && crate::eternal_cube_c8b_v1::entry_choice_decision(state).is_some();
                    if load || waits {
                        let what = if waits {
                            "loaded at a later copy's choice"
                        } else {
                            "loaded with a copy"
                        };
                        for (mode, export) in [EXPORT_MODES[0], EXPORT_MODES[3]] {
                            let out = match export_now(&game, viewer, lists, export) {
                                Ok(out) => out,
                                refused => {
                                    let words = told(&refused, &game, viewer, lists);
                                    tally.add(format!("{what}, {mode}: {words}"));
                                    continue;
                                }
                            };
                            match ac3_check(&game, &out, seed ^ at as u64) {
                                Ok(()) => {
                                    tally.add(format!("{what}, {mode}: plays on"));
                                }
                                Err(error) => {
                                    let first = serde_json::to_value(&rows[0]).unwrap();
                                    let source = first["source"]["arena_id"].as_u64();
                                    let source = source.map(|id| {
                                        let id = ObjectId(id as u32);
                                        let object = state.objects.get(id);
                                        (CARD_DEFS[usize::from(object.card_def)].name, object.zone)
                                    });
                                    tally.add(format!("{what}, {mode}: differs"));
                                    tally.note(format!(
                                        "seed {seed}, decision {at}, {viewer:?}, {mode}, loaded, \
                                         {} of {source:?}: {error}",
                                        first["action_kind"],
                                    ));
                                }
                            }
                        }
                    }
                }
                if actor != viewer {
                    if let Some(a) = from_hand(&rows[row], state, actor) {
                        let old = copied(state);
                        let twin = (0..rows.len()).find_map(|other| {
                            let b = from_hand(&rows[other], state, actor)?;
                            let same =
                                state.objects.get(a).card_def == state.objects.get(b).card_def;
                            (b != a && same && old.contains(&a) != old.contains(&b))
                                .then_some((b, other))
                        });
                        if let Some((b, other)) = twin {
                            tally.add("the opponent plays one of two cards, one a former copy");
                            played.casts.push(Cast {
                                at,
                                game: game.clone(),
                                cards: [a, b],
                                rows: [row, other],
                            });
                        }
                    }
                }
                played.rows.push(local_menu(&game)[row].clone());
                if let Err(error) = game.step(decision.episode_id, decision.step, row as u32) {
                    tally.note(format!("seed {seed}, decision {at}: {error:?}"));
                    break;
                }
            }
            played.end = game;
            played
        }

        /// Plays two games on with the same choices, and compares what the
        /// viewer gets while the viewer sees the same in both.
        #[allow(clippy::too_many_arguments)]
        fn compare(
            tally: &mut Tally,
            family: &str,
            label: &str,
            games: [FastActorSessionV1; 2],
            rows: &[Vec<u8>],
            swap: Option<[ObjectId; 2]>,
            viewer: PlayerId,
            lists: &[Vec<u16>; 2],
        ) {
            tally.add(format!("{family}: pairs of games"));
            let [mut one, mut two] = games;
            let mut compared = 0;
            let mut history = false;
            // Choices that look the same, but use another object.
            let mut trail: Vec<String> = Vec::new();
            let mut end = "end of the game";
            for (at, chosen) in rows.iter().enumerate() {
                let (FastActorResponseV1::Decision(d), FastActorResponseV1::Decision(e)) =
                    (one.current_response(), two.current_response())
                else {
                    break;
                };
                if seat(d.acting_player) == viewer && d.legal_action_count >= 2 {
                    let views = [&one, &two].map(view);
                    if views[0].is_none() {
                        end = "no view";
                        break;
                    }
                    if views[0] != views[1] {
                        end = "the viewer sees a difference";
                        break;
                    }
                    if chosen_names(&one) != chosen_names(&two) {
                        end = "the viewer heard another chosen name";
                        break;
                    }
                    let copies = live_copies(one.game_state());
                    let old = !copied(one.game_state()).is_empty();
                    if copies > 0 || old || at.is_multiple_of(8) {
                        compared += 1;
                        tally.add(format!("{family}: decisions compared"));
                        if copies > 0 {
                            tally.add(format!("{family}: decisions compared with a copy in play"));
                        }
                        for (mode, export) in EXPORT_MODES {
                            let [x, y] =
                                [&one, &two].map(|game| export_now(game, viewer, lists, export));
                            let words = told(&x, &one, viewer, lists);
                            if x.is_err() {
                                let records = copied(one.game_state()).len();
                                tally.firsts.entry(words.clone()).or_insert(format!(
                                    "{family} {label}, {viewer:?}, {mode}, {at} later, {copies} \
                                     copies, {records} permanents with a copy record"
                                ));
                            }
                            tally.add(format!("{family}, {mode}: {words}"));
                            if outcome(&x) == outcome(&y) {
                                continue;
                            }
                            let [a, b] =
                                [&one, &two].map(|game| public_history(game.game_state(), viewer));
                            if a != b {
                                let at_event = (0..a.len().max(b.len()))
                                    .find(|&e| a.get(e) != b.get(e))
                                    .unwrap();
                                let from = at_event.saturating_sub(3);
                                let part = |events: &[String]| -> Vec<String> {
                                    let events = events.iter().skip(from).take(8);
                                    events
                                        .map(|event| event.chars().take(180).collect())
                                        .collect()
                                };
                                tally.note(format!(
                                    "SEEN {family} {label}, {viewer:?}, {mode}, {at} later, the \
                                     history differs at event {at_event} of {} and {}: {:#?} and \
                                     {:#?}",
                                    a.len(),
                                    b.len(),
                                    part(&a),
                                    part(&b),
                                ));
                                history = true;
                                break;
                            }
                            tally.add(format!("DIFFERENT, {family}, {mode}"));
                            let paths = match (&x, &y) {
                                (Ok(x), Ok(y)) => places(x, y),
                                _ => vec![
                                    told(&x, &one, viewer, lists),
                                    told(&y, &two, viewer, lists),
                                ],
                            };
                            let from = trail.len().saturating_sub(3);
                            tally.note(format!(
                                "DIFFERENT {family} {label}, {viewer:?}, {mode}, {at} later, \
                                 {copies} copies: {paths:?}; first other objects: {:?}; last: {:?}",
                                &trail[..trail.len().min(4)],
                                &trail[from..],
                            ));
                        }
                        if history {
                            end = "the viewer saw a difference in the history";
                            break;
                        }
                    }
                }
                let Some(a) = local_menu(&one).iter().position(|row| row == chosen) else {
                    end = "no such choice in the first game";
                    break;
                };
                let b = match swap {
                    None => local_menu(&two).iter().position(|row| row == chosen),
                    Some(_) => {
                        let row = &plain_menu(&one, swap)[a];
                        plain_menu(&two, None).iter().position(|other| other == row)
                    }
                };
                let Some(b) = b else {
                    end = "no such choice in the second game";
                    break;
                };
                let [p, q] =
                    [(&one, a), (&two, b)].map(|(game, row)| native_action(game, row).to_string());
                if p != q {
                    let [p, q] = [p, q].map(|text| text.chars().take(240).collect::<String>());
                    trail.push(format!("{at}: {p} and {q}"));
                }
                if one.step(d.episode_id, d.step, a as u32).is_err()
                    || two.step(e.episode_id, e.step, b as u32).is_err()
                {
                    end = "a step fails";
                    break;
                }
            }
            tally.add(format!("{family} stops: {end}"));
            if compared == 0 {
                tally.add(format!("{family}: nothing compared"));
            }
        }

        /// The three ways to change what the viewer can't see.
        fn pairs(tally: &mut Tally, seed: u64) {
            pairs_of(tally, seed, COPIES);
        }

        /// The same without Urza's Saga, which stops most exports.
        fn pairs_without_saga(tally: &mut Tally, seed: u64) {
            pairs_of(tally, seed, &COPIES[..COPIES.len() - 1]);
        }

        fn pairs_of(tally: &mut Tally, seed: u64, deck: &[(&str, usize)]) {
            let viewer = BOTH[(seed / 2 % 2) as usize];
            let (start, lists) = begin(deck, seed);
            let game = play(tally, &start, &lists, viewer, seed);
            tally.add("games");
            if !copied(game.end.game_state()).is_empty() {
                tally.add("games with a copy");
            }

            // Two cards that the viewer never saw change places in the deal.
            let end = game.end.game_state();
            let seen = project_v1(end, end.observation_journal.notes(), viewer);
            let unseen: Vec<ObjectId> = hidden(end, viewer, viewer.opponent())
                .into_iter()
                .filter(|id| seen.objects[id.0 as usize].spans.is_empty())
                .collect();
            let first = game.start.game_state();
            let differ = |a: ObjectId, b: ObjectId| {
                first.objects.get(a).card_def != first.objects.get(b).card_def
            };
            let pair = unseen
                .iter()
                .flat_map(|&a| unseen.iter().map(move |&b| (a, b)))
                .find(|&(a, b)| differ(a, b));
            if let Some((a, b)) = pair {
                let mut other = first.clone();
                swap_objects(&mut other, a, b);
                let two = FastActorSessionV1::import_infoset_v1(&game.start, other, 0);
                let games = [game.start.clone(), two];
                let label = format!("seed {seed}, {a:?} and {b:?}");
                compare(
                    tally, "deal", &label, games, &game.rows, None, viewer, &lists,
                );
            }

            // A former copy and another hidden card change places.
            for Slot {
                at,
                game: now,
                cards,
            } in &game.slots
            {
                let [a, b] = *cards;
                let state = now.game_state();
                let name = |id| CARD_DEFS[usize::from(state.objects.get(id).card_def)].name;
                let family = if name(a) == name(b) {
                    "slot, one name"
                } else {
                    "slot, two names"
                };
                let mut other = state.clone();
                move_objects(&mut other, a, b);
                let games = [state.clone(), other]
                    .map(|state| FastActorSessionV1::import_infoset_v1(now, state, 0));
                let label = format!("seed {seed}, decision {at}, {} and {}", name(a), name(b));
                compare(
                    tally,
                    family,
                    &label,
                    games,
                    &game.rows[*at..],
                    None,
                    viewer,
                    &lists,
                );
            }

            // The opponent plays the other card of the same name.
            for Cast {
                at,
                game: now,
                cards,
                rows,
            } in game.casts.iter().take(4)
            {
                let mut games = [now.clone(), now.clone()];
                let mut failed = false;
                for (game, row) in games.iter_mut().zip(rows) {
                    let FastActorResponseV1::Decision(d) = game.current_response() else {
                        unreachable!()
                    };
                    failed |= game.step(d.episode_id, d.step, *row as u32).is_err();
                }
                if failed {
                    tally.add("cast: a step fails");
                    continue;
                }
                let label = format!("seed {seed}, decision {at}, {cards:?}");
                let rest = &game.rows[*at + 1..];
                compare(
                    tally,
                    "cast",
                    &label,
                    games,
                    rest,
                    Some(*cards),
                    viewer,
                    &lists,
                );
            }
        }

        /// Which records a legal game holds, and what the player to act gets.
        fn records(tally: &mut Tally, seed: u64) {
            let (mut game, lists) = begin(RECORDS, seed);
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            let mut last: Vec<String> = Vec::new();
            tally.add("games");
            for at in 0..DECISIONS {
                let decision = match game.current_response() {
                    FastActorResponseV1::Decision(decision) => decision,
                    FastActorResponseV1::Terminal(end) => {
                        tally.add(format!("game ends: {:?}", end.terminal_classification));
                        let state = game.game_state();
                        if let Some((mechanic, id)) = state.engine.halted {
                            let card = own_card_v1(state, id);
                            let name = CARD_DEFS[usize::from(card)].name;
                            tally.add(format!("halted: {mechanic:?} of {name}"));
                            let from = last.len().saturating_sub(4);
                            tally.note(format!(
                                "seed {seed}, decision {at}: {mechanic:?} of {name} after {:?}",
                                &last[from..]
                            ));
                        }
                        break;
                    }
                };
                let state = game.game_state();
                let actor = seat(decision.acting_player);
                let saved = [
                    (
                        "standard_v1",
                        serde_json::to_value(&state.standard_v1).unwrap(),
                    ),
                    (
                        "eternal_v1",
                        serde_json::to_value(&state.eternal_v1).unwrap(),
                    ),
                ];
                let held: Vec<&str> = FIELDS
                    .iter()
                    .filter(|(part, module, field)| {
                        let (_, saved) = saved.iter().find(|(name, _)| name == part).unwrap();
                        let at = if module.is_empty() {
                            saved
                        } else {
                            &saved[*module]
                        };
                        at[*field].as_array().is_some_and(|rows| !rows.is_empty())
                    })
                    .map(|(_, _, field)| *field)
                    .collect();
                tally.add("decisions");
                if held.is_empty() {
                    tally.add("decisions without such a record");
                }
                if !held.is_empty() || rng.next_u64().is_multiple_of(8) {
                    for (mode, export) in [EXPORT_MODES[0], EXPORT_MODES[3]] {
                        let result = export_now(&game, actor, &lists, export);
                        let result = told(&result, &game, actor, &lists);
                        let held = if held.is_empty() {
                            "none".into()
                        } else {
                            held.join(" ")
                        };
                        tally.add(format!("{mode}, held: {held}: {result}"));
                    }
                }
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                unread(tally, state, &rows);
                let row = choose(&rows, &mut rng);
                let chosen = serde_json::to_value(&rows[row]).unwrap();
                let source = chosen["source"]["arena_id"].as_u64();
                let source = source.map(|id| {
                    let card = own_card_v1(state, ObjectId(id as u32));
                    CARD_DEFS[usize::from(card)].name
                });
                let text: String = chosen.to_string().chars().take(300).collect();
                last.push(format!("{source:?} {text}"));
                if let Err(error) = game.step(decision.episode_id, decision.step, row as u32) {
                    tally.note(format!("seed {seed}: {error:?}"));
                    break;
                }
            }
        }

        /// Mana, and cards picked at random from the whole catalog.
        fn any_cards(seed: u64) -> Vec<(&'static str, usize)> {
            let mut rng = SplitMix64::seed(seed ^ 0x2560);
            let mut deck = vec![
                ("Black Lotus", 3),
                ("Mox Sapphire", 2),
                ("Mox Jet", 1),
                ("Mox Ruby", 1),
                ("Mox Pearl", 1),
                ("Mox Emerald", 1),
                ("Sol Ring", 2),
                ("Mana Crypt", 2),
                ("City of Brass", 5),
                ("Mana Confluence", 5),
                ("Engineered Explosives", 1),
                ("Pentad Prism", 1),
            ];
            while deck.len() < 44 {
                let card = &CARD_DEFS[(rng.next_u64() % CARD_DEFS.len() as u64) as usize];
                if card.is_castable() || card.is_playable_land() {
                    deck.push((card.name, 1));
                }
            }
            deck
        }

        /// While nothing in the game has been a copy, every export is the
        /// same, byte for byte, with the #1560 repair and without it.
        fn unchanged(tally: &mut Tally, seed: u64) {
            use crate::infoset_v1::projection::off1560;
            off1560::set(0);
            let (mut game, lists) = begin(&any_cards(seed), seed);
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            tally.add("games");
            for at in 0..DECISIONS {
                let FastActorResponseV1::Decision(decision) = game.current_response() else {
                    tally.add("games that ended");
                    return;
                };
                if !copied(game.game_state()).is_empty() {
                    tally.add("games that stop at their first copy");
                    return;
                }
                tally.add("decisions");
                for viewer in BOTH {
                    for (mode, export) in EXPORT_MODES {
                        let [with, without] = [0, (1 << 19) - 1].map(|mask| {
                            off1560::set(mask);
                            let result = export_now(&game, viewer, &lists, export);
                            off1560::set(0);
                            match result {
                                Ok(out) => (true, out.bytes),
                                Err(error) => (false, format!("{error:?}").into_bytes()),
                            }
                        });
                        if with == without {
                            let told = if with.0 { "exports" } else { "refusals" };
                            tally.add(format!("{mode}: equal {told}"));
                        } else {
                            tally.add(format!("{mode}: DIFFERENT"));
                            tally.note(format!(
                                "DIFFERENT: seed {seed}, decision {at}, {viewer:?}, {mode}"
                            ));
                        }
                    }
                }
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let row = choose(&rows, &mut rng);
                if let Err(error) = game.step(decision.episode_id, decision.step, row as u32) {
                    tally.note(format!("seed {seed}: {error:?}"));
                    return;
                }
            }
        }

        /// Permanents that choose what they copy, cards to copy, and ways to
        /// put several cards into play at once.
        const ENTRIES: &[(&str, usize)] = &[
            ("Phantasmal Image", 5),
            ("Superior Spider-Man", 4),
            ("Echoing Deeps", 4),
            ("Show and Tell", 4),
            ("Exhume", 3),
            ("Reanimate", 1),
            ("Flash", 1),
            ("Recurring Nightmare", 1),
            ("Goblin Welder", 1),
            ("Phyrexian Metamorph", 2),
            ("Baleful Strix", 4),
            ("Thraben Inspector", 2),
            ("Skyclave Apparition", 2),
            ("Orcish Bowmasters", 2),
            ("Guide of Souls", 2),
            ("Mulldrifter", 2),
            ("Llanowar Elves", 1),
            ("Radiant Fountain", 2),
            ("Khalni Garden", 1),
            ("Entomb", 1),
            ("Faithless Looting", 2),
            ("Timetwister", 1),
            ("Black Lotus", 3),
            ("Mox Sapphire", 2),
            ("Mox Jet", 2),
            ("Mox Pearl", 1),
            ("Sol Ring", 2),
            ("Mana Crypt", 2),
            ("City of Brass", 4),
            ("Mana Confluence", 4),
        ];

        /// The cards of which an ability left a record for copies.
        fn used_abilities(state: &GameState) -> BTreeSet<&'static str> {
            state
                .engine
                .event_history
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::CopyProducerAbilityPublishedV1 { publication } => {
                        Some(CARD_DEFS[usize::from(publication.source.card_def)].name)
                    }
                    _ => None,
                })
                .collect()
        }

        /// The kinds of the waiting events, and of the last ones in the
        /// history.
        fn tails(state: &GameState) -> String {
            let kind = |event: &CommittedEvent| -> String {
                let event = serde_json::to_value(event).unwrap();
                let kind = event.as_object().and_then(|row| row.keys().next().cloned());
                kind.unwrap_or_default()
            };
            let history = &state.engine.event_history;
            let log = &state.engine.event_log;
            let start = history.len().saturating_sub(log.len() + 3);
            let waiting: Vec<String> = log.iter().map(kind).collect();
            let last: Vec<String> = history.range_v2(start..).iter().map(kind).collect();
            format!("waiting {waiting:?}, the history ends with {last:?}")
        }

        /// At each choice what a permanent copies: does the chooser's loaded
        /// game show the same and play on, as the export is, and with its
        /// waiting events from the end of its own history? If it stops, the
        /// checks that refuse it and the last lines that stopped it.
        fn waiting(tally: &mut Tally, seed: u64) {
            use crate::infoset_v1::projection::off1560;
            off1560::set(0);
            let (mut game, lists) = begin(ENTRIES, seed);
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            tally.add("games");
            for at in 0..DECISIONS {
                let FastActorResponseV1::Decision(decision) = game.current_response() else {
                    tally.add("games that ended");
                    return;
                };
                let state = game.game_state();
                let deeps = crate::eternal_legacy_e9a_v1::statics::deeps_needing_choice(state);
                let entered = crate::eternal_cube_c8b_v1::entry_choice_source_at_staging_v1(state);
                if let Some(source) = deeps.or(entered) {
                    let name = CARD_DEFS[usize::from(state.objects.get(source).card_def)].name;
                    let when = if copied(state).is_empty() {
                        "first"
                    } else {
                        "later"
                    };
                    tally.add(format!("{when} {name}"));
                    let viewer = seat(decision.acting_player);
                    let used = used_abilities(state);
                    for (mode, export) in EXPORT_MODES {
                        for (how, mask) in [("as it is", 0), ("history", 1 << 17)] {
                            off1560::set(mask);
                            let out = export_now(&game, viewer, &lists, export);
                            off1560::set(0);
                            let out = match out {
                                Ok(out) if mask == 0 => Ok(out),
                                Ok(out) => from_history(state, out),
                                refused => Err(told(&refused, &game, viewer, &lists)),
                            };
                            let place = format!("seed {seed}, decision {at}, {name}, {mode}");
                            let words = match out {
                                Err(words) => {
                                    if words.contains("not the end of the history") {
                                        let tails = tails(state);
                                        tally.firsts.entry(tails).or_insert(place);
                                    }
                                    words
                                }
                                Ok(out) => {
                                    crate::engine::halts1560();
                                    match ac3_check(&game, &out, seed ^ at as u64) {
                                        Ok(()) => "plays on".into(),
                                        Err(error) => {
                                            let halts = crate::engine::halts1560();
                                            let refused = crate::engine::refused1560(&out.state);
                                            let kind =
                                                error.split([':', '[']).next().unwrap_or_default();
                                            let words = format!(
                                                "{kind}, refused by {refused:?}, used {used:?}"
                                            );
                                            let error: String = error.chars().take(900).collect();
                                            tally.firsts.entry(words.clone()).or_insert(format!(
                                                "{place}, {when}, {how}, lines {halts:?}, {error}"
                                            ));
                                            words
                                        }
                                    }
                                }
                            };
                            tally.add(format!("{when} choice, {mode}, {how}: {words}"));
                        }
                    }
                }
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let row = choose(&rows, &mut rng);
                if let Err(error) = game.step(decision.episode_id, decision.step, row as u32) {
                    tally.note(format!("seed {seed}: {error:?}"));
                    return;
                }
            }
        }

        /// Cards whose abilities or spells leave a record for copies, and
        /// cheap cards for them. Nothing here is a copy.
        const USERS: &[(&str, usize)] = &[
            ("Goblin Welder", 4),
            ("Recurring Nightmare", 4),
            ("Animate Dead", 4),
            ("Oath of Druids", 2),
            ("Show and Tell", 4),
            ("Exhume", 2),
            ("Reanimate", 2),
            ("Entomb", 2),
            ("Baleful Strix", 4),
            ("Thraben Inspector", 2),
            ("Llanowar Elves", 3),
            ("Mulldrifter", 2),
            ("Black Lotus", 3),
            ("Mox Sapphire", 2),
            ("Mox Jet", 2),
            ("Mox Ruby", 2),
            ("Sol Ring", 2),
            ("Mana Crypt", 2),
            ("City of Brass", 5),
            ("Mana Confluence", 5),
        ];

        /// Both players pass until the top of the stack resolves. Then as
        /// [`next_priority`].
        fn resolve_top(game: &mut FastActorSessionV1) -> Result<Vec<Vec<String>>, String> {
            let before = game.game_state().stack.len();
            for _ in 0..4 {
                let decision = match game.current_response() {
                    FastActorResponseV1::Decision(decision) => decision,
                    FastActorResponseV1::Terminal(end) => return Err(end.terminal_reason),
                };
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let pass = rows
                    .iter()
                    .position(|row| matches!(row, Semantic::Pass { .. }));
                let Some(pass) = pass.filter(|_| game.game_state().stack.len() >= before) else {
                    break;
                };
                game.step(decision.episode_id, decision.step, pass as u32)
                    .map_err(|error| format!("{error:?}"))?;
            }
            match game.current_response() {
                FastActorResponseV1::Decision(_) => next_priority(game),
                FastActorResponseV1::Terminal(end) => Err(end.terminal_reason),
            }
        }

        /// No card here is a copy: does each export load, and does a spell on
        /// the stack resolve in the loaded game like in the original?
        fn used(tally: &mut Tally, seed: u64) {
            crate::infoset_v1::projection::off1560::set(0);
            let (mut game, lists) = begin(USERS, seed);
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            tally.add("games");
            for at in 0..DECISIONS {
                let FastActorResponseV1::Decision(decision) = game.current_response() else {
                    tally.add("games that ended");
                    return;
                };
                let state = game.game_state();
                let viewer = seat(decision.acting_player);
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let used = used_abilities(state);
                let priority = rows.iter().any(|row| matches!(row, Semantic::Pass { .. }));
                let spell = state
                    .stack
                    .last()
                    .filter(|row| priority && row.kind == crate::state::StackItemKind::Spell)
                    .map(|row| state.objects.get(row.source).card_def)
                    .map(|def| CARD_DEFS[usize::from(def)].name);
                let context = game.surface_context_v1();
                if let (Some(context), true) = (context, spell.is_some() || !used.is_empty()) {
                    let expected = spell.map(|_| resolve_top(&mut game.clone()));
                    for (mode, export) in [EXPORT_MODES[0], EXPORT_MODES[3]] {
                        let out = match export_now(&game, viewer, &lists, export) {
                            Ok(out) => out,
                            refused => {
                                let words = told(&refused, &game, viewer, &lists);
                                tally.add(format!("{mode}, used {used:?}: {words}"));
                                continue;
                            }
                        };
                        let mut loaded = FastActorSessionV1::import_infoset_with_surface_v1(
                            &game,
                            out.state.clone(),
                            0,
                            Some(context.clone()),
                        );
                        if let FastActorResponseV1::Terminal(end) = loaded.current_response() {
                            let refused = crate::engine::refused1560(&out.state);
                            let words = format!("{}, refused by {refused:?}", end.terminal_reason);
                            let place = format!("seed {seed}, decision {at}, {viewer:?}, {mode}");
                            tally.firsts.entry(words.clone()).or_insert(place);
                            tally.add(format!("{mode}, used {used:?}: stops, {words}"));
                            continue;
                        }
                        tally.add(format!("{mode}, used {used:?}: loads"));
                        let Some((spell, expected)) = spell.zip(expected.as_ref()) else {
                            continue;
                        };
                        let result = resolve_top(&mut loaded);
                        let words = match (&result, expected) {
                            (result, expected) if *result == *expected => "same".to_string(),
                            (Err(error), Ok(_)) => format!("stops: {error}"),
                            _ => "differs, or another choice".to_string(),
                        };
                        tally.add(format!("{mode}, {spell} on the stack: {words}"));
                    }
                }
                let row = choose(&rows, &mut rng);
                if let Err(error) = game.step(decision.episode_id, decision.step, row as u32) {
                    tally.note(format!("seed {seed}: {error:?}"));
                    return;
                }
            }
        }

        /// Mana, and cards picked at random from the Cube list.
        fn cube_cards(seed: u64) -> Vec<(&'static str, usize)> {
            static POOL: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
            let pool = POOL.get_or_init(|| {
                let list = include_str!("../../../data/cube_v1/mtgo_vintage_cube_20261007.json");
                let list: serde_json::Value = serde_json::from_str(list).unwrap();
                let cards = list["cards"].as_array().unwrap();
                let names: BTreeSet<&str> = cards
                    .iter()
                    .filter_map(|card| card["name"].as_str())
                    .collect();
                CARD_DEFS
                    .iter()
                    .filter(|card| card.is_castable() || card.is_playable_land())
                    .map(|card| card.name)
                    .filter(|name| names.contains(name))
                    .collect()
            });
            let mut rng = SplitMix64::seed(seed ^ 0x3560);
            let mut deck = any_cards(seed);
            deck.truncate(12);
            while deck.len() < 44 {
                deck.push((pool[(rng.next_u64() % pool.len() as u64) as usize], 1));
            }
            deck
        }

        /// Plays to the next priority: ends a selection, keeps triggers in
        /// their order, or takes the first row. Returns what both players see.
        pub(super) fn next_priority(
            game: &mut FastActorSessionV1,
        ) -> Result<Vec<Vec<String>>, String> {
            for _ in 0..40 {
                let FastActorResponseV1::Decision(decision) = game.current_response() else {
                    return Err("the game ends".into());
                };
                let [episode, step] = [decision.episode_id, decision.step];
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                if rows.iter().any(|row| matches!(row, Semantic::Pass { .. })) {
                    return Ok(public_outcome(game.game_state()));
                }
                let row = rows.iter().position(|row| match row {
                    Semantic::FinishEffectSelection { .. } => true,
                    Semantic::OrderTriggers { order, .. } => order.is_sorted(),
                    _ => false,
                });
                game.step(episode, step, row.unwrap_or(0) as u32)
                    .map_err(|error| format!("{error:?}"))?;
            }
            Err("no priority in 40 choices".into())
        }

        /// Cube cards: at each choice while the log holds events that the
        /// engine hasn't read yet, does the chooser's loaded game reach the
        /// next priority like the original? As the export is, and with the
        /// events from the end of its own history.
        fn other_choices(tally: &mut Tally, seed: u64) {
            crate::infoset_v1::projection::off1560::set(0);
            let (mut game, lists) = begin(&cube_cards(seed), seed);
            let mut rng = SplitMix64::seed(seed ^ 0x51ed);
            tally.add("games");
            for at in 0..DECISIONS {
                let FastActorResponseV1::Decision(decision) = game.current_response() else {
                    tally.add("games that ended");
                    return;
                };
                tally.add("decisions");
                let state = game.game_state();
                let rows = game
                    .diagnostic_current_action_semantics()
                    .unwrap_or_default();
                let moves: BTreeSet<String> = state
                    .engine
                    .event_log
                    .iter()
                    .filter_map(|event| match event {
                        CommittedEvent::ZoneChange { from, to, .. } => {
                            Some(format!("{from:?} to {to:?}"))
                        }
                        other => {
                            let other = serde_json::to_value(other).unwrap();
                            other.as_object().and_then(|row| row.keys().next().cloned())
                        }
                    })
                    .collect();
                let priority = rows.iter().any(|row| matches!(row, Semantic::Pass { .. }));
                if !moves.is_empty() && !priority {
                    let row = serde_json::to_value(rows.first()).unwrap();
                    let source = row["source"]["arena_id"].as_u64().map(|id| {
                        let card = own_card_v1(state, ObjectId(id as u32));
                        CARD_DEFS[usize::from(card)].name
                    });
                    let what = format!("{source:?}, {}", row["action_kind"]);
                    tally.add(format!("choice of {what}: {moves:?}"));
                    let viewer = seat(decision.acting_player);
                    let expected = next_priority(&mut game.clone());
                    let context = game.surface_context_v1();
                    let out = export_now(&game, viewer, &lists, EXPORT_MODES[2].1);
                    let out = match out {
                        Ok(out) => out,
                        refused => {
                            let words = told(&refused, &game, viewer, &lists);
                            tally.add(format!("choice of {what}: {words}"));
                            continue_game(tally, &mut game, &rows, &mut rng);
                            continue;
                        }
                    };
                    let copied_rows = export_now(&game, viewer, &lists, EXPORT_MODES[2].1)
                        .map_err(|error| format!("{error:?}"))
                        .and_then(|out| from_history(state, out));
                    for (how, out) in [("as it is", Ok(out)), ("history", copied_rows)] {
                        let words = match (out, context.clone()) {
                            (Err(words), _) => words,
                            (_, None) => "no context".into(),
                            (Ok(out), Some(context)) => {
                                let mut loaded = FastActorSessionV1::import_infoset_with_surface_v1(
                                    &game,
                                    out.state,
                                    0,
                                    Some(context),
                                );
                                let result = next_priority(&mut loaded);
                                if result == expected {
                                    "same".into()
                                } else {
                                    let pair = result.as_ref().ok().zip(expected.as_ref().ok());
                                    let parts = pair.map(|(x, y)| {
                                        let parts = x.iter().zip(y).enumerate();
                                        let parts = parts.filter(|(_, (x, y))| x != y);
                                        parts
                                            .map(|(part, pair)| format!("{part}: {pair:?}"))
                                            .collect::<Vec<_>>()
                                    });
                                    tally.note(format!(
                                        "seed {seed}, decision {at}, {what}, {how}, {moves:?}: {parts:?}"
                                    ));
                                    "differs".into()
                                }
                            }
                        };
                        tally.add(format!("choice of {what}, {how}: {words}"));
                    }
                }
                continue_game(tally, &mut game, &rows, &mut rng);
            }
        }

        fn continue_game(
            tally: &mut Tally,
            game: &mut FastActorSessionV1,
            rows: &[Semantic],
            rng: &mut SplitMix64,
        ) {
            let FastActorResponseV1::Decision(decision) = game.current_response() else {
                return;
            };
            let [episode, step] = [decision.episode_id, decision.step];
            if let Err(error) = game.step(episode, step, choose(rows, rng) as u32) {
                tally.note(format!("{error:?}"));
            }
        }

        #[test]
        fn random1560_other_choices_part_0() {
            run(80, other_choices);
        }

        #[test]
        fn random1560_other_choices_part_1() {
            run(81, other_choices);
        }

        #[test]
        fn random1560_other_choices_part_2() {
            run(82, other_choices);
        }

        #[test]
        fn random1560_used_part_0() {
            run(90, used);
        }

        #[test]
        fn random1560_used_part_1() {
            run(91, used);
        }

        #[test]
        fn random1560_waiting_part_0() {
            run(70, waiting);
        }

        #[test]
        fn random1560_waiting_part_1() {
            run(71, waiting);
        }

        #[test]
        fn random1560_unchanged_part_0() {
            run(60, unchanged);
        }

        #[test]
        fn random1560_unchanged_part_1() {
            run(61, unchanged);
        }

        #[test]
        fn random1560_unchanged_part_2() {
            run(62, unchanged);
        }

        #[test]
        fn random1560_unchanged_part_3() {
            run(63, unchanged);
        }

        fn run(part: u64, one: fn(&mut Tally, u64)) -> ! {
            run_from(part * 10_000, one)
        }

        fn run_from(mut seed: u64, one: fn(&mut Tally, u64)) -> ! {
            let begun = Instant::now();
            let mut tally = Tally::default();
            while begun.elapsed() < BUDGET {
                let result = catch_unwind(AssertUnwindSafe(|| one(&mut tally, seed)));
                if let Err(message) = result {
                    let text = match message.downcast_ref::<String>() {
                        Some(text) => text.as_str(),
                        None => message.downcast_ref::<&str>().copied().unwrap_or("?"),
                    };
                    tally.note(format!("seed {seed} panics: {text}"));
                }
                seed += 1;
            }
            tally.print()
        }

        #[test]
        fn random1560_copies_part_0() {
            run(0, pairs);
        }

        #[test]
        fn random1560_copies_part_1() {
            run(1, pairs);
        }

        #[test]
        fn random1560_copies_part_2() {
            run(2, pairs);
        }

        #[test]
        fn random1560_copies_part_3() {
            run(6, pairs_without_saga);
        }

        #[test]
        fn random1560_copies_part_4() {
            run(7, pairs_without_saga);
        }

        #[test]
        fn random1560_copies_part_5() {
            run(8, pairs_without_saga);
        }

        #[test]
        fn random1560_copies_part_6() {
            run(9, pairs_without_saga);
        }

        /// The seeds after the ones that part 2 reached on a slow machine.
        #[test]
        fn random1560_copies_from_20007() {
            run_from(20_007, pairs);
        }

        #[test]
        fn random1560_copies_from_100000() {
            run_from(100_000, pairs_without_saga);
        }

        #[test]
        fn random1560_copies_from_110000() {
            run_from(110_000, pairs_without_saga);
        }

        #[test]
        fn random1560_fresh_from_200000() {
            run_from(200_000, pairs);
        }

        #[test]
        fn random1560_fresh_from_300000() {
            run_from(300_000, pairs_without_saga);
        }

        #[test]
        fn random1560_fresh_from_400000() {
            run_from(400_000, pairs_without_saga);
        }

        #[test]
        fn random1560_fresh_from_500000() {
            run_from(500_000, pairs_without_saga);
        }

        #[test]
        fn random1560_records_part_0() {
            run(4, records);
        }

        #[test]
        fn random1560_records_part_1() {
            run(5, records);
        }
    }
}

/// For one hosted run only, not for a pull request: does a legal game reach
/// the two refusals that were found by reading in #1532?
#[cfg(feature = "eternal-fixtures")]
mod legal_refusals {
    use super::life_payment::{decks, in_hand};
    use super::*;
    use crate::card_def::CARD_DEFS;
    use crate::rl::legal_action_candidates_v1;
    use crate::state::SplitMix64;
    use crate::surface::{SurfaceAction, SurfaceDecision};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    const BOTH: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

    /// Every refused export of `state`.
    fn refusals(state: &GameState, lists: &[Vec<u16>; 2], label: &str) -> Vec<String> {
        let mut refused = Vec::new();
        for (mode, export) in EXPORT_MODES {
            for viewer in BOTH {
                if let Err(error) = export(&token_input(state, viewer, lists)) {
                    refused.push(format!("{label}, {mode}, {viewer:?}: {error:?}"));
                }
            }
        }
        refused
    }

    /// Faithless Looting can be cast from the graveyard with its own
    /// Flashback, and with the one that Snapcaster Mage gives it.
    #[test]
    fn witness1532_a_graveyard_card_with_two_ways_to_cast_it() {
        let mut refused = Vec::new();
        for me in BOTH {
            for colorless in [2, 0] {
                let at = |when: &str| format!("{me:?}, {colorless} more mana, {when}");
                let [looting, mage] = ["Faithless Looting", "Snapcaster Mage"];
                let lists = decks(
                    me,
                    &[
                        looting, mage, "Island", "Island", "Island", "Island", "Island",
                    ],
                    &["Lightning Bolt", "Island", "Island", "Island", "Island"],
                );
                let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
                let [looting, mage] = [looting, mage].map(|name| in_hand(&state, me, name));
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(looting, Zone::Graveyard),
                );
                float(&mut state, me, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
                act(&mut state, Action::CastSpell(mage)).unwrap();
                loop {
                    let action = match advance_until_decision(&mut state) {
                        Decision::ChooseTargets { .. } => {
                            Action::ChooseTarget(Target::Object(looting))
                        }
                        Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                        Decision::CastSpellOrPass { .. } => Action::Pass,
                        other => panic!("casting Snapcaster Mage: {other:?}"),
                    };
                    act(&mut state, action).unwrap();
                }
                let mana = [(ManaColor::R, 1), (ManaColor::C, colorless)];
                float(&mut state, me, &mana);
                refused.extend(refusals(&state, &lists, &at("before the cast")));
                act(&mut state, Action::CastSpell(looting)).unwrap();
                loop {
                    match advance_until_decision(&mut state) {
                        Decision::ChooseEffectOption { .. } => {
                            refused.extend(refusals(&state, &lists, &at("choosing the way")));
                            act(&mut state, Action::ChooseEffectOption(0)).unwrap();
                        }
                        Decision::CastSpellOrPass { .. } => break,
                        other => panic!("casting Faithless Looting: {other:?}"),
                    }
                }
                assert_eq!(state.stack.last().unwrap().source, looting);
                refused.extend(refusals(&state, &lists, &at("waiting")));
                loop {
                    let action = match advance_until_decision(&mut state) {
                        Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                        Decision::CastSpellOrPass { .. } => Action::Pass,
                        Decision::Discard { count, choices, .. } => {
                            Action::Discard(choices[..count as usize].to_vec())
                        }
                        other => panic!("resolving Faithless Looting: {other:?}"),
                    };
                    act(&mut state, action).unwrap();
                }
                refused.extend(refusals(&state, &lists, &at("resolved")));
            }
        }
        assert!(refused.is_empty(), "\n{}", refused.join("\n"));
    }

    const PARTS: usize = 4;
    /// Mana sources that are also things to sacrifice, tap, return or exile.
    const IN_PLAY: [&str; 14] = [
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
        "Plains",
        "Great Furnace",
        "Lotus Petal",
        "Sol Ring",
        "Mox Opal",
        "Llanowar Elves",
        "Saruli Caretaker",
        "Deathrite Shaman",
        "Birds of Paradise",
        "Underworld Breach",
    ];
    const IN_GRAVEYARD: [&str; 6] = [
        "Swamp",
        "Island",
        "Llanowar Elves",
        "Counterspell",
        "Lotus Petal",
        "Lightning Bolt",
    ];
    const HELD: [&str; 4] = [
        "Counterspell",
        "Elvish Spirit Guide",
        "Simian Spirit Guide",
        "Island",
    ];

    /// Casts `card` from a random board and answers every choice at random
    /// from the engine's own menu. `None` if the game does not offer the cast,
    /// or else the steps of a cast that the engine took back.
    fn cast_once(card: u16, seed: u64) -> Option<Option<String>> {
        let mut rng = SplitMix64::seed(seed);
        let mut some = |names: &[&str]| -> Vec<u16> {
            let picked = names.iter().filter(|_| rng.next_u64().is_multiple_of(2));
            picked.map(|name| card_id_by_name(name).unwrap()).collect()
        };
        let groups = [some(&HELD), some(&IN_PLAY), some(&IN_GRAVEYARD)];
        let [bolt, island, elves] = ["Lightning Bolt", "Island", "Llanowar Elves"]
            .map(|name| card_id_by_name(name).unwrap());
        let [held, in_play, _] = [&groups[0], &groups[1], &groups[2]].map(|group| group.len());
        let mut mine = vec![card, bolt];
        mine.extend(groups.concat());
        let drawn = mine.len();
        mine.extend([island; 3]);
        let lists = [mine, vec![elves, island, island, island]];
        let draws = [vec![PlayerId::P0; drawn], vec![PlayerId::P1; 2]].concat();
        let mut state = copy_game(&lists, &draws);
        let hand = state.players[0].hand.clone();
        let spell = hand[0];
        for (index, &id) in hand.iter().enumerate().skip(2 + held) {
            let zone = if index < 2 + held + in_play {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            };
            propose_and_commit(&mut state, ProposedEvent::zone_change(id, zone));
            state.objects.get_mut(id).summoning_sick = false;
        }
        let blocker = state.players[1].hand[0];
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(blocker, Zone::Battlefield),
        );
        if rng.next_u64().is_multiple_of(4) {
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(spell, Zone::Graveyard),
            );
        }
        // Something to answer on the stack.
        if rng.next_u64().is_multiple_of(3) {
            float(&mut state, PlayerId::P0, &[(ManaColor::R, 1)]);
            act(&mut state, Action::CastSpell(hand[1])).ok()?;
            let face = Target::Player(PlayerId::P1);
            act(&mut state, Action::ChooseTarget(face)).ok()?;
        }
        let spare = (rng.next_u64() % 3) as u8;
        advance_until_decision(&mut state);
        float(&mut state, PlayerId::P0, &[(ManaColor::C, spare)]);
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass {
                castable_spells, ..
            } if castable_spells.contains(&spell) => {}
            _ => return None,
        }
        let before = state.objects.get(spell).clone();
        let mut steps = vec![format!("{} from {:?}", before.name, before.zone)];
        act(&mut state, Action::CastSpell(spell)).ok()?;
        for _ in 0..200 {
            let decision = advance_until_decision(&mut state);
            if state.engine.pending_cast.is_none() {
                let now = state.objects.get(spell);
                let back = now.zone == before.zone
                    && now.zone_change_count == before.zone_change_count + 2;
                return Some(back.then(|| steps.join(", ")));
            }
            let decision = SurfaceDecision::Decision(decision);
            let rows = legal_action_candidates_v1(&decision, &state).ok()?;
            let row = rng.next_u64() as usize % rows.len();
            let SurfaceAction::Action(action) = rows[row].surface_action.clone() else {
                return None;
            };
            steps.push(format!("{action:?}"));
            act(&mut state, action).ok()?;
        }
        None
    }

    /// Reports the casts of one part of the catalog, so it always fails.
    fn report_casts(part: usize) {
        let started = std::time::Instant::now();
        let mut rng = SplitMix64::seed(1532 + part as u64);
        let [mut tried, mut begun, mut panicked] = [0; 3];
        let mut taken_back = Vec::new();
        'casts: for _ in 0..200 {
            for card in (part..CARD_DEFS.len()).step_by(PARTS) {
                if started.elapsed().as_secs() >= 45 {
                    break 'casts;
                }
                if !CARD_DEFS[card].is_castable() {
                    continue;
                }
                let seed = rng.next_u64();
                tried += 1;
                match catch_unwind(AssertUnwindSafe(|| cast_once(card as u16, seed))) {
                    Ok(None) => {}
                    Ok(Some(back)) => {
                        begun += 1;
                        taken_back.extend(back);
                    }
                    Err(_) => panicked += 1,
                }
                if panicked == 20 || taken_back.len() == 20 {
                    break 'casts;
                }
            }
        }
        panic!(
            "part {part}: {tried} tries, {begun} casts begun, {panicked} panics, {} taken back\n{}",
            taken_back.len(),
            taken_back.join("\n")
        );
    }

    #[test]
    fn witness1532_casts_taken_back_part_0() {
        report_casts(0);
    }

    #[test]
    fn witness1532_casts_taken_back_part_1() {
        report_casts(1);
    }

    #[test]
    fn witness1532_casts_taken_back_part_2() {
        report_casts(2);
    }

    #[test]
    fn witness1532_casts_taken_back_part_3() {
        report_casts(3);
    }
}
