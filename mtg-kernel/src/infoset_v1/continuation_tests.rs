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

#[cfg(feature = "eternal-fixtures")]
#[path = "x_target_tests.rs"]
mod x_targets;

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
/// turns later. `Through` also answers every other choice, after it uses the
/// card of the given name. `PassTurn` passes until the other player's first main
/// phase. `Aim` chooses the card of the given name wherever a spell can be aimed
/// at it, and otherwise passes until the first main phase of the given player.
/// `Room` keeps the legend that is no copy, and stops where a player chooses the
/// next room of a dungeon. `Ward` passes until the stack is empty and answers
/// each payment on the way. Only Eternal builds have the cards for the last ten.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(super) enum Next {
    Priority,
    Payment,
    Retarget,
    Target,
    /// Casts Troublemaker Ouphe, pays for bargain with the one token, and
    /// passes until the stack is empty (Standard and Eternal builds).
    BargainToken,
    Settle,
    Turns(u32),
    KeepTargets,
    BoltToken,
    UntapLand,
    Through(Option<&'static str>),
    PassTurn,
    Aim(&'static str, PlayerId),
    Room,
    Ward {
        pay: bool,
    },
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
        Next::Ward { pay } => {
            for _ in 0..16 {
                if session.game_state().stack.is_empty() {
                    return;
                }
                answer(
                    session,
                    |a| match a {
                        Semantic::ChooseEffectBoolean { value, .. } => *value == pay,
                        a => matches!(a, Semantic::Pass { .. }),
                    },
                    at,
                );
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
        Next::BargainToken => {
            let state = session.game_state();
            let me = state.priority_player;
            let ouphe = card_id_by_name("Troublemaker Ouphe").unwrap();
            let ouphe = hand_card(state, me, ouphe);
            let battlefield = &state.players[me.index()].battlefield;
            let token = *battlefield
                .iter()
                .find(|&&id| state.objects.get(id).v4.is_token)
                .unwrap();
            answer(
                session,
                |a| matches!(a, Semantic::CastSpell { source, .. } if source.arena_id == ouphe.0),
                at,
            );
            answer(
                session,
                |a| {
                    matches!(
                        a,
                        Semantic::ChooseEffectOption {
                            option_index: 1,
                            ..
                        }
                    )
                },
                at,
            );
            // Nothing else can pay, so the session may choose the token itself.
            let paid = |session: &FastActorSessionV1| {
                let row = session.game_state().stack.last().unwrap();
                assert_eq!(row.source, ouphe, "{at}");
                row.v4.paid_cost_refs.first().map(|paid| paid.object)
            };
            if paid(session).is_none() {
                answer(
                    session,
                    |a| {
                        matches!(a, Semantic::ChooseCostTarget { candidate, .. }
                            if candidate.arena_id == token.0)
                    },
                    at,
                );
            }
            assert_eq!(paid(session), Some(token), "{at}");
            play(session, Next::Settle, at);
            let state = session.game_state();
            assert_eq!(state.objects.get(ouphe).zone, Zone::Battlefield, "{at}");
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
        Next::Room => {
            for _ in 0..16 {
                let menu = session
                    .diagnostic_current_action_semantics()
                    .unwrap_or_else(|| panic!("{at}: {:?}", session.current_response()));
                if matches!(menu[0], Semantic::ChooseEffectOption { .. }) {
                    return;
                }
                let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
                let state = session.game_state();
                let original = |a: &Semantic| {
                    let Semantic::ChooseLegendPermanent { keep, .. } = a else {
                        return false;
                    };
                    let id = ObjectId(keep.arena_id);
                    let own = crate::infoset_v1::projection::own_card_v1(state, id);
                    own == state.objects.get(id).card_def
                };
                let index = menu.iter().position(original).or(pass);
                let index = index.unwrap_or(menu.len() - 1) as u32;
                resume_with(session, index).unwrap_or_else(|error| panic!("{at}: {error}"));
            }
            panic!("{at}: no room was offered");
        }
        Next::Aim(name, player) => {
            let id = card_id_by_name(name).unwrap();
            let aimed = |a: &Semantic| match a {
                Semantic::ChooseTarget { target, .. }
                | Semantic::ChooseEffectTarget { target, .. } => match target {
                    TargetRefV1::Object { object } => object.card_db_id == id,
                    TargetRefV1::StackItem { source, .. } => source.card_db_id == id,
                    TargetRefV1::Player { .. } => false,
                },
                _ => false,
            };
            for _ in 0..64 {
                let state = session.game_state();
                let there = state.active_player == player
                    && state.step == crate::state::Step::Main1
                    && state.stack.is_empty();
                let menu = session
                    .diagnostic_current_action_semantics()
                    .unwrap_or_else(|| panic!("{at}: {:?}", session.current_response()));
                let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
                if there && pass.is_some() {
                    return;
                }
                let index = menu.iter().position(aimed).or(pass);
                let index = index.unwrap_or(menu.len() - 1) as u32;
                resume_with(session, index).unwrap_or_else(|error| panic!("{at}: {error}"));
            }
            panic!("{at}: the turn of {player:?} never came");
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
/// life total, the names on each battlefield, in each graveyard and in exile,
/// the monarch, and who has the initiative.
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
    let mut exile = names(&state.exile);
    exile.sort_unstable();
    seen.push(exile);
    let designations = [state.monarch, state.initiative];
    seen.push(designations.map(|player| format!("{player:?}")).to_vec());
    seen
}

/// Both games have the same [`public_outcome`] after `next`. If they stopped in
/// the same step of the same turn, each hand and library has the same size too.
/// A pass can be forced or not with the hidden cards, so elsewhere one game may
/// be further on and have drawn for a later turn. After `Aim` that can't be: the
/// player always has a land to play there.
fn assert_same_outcome(next: Next, game: &GameState, original: &GameState, at: &str) {
    assert_eq!(public_outcome(game), public_outcome(original), "{at}");
    let stop = |state: &GameState| (turns_begun(state), state.step);
    if matches!(next, Next::Aim(..)) || stop(game) == stop(original) {
        let counts = |state: &GameState| {
            let players = state.players.iter();
            let counts = players.map(|player| [player.hand.len(), player.library.len()]);
            counts.collect::<Vec<_>>()
        };
        assert_eq!(counts(game), counts(original), "{at}: hands and libraries");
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
    check_exports(native, lists, label, next, |_, viewer| {
        viewers.contains(&viewer)
    });
}

/// As [`check`], for the exports that `wanted` picks by mode and viewer.
pub(super) fn check_exports(
    native: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    next: Next,
    wanted: impl Fn(&str, PlayerId) -> bool,
) {
    check_exports_and(native, lists, label, next, wanted, |_, _| {});
}

/// As [`check_exports`]. `after` also checks the game itself and each loaded
/// and each renumbered export, where `next` ends.
fn check_exports_and(
    native: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    next: Next,
    wanted: impl Fn(&str, PlayerId) -> bool,
    after: impl Fn(&mut FastActorSessionV1, &str),
) {
    let template = import_template();
    let mut original =
        FastActorSessionV1::import_infoset_with_surface_v1(&template, native.clone(), 0, None);
    play(&mut original, next, label);
    after(&mut original, label);
    #[cfg(feature = "eternal-fixtures")]
    let mut renumbered = [false; 2];
    for (mode, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            if !wanted(mode, viewer) {
                continue;
            }
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(native, viewer, lists))
                .unwrap_or_else(|e| panic!("{at}: {e:?}"));
            // Package the engine decision before the payer opens a private
            // surface reshape, as in reckless_impulse_optional_cost_offer_exports_and_resumes.
            let payload = PayloadV1::new(&out, &template, viewer, 0).expect("fresh surface");
            let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
            let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
            play(&mut imported, next, &at);
            assert_same_outcome(next, imported.game_state(), original.game_state(), &at);
            after(&mut imported, &at);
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
            // canonical game after each viewer's first export, with all
            // archived references.
            #[cfg(feature = "eternal-fixtures")]
            if !std::mem::replace(&mut renumbered[viewer.index()], true) {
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
                    let at = format!("{at}, B21 {seed}");
                    play(&mut session, next, &at);
                    assert_same_outcome(next, session.game_state(), original.game_state(), &at);
                    after(&mut session, &at);
                }
            }
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
#[path = "face_down_land_cost_tests.rs"]
mod face_down_land_cost_tests;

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

/// A decision that separates two departures from the caster's hand.
#[cfg(feature = "eternal-fixtures")]
fn cast_mark(state: &mut GameState, me: PlayerId, spell: ObjectId) -> [(usize, usize); 1] {
    let decision = advance_until_decision(state);
    assert!(matches!(
        decision,
        Decision::CastSpellOrPass { player, castable_spells, .. }
            if player == me && castable_spells.contains(&spell)
    ));
    [(
        state.engine.event_history.len(),
        state.observation_journal.notes().len(),
    )]
}

#[cfg(feature = "eternal-fixtures")]
#[path = "producer_receipt_tests.rs"]
mod producer_receipts;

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
        // The opponent keeps a response, so that their passes aren't forced.
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        advance_until_decision(&mut state);
        // The menu lists what can pay, so the token must still be known here.
        // The imported game casts the Ouphe from its own menu and pays too.
        check(&state, &lists, "the token waits", Next::Priority);
        check(&state, &lists, "the token pays", Next::BargainToken);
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
        act(&mut state, Action::Pass).unwrap();
        advance_until_decision(&mut state);
        assert_eq!(state.priority_player, me.opponent());
        assert_eq!(state.stack.len(), 1);
        check(&state, &lists, "the Ouphe resolves", Next::Priority);
    }
}

/// Resolves the stack and chooses `target` once.
#[cfg(feature = "standard-magezero-fixtures")]
fn resolve_choosing(state: &mut GameState, target: Option<ObjectId>) {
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
}

/// `me`'s Monastery Swiftspear is a copy of the opponent's creature `original`
/// through Assimilation Aegis, and Troublemaker Ouphe is in `me`'s hand.
#[cfg(feature = "standard-magezero-fixtures")]
fn swiftspear_copies(me: PlayerId, original: &str) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let id = |name: &str| card_id_by_name(name).unwrap();
    let mut lists = [Vec::new(), Vec::new()];
    lists[me.index()] = [
        "Assimilation Aegis",
        "Monastery Swiftspear",
        "Troublemaker Ouphe",
    ]
    .map(id)
    .to_vec();
    lists[me.opponent().index()] = [original, "Lightning Bolt", "Burst Lightning"]
        .map(id)
        .to_vec();
    let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
    let swiftspear = hand_card(&state, me, id("Monastery Swiftspear"));
    let theirs = hand_card(&state, me.opponent(), id(original));
    let aegis = hand_card(&state, me, id("Assimilation Aegis"));
    for creature in [swiftspear, theirs] {
        let entry = ProposedEvent::zone_change(creature, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
    }
    resolve_choosing(&mut state, None);
    let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 1)];
    float(&mut state, me, &mana);
    act(&mut state, Action::CastSpell(aegis)).unwrap();
    resolve_choosing(&mut state, Some(theirs));
    float(&mut state, me, &[(ManaColor::C, 2)]);
    act(&mut state, Action::ActivateAbility(aegis, 0)).unwrap();
    resolve_choosing(&mut state, Some(swiftspear));
    let copied = state.objects.get(swiftspear).card_def;
    assert_eq!(copied, id(original));
    (state, lists, swiftspear)
}

/// `me` has the mana for Troublemaker Ouphe and the opponent keeps a response,
/// so that no pass is forced.
#[cfg(feature = "standard-magezero-fixtures")]
fn ready_for_the_ouphe(state: &mut GameState, me: PlayerId) {
    float(state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    float(state, me.opponent(), &[(ManaColor::R, 1)]);
    advance_until_decision(state);
}

/// `me` casts Troublemaker Ouphe and sacrifices `paid` for its bargain. The
/// game doesn't ask if nothing else can pay.
#[cfg(feature = "standard-magezero-fixtures")]
fn bargain_with(state: &mut GameState, me: PlayerId, paid: ObjectId) {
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
    assert_eq!(state.objects.get(paid).zone, Zone::Graveyard);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].v4.paid_cost_refs[0].object, paid);
}

/// Whether the game stops before the stack is empty.
#[cfg(feature = "standard-magezero-fixtures")]
fn stops_while_it_resolves(mut game: GameState) -> bool {
    loop {
        let action = match advance_until_decision(&mut game) {
            Decision::Halted { .. } => return true,
            Decision::CastSpellOrPass { .. } if game.stack.is_empty() => return false,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            // The Ouphe exiles what the opponent has.
            Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
            // Casualty's copy, and a counter that asks for mana.
            Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
            other => panic!("unexpected decision: {other:?}"),
        };
        if act(&mut game, action).is_err() {
            return true;
        }
    }
}

/// #1664: `me`'s Monastery Swiftspear died as a copy of Enduring Innocence
/// and came back as an enchantment. Returns the game before and after `me`
/// sacrifices it for Troublemaker Ouphe's bargain, and the card.
#[cfg(feature = "standard-magezero-fixtures")]
fn enduring_bargain(me: PlayerId) -> ([GameState; 2], [Vec<u16>; 2], ObjectId) {
    let (mut state, lists, swiftspear) = swiftspear_copies(me, "Enduring Innocence");
    let death = ProposedEvent::zone_change(swiftspear, Zone::Graveyard);
    propose_and_commit(&mut state, death);
    resolve_choosing(&mut state, None);
    let live = state.objects.get(swiftspear);
    assert_eq!(live.zone, Zone::Battlefield);
    assert!(live.v4.enduring_enchantment_v1);
    ready_for_the_ouphe(&mut state, me);
    let before = state.clone();
    bargain_with(&mut state, me, swiftspear);
    ([before, state], lists, swiftspear)
}

/// The same card can come back by another effect, while the copied trigger
/// waits. It is a creature again, and its way is the same in the history. `me`
/// has sacrificed it and pays for bargain with Assimilation Aegis. A save that
/// names the Swiftspear as the payment stops. If it came back as an enchantment,
/// it could have paid. The eternal catalog asks for no proof.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1664_a_save_cannot_pay_bargain_with_a_creature_that_came_back_as_itself() {
    for me in [PlayerId::P0, PlayerId::P1] {
        for as_itself in [false, true] {
            let (mut state, _, swiftspear) = swiftspear_copies(me, "Enduring Innocence");
            let go = |state: &mut GameState, zone: Zone| {
                propose_and_commit(state, ProposedEvent::zone_change(swiftspear, zone));
                assert_eq!(state.objects.get(swiftspear).zone, zone);
            };
            go(&mut state, Zone::Graveyard);
            advance_until_decision(&mut state);
            assert_eq!(state.stack.len(), 1);
            if as_itself {
                go(&mut state, Zone::Battlefield);
            }
            resolve_choosing(&mut state, None);
            let live = state.objects.get(swiftspear);
            assert_eq!(live.zone, Zone::Battlefield);
            assert_eq!(live.v4.enduring_enchantment_v1, !as_itself);
            crate::event::log_sacrifice(&mut state, swiftspear);
            go(&mut state, Zone::Graveyard);
            resolve_choosing(&mut state, None);
            ready_for_the_ouphe(&mut state, me);
            let aegis = card_id_by_name("Assimilation Aegis").unwrap();
            let battlefield = &state.players[me.index()].battlefield;
            let aegis = battlefield
                .iter()
                .copied()
                .find(|&id| state.objects.get(id).card_def == aegis)
                .unwrap();
            bargain_with(&mut state, me, aegis);
            assert!(!stops_while_it_resolves(state.clone()));

            let mut claimed: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            let live = claimed.objects.get(swiftspear);
            let (card_def, generation) = (live.card_def, live.zone_change_count);
            let paid = &mut claimed.stack[0].v4.paid_cost_refs[0];
            paid.object = swiftspear;
            paid.card_def = card_def;
            paid.zone_change_count = generation;
            let expected = as_itself && !cfg!(feature = "eternal-fixtures");
            let stops = stops_while_it_resolves(claimed);
            assert_eq!(stops, expected, "{me:?}, as itself: {as_itself}");
        }
    }
}

/// An animated Mishra's Foundry and a Swiftspear that is a copy of Yotian
/// Frontliner are artifacts only until they leave (#1621). An export keeps what
/// shows that, so the Ouphe they paid for resolves there too. Version 1 can't
/// export a game with a copy.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1621_a_payment_that_was_an_artifact_for_a_time_exports_and_resumes() {
    let id = |name: &str| card_id_by_name(name).unwrap();
    for me in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists, swiftspear) = swiftspear_copies(me, "Yotian Frontliner");
        ready_for_the_ouphe(&mut state, me);
        bargain_with(&mut state, me, swiftspear);
        assert_eq!(
            state.objects.get(swiftspear).card_def,
            id("Monastery Swiftspear")
        );
        check_exports(&state, &lists, "a copy paid", Next::Priority, |mode, _| {
            mode != "v1"
        });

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
        float(&mut state, me, &[(ManaColor::C, 2)]);
        advance_until_decision(&mut state);
        act(&mut state, Action::ActivateAbility(foundry, 0)).unwrap();
        resolve_choosing(&mut state, None);
        ready_for_the_ouphe(&mut state, me);
        bargain_with(&mut state, me, foundry);
        check(&state, &lists, "an animated land paid", Next::Priority);
    }
}

/// The trigger of a copy waits after the copy has left. An ability that targets
/// it knows it by the card it copied, and the stack row by the card itself. The
/// network's input takes both for the same one in every build (#1604).
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1604_a_departed_copys_trigger_matches_its_own_stack_row() {
    use crate::flat_policy_v6::stack_targets_v1 as stack_targets;
    for me in [PlayerId::P0, PlayerId::P1] {
        let (mut state, _, swiftspear) = swiftspear_copies(me, "Enduring Innocence");
        let death = ProposedEvent::zone_change(swiftspear, Zone::Graveyard);
        propose_and_commit(&mut state, death);
        advance_until_decision(&mut state);
        let [row] = state.stack.as_slice() else {
            panic!("only the trigger waits: {:?}", state.stack);
        };
        let row = row.v4.stack_item_id;
        let target = crate::rl::stack_item_target_ref(&state, row).unwrap();
        let TargetRefV1::StackItem { source, .. } = &target else {
            panic!("expected the trigger: {target:?}");
        };
        let public = stack_targets::public_stack_source_v1(&state, 0).unwrap();
        let id = |name: &str| card_id_by_name(name).unwrap();
        assert_eq!(source.card_db_id, id("Enduring Innocence"));
        assert_eq!(public.card_db_id, id("Monastery Swiftspear"));
        let target_row = Target::StackItem(row);
        assert!(stack_targets::stack_item_row_matches_v1(
            &state, &target, target_row
        ));
        // A card that it never copied is still another source.
        let mut other = public.clone();
        other.card_db_id = id("Troublemaker Ouphe");
        assert!(!stack_targets::same_incarnation_v1(&state, &other, &public));
    }
}

/// The paid Ouphe resolves in the game itself, in a saved copy and in every
/// export mode that supports the game.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1664_a_returned_enchantment_paid_for_bargain_exports_and_resumes() {
    // An Assimilation Aegis copy leaves a record that version 1 can't export,
    // also after the copy has ended (#1560). The other modes export and resume
    // both games.
    const UNSUPPORTED: [&str; 1] = ["v1"];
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
        let ([mut waiting, _], _, card) = enduring_bargain(me);
        // It lost its abilities in another stay, which proves nothing here. An
        // edit below names the stay as the copy. A new row would also move the
        // saved position of the Ouphe's cast.
        let copy_stay = waiting.objects.get(card).zone_change_count - 2;
        let lost = waiting.engine.event_history.len();
        let other_stay = CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
            object: card,
            zone_change_count: copy_stay + 1,
        };
        waiting.engine.event_history.push(other_stay).unwrap();
        bargain_with(&mut waiting, me, card);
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
                let CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                    zone_change_count,
                    ..
                } = &mut rows(game)[lost]
                else {
                    unreachable!()
                };
                *zone_change_count = copy_stay;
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

#[cfg(feature = "eternal-fixtures")]
#[path = "face_down_sacrifice_tests.rs"]
mod face_down_sacrifice_tests;

#[cfg(feature = "eternal-fixtures")]
#[path = "land_side_sacrifice_tests.rs"]
mod land_side_sacrifice_tests;

#[cfg(feature = "eternal-fixtures")]
#[path = "uncast_metamorph_tests.rs"]
mod uncast_metamorph;

#[cfg(feature = "eternal-fixtures")]
#[path = "copy_question_tests.rs"]
mod copy_question;

#[cfg(feature = "eternal-fixtures")]
#[path = "land_side_departure_tests.rs"]
mod land_side_departure_tests;

/// Copies and tokens whose original has moved on, or that are gone
/// themselves, and a ward whose grantor is gone.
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

    /// `me` exiles Hexing Squelcher while the ward it gave Llanowar Elves
    /// waits above a Lightning Bolt. The ward doesn't need Squelcher any more
    /// (113.7a), so every export plays on to its payment, for both viewers.
    #[test]
    fn issue1604_a_ward_that_outlived_its_grantor_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(
                me,
                &["Lightning Bolt", "Swords to Plowshares", "Island"],
                &["Hexing Squelcher", "Llanowar Elves", "Counterspell"],
            );
            let [squelcher, elves] = ["Hexing Squelcher", "Llanowar Elves"].map(|name| {
                let card = hand_card(&state, opponent, card_id_by_name(name).unwrap());
                put(&mut state, card, Zone::Battlefield);
                advance_until_decision(&mut state);
                card
            });
            // The opponent keeps a response, so that no pass is forced.
            float(&mut state, opponent, &[(ManaColor::U, 2)]);
            let red = [(ManaColor::R, 1)];
            let aim = Target::Object(elves);
            let bolt = cast(&mut state, me, "Lightning Bolt", &red, aim);
            let white = [(ManaColor::W, 1)];
            let aim = Target::Object(squelcher);
            cast(&mut state, me, "Swords to Plowshares", &white, aim);
            // Squelcher's own ward asks first, and `me` pays.
            pass(&mut state, 2);
            act(&mut state, Action::ChooseEffectBoolean(true)).unwrap();
            pass(&mut state, 2);
            assert_eq!(state.objects.get(squelcher).zone, Zone::Exile);
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [bolt, elves]);
            assert_eq!(state.players[me.index()].life, 18);
            for (pay, zone, life) in [(true, Zone::Graveyard, 16), (false, Zone::Battlefield, 18)] {
                let label = format!("ward without Squelcher, {me:?}, pay {pay}");
                check(&state, &lists, &label, Next::Ward { pay });
                // The same answers in the game itself.
                let mut state = state.clone();
                pass(&mut state, 2);
                act(&mut state, Action::ChooseEffectBoolean(pay)).unwrap();
                pass_until_stack_empty(&mut state);
                assert_eq!(state.objects.get(elves).zone, zone, "{label}");
                assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard, "{label}");
                assert_eq!(state.players[me.index()].life, life, "{label}");
                check(&state, &lists, &label, Next::Priority);
            }
        }
    }

    /// `actor` aims `changer` at `spell` and turns it to the other player.
    fn turn(state: &mut GameState, actor: PlayerId, changer: &str, spell: ObjectId) {
        let generic = if changer == "Commandeer" { 5 } else { 3 };
        let mana = [(ManaColor::U, 2), (ManaColor::C, generic)];
        cast(state, actor, changer, &mana, Target::Object(spell));
        pass(state, 2);
        let face = Target::Player(actor.opponent());
        act(state, Action::ChooseEffectTarget(face)).unwrap();
        advance_until_decision(state);
        let row = state.stack.iter().find(|row| row.source == spell);
        assert_eq!(row.unwrap().targets, [face]);
    }

    /// `payer` is asked for {2} next. Every export plays on to that question
    /// and past it, for both viewers, as the game itself does. Lightning Bolt
    /// hits `face` if they pay.
    fn check_two_mana(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        payer: PlayerId,
        face: PlayerId,
        label: &str,
    ) {
        for pay in [true, false] {
            let label = format!("{label}, pay {pay}");
            check(state, lists, &label, Next::Ward { pay });
            let mut state = state.clone();
            pass(&mut state, 2);
            let decision = advance_until_decision(&mut state);
            assert!(
                matches!(decision, Decision::ChooseEffectBoolean { player, .. } if player == payer),
                "{label}: {decision:?}"
            );
            act(&mut state, Action::ChooseEffectBoolean(pay)).unwrap();
            pass_until_stack_empty(&mut state);
            let life = state.players[face.index()].life;
            assert_eq!(life, if pay { 17 } else { 20 }, "{label}");
        }
    }

    /// The ward of Patchwork Automaton waits above `me`'s Lightning Bolt, which
    /// Misdirection or Commandeer then turns to a player. `me` is asked to pay.
    #[test]
    fn issue1346_a_ward_whose_spell_was_changed_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for changer in ["Misdirection", "Commandeer"] {
                let opponent = me.opponent();
                let (mut state, lists) = game(
                    me,
                    &["Lightning Bolt", "Misdirection", "Island"],
                    &["Patchwork Automaton", "Commandeer", "Counterspell"],
                );
                let automaton = card_id_by_name("Patchwork Automaton").unwrap();
                let automaton = hand_card(&state, opponent, automaton);
                put(&mut state, automaton, Zone::Battlefield);
                advance_until_decision(&mut state);
                // The opponent keeps a response, so that no pass is forced.
                let response = [(ManaColor::U, 2)];
                float(&mut state, opponent, &response);
                let red = [(ManaColor::R, 1)];
                let aim = Target::Object(automaton);
                let bolt = cast(&mut state, me, "Lightning Bolt", &red, aim);
                let actor = if changer == "Commandeer" {
                    pass(&mut state, 1);
                    opponent
                } else {
                    me
                };
                turn(&mut state, actor, changer, bolt);
                let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
                assert_eq!(waiting, [bolt, automaton]);
                float(&mut state, opponent, &response);
                float(&mut state, me, &[(ManaColor::C, 2)]);
                let label = format!("ward, {changer}, {me:?}");
                check_two_mana(&state, &lists, me, actor.opponent(), &label);
            }
        }
    }

    /// The opponent aims Spell Pierce at `me`'s Lightning Bolt and then takes
    /// the Bolt with Commandeer, so they are asked to pay for it.
    #[test]
    fn issue1346_a_commandeered_spell_that_must_be_paid_for_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(
                me,
                &["Lightning Bolt", "Mountain", "Island"],
                &["Spell Pierce", "Commandeer", "Counterspell"],
            );
            let red = [(ManaColor::R, 1)];
            let aim = Target::Player(opponent);
            let bolt = cast(&mut state, me, "Lightning Bolt", &red, aim);
            pass(&mut state, 1);
            let blue = [(ManaColor::U, 1)];
            let aim = Target::Object(bolt);
            let pierce = cast(&mut state, opponent, "Spell Pierce", &blue, aim);
            turn(&mut state, opponent, "Commandeer", bolt);
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [bolt, pierce]);
            // {2} for Spell Pierce and a response.
            let mana = [(ManaColor::U, 2), (ManaColor::C, 2)];
            float(&mut state, opponent, &mana);
            let label = format!("Spell Pierce, {me:?}");
            check_two_mana(&state, &lists, opponent, me, &label);
        }
    }

    /// Squelcher goes into its owner's library, and the hidden cards are dealt
    /// again as a search does. The ward is still accepted, and the player who
    /// searches sees the same position whatever was dealt.
    #[test]
    fn issue1604_a_ward_survives_a_new_deal_of_the_hidden_cards() {
        use crate::kernel_native_search_opponent_v1::redeterminize_hidden_zones_v1;
        use crate::policy_surface_v5::PolicySurfaceV5;
        let seen = |state: &GameState, viewer: PlayerId| {
            let mut state = state.clone();
            let mut surface = PolicySurfaceV5::new();
            let decision = surface.next_decision(&mut state).unwrap();
            assert_eq!(decision.actor(&state), Some(viewer));
            crate::rl::observe_policy_v8(&state, &surface, viewer, 0, 0, 0, 1).unwrap()
        };
        let printing = card_id_by_name("Hexing Squelcher").unwrap();
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let theirs = [
                "Hexing Squelcher",
                "Llanowar Elves",
                "Counterspell",
                "Island",
                "Island",
            ];
            let mine = ["Lightning Bolt", "Swords to Plowshares", "Island"];
            let (mut state, _) = game(me, &mine, &theirs);
            let [squelcher, elves] = ["Hexing Squelcher", "Llanowar Elves"].map(|name| {
                let card = hand_card(&state, opponent, card_id_by_name(name).unwrap());
                put(&mut state, card, Zone::Battlefield);
                advance_until_decision(&mut state);
                card
            });
            let red = [(ManaColor::R, 1)];
            let aim = Target::Object(elves);
            cast(&mut state, me, "Lightning Bolt", &red, aim);
            put(&mut state, squelcher, Zone::Library);
            float(&mut state, me, &[(ManaColor::W, 1)]);
            float(&mut state, opponent, &[(ManaColor::U, 2)]);
            for viewer in [me, opponent] {
                let mut state = state.clone();
                if viewer == opponent {
                    pass(&mut state, 1);
                }
                let view = seen(&state, viewer);
                assert_eq!(view.extensions.queued_ward_life_payments.len(), 1);
                let mut moved = 0;
                for seed in 0..8 {
                    let at = format!("{me:?}, seen by {viewer:?}, seed {seed}");
                    let mut dealt = state.clone();
                    redeterminize_hidden_zones_v1(&mut dealt, viewer, seed).unwrap();
                    moved += usize::from(dealt.objects.get(squelcher).card_def != printing);
                    assert_eq!(seen(&dealt, viewer), view, "{at}");
                    pass(&mut dealt, if viewer == me { 2 } else { 1 });
                    act(&mut dealt, Action::ChooseEffectBoolean(true)).unwrap();
                    pass_until_stack_empty(&mut dealt);
                    assert_eq!(dealt.objects.get(elves).zone, Zone::Graveyard, "{at}");
                    assert_eq!(dealt.players[me.index()].life, 18, "{at}");
                }
                assert!(moved > 0, "no deal gave Squelcher's place to another card");
            }
        }
    }

    /// The same with Squelcher back in its owner's hand. The export deals that
    /// hand again from the decklist, and still plays on to the payment.
    #[test]
    fn issue1604_a_ward_exports_after_its_grantor_went_to_a_hand() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(
                me,
                &["Lightning Bolt", "Swords to Plowshares", "Island"],
                &["Hexing Squelcher", "Llanowar Elves", "Counterspell"],
            );
            let [squelcher, elves] = ["Hexing Squelcher", "Llanowar Elves"].map(|name| {
                let card = hand_card(&state, opponent, card_id_by_name(name).unwrap());
                put(&mut state, card, Zone::Battlefield);
                advance_until_decision(&mut state);
                card
            });
            let red = [(ManaColor::R, 1)];
            let aim = Target::Object(elves);
            let bolt = cast(&mut state, me, "Lightning Bolt", &red, aim);
            put(&mut state, squelcher, Zone::Hand);
            // Both players keep a response, so that no pass is forced.
            float(&mut state, me, &[(ManaColor::W, 1)]);
            float(&mut state, opponent, &[(ManaColor::U, 2)]);
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [bolt, elves]);
            for pay in [true, false] {
                let label = format!("Squelcher in hand, {me:?}, pay {pay}");
                check(&state, &lists, &label, Next::Ward { pay });
            }
        }
    }

    /// The opponent aims `spell`, which costs `mana`, at `me`'s Sage token, and
    /// the ward that Hexing Squelcher gives the token waits above it: the game,
    /// the decklists, the original Sage, its token and the spell. The opponent
    /// has priority, and `me` holds Swords to Plowshares.
    fn warded_sage_token(
        me: PlayerId,
        spell: &str,
        mana: &[(ManaColor, u8)],
    ) -> (GameState, [Vec<u16>; 2], [ObjectId; 3]) {
        let opponent = me.opponent();
        let swords = "Swords to Plowshares";
        let (mut state, lists) = game(
            me,
            &["Lightning Bolt", SAGE, "Hexing Squelcher", swords],
            &[spell, "Counterspell", swords],
        );
        propose_and_commit(&mut state, ProposedEvent::draw(me));
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        let squelcher = hand_card(&state, me, card_id_by_name("Hexing Squelcher").unwrap());
        let sage = hand_card(&state, me, card_id_by_name(SAGE).unwrap());
        cast_sage_until_its_token_enters(&mut state, me, sage);
        pass_until_stack_empty(&mut state);
        let token = sage_token(&state);
        put(&mut state, squelcher, Zone::Battlefield);
        advance_until_decision(&mut state);
        pass(&mut state, 1);
        let aim = Target::Object(token);
        let spell = cast(&mut state, opponent, spell, mana, aim);
        // The smallest X that is allowed.
        if let Decision::ChooseEffectOption { .. } = advance_until_decision(&mut state) {
            act(&mut state, Action::ChooseEffectOption(0)).unwrap();
            advance_until_decision(&mut state);
        }
        // The opponent keeps a response, so that no pass is forced later.
        float(&mut state, opponent, &[(ManaColor::W, 1)]);
        let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
        assert_eq!(waiting, [spell, token]);
        (state, lists, [sage, token, spell])
    }

    /// `me` answers with Swords to Plowshares and exiles the token. The
    /// opponent's spell and the ward still wait, and `me` has priority.
    fn exile_warded_token(state: &mut GameState, me: PlayerId, token: ObjectId) {
        pass(state, 1);
        let white = [(ManaColor::W, 1)];
        let aim = Target::Object(token);
        cast(state, me, "Swords to Plowshares", &white, aim);
        pass(state, 2);
        assert_eq!(state.objects.get(token).zone, Zone::Exile);
        assert!(ceased_copy_v1(state, token));
        assert_eq!(state.stack.len(), 2, "the spell and the ward");
    }

    /// Exports play on to the ward's payment, also after the token left. If the
    /// Bolt was countered, the ward asks for nothing.
    #[test]
    fn issue1696_the_ward_of_a_sage_token_exports_and_resumes() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let red = [(ManaColor::R, 1)];
            let (state, lists, [_, token, bolt]) = warded_sage_token(me, "Lightning Bolt", &red);

            let mut countered = state.clone();
            let blue = [(ManaColor::U, 2)];
            let aim = Target::Object(bolt);
            cast(&mut countered, opponent, "Counterspell", &blue, aim);
            pass(&mut countered, 2);
            assert_eq!(countered.objects.get(bolt).zone, Zone::Graveyard);
            assert_eq!(countered.stack.len(), 1, "the ward");
            let label = format!("the Bolt is gone, {me:?}");
            check(&countered, &lists, &label, Next::Settle);

            let mut left = state.clone();
            exile_warded_token(&mut left, me, token);
            for (at, state) in [("in play", &state), ("gone", &left)] {
                for pay in [true, false] {
                    let label = format!("token {at}, {me:?}, pay {pay}");
                    check(state, &lists, &label, Next::Ward { pay });
                    // The same answers in the game itself.
                    let mut state = state.clone();
                    let life = state.players[opponent.index()].life;
                    pass(&mut state, 2);
                    act(&mut state, Action::ChooseEffectBoolean(pay)).unwrap();
                    pass_until_stack_empty(&mut state);
                    let paid = life - state.players[opponent.index()].life;
                    assert_eq!(paid, if pay { 2 } else { 0 }, "{label}");
                    let survives = at == "in play" && !pay;
                    let in_play = &state.players[me.index()].battlefield;
                    assert_eq!(in_play.contains(&token), survives, "{label}");
                    assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard, "{label}");
                }
            }
        }
    }

    /// The token is exiled first, and then the opponent counters their own
    /// Bolt. The ward resolves without a payment, because the Bolt's targeting
    /// event still shows the token. Exports from before and after the Bolt
    /// left keep that event. Once the original Sage is in a hand, an export
    /// can't show where the token came from and is refused.
    #[test]
    fn issue1696_a_sage_wards_export_outlives_the_token_and_the_spell() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let red = [(ManaColor::R, 1)];
            let (mut state, lists, [sage, token, bolt]) =
                warded_sage_token(me, "Lightning Bolt", &red);
            exile_warded_token(&mut state, me, token);
            pass(&mut state, 1);
            let blue = [(ManaColor::U, 2)];
            let aim = Target::Object(bolt);
            cast(&mut state, opponent, "Counterspell", &blue, aim);
            let label = format!("the token is gone and the Bolt is next, {me:?}");
            check(&state, &lists, &label, Next::Settle);

            pass(&mut state, 2);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [token], "the ward");
            let label = format!("the token and the Bolt are gone, {me:?}");
            check(&state, &lists, &label, Next::Settle);

            let mut hidden = state.clone();
            put(&mut hidden, sage, Zone::Hand);
            // With no decision between them, the token's and the card's moves
            // off the battlefield alone would refuse the export.
            let marks = every_event_marks(&hidden, hidden.observation_journal.notes());
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, {me:?}, {viewer:?}");
                    let mut input = token_input(&hidden, viewer, &lists);
                    input.marks = Some(&marks);
                    let Err(ExportErrorV1::Refused { detail, .. }) = export(&input) else {
                        panic!("{at}: the original Sage is in a hand");
                    };
                    // `me` knows that card, but its cast is no longer shown,
                    // so nothing proves where the token came from.
                    let lost = "the export's stack continuation does not authenticate: \
                                resolved permanent spell copy lost its exact ancestry";
                    assert!(viewer != me || detail == lost, "{at}: {detail}");
                }
            }

            let life = state.players[opponent.index()].life;
            pass_until_stack_empty(&mut state);
            assert_eq!(state.players[opponent.index()].life, life, "{me:?}");
            let label = format!("the ward is gone too, {me:?}");
            check(&state, &lists, &label, Next::Priority);
            // An export can still list the exiled token, but it no longer says
            // which spell the token was copied from.
            copies_are_gone(&state, &lists, &[], &label);
        }
    }

    /// Dominate aims at the token, the token is exiled in response, and the
    /// ward is paid. Dominate still waits. The game then looks for the event
    /// in which Dominate targeted the token, and stops without it. Exports
    /// from before and after the payment keep that event, so Dominate fails to
    /// resolve, because its only target is illegal (608.2b).
    #[test]
    fn issue1696_a_spell_outlives_the_sage_token_and_its_paid_ward() {
        let reload = |state: &GameState| -> GameState {
            let saved = serde_json::to_vec(state).unwrap();
            let mut reloaded: GameState = serde_json::from_slice(&saved).unwrap();
            // The players' observations aren't part of a save, and an export
            // needs them.
            reloaded.observation_journal = state.observation_journal.clone();
            reloaded.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
            reloaded
        };
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let mana = [(ManaColor::U, 2), (ManaColor::C, 4)];
            let (mut state, lists, [_, token, dominate]) = warded_sage_token(me, "Dominate", &mana);
            assert_eq!(state.stack[0].v4.x_value, 3);
            exile_warded_token(&mut state, me, token);
            for pay in [true, false] {
                let label = format!("Dominate and the ward wait, {me:?}, pay {pay}");
                check(&state, &lists, &label, Next::Ward { pay });
            }

            let life = state.players[opponent.index()].life - 2;
            for mut state in [reload(&state), state] {
                pass(&mut state, 2);
                act(&mut state, Action::ChooseEffectBoolean(true)).unwrap();
                advance_until_decision(&mut state);
                let waiting: Vec<ObjectId> = state.stack.iter().map(|row| row.source).collect();
                assert_eq!(waiting, [dominate], "the ward was paid");
                let label = format!("only Dominate waits, {me:?}");
                check(&state, &lists, &label, Next::Settle);

                for mut state in [reload(&state), state] {
                    pass_until_stack_empty(&mut state);
                    let spell = state.objects.get(dominate);
                    assert_eq!(spell.zone, Zone::Graveyard, "{label}");
                    assert_eq!(state.players[opponent.index()].life, life, "{label}");
                    for player in &state.players {
                        assert!(!player.battlefield.contains(&token), "{label}");
                    }
                }
            }
        }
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
                let [game, original] = [&imported, &original].map(|played| played.game_state());
                assert_same_outcome(Next::Priority, game, original, &at);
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

    /// The opponent casts Lightning Bolt, and `me` answers with Make Disappear
    /// and the only creature there for casualty. Returns Make Disappear. Its
    /// casualty trigger waits above it.
    fn bolt_and_make_disappear(state: &mut GameState, me: PlayerId) -> ObjectId {
        let red = [(ManaColor::R, 1)];
        float(state, me, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        float(state, me.opponent(), &red);
        pass(state, 1);
        let face = Target::Player(me);
        let bolt = cast(state, me.opponent(), "Lightning Bolt", &red, face);
        // The opponent keeps a response, so that no pass is forced later.
        float(state, me.opponent(), &red);
        pass(state, 1);
        let counter = card_id_by_name("Make Disappear").unwrap();
        let counter = hand_card(state, me, counter);
        act(state, Action::CastSpell(counter)).unwrap();
        loop {
            let action = match advance_until_decision(state) {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(bolt)),
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected decision: {other:?}"),
            };
            act(state, action).unwrap();
        }
        assert_eq!(state.stack.len(), 3);
        counter
    }

    /// Names `me`'s `name` in the graveyard as the payment of the waiting spell,
    /// also in the trigger that copies the spell.
    fn claim_payment(state: &mut GameState, me: PlayerId, name: &str) {
        let def = card_id_by_name(name).unwrap();
        let graveyard = &state.players[me.index()].graveyard;
        let mut named = graveyard
            .iter()
            .copied()
            .filter(|&id| state.objects.get(id).card_def == def);
        let object = named.next().unwrap();
        assert!(named.next().is_none());
        let generation = state.objects.get(object).zone_change_count;
        let claim = |refs: &mut Vec<crate::state::PaidCostRefV4>| {
            for paid in refs {
                paid.object = object;
                paid.card_def = def;
                paid.zone_change_count = generation;
            }
        };
        for row in &mut state.stack {
            claim(&mut row.v4.paid_cost_refs);
            if let Some(crate::effect::EffectOp::CopySpellSnapshot { spell }) =
                &mut row.inline_effect
            {
                claim(&mut spell.v4.paid_cost_refs);
            }
        }
    }

    /// Birds of Paradise died earlier, and Llanowar Elves pay for casualty. A
    /// save that names an Island in the graveyard instead stops, in the game and
    /// in every export of it, whatever creature left before (#1621). One that
    /// names the Birds goes on: a creature card needs no other proof.
    #[test]
    fn issue1621_a_save_cannot_pay_casualty_with_a_land_that_was_no_creature() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists) = game(
                me,
                &[
                    "Llanowar Elves",
                    "Make Disappear",
                    "Island",
                    "Birds of Paradise",
                ],
                &["Lightning Bolt", "Burst Lightning", "Island"],
            );
            let id = |name| card_id_by_name(name).unwrap();
            let library = &state.players[me.index()].library;
            let birds = library
                .iter()
                .copied()
                .find(|&card| state.objects.get(card).card_def == id("Birds of Paradise"))
                .unwrap();
            put(&mut state, birds, Zone::Battlefield);
            put(&mut state, birds, Zone::Graveyard);
            let island = hand_card(&state, me, id("Island"));
            put(&mut state, island, Zone::Graveyard);
            let elves = hand_card(&state, me, id("Llanowar Elves"));
            put(&mut state, elves, Zone::Battlefield);
            bolt_and_make_disappear(&mut state, me);
            assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);

            let mut games = vec![("the game".to_string(), state.clone())];
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|e| panic!("{at}: {e:?}"));
                    games.push((at, out.state));
                }
            }
            for (at, game) in games {
                assert!(!stops_while_it_resolves(game.clone()), "{me:?}, {at}");
                for (name, expected) in [("Birds of Paradise", false), ("Island", true)] {
                    let mut claimed = game.clone();
                    claim_payment(&mut claimed, me, name);
                    let stops = stops_while_it_resolves(claimed);
                    assert_eq!(stops, expected, "{me:?}, {at}, {name}");
                }
            }
        }
    }

    /// A land that was a creature as it paid for casualty is accepted in an
    /// exported game too. Its last stats still name that land there, and they
    /// are what proves it.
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
            let counter = bolt_and_make_disappear(&mut state, me);
            assert_eq!(state.objects.get(foundry).zone, Zone::Graveyard);
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{mode}, {viewer:?}");
                    let mut game = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|e| panic!("{at}: {e:?}"))
                        .state;
                    let paid = game.stack[1].v4.paid_cost_refs[0];
                    let stats = game.creature_stats_lki_v1.iter_mut().flatten();
                    let mut stats = stats.filter(|stats| stats.source.object == paid.object);
                    let left = &mut stats.next().unwrap().source;
                    assert_eq!(left.zone_change_count + 1, paid.zone_change_count, "{at}");
                    assert!(stats.next().is_none(), "{at}");
                    left.zone_change_count += 1;
                    assert!(stops_while_it_resolves(game), "{at}");
                }
            }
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

    /// Such a game exported before #1692 was repaired too. It has to stay so.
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

    /// Such a game exported before #1692 was repaired too. It has to stay so.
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
    pub(super) fn check_returned(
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
    use super::copied_permanent::modes;
    use super::gone_tokens::{game, pass};
    use super::monarch_draw::check_returned;
    use super::*;
    use crate::eternal_cards_v1::owned_draws_v1::row_hashes::rebuild_v1;
    use crate::eternal_cards_v1::owned_draws_v1::{knowledge, JournalV1};
    use crate::flat_policy_v6::tests::action_coverage::{relabeled_state_v1, renumbering_v1};
    use crate::infoset_v1::export::{
        delayed_trigger_rows_v1, R1_DELAYED_TRIGGER_DETAIL, R1_SAME_NAME_BATCH_DETAIL,
        R1_SAME_NAME_HAND_DETAIL, R1_SAME_NAME_HAND_REVEAL_DETAIL, R2_DELAYED_TRIGGER_COPY_DETAIL,
    };
    use crate::state::{ObservationNoteKindV1 as Note, ObservationNoteV1, Step};
    use std::collections::BTreeMap;

    const KNOWLEDGE: &str = "Accumulated Knowledge";
    const PORTENT: &str = "Portent";
    const DENIAL: &str = "Arcane Denial";
    const STANDSTILL: &str = "Standstill";
    const ORNAMENT: &str = "Bonder's Ornament";
    const METAMORPH: &str = "Phyrexian Metamorph";
    const BOLT: &str = "Lightning Bolt";
    const INCINERATE: &str = "Incinerate";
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
        /// Version 1 has no rule for that and refuses.
        RefusedByV1,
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
        let mut target = target;
        loop {
            let action = match advance_until_decision(state) {
                Decision::CastSpellOrPass { .. } => break,
                Decision::ChooseCastMode { .. } => Action::ChooseCastMode(engine::CastMode::Normal),
                // Only Vision Charm has modes here: the third one.
                Decision::ChooseSpellMode { mode_count, .. } => {
                    Action::ChooseSpellMode(mode_count - 1)
                }
                Decision::ChooseTargets { .. } if target.is_some() => {
                    Action::ChooseTarget(target.take().unwrap())
                }
                other => panic!("{name}: {other:?}"),
            };
            act(state, action).unwrap();
        }
        assert_eq!(target, None, "{name}");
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
            shot.3 = Other::RefusedByV1;
        }
        (vec![waits, scheduled, again, trigger], lists)
    }

    /// Once the caster drew a card that Portent showed them, version 1 refuses
    /// their own view too: the history still names all three. The later versions
    /// keep a stand-in for each card that the viewer can't follow.
    #[test]
    fn issue1737_portent_exports_after_its_draw() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = portent_shots(me, 0);
            let mut state = shots.last().unwrap().1.clone();
            settle(&mut state);
            for viewer in [PlayerId::P0, PlayerId::P1] {
                assert_export_refused(
                    export_v1_default(&token_input(&state, viewer, &lists)),
                    RefusalCodeV1::R2,
                    "a EternalOwnedDrawV1 event names a hidden object",
                    &format!("{me:?}, v1, {viewer:?}"),
                );
            }
            let label = format!("{me:?}, drawn");
            check_exports(&state, &lists, &label, Next::Priority, |mode, _| {
                mode != "v1"
            });
        }
    }

    /// At the next upkeep the draw still belongs to Portent on the stack,
    /// even though the spell card is now in the graveyard. Either answer to
    /// the dredge question must work after loading either view.
    #[test]
    fn issue1737_portent_keeps_its_source_while_dredge_asks() {
        const LOAM: &str = "Life from the Loam";
        let template = import_template();
        for me in [PlayerId::P0, PlayerId::P1] {
            let mine = [
                PORTENT, LOAM, "Island", "Forest", "Forest", "Forest", "Island",
            ];
            let theirs = [BOLT, "Mountain", "Mountain", "Mountain", "Mountain"];
            let (mut state, lists) = game(me, &mine, &theirs);
            let loam = hand_card(&state, me, card_id_by_name(LOAM).unwrap());
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(loam, Zone::Graveyard),
            );
            let aim = Some(Target::Player(me));
            cast(&mut state, me, (PORTENT, 0), &[(ManaColor::U, 1)], aim);
            settle(&mut state);
            for _ in 0..64 {
                if state.eternal_owned_draw_progress_v1.is_some() {
                    break;
                }
                step(&mut state);
            }
            assert!(state.eternal_owned_draw_progress_v1.is_some());
            assert_eq!(state.step, Step::Upkeep);
            let check = |game: &GameState, at: &str| {
                let mut game = game.clone();
                let decision = advance_until_decision(&mut game);
                let Decision::ChooseEffectTargets {
                    legal_targets,
                    player,
                    ..
                } = &decision
                else {
                    panic!("{at}: {decision:?}");
                };
                assert_eq!(*player, me, "{at}");
                let [Target::Object(card)] = legal_targets.as_slice() else {
                    panic!("{at}: {legal_targets:?}");
                };
                assert_eq!(
                    game.objects.get(*card).card_def,
                    card_id_by_name(LOAM).unwrap()
                );
                let before = &game.players[me.index()];
                for dredge in [false, true] {
                    let mut played = game.clone();
                    let action = if dredge {
                        Action::ChooseEffectTarget(Target::Object(*card))
                    } else {
                        Action::FinishEffectSelection
                    };
                    act(&mut played, action).unwrap_or_else(|error| panic!("{at}: {error}"));
                    let next = advance_until_decision(&mut played);
                    assert!(
                        matches!(next, Decision::CastSpellOrPass { .. }),
                        "{at}: {next:?}"
                    );
                    let after = &played.players[me.index()];
                    let removed = if dredge { 3 } else { 1 };
                    assert_eq!(before.library.len(), after.library.len() + removed, "{at}");
                    assert_eq!(before.hand.len() + 1, after.hand.len(), "{at}");
                    assert_eq!(after.hand.contains(card), dredge, "{at}");
                }
            };
            check(&state, "original");
            for (mode, export) in &EXPORT_MODES[1..] {
                for viewer in [me, me.opponent()] {
                    let at = format!("{me:?}, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                    let loaded = payload
                        .import()
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                    check(loaded.game_state(), &at);
                }
            }
        }
    }

    fn denial_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            DENIAL, DENIAL, RETURNS, "Mountain", "Island", "Mountain", "Island",
        ];
        let theirs = [
            BOLT, BOLT, INCINERATE, "Island", "Mountain", "Island", "Mountain", "Island",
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
        // Not another Bolt: these exports get no decision marks, so the caster's
        // own view couldn't tell which of the two left their hand first.
        let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
        let aim = Some(Target::Player(me));
        cast(&mut state, me.opponent(), (INCINERATE, 0), &mana, aim);
        pass(&mut state, 1);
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
        (vec![waits], lists)
    }

    /// The row of a finished sacrifice holds a generation without its object.
    /// Version 1 refuses every later export for that.
    const SACRIFICE_DETAIL: &str =
        "generation field `departed_generation` under `SacrificeCompleted` pairs with no object";

    #[test]
    fn issue1691_version_1_refuses_standstill_after_its_sacrifice() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = standstill_shots(me, 0);
            let mut state = shots[0].1.clone();
            settle(&mut state);
            assert!(delayed_trigger_rows_v1(&state).unwrap().is_empty());
            for viewer in [PlayerId::P0, PlayerId::P1] {
                assert_export_refused(
                    export_v1_default(&token_input(&state, viewer, &lists)),
                    RefusalCodeV1::R2,
                    SACRIFICE_DETAIL,
                    &format!("{me:?}, {viewer:?}"),
                );
            }
        }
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

    /// Phyrexian Metamorph is a copy of the Ornament, and its ability waits, or
    /// that of the first Ornament if `printed`. The other one is still there.
    fn copied_ornament(
        me: PlayerId,
        theirs: &[&str],
        printed: bool,
    ) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let mine = [
            ORNAMENT, METAMORPH, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let (mut state, lists) = game(me, &mine, theirs);
        let three = [(ManaColor::C, 3)];
        let first = cast(&mut state, me, (ORNAMENT, 0), &three, None);
        settle(&mut state);
        let mana = [(ManaColor::U, 1), (ManaColor::C, 3)];
        let metamorph = cast(&mut state, me, (METAMORPH, 0), &mana, None);
        settle(&mut state);
        let ornament = card_id_by_name(ORNAMENT).unwrap();
        assert_eq!(state.objects.get(metamorph).card_def, ornament);
        let source = if printed { first } else { metamorph };
        activate(&mut state, me, source);
        (state, lists, source)
    }

    /// The opponent destroys the copied Ornament while its ability waits.
    fn metamorph_shots(me: PlayerId, _: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let theirs = ["Disenchant", BOLT, "Island", "Island", "Mountain"];
        let (mut state, lists, metamorph) = copied_ornament(me, &theirs, false);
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

    /// The game after the stack has resolved. `me` has drawn `drawn` cards, and
    /// the opponent none.
    fn settle_drawing(state: &GameState, me: PlayerId, drawn: usize) -> GameState {
        let mut after = state.clone();
        settle(&mut after);
        let cards = |state: &GameState| {
            [me, me.opponent()].map(|player| state.players[player.index()].library.len())
        };
        let [mine, theirs] = cards(state);
        assert_eq!(cards(&after), [mine - drawn, theirs]);
        after
    }

    /// The copied Ornament phases out while its ability waits. Then the
    /// opponent counters the ability, so nobody draws.
    ///
    /// With `which` 1 the ability resolves instead, and `me` draws for the
    /// first Ornament. With 2 that one phases out, and `me` draws for the copy.
    fn phased_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let theirs = ["Vision Charm", "Stifle", BOLT, "Island", "Mountain"];
        let (mut state, lists, source) = copied_ornament(me, &theirs, which == 2);
        let opponent = me.opponent();
        let ability = Target::StackItem(state.stack[0].v4.stack_item_id);
        let blue = [(ManaColor::U, 1)];
        pass(&mut state, 1);
        let aim = Some(Target::Object(source));
        cast(&mut state, opponent, ("Vision Charm", 0), &blue, aim);
        pass(&mut state, 2);
        assert!(crate::state::object_is_phased_out(&state, source));
        if which > 0 {
            assert_eq!(state.stack.len(), 1);
            let after = settle_drawing(&state, me, 1);
            assert!(crate::state::object_is_phased_out(&after, source));
            let resolves = shot("phased out, resolves", &state, me, Next::Through(None));
            return (vec![resolves], lists);
        }
        pass(&mut state, 1);
        cast(&mut state, opponent, ("Stifle", 0), &blue, Some(ability));
        assert_eq!(state.stack.len(), 2);
        let after = settle_drawing(&state, me, 0);
        assert!(crate::state::object_is_phased_out(&after, source));
        let countered = shot("phased out", &state, me, Next::Through(None));
        (vec![countered], lists)
    }

    /// The copied Ornament is a creature through Karn, and Agatha's Soul
    /// Cauldron lends it the ability of Curie. While its own ability waits, it
    /// becomes a copy of a Myr Enforcer with that. Then the opponent destroys
    /// it, and `me` draws for the first Ornament.
    ///
    /// With `which` 1 nobody destroys it. With 2 all this happens to the first
    /// Ornament, and `me` draws for the copy.
    fn covered_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        use super::copied_permanent::{self as copies, deal, pass_turns, play_copy, put};
        const ENFORCER: &str = "Myr Enforcer";
        let mine = [
            ORNAMENT,
            METAMORPH,
            "Karn, the Great Creator",
            "Agatha's Soul Cauldron",
            "Curie, Emergent Intelligence",
            ENFORCER,
        ];
        let (mut state, lists) = deal(me, &mine, &["Disenchant", BOLT]);
        let in_hand =
            |state: &GameState, name| hand_card(state, me, card_id_by_name(name).unwrap());
        let [ornament, metamorph, karn, cauldron, curie] =
            [mine[0], mine[1], mine[2], mine[3], mine[4]].map(|name| in_hand(&state, name));
        copies::cast(&mut state, me, ornament, &[(ManaColor::C, 3)], &[]);
        play_copy(&mut state, me, metamorph, ornament);
        let source = if which == 2 { ornament } else { metamorph };
        // A creature can't pay {T} in the turn it came.
        pass_turns(&mut state, 2, &[]);
        copies::cast(&mut state, me, karn, &[(ManaColor::C, 4)], &[]);
        copies::activate(&mut state, me, karn, &[], &[source]);
        let enforcer = in_hand(&state, ENFORCER);
        for (card, zone) in [
            (curie, Zone::Graveyard),
            (cauldron, Zone::Battlefield),
            (enforcer, Zone::Battlefield),
        ] {
            put(&mut state, card, zone);
        }
        copies::activate(&mut state, me, cauldron, &[], &[curie, source]);
        assert_eq!(state.objects.get(source).counters.plus1_plus1, 1);
        activate(&mut state, me, source);
        float(&mut state, me, &BLUE_AND_ONE);
        let abilities = match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass {
                activatable_abilities,
                ..
            } => activatable_abilities,
            other => panic!("{other:?}"),
        };
        // The lent ability comes after the Ornament's own.
        let its = abilities.iter().filter(|ability| ability.0 == source);
        let lent = its.map(|ability| ability.1).max().unwrap();
        act(&mut state, Action::ActivateAbility(source, lent)).unwrap();
        // The engine still offers every artifact as the cost (#1587). Without
        // that, the Enforcer pays and nobody is asked.
        if let Decision::ChooseCostTargets { .. } = advance_until_decision(&mut state) {
            act(&mut state, Action::ChooseCostTarget(enforcer)).unwrap();
            advance_until_decision(&mut state);
        }
        assert_eq!(state.objects.get(enforcer).zone, Zone::Exile);
        pass(&mut state, 2);
        let shown = state.objects.get(source).card_def;
        assert_eq!(shown, card_id_by_name(ENFORCER).unwrap());
        assert_eq!(state.stack.len(), 1);
        if which > 0 {
            let after = settle_drawing(&state, me, 1);
            assert_eq!(after.objects.get(source).card_def, shown);
            let resolves = shot("covered, resolves", &state, me, Next::Through(None));
            return (vec![resolves], lists);
        }
        pass(&mut state, 1);
        let mana = [(ManaColor::W, 1), (ManaColor::C, 1)];
        let aim = Some(Target::Object(source));
        cast(&mut state, me.opponent(), ("Disenchant", 0), &mana, aim);
        assert_eq!(state.stack.len(), 2);
        let after = settle_drawing(&state, me, 1);
        assert_eq!(after.objects.get(source).zone, Zone::Graveyard);
        let covered = shot("covered", &state, me, Next::Through(None));
        (vec![covered], lists)
    }

    /// The Ornament is destroyed or returned while its ability waits.
    fn departed_shots(me: PlayerId, which: usize) -> (Vec<Shot>, [Vec<u16>; 2]) {
        let mine = [
            ORNAMENT, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let removal = ["Disenchant", "Echoing Truth"];
        let theirs = [removal[0], removal[1], BOLT, "Island", "Mountain"];
        let (mut state, lists) = game(me, &mine, &theirs);
        let three = [(ManaColor::C, 3)];
        let ornament = cast(&mut state, me, (ORNAMENT, 0), &three, None);
        settle(&mut state);
        activate(&mut state, me, ornament);
        pass(&mut state, 1);
        let mana = [([ManaColor::W, ManaColor::U][which], 1), (ManaColor::C, 1)];
        let aim = Some(Target::Object(ornament));
        let opponent = me.opponent();
        cast(&mut state, opponent, (removal[which], 0), &mana, aim);
        float(&mut state, opponent, &RED);
        pass(&mut state, 2);
        let zone = [Zone::Graveyard, Zone::Hand][which];
        assert_eq!(state.objects.get(ornament).zone, zone);
        assert_eq!(state.stack.len(), 1);
        let left = shot("the Ornament left", &state, me, Next::Through(None));
        (vec![left], lists)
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
            done.3 = Other::RefusedByV1;
        }
        (vec![waits, done], lists)
    }

    type Game = fn(PlayerId, usize) -> (Vec<Shot>, [Vec<u16>; 2]);

    /// Every position exports, imports and plays on in all versions that know
    /// it, and no export holds a hash from the original game.
    fn check_shots(play: Game, which: usize) {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = play(me, which);
            for (name, state, next, other) in shots {
                let at = format!("{me:?}, {name}");
                let known = modes(&state, &lists, &at);
                let check = |viewer: PlayerId, next: Next| {
                    check_exports(&state, &lists, &at, next, |mode, seat| {
                        seat == viewer && known.iter().any(|(name, _)| *name == mode)
                    });
                };
                check(me, next);
                match other {
                    Other::Same => check(me.opponent(), next),
                    Other::Passes => check(me.opponent(), Next::Priority),
                    Other::RefusedByV1 => {
                        assert_export_refused(
                            export_v1_default(&token_input(&state, me.opponent(), &lists)),
                            RefusalCodeV1::R2,
                            "a EternalOwnedDrawV1 event names a hidden object",
                            &format!("{at}, v1"),
                        );
                        // As with `Passes`, this view doesn't know the hand.
                        let next = match next {
                            Next::Through(Some(_)) => Next::Priority,
                            next => next,
                        };
                        check_exports(&state, &lists, &at, next, |mode, seat| {
                            seat != me && mode != "v1"
                        });
                    }
                }
                let hashes = stored_hashes(&state);
                assert!(!hashes.is_empty(), "{at}");
                for &(mode, export) in known {
                    for viewer in [PlayerId::P0, PlayerId::P1] {
                        if viewer != me && other == Other::RefusedByV1 && mode == "v1" {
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
                let known = modes(&state, &lists, name);
                for seed in 0..=3 {
                    let (other, journal) = renumbered(&state, seed);
                    for &(mode, export) in known {
                        for viewer in [PlayerId::P0, PlayerId::P1] {
                            if viewer != me && other_view == Other::RefusedByV1 && mode == "v1" {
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
                for (mode, export) in EXPORT_MODES {
                    if viewer != me && *other == Other::RefusedByV1 && mode == "v1" {
                        continue;
                    }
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
            (standstill_shots, &[true]),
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

    /// Both views are refused in every version.
    fn check_refused(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        code: RefusalCodeV1,
        detail: &str,
        label: &str,
    ) {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                assert_export_refused(
                    export(&token_input(state, viewer, lists)),
                    code,
                    detail,
                    &format!("{label}, {mode}, {viewer:?}"),
                );
            }
        }
    }

    /// Arcane Denial counters a copy of Lightning Bolt. Until its triggers are
    /// done, its rows name the Bolt as the copy's parent.
    #[test]
    fn issue1691_a_countered_copy_with_a_due_trigger_is_refused() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let mine = [DENIAL, "Island", "Mountain", "Island", "Mountain"];
            let theirs = [BOLT, "Island", "Mountain", "Island", "Mountain"];
            let (mut state, lists) = game(me, &mine, &theirs);
            pass(&mut state, 1);
            let aim = Some(Target::Player(me));
            let bolt = cast(&mut state, me.opponent(), (BOLT, 0), &RED, aim);
            let (copy, row) = engine::copy_spell_for(&mut state, bolt, me.opponent()).unwrap();
            engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
            pass(&mut state, 1);
            let aim = Some(Target::Object(copy));
            cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, aim);
            settle(&mut state);
            let (code, detail) = (RefusalCodeV1::R2, R2_DELAYED_TRIGGER_COPY_DETAIL);
            check_refused(&state, &lists, code, detail, &format!("{me:?}"));
        }
    }

    /// Portent or Arcane Denial goes back to the hand before its trigger. A
    /// link to it would name a card in a hidden zone. The opponent's view is
    /// refused by the tests that every live reference takes. After Portent,
    /// version 1 refuses it earlier, for the cards that the caster saw.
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
                for (mode, export) in EXPORT_MODES {
                    let opponent = if name == PORTENT && mode == "v1" {
                        let detail = "a EternalOwnedDrawV1 event names a hidden object";
                        (RefusalCodeV1::R2, detail)
                    } else {
                        after_a_return(mode)
                    };
                    let own = (RefusalCodeV1::R1, R1_DELAYED_TRIGGER_DETAIL);
                    for (viewer, (code, detail)) in [(me, own), (me.opponent(), opponent)] {
                        assert_export_refused(
                            export(&token_input(&state, viewer, &lists)),
                            code,
                            detail,
                            &format!("{me:?}, {name}, {mode}, {viewer:?}"),
                        );
                    }
                }
            }
        }
    }

    /// Remand triggers Standstill again and returns the first spell to its
    /// owner's hand. The first trigger still waits below it, and its rows name
    /// that spell. The second one has made the sacrifice by then, and version 1
    /// already refuses that (#1733).
    #[test]
    fn issue1691_a_second_standstill_sacrifice_is_refused_before_its_returned_spell() {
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
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    // Standstill still names the earlier Bolt in the
                    // opponent's hand. Even v4 flags that reference under
                    // the reveal rule before checking same-name moves.
                    let (code, detail) = match mode {
                        "v1" => (RefusalCodeV1::R2, SACRIFICE_DETAIL),
                        _ if viewer == me => after_a_reveal(mode),
                        _ => (RefusalCodeV1::R1, R1_DELAYED_TRIGGER_DETAIL),
                    };
                    assert_export_refused(
                        export(&token_input(&state, viewer, &lists)),
                        code,
                        detail,
                        &format!("{me:?}, {mode}, {viewer:?}"),
                    );
                }
            }
        }
    }

    /// The code and the wording of a refusal in the export of this version.
    type Refusal = fn(&str) -> (RefusalCodeV1, &'static str);

    fn after_a_reveal(_: &str) -> (RefusalCodeV1, &'static str) {
        (RefusalCodeV1::R1, R1_SAME_NAME_HAND_REVEAL_DETAIL)
    }

    /// Version 4 keeps only the reveals it can't explain, so it refuses a card
    /// that went back to a hand for the equal cards there.
    fn after_a_return(mode: &str) -> (RefusalCodeV1, &'static str) {
        if mode == "reveal_v4" {
            (RefusalCodeV1::R1, R1_SAME_NAME_HAND_DETAIL)
        } else {
            after_a_reveal(mode)
        }
    }

    fn in_one_batch(_: &str) -> (RefusalCodeV1, &'static str) {
        (RefusalCodeV1::R1, R1_SAME_NAME_BATCH_DETAIL)
    }

    /// Two games differ only in which of two equal cards moved. `viewer` can't
    /// tell, so both are refused in the same words, and the bridge reports
    /// both the same way.
    fn check_same_refusal(
        games: [(GameState, [Vec<u16>; 2]); 2],
        viewer: PlayerId,
        label: &str,
        refusal: Refusal,
    ) {
        use crate::agent_bridge_infoset_v1::export_refusal_subclass_v1;
        for (mode, export) in EXPORT_MODES {
            let (code, detail) = refusal(mode);
            let reported = [0, 1].map(|which| {
                let (state, lists) = &games[which];
                let result = export(&token_input(state, viewer, lists));
                let error = result.as_ref().err().map(export_refusal_subclass_v1);
                let at = format!("{label}, {mode}, card {which}");
                assert_export_refused(result, code, detail, &at);
                error.unwrap()
            });
            assert_eq!(reported[0], reported[1], "{label}, {mode}");
        }
    }

    /// `player` begins to cast the first Lightning Bolt in their hand and can't
    /// pay for it. It goes back to the hand, and the other player has seen it.
    /// Then `player` has priority again.
    fn take_back_a_bolt(state: &mut GameState, player: PlayerId) {
        float(state, player, &RED);
        let bolt = hand_card(state, player, card_id_by_name(BOLT).unwrap());
        act(state, Action::CastSpell(bolt)).unwrap();
        let decision = advance_until_decision(state);
        assert!(
            matches!(decision, Decision::ChooseTargets { .. }),
            "{decision:?}"
        );
        state.players[player.index()].mana_pool.fill(0);
        act(
            state,
            Action::ChooseTarget(Target::Player(player.opponent())),
        )
        .unwrap();
        advance_until_decision(state);
        assert_eq!(state.objects.get(bolt).zone, Zone::Hand);
        while state.priority_player != player {
            pass(state, 1);
        }
    }

    /// The opponent showed one of two Lightning Bolts when they took back its
    /// cast. Then they cast that one or the other, and Arcane Denial counters
    /// it. Without the Bolt that was taken back, this is the game of
    /// `denial_shots`, which exports and plays on.
    #[test]
    fn issue1691_a_due_trigger_does_not_say_which_shown_card_was_cast() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let games = [0, 1].map(|which| {
                let mine = [DENIAL, "Island", "Mountain", "Island", "Mountain"];
                let theirs = [BOLT, BOLT, "Island", "Mountain", "Island", "Mountain"];
                let (mut state, lists) = game(me, &mine, &theirs);
                pass(&mut state, 1);
                take_back_a_bolt(&mut state, me.opponent());
                let bolt = Some(Target::Object(bolt_me(&mut state, me, which)));
                cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, bolt);
                settle(&mut state);
                (state, lists)
            });
            // A save without the reveal transcript still reaches the due trigger.
            for (state, lists) in &games {
                let mut legacy = state.clone();
                legacy.reveal_meaning_v3 = Default::default();
                for &(mode, export) in &EXPORT_MODES[..3] {
                    let (code, detail) = after_a_reveal(mode);
                    let out = export(&token_input(&legacy, me, lists));
                    assert_export_refused(out, code, detail, &format!("{me:?}, {mode}"));
                }
            }
            let withdrawn = |_: &str| (RefusalCodeV1::R2, super::past_rows::WITHDRAWN_DETAIL);
            check_same_refusal(games, me, &format!("{me:?}"), withdrawn);
        }
    }

    /// Two Lightning Bolts leave the stack, and Arcane Denial counters one of
    /// them. `mover` then takes the Bolt number `which` out of the graveyard.
    fn one_bolt_moved(me: PlayerId, mover: &str, which: usize) -> (GameState, [Vec<u16>; 2]) {
        let caster = me.opponent();
        let mine = [DENIAL, "Island", "Mountain", "Island", "Mountain"];
        let theirs = [BOLT, BOLT, mover, "Island", "Mountain", "Island"];
        let (mut state, lists) = game(caster, &theirs, &mine);
        let aim = Some(Target::Player(me));
        let bolts = [0, 0].map(|first| cast(&mut state, caster, (BOLT, first), &RED, aim));
        pass(&mut state, 1);
        let aim = Some(Target::Object(bolts[1]));
        cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, aim);
        settle(&mut state);
        let bolt = Target::Object(bolts[which]);
        if mover == RETURNS {
            let mana = [(ManaColor::U, 2), (ManaColor::C, 2)];
            cast(&mut state, caster, (mover, 0), &mana, None);
            loop {
                match advance_until_decision(&mut state) {
                    Decision::CastSpellOrPass { .. } => pass(&mut state, 1),
                    Decision::ChooseTargets { .. } => break,
                    other => panic!("{other:?}"),
                }
            }
            act(&mut state, Action::ChooseTarget(bolt)).unwrap();
        } else {
            float(&mut state, caster, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            let spell = hand_card(&state, caster, card_id_by_name(mover).unwrap());
            act(&mut state, Action::CastSpell(spell)).unwrap();
            for target in [Target::Player(caster), bolt] {
                act(&mut state, Action::ChooseTarget(target)).unwrap();
            }
            let decision = advance_until_decision(&mut state);
            if let Decision::ChooseTargets { can_finish, .. } = decision {
                assert!(can_finish);
                act(&mut state, Action::FinishEffectSelection).unwrap();
            }
        }
        advance_until_decision(&mut state);
        settle(&mut state);
        let zones = bolts.map(|bolt| state.objects.get(bolt).zone);
        let left = [Zone::Library, Zone::Hand][usize::from(mover == RETURNS)];
        assert_eq!((zones[which], zones[1 - which]), (left, Zone::Graveyard));
        (state, lists)
    }

    /// These exports have no decision marks, so nobody can tell the two Bolts
    /// apart once both have left the stack. No refusal may say whether the
    /// countered one is still in the graveyard.
    #[test]
    fn issue1691_a_due_trigger_does_not_say_which_of_two_cards_left_the_graveyard() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for (mover, refusal) in [
                ("Krosan Reclamation", in_one_batch as Refusal),
                (RETURNS, after_a_return as Refusal),
            ] {
                let games = [0, 1].map(|which| one_bolt_moved(me, mover, which));
                check_same_refusal(games, me, &format!("{me:?}, {mover}"), refusal);
            }
        }
    }

    /// What happens to a waiting Arcane Denial whose target has left.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change {
        Nothing,
        Misdirection,
        Commandeer,
        /// Misdirection has moved it already, and Commandeer moves it back.
        MovedBefore,
    }

    /// Lightning Bolt and Incinerate wait, and Arcane Denial above them names
    /// one of the two. `removal` has taken that one from the stack. The spell
    /// that changes the Denial waits on top.
    fn gone_target(me: PlayerId, removal: &str, change: Change) -> (GameState, [Vec<u16>; 2]) {
        const MISDIRECTION: &str = "Misdirection";
        const COMMANDEER: &str = "Commandeer";
        let mine = [
            DENIAL,
            removal,
            MISDIRECTION,
            "Island",
            "Mountain",
            "Island",
            "Mountain",
        ];
        let theirs = [
            BOLT, INCINERATE, COMMANDEER, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let seven = [(ManaColor::U, 2), (ManaColor::C, 5)];
        let opponent = me.opponent();
        let (mut state, lists) = game(me, &mine, &theirs);
        pass(&mut state, 1);
        let aim = Some(Target::Player(me));
        let bolt = cast(&mut state, opponent, (BOLT, 0), &RED, aim);
        let mana = [(ManaColor::R, 1), (ManaColor::C, 1)];
        let mut target = cast(&mut state, opponent, (INCINERATE, 0), &mana, aim);
        pass(&mut state, 1);
        let aim = Some(Target::Object(target));
        let denial = cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, aim);
        let aim = Some(Target::Object(denial));
        if change == Change::MovedBefore {
            cast(&mut state, me, (MISDIRECTION, 0), &seven, aim);
            pass(&mut state, 2);
            target = bolt;
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(target)),
            )
            .unwrap();
            advance_until_decision(&mut state);
        }
        let targets = &state.stack.last().unwrap().targets;
        assert_eq!(*targets, [Target::Object(target)]);
        let mana = [(ManaColor::U, 2)];
        let gone = Some(Target::Object(target));
        cast(&mut state, me, (removal, 0), &mana, gone);
        pass(&mut state, 2);
        assert_ne!(state.objects.get(target).zone, Zone::Stack);
        assert_eq!(state.stack.last().unwrap().source, denial);
        assert_eq!(state.stack.len(), 2);
        match change {
            Change::Nothing => {}
            Change::Misdirection => {
                cast(&mut state, me, (MISDIRECTION, 0), &seven, aim);
            }
            Change::Commandeer | Change::MovedBefore => {
                pass(&mut state, 1);
                cast(&mut state, opponent, (COMMANDEER, 0), &seven, aim);
            }
        }
        float(&mut state, opponent, &RED);
        (state, lists)
    }

    /// The history row of a waiting Arcane Denial keeps a target that has left
    /// the stack. The rules compare the two when another spell changes the
    /// Denial. It then counters the last spell, and at the next upkeep its two
    /// triggers draw. If nothing changes it, it does nothing.
    #[test]
    fn issue1691_a_waiting_denial_whose_target_left_plays_on() {
        let template = import_template();
        for me in [PlayerId::P0, PlayerId::P1] {
            for (change, next, life, draws) in [
                (Change::Nothing, BOLT, 17, [0, 1]),
                (Change::Misdirection, BOLT, 20, [1, 3]),
                (Change::Commandeer, BOLT, 20, [0, 4]),
                (Change::MovedBefore, INCINERATE, 20, [0, 4]),
            ] {
                let (state, lists) = gone_target(me, "Counterspell", change);
                let at = format!("{me:?}, {change:?}");
                let mut original = FastActorSessionV1::import_infoset_with_surface_v1(
                    &template,
                    state.clone(),
                    0,
                    None,
                );
                let next = Next::Aim(next, me.opponent());
                play(&mut original, next, &at);
                let end = original.game_state();
                assert_eq!(end.players[me.index()].life, life, "{at}");
                let drawn = [me, me.opponent()].map(|player| {
                    let cards = |state: &GameState| state.players[player.index()].library.len();
                    cards(&state) - cards(end)
                });
                assert_eq!(drawn, draws, "{at}");
                check(&state, &lists, &at, next);
            }
        }
    }

    /// Remand puts the target back into its owner's hand. The owner's view
    /// plays on. The other view is refused, because the waiting Denial itself
    /// names a card in a hidden hand.
    #[test]
    fn issue1691_a_waiting_denial_whose_target_returned_plays_on_for_its_owner() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for change in [Change::Nothing, Change::Misdirection, Change::Commandeer] {
                let (state, lists) = gone_target(me, "Remand", change);
                let at = format!("{me:?}, {change:?}");
                let opponent = me.opponent();
                let next = Next::Aim(BOLT, opponent);
                check_views(&state, &lists, &at, next, &[opponent]);
                for (mode, export) in EXPORT_MODES {
                    let (code, detail) = after_a_reveal(mode);
                    let result = export(&token_input(&state, me, &lists));
                    assert_export_refused(result, code, detail, &format!("{at}, {mode}"));
                }
            }
        }
    }

    /// Arcane Denial waits above a copy of Lightning Bolt whose original was
    /// countered. Its history row names both.
    #[test]
    fn issue1691_a_waiting_denial_on_a_copy_plays_on_after_the_original_left() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let mine = [DENIAL, "Counterspell", "Mountain", "Island", "Mountain"];
            let theirs = [BOLT, "Island", "Mountain", "Island", "Mountain"];
            let (mut state, lists) = game(me, &mine, &theirs);
            pass(&mut state, 1);
            let aim = Some(Target::Player(me));
            let bolt = cast(&mut state, me.opponent(), (BOLT, 0), &RED, aim);
            let (copy, row) = engine::copy_spell_for(&mut state, bolt, me.opponent()).unwrap();
            engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
            pass(&mut state, 1);
            let aim = Some(Target::Object(copy));
            cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, aim);
            let aim = Some(Target::Object(bolt));
            cast(
                &mut state,
                me,
                ("Counterspell", 0),
                &[(ManaColor::U, 2)],
                aim,
            );
            pass(&mut state, 2);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            assert_eq!(state.stack.len(), 2);
            float(&mut state, me.opponent(), &RED);
            check(&state, &lists, &format!("{me:?}"), Next::Through(None));
        }
    }

    fn in_a_hidden_row(_: &str) -> (RefusalCodeV1, &'static str) {
        let detail = "a EternalOwnedDrawV1 event names a hidden object";
        (RefusalCodeV1::R2, detail)
    }

    /// Remand returns the first of two Weather the Storm. Its Storm trigger
    /// still makes a copy, and Arcane Denial is cast at that copy. Then the
    /// opponent casts the other card (0) or the returned one (1).
    fn denied_storm_copy(me: PlayerId, which: usize) -> (GameState, [Vec<u16>; 2]) {
        const WEATHER: &str = "Weather the Storm";
        let mine = [DENIAL, "Remand", "Island", "Mountain", "Island", "Mountain"];
        let theirs = [BOLT, WEATHER, WEATHER, "Island", "Mountain", "Island"];
        let opponent = me.opponent();
        let green = [(ManaColor::G, 1), (ManaColor::C, 1)];
        let (mut state, lists) = game(me, &mine, &theirs);
        pass(&mut state, 1);
        let aim = Some(Target::Player(me));
        cast(&mut state, opponent, (BOLT, 0), &RED, aim);
        let first = cast(&mut state, opponent, (WEATHER, 0), &green, None);
        pass(&mut state, 1);
        let aim = Some(Target::Object(first));
        cast(&mut state, me, ("Remand", 0), &BLUE_AND_ONE, aim);
        pass(&mut state, 2);
        assert_eq!(state.objects.get(first).zone, Zone::Hand);
        pass(&mut state, 2);
        let [_, copy] = state.stack.as_slice() else {
            panic!("{:?}", state.stack);
        };
        assert!(copy.is_copy);
        let aim = Some(Target::Object(copy.source));
        cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, aim);
        pass(&mut state, 1);
        let again = cast(&mut state, opponent, (WEATHER, which), &green, None);
        assert_eq!(again == first, which == 1);
        (state, lists)
    }

    /// Arcane Denial's history row names the original of the copy too. That
    /// card was back in the hand when the row was written. If the second card is
    /// cast before that, the two games still differ (#1860).
    #[test]
    fn issue1691_a_waiting_denial_on_a_storm_copy_does_not_say_which_card_was_cast_later() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let games = [0, 1].map(|which| denied_storm_copy(me, which));
            check_same_refusal(games, me, &format!("{me:?}"), in_a_hidden_row);
        }
    }

    /// Arcane Denial waits above the first of two Lightning Bolts, or above a
    /// copy of it. `removal` takes its target from the stack, and Counterspell
    /// the copied Bolt. Then the opponent gains control of the Denial with
    /// Commandeer. No other spell is left, so it keeps its target, and its last
    /// history row is younger than the target's departure. Returns the Bolt too.
    fn stolen_denial(
        me: PlayerId,
        removal: &str,
        copied: bool,
    ) -> (GameState, [Vec<u16>; 2], ObjectId) {
        use crate::eternal_cards_v1::owned_draws_v1::denial::JournalV1::Rebound;
        const COMMANDEER: &str = "Commandeer";
        let mine = [
            DENIAL,
            removal,
            "Counterspell",
            "Island",
            "Mountain",
            "Island",
            "Mountain",
        ];
        let theirs = [
            BOLT, BOLT, COMMANDEER, "Island", "Mountain", "Island", "Mountain", "Island",
        ];
        let opponent = me.opponent();
        let (mut state, lists) = game(me, &mine, &theirs);
        pass(&mut state, 1);
        let aim = Some(Target::Player(me));
        let bolt = cast(&mut state, opponent, (BOLT, 0), &RED, aim);
        let mut target = bolt;
        if copied {
            let (copy, row) = engine::copy_spell_for(&mut state, bolt, opponent).unwrap();
            engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
            target = copy;
        }
        pass(&mut state, 1);
        let gone = Some(Target::Object(target));
        let denial = cast(&mut state, me, (DENIAL, 0), &BLUE_AND_ONE, gone);
        let blue = [(ManaColor::U, 2)];
        cast(&mut state, me, (removal, 0), &blue, gone);
        pass(&mut state, 2);
        if copied {
            let aim = Some(Target::Object(bolt));
            cast(&mut state, me, ("Counterspell", 0), &blue, aim);
            pass(&mut state, 2);
        }
        assert_eq!(state.stack.len(), 1);
        pass(&mut state, 1);
        let aim = Some(Target::Object(denial));
        let seven = [(ManaColor::U, 2), (ManaColor::C, 5)];
        cast(&mut state, opponent, (COMMANDEER, 0), &seven, aim);
        pass(&mut state, 2);
        if let Decision::ChooseEffectTargets { .. } = advance_until_decision(&mut state) {
            let keep = Action::ChooseEffectTarget(Target::Object(target));
            act(&mut state, keep).unwrap();
            advance_until_decision(&mut state);
        }
        let row = state.stack.last().unwrap();
        assert_eq!((row.source, row.controller), (denial, opponent));
        assert_eq!(row.targets, [Target::Object(target)]);
        let last = state.engine.event_history.iter().rev().find_map(|event| {
            let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
                return None;
            };
            Some(&**journal)
        });
        assert!(matches!(last, Some(JournalV1::DenialV1(Rebound { .. }))));
        (state, lists, bolt)
    }

    /// Remand returned the Bolt before the row was written. Then the opponent
    /// casts the other Bolt (0) or the returned one (1). If they do so before the
    /// row is written, the two games still differ (#1860).
    #[test]
    fn issue1691_a_stolen_denial_does_not_say_which_card_was_cast_later() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let games = [0, 1].map(|which| {
                let (mut state, lists, first) = stolen_denial(me, "Remand", false);
                assert_eq!(state.objects.get(first).zone, Zone::Hand);
                pass(&mut state, 1);
                let aim = Some(Target::Player(me));
                let again = cast(&mut state, me.opponent(), (BOLT, which), &RED, aim);
                assert_eq!(again == first, which == 1);
                (state, lists)
            });
            check_same_refusal(games, me, &format!("{me:?}"), in_a_hidden_row);
        }
    }

    /// The row keeps what the viewer followed: a countered Bolt, a countered
    /// copy and its countered original, and a Bolt that is back in the viewer's
    /// own hand. The copy itself would stay in the row without the link. The
    /// Bolts need it.
    #[test]
    fn issue1691_a_stolen_denial_whose_target_left_before_plays_on() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let both = [me, me.opponent()];
            for (removal, copied, viewers) in [
                ("Counterspell", false, &both[..]),
                ("Counterspell", true, &both[..]),
                ("Remand", false, &both[1..]),
            ] {
                let (mut state, lists, _) = stolen_denial(me, removal, copied);
                float(&mut state, me.opponent(), &RED);
                let at = format!("{me:?}, {removal}, copied {copied}");
                check_views(&state, &lists, &at, Next::Through(None), viewers);
            }
        }
    }

    /// Ragavan phases in while a Phantasmal Image is a copy of the other
    /// player's Ragavan. The choice between the two comes before the trigger of
    /// the same upkeep is put on the stack. That trigger is the initiative's,
    /// and the Hunter that gave it has died. It resolves, and its player chooses
    /// the next room. The tests of #1838 play on from such a choice.
    #[test]
    fn issue1713_a_trigger_behind_the_legend_rule_resolves() {
        const RAGAVAN: &str = "Ragavan, Nimble Pilferer";
        const HUNTER: &str = "Avenging Hunter";
        const GATES: &str = "Talon Gates of Madara";
        const IMAGE: &str = "Phantasmal Image";
        let mine = [
            RAGAVAN, HUNTER, GATES, IMAGE, "Forest", "Mountain", "Forest", "Island", "Island",
            "Island",
        ];
        let theirs = [
            RAGAVAN,
            "Snuff Out",
            BOLT,
            "Island",
            "Mountain",
            "Island",
            "Mountain",
        ];
        for me in [PlayerId::P0, PlayerId::P1] {
            let opponent = me.opponent();
            let (mut state, lists) = game(opponent, &theirs, &mine);
            cast(&mut state, opponent, (RAGAVAN, 0), &RED, None);
            settle(&mut state);
            step_until(&mut state, |state| {
                state.priority_player == me
                    && state.step == Step::Main1
                    && state.active_player == me
            });
            let ragavan = cast(&mut state, me, (RAGAVAN, 0), &RED, None);
            settle(&mut state);
            let mana = [(ManaColor::G, 1), (ManaColor::C, 4)];
            let hunter = cast(&mut state, me, (HUNTER, 0), &mana, None);
            settle(&mut state);
            pass(&mut state, 1);
            let mana = [(ManaColor::B, 1), (ManaColor::C, 3)];
            let aim = Some(Target::Object(hunter));
            cast(&mut state, opponent, ("Snuff Out", 0), &mana, aim);
            settle(&mut state);
            assert_eq!(state.objects.get(hunter).zone, Zone::Graveyard);
            let gates = hand_card(&state, me, card_id_by_name(GATES).unwrap());
            act(&mut state, Action::PlayLand(gates)).unwrap();
            advance_until_decision(&mut state);
            act(&mut state, Action::ChooseTarget(Target::Object(ragavan))).unwrap();
            advance_until_decision(&mut state);
            settle(&mut state);
            assert_eq!(state.objects.get(ragavan).zone, Zone::Command);
            let image = cast(&mut state, me, (IMAGE, 0), &BLUE_AND_ONE, None);
            // The Image chooses what it copies after it has left the stack.
            let copied = card_id_by_name(RAGAVAN).unwrap();
            step_until(&mut state, |state| {
                state.objects.get(image).card_def == copied
            });
            for _ in 0..100 {
                if state.pending_legend_rule_v1.is_some() {
                    break;
                }
                step(&mut state);
            }
            let decision = advance_until_decision(&mut state);
            assert!(
                matches!(decision, Decision::ChooseLegendPermanent { .. }),
                "{decision:?}"
            );
            assert!(state.stack.is_empty() && state.engine.pending_triggers.is_empty());
            assert_eq!(engine::queued_triggers_v1(&state).count(), 1);
            float(&mut state, opponent, &RED);
            let at = format!("{me:?}");
            let known = modes(&state, &lists, &at);
            check_exports(&state, &lists, &at, Next::Room, |mode, _| {
                known.iter().any(|(name, _)| *name == mode)
            });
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
    fn issue1691_a_destroyed_ornament_exports_and_resumes() {
        check_shots(departed_shots, 0);
    }

    #[test]
    fn issue1691_a_returned_ornament_exports_and_resumes_for_its_owner() {
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = departed_shots(me, 1);
            let (_, state, next, _) = &shots[0];
            check_returned(state, &lists, me, &format!("{me:?}"), *next);
        }
    }

    #[test]
    fn issue1691_a_copied_ornament_exports_and_resumes() {
        check_shots(metamorph_shots, 0);
    }

    #[test]
    fn issue1691_a_copied_ornament_that_phased_out_exports_and_resumes() {
        check_shots(phased_shots, 0);
        check_numbers(phased_shots, 0);
    }

    #[test]
    fn issue1691_a_copied_ornament_under_another_copy_exports_and_resumes() {
        check_shots(covered_shots, 0);
        check_numbers(covered_shots, 0);
    }

    /// The ability resolves although its source phased out: the copied
    /// Ornament, then the printed one.
    #[test]
    fn issue1872_an_ability_of_a_phased_out_ornament_resolves_and_exports() {
        for which in [1, 2] {
            check_shots(phased_shots, which);
            check_numbers(phased_shots, which);
        }
    }

    /// The ability resolves although its source became a copy of a Myr
    /// Enforcer: the copied Ornament, then the printed one.
    #[test]
    fn issue1872_an_ability_of_an_ornament_under_another_copy_resolves_and_exports() {
        for which in [1, 2] {
            check_shots(covered_shots, which);
            check_numbers(covered_shots, which);
        }
    }

    /// The copied Ornament phased out or became a copy of something else, and
    /// the payment of its waiting ability doesn't agree with it. The game still
    /// halts there.
    #[test]
    fn issue1872_a_payment_that_disagrees_with_a_changed_ornament_still_halts() {
        for me in [PlayerId::P0, PlayerId::P1] {
            for play in [phased_shots as Game, covered_shots] {
                let (shots, _) = play(me, 1);
                for changed in ["controller", "tap_at", "copy", "printed"] {
                    let mut state = shots[0].1.clone();
                    let mut payments = 0;
                    for event in state.engine.event_history.iter_mut() {
                        let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
                            continue;
                        };
                        let mut row = serde_json::to_value(&**journal).unwrap();
                        let Some(paid) = row.get_mut("BonderPaidV1") else {
                            continue;
                        };
                        match changed {
                            "controller" => {
                                let other = serde_json::to_value(me.opponent()).unwrap();
                                paid["source"]["controller"] = other;
                            }
                            "tap_at" => paid["tap_at"] = 0.into(),
                            "copy" => {
                                let hash = &mut paid["original"]["Metamorph"]["copy_sha256"];
                                let first = hash[0].as_u64().unwrap();
                                hash[0] = (first ^ 1).into();
                            }
                            _ => paid["original"] = "Printed".into(),
                        }
                        **journal = serde_json::from_value(row).unwrap();
                        payments += 1;
                    }
                    assert_eq!(payments, 1);
                    let at = format!("{me:?}, {}, {changed}", shots[0].0);
                    let mut original = FastActorSessionV1::import_infoset_with_surface_v1(
                        &import_template(),
                        state,
                        0,
                        None,
                    );
                    check_halts(&mut original, &at);
                }
            }
        }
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
        check_numbers(departed_shots, 0);
        for which in 0..3 {
            check_numbers(changed_shots, which);
        }
    }

    /// Passes until the game halts at the waiting ability.
    fn check_halts(session: &mut FastActorSessionV1, at: &str) {
        for _ in 0..16 {
            assert!(!session.game_state().stack.is_empty(), "{at}: it resolved");
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let pass = menu.iter().position(|a| matches!(a, Semantic::Pass { .. }));
            if let Err(error) = resume_with(session, pass.unwrap() as u32) {
                let halt = "play halts after the decision: engine_halted:InvalidEffectContinuation";
                assert!(error.starts_with(halt), "{at}: {error}");
                return;
            }
        }
        panic!("{at}: neither halted nor resolved");
    }

    /// The payment or the tap of an Ornament that left doesn't agree with its
    /// waiting ability. The original game halts there, and an export must not
    /// repair that.
    #[test]
    fn issue1691_an_ornament_whose_payment_disagrees_still_halts() {
        let template = import_template();
        for me in [PlayerId::P0, PlayerId::P1] {
            let (shots, lists) = departed_shots(me, 0);
            for changed in ["controller", "tap_at"] {
                let mut state = shots[0].1.clone();
                let mut payments = 0;
                for event in state.engine.event_history.iter_mut() {
                    let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
                        continue;
                    };
                    let mut row = serde_json::to_value(&**journal).unwrap();
                    let Some(paid) = row.get_mut("BonderPaidV1") else {
                        continue;
                    };
                    if changed == "tap_at" {
                        paid["tap_at"] = 0.into();
                    } else {
                        let other = serde_json::to_value(me.opponent()).unwrap();
                        paid["source"]["controller"] = other;
                    }
                    **journal = serde_json::from_value(row).unwrap();
                    payments += 1;
                }
                assert_eq!(payments, 1);
                let at = format!("{me:?}, {changed}");
                let mut original = FastActorSessionV1::import_infoset_with_surface_v1(
                    &template,
                    state.clone(),
                    0,
                    None,
                );
                check_halts(&mut original, &at);
                for (mode, export) in EXPORT_MODES {
                    for viewer in [PlayerId::P0, PlayerId::P1] {
                        let at = format!("{at}, {mode}, {viewer:?}");
                        let out = export(&token_input(&state, viewer, &lists)).unwrap();
                        let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                        check_halts(&mut payload.import().unwrap(), &at);
                    }
                }
            }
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

/// Spells cast by paying X life (#1532). The payment is public, but the game
/// records it just before the cast that shows the card.
#[cfg(feature = "eternal-fixtures")]
mod life_payment {
    use super::*;
    use crate::cast_identity_v1::PublicIdentityV1;
    use crate::state::Step;

    pub(super) const DELUGE: &str = "Toxic Deluge";
    pub(super) const DELUGE_MANA: [(ManaColor, u8); 2] = [(ManaColor::B, 1), (ManaColor::C, 2)];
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
    pub(super) fn pay_life(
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

    /// Version 1 has no rule for a life payment. It refuses a viewer who had
    /// not seen the card, and while the spell waits everybody else as well.
    pub(super) const V1_HIDDEN: &str = "a CastLifeXPaidV1 event names a hidden object";
    const V1_WAITING: &str = "the export's stack continuation does not authenticate: \
         spell X disagrees with its additional life payment";

    /// `check`, and what each payment names in every export: the spell, while
    /// that cast waits on the stack. Later it names a placeholder, which
    /// shows the card only to the viewers in `knew`. The rest of the payment
    /// is unchanged, and the receipt of the same cast shows both players the
    /// card. Version 1 exports only a resolved spell, to the viewers in `knew`.
    fn check_payments(state: &GameState, lists: &[Vec<u16>; 2], label: &str, knew: &[PlayerId]) {
        let resolved = state.stack.is_empty();
        let next = if resolved {
            Next::Priority
        } else {
            Next::Settle
        };
        let exports =
            |mode: &str, viewer: PlayerId| mode != "v1" || (resolved && knew.contains(&viewer));
        for viewer in [PlayerId::P0, PlayerId::P1] {
            if !exports("v1", viewer) {
                let detail = if knew.contains(&viewer) {
                    V1_WAITING
                } else {
                    V1_HIDDEN
                };
                let result = export_v1_default(&token_input(state, viewer, lists));
                let at = format!("{label}, v1, {viewer:?}");
                assert_export_refused(result, RefusalCodeV1::R2, detail, &at);
            }
        }
        check_exports(state, lists, label, next, exports);
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                if !exports(mode, viewer) {
                    continue;
                }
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
    /// life and for two. After version 1 both views export while the spell
    /// waits, once it has resolved and on the caster's next turn. The exported
    /// spell resolves with the same X as the real one.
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
            for (mode, export) in &EXPORT_MODES[1..] {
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

    /// Games that look the same to a viewer export the same bytes, or version
    /// 1 refuses them in the same words. The opponent does not learn which of
    /// two copies the life paid for, how often that copy had moved, or whether
    /// the caster holds the other. The caster learns nothing of the opponent's
    /// hand.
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
                            export(&token_input(state, viewer, &lists)).map(|out| out.bytes)
                        };
                        let first = bytes(&worlds[0]);
                        if mode != "v1" {
                            assert!(first.is_ok(), "{at}: {:?}", first.as_ref().err());
                        }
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
    /// it did before #1532. After version 1 the spell also exports while it
    /// waits.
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
    /// opponent may not look at it. Every export after version 1 refuses both
    /// games in the same words, before the life payment, while the spell waits
    /// and after it has resolved. Version 1 shows such a creature. It refuses
    /// both games in the same words once the life is paid.
    #[test]
    fn issue1532_a_paid_life_shows_no_face_down_creature() {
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
                    for (mode, export) in EXPORT_MODES {
                        let detail = match mode {
                            "v1" if when == "before the cast" => continue,
                            "v1" => V1_HIDDEN,
                            _ => "active face-down object is not representable in infoset v2",
                        };
                        assert_export_refused(
                            export(&token_input(state, me.opponent(), &lists)),
                            RefusalCodeV1::R2,
                            detail,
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
    use super::life_payment::{decks, in_hand, pay_life, DELUGE, DELUGE_MANA, V1_HIDDEN};
    use super::*;
    use crate::card_def::CARD_DEFS;
    use crate::infoset_v1::export::{R1_SAME_NAME_HAND_REVEAL_DETAIL, R2_LOST_EQUAL_CARD_DETAIL};
    use crate::infoset_v1::rewrite::{tagged_value, ClassV1, RefV1, ResolvedV1, WalkerV1};
    use crate::state::Step;

    const AEGIS: &str = "Assimilation Aegis";
    pub(super) const SAHEELI: &str = "Saheeli, Sublime Artificer";
    pub(super) const BOTH: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
    pub(super) const BLUE: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 1)];
    /// Version 1 says this of every Metamorph that entered without being
    /// cast, and every version says it of a name for Meddling Mage.
    pub(super) const NAMED: &str =
        "Meddling Mage named entry is unavailable in this infoset export";
    const TWO: [(ManaColor, u8); 1] = [(ManaColor::C, 2)];
    pub(super) const THREE: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 2)];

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

    pub(super) fn def(name: &str) -> u16 {
        card_id_by_name(name).unwrap()
    }

    pub(super) fn shown(state: &GameState, id: ObjectId) -> &'static str {
        CARD_DEFS[usize::from(state.objects.get(id).card_def)].name
    }

    /// Each player holds the first five cards of their list, and basic lands
    /// fill both lists up. `me` starts. With Absorbing Man the opponent does,
    /// because he has to enter before a main phase of `me` begins.
    pub(super) fn deal(me: PlayerId, mine: &[&str], theirs: &[&str]) -> (GameState, [Vec<u16>; 2]) {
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

    /// Exchange the fifth card in one hand with the top of its library.
    /// The other player sees the same play and the same public decklists.
    pub(super) fn check_hidden_land_swap(
        me: PlayerId,
        mine: &[&'static str],
        theirs: &[&'static str],
        play: impl Fn(&mut GameState),
    ) {
        let world = |swap: Option<PlayerId>| {
            let cards = |player, hand: &[&'static str]| {
                assert!(hand.len() <= 4);
                let mut names = hand.to_vec();
                names.resize(4, "Forest");
                names.extend(["Plains", "Swamp"]);
                if swap == Some(player) {
                    names.swap(4, 5);
                }
                names
            };
            let (mut state, lists) = deal(me, &cards(me, mine), &cards(me.opponent(), theirs));
            play(&mut state);
            (state, lists)
        };
        let (state, lists) = world(None);
        for viewer in BOTH {
            let hidden = viewer.opponent();
            let (other, _) = world(Some(hidden));
            let has_plains = |game: &GameState| {
                game.players[hidden.index()]
                    .hand
                    .iter()
                    .any(|&id| shown(game, id) == "Plains")
            };
            assert!(has_plains(&state) && !has_plains(&other));
            for (mode, export) in &EXPORT_MODES[1..] {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let read = |game| {
                    export(&token_input(game, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                        .bytes
                };
                assert!(read(&state) == read(&other), "{at}: revealed a hidden land");
            }
        }
    }

    pub(super) fn put(state: &mut GameState, object: ObjectId, zone: Zone) {
        propose_and_commit(state, ProposedEvent::zone_change(object, zone));
        assert_eq!(state.objects.get(object).zone, zone);
    }

    /// The exports that know what a copy on a permanent is. Version 1 doesn't,
    /// so it refuses every game with the record of one, for both viewers and
    /// always in the same words.
    pub(super) fn modes(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
    ) -> &'static [(&'static str, ExportModeV1)] {
        const ALL: &[(&str, ExportModeV1)] = &EXPORT_MODES;
        let saved = serde_json::to_value(state).unwrap();
        let field = if saved.pointer("/standard_v1/aegis_copies").is_some() {
            "aegis"
        } else if saved.pointer("/standard_v1/copied_card_defs").is_some() {
            "copied_card_defs"
        } else {
            return ALL;
        };
        let tuple = format!("an unregistered tuple holds an object and numbers under `{field}`");
        let mut history = state.engine.event_history.iter();
        let uncast = history.any(|e| matches!(e, CommittedEvent::MeddlingMageEntryV1 { .. }));
        let (code, detail) = if uncast {
            (RefusalCodeV1::R3, NAMED)
        } else {
            (RefusalCodeV1::R2, tuple.as_str())
        };
        for viewer in BOTH {
            assert_export_refused(
                export_v1_default(&token_input(state, viewer, lists)),
                code,
                detail,
                &format!("{label}, v1, {viewer:?}"),
            );
        }
        &ALL[1..]
    }

    /// The shared check, for the exports in [`modes`].
    pub(super) fn check(state: &GameState, lists: &[Vec<u16>; 2], label: &str, next: Next) {
        let known = modes(state, lists, label);
        check_exports(state, lists, label, next, |mode, _| {
            known.iter().any(|(name, _)| *name == mode)
        });
    }

    /// `games` look the same to `viewer`, so each export in [`modes`] has the
    /// same bytes for all of them.
    pub(super) fn check_alike(
        games: &[&GameState],
        lists: &[Vec<u16>; 2],
        viewer: PlayerId,
        label: &str,
    ) {
        let mut first = Vec::new();
        for (index, game) in games.iter().enumerate() {
            for (position, &(mode, export)) in modes(game, lists, label).iter().enumerate() {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(game, viewer, lists));
                let bytes = out.unwrap_or_else(|error| panic!("{at}: {error:?}")).bytes;
                if index == 0 {
                    first.push(bytes);
                } else {
                    let same = bytes == first[position];
                    assert!(same, "{at} can tell game {index} from game 0");
                }
            }
        }
    }

    /// `viewer` has lost sight of one of two equal cards. Each export after
    /// version 1 refuses all of `games` in the same words.
    pub(super) fn check_lost(
        games: &[&GameState],
        lists: &[Vec<u16>; 2],
        viewer: PlayerId,
        label: &str,
    ) {
        for game in games {
            let known = modes(game, lists, label).iter();
            for &(mode, export) in known.filter(|(mode, _)| *mode != "v1") {
                assert_export_refused(
                    export(&token_input(game, viewer, lists)),
                    RefusalCodeV1::R2,
                    R2_LOST_EQUAL_CARD_DETAIL,
                    &format!("{label}, {mode}, {viewer:?}"),
                );
            }
        }
    }

    /// `state` as it is, and every export of it in [`modes`] as a loaded game.
    /// Each comes with the numbers that `objects` have there. Start at the
    /// exported position, before the session can pass for both players.
    pub(super) fn with_loaded_games<const N: usize>(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
        objects: [ObjectId; N],
    ) -> Vec<(String, GameState, [ObjectId; N])> {
        let mut games = vec![(label.to_string(), state.clone(), objects)];
        for &(mode, export) in modes(state, lists, label) {
            for viewer in BOTH {
                let at = format!("{label}, {mode}, {viewer:?}");
                let out = export(&token_input(state, viewer, lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let game = super::super::timestamps::imported(&out, viewer, &at);
                let numbers = objects.map(|object| number(&out, object).unwrap());
                games.push((at, game, numbers));
            }
        }
        games
    }

    /// Passes, never attacks, keeps triggers in their order, and takes the
    /// first of `picks` that a choice offers, or nothing.
    pub(super) fn reply(decision: &Decision, picks: &[ObjectId]) -> Action {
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
            // Minsc can create a second Boo at upkeep.
            Decision::ChooseLegendPermanent { candidates, .. } => {
                Action::ChooseLegendPermanent(candidates[0])
            }
            // The first creature that Phantasmal Image or Superior Spider-Man
            // can copy.
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            Decision::ChooseTargets { legal_targets, .. } => {
                pick(legal_targets).map_or(Action::FinishEffectSelection, Action::ChooseTarget)
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish,
                ..
            } => match pick(legal_targets) {
                Some(target) => Action::ChooseEffectTarget(target),
                None if *can_finish => Action::FinishEffectSelection,
                // An order that has to be given, as after scry.
                None => Action::ChooseEffectTarget(legal_targets[0]),
            },
            other => panic!("no answer for {other:?}"),
        }
    }

    /// Replies until a player has priority and `done` holds. Each Pithing
    /// Needle names itself, so that it stops no ability.
    pub(super) fn reply_until(
        state: &mut GameState,
        picks: &[ObjectId],
        done: impl Fn(&GameState) -> bool,
    ) {
        for _ in 0..200 {
            let decision = advance_until_decision(state);
            if matches!(decision, Decision::CastSpellOrPass { .. }) && done(state) {
                return;
            }
            let action = match decision {
                Decision::ChooseEffectOption { player, source, .. }
                    if shown(state, source) == "Pithing Needle" =>
                {
                    let names = crate::eternal_lurrus_v1::needle_name_options(state, player);
                    let own = names.iter().position(|&name| name == def("Pithing Needle"));
                    Action::ChooseEffectOption(own.unwrap() as u16)
                }
                _ => reply(&decision, picks),
            };
            act(state, action).unwrap();
        }
        panic!("the game never got there");
    }

    pub(super) fn settle(state: &mut GameState, picks: &[ObjectId]) {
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
    pub(super) fn pass_turns(state: &mut GameState, turns: u32, picks: &[ObjectId]) {
        let goal = turns_begun(state) + turns;
        reply_until(state, picks, |state| {
            turns_begun(state) >= goal && state.step == Step::Main1 && state.stack.is_empty()
        });
    }

    pub(super) fn cast(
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
    pub(super) fn activate(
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
    pub(super) fn play_copy(state: &mut GameState, me: PlayerId, card: ObjectId, donor: ObjectId) {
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
    /// last spell that was cast. If that spell was cast again after it went back
    /// to the hand, the opponent's exports refuse until the next one, copy or
    /// not.
    pub(super) fn cast_free(state: &mut GameState, me: PlayerId, name: &str) {
        let spell = in_hand(state, me, name);
        cast(state, me, spell, &[], &[]);
    }

    /// `me` casts Engineered Explosives for one mana of each of `colors`, and
    /// the game saves how many there were.
    pub(super) fn cast_explosives(
        state: &mut GameState,
        me: PlayerId,
        card: ObjectId,
        colors: &[ManaColor],
    ) {
        let mana: Vec<_> = colors.iter().map(|&color| (color, 1)).collect();
        float(state, me, &mana);
        act(state, Action::CastSpell(card)).unwrap();
        let x = advance_until_decision(state);
        assert!(matches!(x, Decision::ChooseEffectOption { .. }), "{x:?}");
        act(state, Action::ChooseEffectOption(colors.len() as u16)).unwrap();
        settle(state, &[]);
        assert_eq!(state.objects.get(card).counters.charge, colors.len() as i32);
    }

    /// How many color counts of Engineered Explosives the game has saved.
    fn color_counts(state: &GameState) -> usize {
        let saved = state.eternal_v1.as_ref();
        saved.map_or(0, |saved| saved.s1b.explosives.len())
    }

    fn clues(state: &GameState, player: PlayerId) -> usize {
        let cards = state.players[player.index()].battlefield.iter();
        cards
            .filter(|&&id| shown(state, id) == "Clue Token")
            .count()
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
    pub(super) fn number(out: &InfosetV1, object: ObjectId) -> Option<ObjectId> {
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
    pub(super) fn check_records(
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
        for &(mode, export) in modes(state, lists, label) {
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
                for &(mode, export) in modes(state, &lists, label) {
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
                check(state, &lists, &at, Next::Turns(2));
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

    /// Absorbing Man copied a Thespian's Stage that is a copy of Great Furnace, so
    /// he has the ability that Stage keeps, and his saved copy says so. Every
    /// export has that mark, and the loaded game can use the ability. The mark
    /// is the only new thing in it, and a game without it has nothing new. It
    /// tells a player nothing about the hidden cards of the other one.
    #[test]
    fn issue1557_absorbing_man_keeps_his_copied_ability_in_every_export() {
        const MARK: &str = "copied_stage_ability";
        fn saved_copy(state: &GameState) -> serde_json::Value {
            let saved = serde_json::to_value(state).unwrap();
            let copies = &saved["eternal_v1"]["c8c"]["absorbing_copies"];
            assert_eq!(copies.as_array().unwrap().len(), 1);
            copies[0].clone()
        }
        let man = By::AbsorbingMan.cards()[0];
        let [stage, furnace] = By::Stage.cards();
        let mine = [man, stage, "Swamp", "Mountain", "Plains"];
        let my_others = [man, stage, "Plains", "Forest", "Swamp", "Mountain"];
        let theirs = ["Lightning Bolt", furnace, "Swamp", "Mountain", "Plains"];
        let their_others = [
            "Island",
            furnace,
            "Swamp",
            "Island",
            "Mountain",
            "Lightning Bolt",
            "Plains",
        ];
        for me in BOTH {
            let opponent = me.opponent();
            let world = |mine: &[&str], theirs: &[&str]| {
                let (mut state, lists) = deal(me, mine, theirs);
                let [man, stage] = [man, stage].map(|name| in_hand(&state, me, name));
                let [donor, swamp] = [furnace, "Swamp"].map(|name| in_hand(&state, opponent, name));
                for card in [donor, swamp, stage, man] {
                    put(&mut state, card, Zone::Battlefield);
                }
                reply_until(&mut state, &[], |state| state.priority_player == me);
                activate(&mut state, me, stage, &TWO, &[donor]);
                assert_eq!(shown(&state, stage), furnace);
                pass_turns(&mut state, 1, &[stage]);
                assert_eq!(state.active_player, me);
                assert_eq!(shown(&state, man), furnace);
                assert_eq!(saved_copy(&state)[MARK], true);
                // The opponent keeps a response, so that no pass is forced.
                float(&mut state, opponent, &[(ManaColor::R, 1)]);
                (state, lists, [man, swamp])
            };
            let (state, lists, objects) = world(&mine, &theirs);
            let label = format!("owner {me:?}");
            check(&state, &lists, &label, Next::Turns(2));
            let (other, ..) = world(&mine, &their_others);
            check_alike(&[&state, &other], &lists, me, &label);
            let (other, ..) = world(&my_others, &theirs);
            check_alike(&[&state, &other], &lists, opponent, &label);

            let mut unmarked = state.clone();
            let eternal = unmarked.eternal_v1.as_mut().unwrap();
            eternal.c8c.absorbing_copies[0].copied_stage_ability = false;
            for &(mode, export) in modes(&state, &lists, &label) {
                for viewer in BOTH {
                    let at = format!("{label}, {mode}, {viewer:?}");
                    let [with, without] = [&state, &unmarked]
                        .map(|state| export(&token_input(state, viewer, &lists)).unwrap());
                    let copy = saved_copy(&with.state);
                    let host = number(&with, objects[0]).unwrap();
                    assert_eq!(copy["host"]["object"], host.0, "{at}");
                    assert_eq!(copy[MARK], true, "{at}");
                    let named = [&with, &without]
                        .map(|out| String::from_utf8_lossy(&out.bytes).matches(MARK).count());
                    assert_eq!(named, [1, 0], "{at}");
                    let mut cleared = with.state.clone();
                    let eternal = cleared.eternal_v1.as_mut().unwrap();
                    eternal.c8c.absorbing_copies[0].copied_stage_ability = false;
                    assert_eq!(
                        serde_json::to_value(&cleared).unwrap(),
                        serde_json::to_value(&without.state).unwrap(),
                        "{at}"
                    );
                }
            }

            let own = &CARD_DEFS[usize::from(def(furnace))].activated_abilities;
            let kept = u8::try_from(own.len()).unwrap();
            for (at, mut game, [man, swamp]) in with_loaded_games(&state, &lists, &label, objects) {
                float(&mut game, me, &TWO);
                act(&mut game, Action::ActivateAbility(man, kept)).unwrap();
                settle(&mut game, &[swamp]);
                assert_eq!(shown(&game, man), "Swamp", "{at}");
            }
        }
    }

    /// `source` triggers when the next main phase of its controller begins. An
    /// export shows its earlier casts with placeholders of the same name in the
    /// command zone. They have no ability there, so every loaded game has that
    /// one trigger too.
    fn check_one_trigger(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
        [source, target]: [ObjectId; 2],
        name: &str,
    ) {
        let games = with_loaded_games(state, lists, label, [source, target]);
        for (index, (at, mut game, [source, target])) in games.into_iter().enumerate() {
            let placeholder = game
                .objects
                .iter()
                .any(|(_, object)| object.zone == Zone::Command && object.card_def == def(name));
            assert_eq!(placeholder, index > 0, "{at}");
            let goal = turns_begun(&game) + 2;
            reply_until(&mut game, &[target], |state| {
                turns_begun(state) >= goal && state.step == Step::Main1
            });
            let waiting: Vec<_> = game.stack.iter().map(|row| row.source).collect();
            assert_eq!(waiting, [source], "{at}");
        }
    }

    /// Absorbing Man was cast once, or went back to the hand and was cast
    /// again. After that Lotus Petal is cast, for the reason in [`cast_free`].
    #[test]
    fn issue1534_absorbing_man_triggers_once_in_every_export() {
        for me in BOTH {
            let [own, ring] = By::AbsorbingMan.cards();
            let petal = "Lotus Petal";
            let (mut state, lists) = deal(me, &[own, petal], &["Lightning Bolt", ring]);
            let man = in_hand(&state, me, own);
            let ring = in_hand(&state, me.opponent(), ring);
            put(&mut state, ring, Zone::Battlefield);
            pass_turns(&mut state, 1, &[]);
            let mana = [(ManaColor::G, 1), (ManaColor::U, 1), (ManaColor::C, 1)];
            cast(&mut state, me, man, &mana, &[]);
            check_one_trigger(&state, &lists, "cast once", [man, ring], own);
            put(&mut state, man, Zone::Hand);
            cast(&mut state, me, man, &mana, &[]);
            cast_free(&mut state, me, petal);
            check_one_trigger(&state, &lists, "cast twice", [man, ring], own);
        }
    }

    /// Thousand Moons Smithy is a copy of Sol Ring until the turn ends.
    #[test]
    fn issue1534_a_copied_smithy_triggers_once_in_every_export() {
        for me in BOTH {
            let own = "Thousand Moons Smithy";
            let (mut state, lists) = deal(me, &[own, SAHEELI, "Sol Ring"], &["Lightning Bolt"]);
            let [smithy, saheeli, ring] =
                [own, SAHEELI, "Sol Ring"].map(|name| in_hand(&state, me, name));
            put(&mut state, ring, Zone::Battlefield);
            let mana = [(ManaColor::W, 2), (ManaColor::C, 2)];
            cast(&mut state, me, smithy, &mana, &[]);
            let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
            cast(&mut state, me, saheeli, &mana, &[]);
            activate(&mut state, me, saheeli, &[], &[smithy, ring]);
            assert_eq!(shown(&state, smithy), "Sol Ring");
            check_one_trigger(&state, &lists, "copied", [smithy, ring], own);
        }
    }

    /// As [`check`], for a waiting ability whose source went back to the hand
    /// of `me`. The opponent's exports refuse that for every card, copy or not.
    fn check_source_in_hand(state: &GameState, lists: &[Vec<u16>; 2], label: &str, me: PlayerId) {
        let template = import_template();
        let mut original =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, state.clone(), 0, None);
        play(&mut original, Next::Settle, label);
        for &(mode, export) in modes(state, lists, label) {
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
                let [game, original] = [&imported, &original].map(|played| played.game_state());
                assert_same_outcome(Next::Settle, game, original, &at);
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
    /// kept to copy another land. That ability stays valid after the Stage
    /// went back to its hand. A Stage that is still there shows the new land.
    #[test]
    fn issue1560_the_kept_ability_of_a_departed_stage_exports_and_resolves() {
        for me in BOTH {
            let [own, furnace] = By::Stage.cards();
            let theirs = ["Lightning Bolt", furnace, "Strip Mine"];
            let (mut state, lists) = deal(me, &[own], &theirs);
            let [furnace, second] =
                [furnace, theirs[2]].map(|name| in_hand(&state, me.opponent(), name));
            for land in [furnace, second] {
                put(&mut state, land, Zone::Battlefield);
            }
            let stage = in_hand(&state, me, own);
            play_copy(&mut state, me, stage, furnace);
            pass_turns(&mut state, 2, &[]);
            float(&mut state, me, &TWO);
            act(&mut state, Action::ActivateAbility(stage, 0)).unwrap();
            act(&mut state, Action::ChooseTarget(Target::Object(second))).unwrap();
            advance_until_decision(&mut state);
            for zone in [Zone::Battlefield, Zone::Graveyard, Zone::Hand] {
                let mut left = state.clone();
                if zone != Zone::Battlefield {
                    put(&mut left, stage, zone);
                }
                let label = format!("the kept ability waits, {zone:?}");
                let after = check_waiting(left, &lists, &label, me, stage);
                let now = if zone == Zone::Battlefield {
                    theirs[2]
                } else {
                    own
                };
                assert_eq!(after.objects.get(stage).zone, zone);
                assert_eq!(shown(&after, stage), now, "{label}");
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

    /// One of two equal cards enters and goes back to the hand. Then one of the
    /// two is cast. The game replaces the first color count, or the first name
    /// chosen for Pithing Needle, if the same card enters again, and otherwise
    /// keeps it. An export would tell the opponent which of the two cards it
    /// was. So it refuses every such game, whether Thespian's Stage has become
    /// a copy or an unseen Toxic Deluge was paid with 1 life. The owner sees
    /// their own hand. If neither card goes back, every export works.
    #[test]
    fn issue1560_no_export_tells_which_of_two_equal_cards_was_cast() {
        let [stage, furnace] = By::Stage.cards();
        let [explosives, needle] = ["Engineered Explosives", "Pithing Needle"];
        let [chain, petal] = ["Chain of Vapor", "Lotus Petal"];
        let counts = "/eternal_v1/s1b/explosives";
        let names = "/eternal_v1/lurrus/needle_names";
        for (opening, own, entries) in [
            (stage, By::Metamorph.cards()[0], counts),
            (stage, explosives, counts),
            (stage, needle, names),
            (DELUGE, needle, names),
        ] {
            for me in BOTH {
                let mine = [opening, own, own, chain, petal];
                let theirs = ["Lightning Bolt", furnace, explosives];
                let lists = deal(me, &mine, &theirs).1;
                let world = |first: usize, second: usize, goes_back: bool| {
                    let (mut state, _) = deal(me, &mine, &theirs);
                    let mut equal = state.players[me.index()].hand.clone();
                    equal.retain(|&id| shown(&state, id) == own);
                    let [opener, chain] = [opening, chain].map(|name| in_hand(&state, me, name));
                    let [furnace, donor] =
                        [furnace, explosives].map(|name| in_hand(&state, me.opponent(), name));
                    for card in [furnace, donor] {
                        put(&mut state, card, Zone::Battlefield);
                    }
                    if opening == stage {
                        play_copy(&mut state, me, opener, furnace);
                    } else {
                        cast(&mut state, me, opener, &DELUGE_MANA, &[]);
                        assert_eq!(state.players[me.index()].life, 19);
                    }
                    let enter = |state: &mut GameState, card: ObjectId| {
                        if own == explosives {
                            cast_explosives(state, me, card, &[ManaColor::U]);
                        } else if own == needle {
                            cast(state, me, card, &[(ManaColor::C, 1)], &[]);
                        } else {
                            play_copy(state, me, card, donor);
                        }
                    };
                    enter(&mut state, equal[first]);
                    if goes_back {
                        // Its controller could sacrifice the Stage for a copy
                        // of the Chain, but doesn't.
                        cast(&mut state, me, chain, &[(ManaColor::U, 1)], &[equal[first]]);
                        assert_eq!(state.objects.get(equal[first]).zone, Zone::Hand);
                    }
                    enter(&mut state, equal[second]);
                    cast_free(&mut state, me, petal);
                    // The opponent keeps a response, so that no pass is forced.
                    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                    let saved = serde_json::to_value(&state).unwrap();
                    let rows = saved.pointer(entries).unwrap().as_array().unwrap().len();
                    assert_eq!(rows, if first == second { 1 } else { 2 }, "{own}");
                    state
                };
                let games = [[0, 0], [0, 1], [1, 0], [1, 1]]
                    .map(|[first, second]| world(first, second, true));
                let label = format!("{opening}, {own}, owner {me:?}");
                check_lost(&games.each_ref(), &lists, me.opponent(), &label);
                if opening == DELUGE {
                    for state in &games {
                        let result = export_v1_default(&token_input(state, me.opponent(), &lists));
                        assert_export_refused(result, RefusalCodeV1::R2, V1_HIDDEN, &label);
                    }
                }
                for state in &games[..2] {
                    check_exports(state, &lists, &label, Next::Turns(2), |mode, viewer| {
                        viewer == me && mode != "v1"
                    });
                }
                let both_stay = world(0, 1, false);
                let label = format!("{label}, both stay");
                check_exports(&both_stay, &lists, &label, Next::Turns(2), |mode, _| {
                    mode != "v1"
                });
            }
        }
    }

    /// Disruptor Flute and Phyrexian Revoker name either face of the opponent's
    /// Tamiyo, whose front face is up. Both players know the name, so it holds
    /// in every export, and it stops her in the front case only (#1828).
    #[test]
    fn issue1828_flute_and_revoker_keep_either_name_in_every_export() {
        use crate::eternal_sideboard_s1a_v1::statics::activation_allowed;
        use crate::eternal_vintage_e7b_v1::statics::activations_prohibited;

        let student = "Tamiyo, Inquisitive Student";
        let id = def(student);
        for me in BOTH {
            for (namer, rows) in [
                ("Disruptor Flute", "/eternal_v1/s1a/flute_names"),
                ("Phyrexian Revoker", "/eternal_v1/e7b/revoker_names"),
            ] {
                let chosen = |state: &GameState| {
                    let saved = serde_json::to_value(state).unwrap();
                    saved.pointer(rows).unwrap()[0][1].clone()
                };
                let (mut state, lists) = deal(me, &[namer], &[student]);
                let tamiyo = in_hand(&state, me.opponent(), student);
                put(&mut state, tamiyo, Zone::Battlefield);
                let card = in_hand(&state, me, namer);
                cast_to_copy_choice(&mut state, me, card, &TWO, &[]);
                if namer == "Disruptor Flute" {
                    let mut letters = crate::eternal_vintage_v1::nameable_definitions().iter();
                    let letter = letters.position(|ids| ids.contains(&id)).unwrap();
                    act(&mut state, Action::ChooseEffectOption(letter as u16)).unwrap();
                }
                let decision = advance_until_decision(&mut state);
                let Decision::ChooseEffectOption { option_count, .. } = decision else {
                    panic!("{namer}, {me:?}: {decision:?}");
                };
                let games: Vec<_> = (0..option_count)
                    .map(|option| {
                        let mut state = state.clone();
                        act(&mut state, Action::ChooseEffectOption(option)).unwrap();
                        settle(&mut state, &[]);
                        state
                    })
                    .collect();
                for (name, stopped) in [
                    (serde_json::json!(id), true),
                    (serde_json::json!({ "back": id }), false),
                ] {
                    let label = format!("{namer}, {name} named, {me:?}");
                    let check = |state: &GameState, at: &str| {
                        assert_eq!(chosen(state), name, "{at}");
                        let battlefield = &state.players[me.opponent().index()].battlefield;
                        let [tamiyo] = battlefield.as_slice() else {
                            panic!("{at}: {battlefield:?}");
                        };
                        let prohibited = !activation_allowed(state, *tamiyo)
                            || activations_prohibited(state, *tamiyo);
                        assert_eq!(prohibited, stopped, "{at}");
                    };
                    let game = games.iter().find(|&state| chosen(state) == name);
                    let game = game.unwrap_or_else(|| panic!("{label}: not offered"));
                    check(game, &label);
                    for (mode, export) in &EXPORT_MODES[1..] {
                        for viewer in BOTH {
                            let at = format!("{label}, {mode}, {viewer:?}");
                            let out = export(&token_input(game, viewer, &lists))
                                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                            check(&out.state, &at);
                        }
                    }
                }
            }
        }
    }

    /// The opponent's Tamiyo is a planeswalker. Pithing Needle names that face
    /// and stops her abilities, or names her front face and doesn't. Both
    /// players know the name, so it holds in every export: as it is, loaded
    /// from its bytes, and renumbered. Each loaded game plays on to the main
    /// phase in which her controller could use her (#1828).
    #[test]
    fn issue1828_a_named_back_face_stays_in_every_export() {
        use crate::eternal_lurrus_v1::{activation_allowed, needle_menu, ChosenCardNameV1};

        let [needle, student] = ["Pithing Needle", "Tamiyo, Inquisitive Student"];
        for me in BOTH {
            let opponent = me.opponent();
            // The only permanent of the opponent, who plays no land.
            let tamiyo_in = |state: &GameState, at: &str| {
                let battlefield = &state.players[opponent.index()].battlefield;
                let [tamiyo] = battlefield.as_slice() else {
                    panic!("{at}: {battlefield:?}");
                };
                assert_eq!(state.objects.get(*tamiyo).v4.face_index, 1, "{at}");
                *tamiyo
            };
            let (mut state, lists) = deal(me, &[needle], &[student]);
            let tamiyo = in_hand(&state, opponent, student);
            put(&mut state, tamiyo, Zone::Battlefield);
            // The opponent's third draw of a turn. The hands were dealt in the
            // first turn, so it has to be a later one.
            pass_turns(&mut state, 1, &[]);
            for _ in 0..2 {
                propose_and_commit(&mut state, ProposedEvent::draw(opponent));
            }
            settle(&mut state, &[]);
            assert_eq!(tamiyo_in(&state, "after three draws"), tamiyo);
            pass_turns(&mut state, 1, &[]);
            let needle = in_hand(&state, me, needle);
            cast_to_copy_choice(&mut state, me, needle, &[(ManaColor::C, 1)], &[]);
            let student = def(student);
            for (name, usable) in [
                (ChosenCardNameV1::Back { back: student }, false),
                (ChosenCardNameV1::Front(student), true),
            ] {
                let mut state = state.clone();
                let menu = needle_menu(&state, me);
                let option = menu.iter().position(|&offered| offered == name).unwrap();
                act(&mut state, Action::ChooseEffectOption(option as u16)).unwrap();
                settle(&mut state, &[]);
                assert_eq!(activation_allowed(&state, tamiyo), usable);
                let label = format!("{name:?} named, {me:?}");
                check_exports_and(
                    &state,
                    &lists,
                    &label,
                    Next::Turns(1),
                    |_, _| true,
                    |session, at| {
                        let state = session.game_state();
                        let turn = (state.active_player, state.step);
                        assert_eq!(turn, (opponent, Step::Main1), "{at}");
                        let tamiyo = tamiyo_in(state, at);
                        assert_eq!(activation_allowed(state, tamiyo), usable, "{at}");
                        let menu = session.diagnostic_current_action_semantics().unwrap();
                        // All her abilities are loyalty abilities.
                        let offered = menu.iter().any(|action| {
                            matches!(action, Semantic::ActivateAbility { source, .. }
                                if source.arena_id == tamiyo.0)
                        });
                        assert_eq!(offered, usable, "{at}: {menu:?}");
                    },
                );
                for (mode, export) in EXPORT_MODES {
                    for viewer in BOTH {
                        let at = format!("{label}, {mode}, {viewer:?}");
                        let out = export(&token_input(&state, viewer, &lists)).unwrap();
                        let names = &out.state.eternal_v1.as_ref().unwrap().lurrus.needle_names;
                        let names: Vec<_> = names.iter().map(|&(_, name)| name).collect();
                        assert_eq!(names, [name], "{at}");
                        let tamiyo = tamiyo_in(&out.state, &at);
                        assert_eq!(activation_allowed(&out.state, tamiyo), usable, "{at}");
                    }
                }
            }
        }
    }

    /// One of two equal Needles goes back to the hand, one of the two is cast,
    /// and then Toxic Deluge for 1 life. #1532 allows an export while the
    /// Deluge waits, and later for an opponent who had not seen it before its
    /// cast. That would tell which Needle was cast, so both games are refused
    /// in the same words. An opponent who had seen the Deluge, in exile with
    /// Reckless Impulse, gets an export once it has resolved, and always the
    /// same one: it leaves out the name chosen for a Needle that is back in the
    /// hand (#1750).
    #[test]
    fn issue1532_a_lost_equal_card_refuses_only_new_exports() {
        let [impulse, needle, chain] = ["Reckless Impulse", "Pithing Needle", "Chain of Vapor"];
        for me in BOTH {
            for seen in [false, true] {
                // The Impulse exiles the sixth card.
                let mut mine = [impulse, needle, needle, chain, DELUGE, "Swamp"];
                if seen {
                    mine.swap(4, 5);
                }
                let lists = deal(me, &mine, &["Lightning Bolt"]).1;
                let mut games = [0, 1].map(|second| {
                    let (mut state, _) = deal(me, &mine, &["Lightning Bolt"]);
                    let mut equal = state.players[me.index()].hand.clone();
                    equal.retain(|&id| shown(&state, id) == needle);
                    let [impulse, chain] = [impulse, chain].map(|name| in_hand(&state, me, name));
                    let spell = if seen {
                        state.players[me.index()].library[0]
                    } else {
                        in_hand(&state, me, DELUGE)
                    };
                    let red = [(ManaColor::R, 1), (ManaColor::C, 1)];
                    cast(&mut state, me, impulse, &red, &[]);
                    cast(&mut state, me, equal[0], &[(ManaColor::C, 1)], &[]);
                    cast(&mut state, me, chain, &[(ManaColor::U, 1)], &[equal[0]]);
                    assert_eq!(state.objects.get(equal[0]).zone, Zone::Hand);
                    cast(&mut state, me, equal[second], &[(ManaColor::C, 1)], &[]);
                    pay_life(&mut state, me, spell, &DELUGE_MANA, 1);
                    state
                });
                let label = format!("owner {me:?}, seen: {seen}");
                let waiting = format!("{label}, waiting");
                check_lost(&games.each_ref(), &lists, me.opponent(), &waiting);
                for state in &mut games {
                    pass_until_stack_empty(state);
                }
                if !seen {
                    check_lost(&games.each_ref(), &lists, me.opponent(), &label);
                    continue;
                }
                check_alike(&games.each_ref(), &lists, me.opponent(), &label);
                for state in &games {
                    check_exports(state, &lists, &label, Next::Priority, |_, viewer| {
                        viewer != me
                    });
                }
            }
        }
    }

    /// Liquimetal Coating and Saheeli make a Forest a copy of Pithing Needle,
    /// and the game asks for a name each time. One Forest goes back to the
    /// hand, after it was a copy or before any Forest was one. Later one of two
    /// equal Forests is played and becomes a copy. An export would tell the
    /// opponent which one it was, so it refuses every such game, also after the
    /// copy has ended. The owner sees their own hand.
    #[test]
    fn issue1560_no_export_tells_which_of_two_forests_became_a_copy() {
        let [coating, needle] = ["Liquimetal Coating", "Pithing Needle"];
        let mine = [coating, needle, SAHEELI, "Simic Growth Chamber", "Forest"];
        for me in BOTH {
            let lists = deal(me, &mine, &["Lightning Bolt"]).1;
            for copied_before in [true, false] {
                let games = [true, false].map(|same| {
                    let (mut state, _) = deal(me, &mine, &["Lightning Bolt"]);
                    let [coating, needle, saheeli, chamber, forest] =
                        mine.map(|name| in_hand(&state, me, name));
                    cast(&mut state, me, coating, &TWO, &[]);
                    cast(&mut state, me, needle, &[(ManaColor::C, 1)], &[]);
                    let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
                    cast(&mut state, me, saheeli, &mana, &[]);
                    let become_copy = |state: &mut GameState, land: ObjectId| {
                        activate(state, me, coating, &[], &[land]);
                        activate(state, me, saheeli, &[], &[land, needle]);
                        assert_eq!(shown(state, land), "Pithing Needle");
                    };
                    act(&mut state, Action::PlayLand(forest)).unwrap();
                    if copied_before {
                        become_copy(&mut state, forest);
                    }
                    pass_turns(&mut state, 2, &[]);
                    act(&mut state, Action::PlayLand(chamber)).unwrap();
                    settle(&mut state, &[forest]);
                    assert_eq!(state.objects.get(forest).zone, Zone::Hand);
                    pass_turns(&mut state, 2, &[]);
                    let mut hand = state.players[me.index()].hand.iter().copied();
                    let land = hand
                        .find(|&id| shown(&state, id) == "Forest" && (id == forest) == same)
                        .unwrap();
                    act(&mut state, Action::PlayLand(land)).unwrap();
                    become_copy(&mut state, land);
                    let mut ended = state.clone();
                    pass_turns(&mut ended, 1, &[]);
                    assert_eq!(shown(&ended, land), "Forest");
                    [state, ended].map(|mut state| {
                        // The opponent keeps a response, so that no pass is
                        // forced.
                        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                        state
                    })
                });
                for (position, when) in ["copied", "ended"].iter().enumerate() {
                    let label = format!("owner {me:?}, copied before: {copied_before}, {when}");
                    let games = games.each_ref().map(|game| &game[position]);
                    check_lost(&games, &lists, me.opponent(), &label);
                    for state in games {
                        check_exports(state, &lists, &label, Next::Priority, |mode, viewer| {
                            viewer == me && mode != "v1"
                        });
                    }
                }
            }
        }
    }

    /// One of two equal cards is shuffled into the library, where its owner
    /// can't see it either. Both players' exports are refused.
    #[test]
    fn issue1560_a_lost_equal_card_in_a_library_refuses_both_views() {
        let [stage, furnace] = By::Stage.cards();
        let [needle, reclamation] = ["Pithing Needle", "Krosan Reclamation"];
        for me in BOTH {
            let mine = [stage, needle, needle, reclamation];
            let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", furnace]);
            let [stage, needle, reclamation] =
                [stage, needle, reclamation].map(|name| in_hand(&state, me, name));
            let furnace = in_hand(&state, me.opponent(), furnace);
            put(&mut state, furnace, Zone::Battlefield);
            play_copy(&mut state, me, stage, furnace);
            cast(&mut state, me, needle, &[(ManaColor::C, 1)], &[]);
            put(&mut state, needle, Zone::Graveyard);
            float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            act(&mut state, Action::CastSpell(reclamation)).unwrap();
            act(&mut state, Action::ChooseTarget(Target::Player(me))).unwrap();
            settle(&mut state, &[needle]);
            assert_eq!(state.objects.get(needle).zone, Zone::Library);
            for viewer in BOTH {
                check_lost(&[&state], &lists, viewer, "shuffled away");
            }
        }
    }

    /// Pithing Needle and a Forest go back to the hand and are played again.
    /// The deck has no second Needle. Equal Forests don't matter, because no
    /// Forest has been a copy, only a Thespian's Stage, which may even be a
    /// copy of a Forest. So every export works.
    #[test]
    fn issue1560_a_lost_card_without_an_equal_one_keeps_its_exports() {
        let [stage, furnace] = By::Stage.cards();
        let [needle, forest, petal] = ["Pithing Needle", "Forest", "Lotus Petal"];
        for me in BOTH {
            for donor in [furnace, forest] {
                let mine = [stage, needle, petal];
                let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", donor]);
                let [stage, needle, forest] =
                    [stage, needle, forest].map(|name| in_hand(&state, me, name));
                let donor = in_hand(&state, me.opponent(), donor);
                put(&mut state, donor, Zone::Battlefield);
                play_copy(&mut state, me, stage, donor);
                for turn in 0..2 {
                    if turn == 1 {
                        for card in [needle, forest] {
                            put(&mut state, card, Zone::Hand);
                        }
                        settle(&mut state, &[]);
                    }
                    cast(&mut state, me, needle, &[(ManaColor::C, 1)], &[]);
                    put(&mut state, forest, Zone::Battlefield);
                }
                cast_free(&mut state, me, petal);
                float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                check(&state, &lists, "played again", Next::Turns(2));
            }
        }
    }

    /// Saheeli makes a Thespian's Stage that is a copy of Great Furnace a copy
    /// of Sol Ring as well. The game saves which copy came first, so it exports
    /// and plays on, and the row follows the Stage to its new number. An older
    /// save has no such row. Then every export refuses until Saheeli's copy
    /// ends.
    #[test]
    fn issue1560_two_copies_on_one_permanent_export_with_their_order() {
        use crate::copy_order_v1::CopyKindV1;

        let [stage, furnace] = By::Stage.cards();
        let mine = [stage, SAHEELI, "Sol Ring"];
        for me in BOTH {
            let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", furnace]);
            let [stage, saheeli, ring] = mine.map(|name| in_hand(&state, me, name));
            let donor = in_hand(&state, me.opponent(), furnace);
            for card in [donor, ring] {
                put(&mut state, card, Zone::Battlefield);
            }
            play_copy(&mut state, me, stage, donor);
            let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
            cast(&mut state, me, saheeli, &mana, &[]);
            activate(&mut state, me, saheeli, &[], &[stage, ring]);
            assert_eq!(shown(&state, stage), "Sol Ring");
            float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
            check(&state, &lists, "two copies", Next::Turns(2));
            check_records(&state, &lists, "two copies", stage, def(mine[0]));

            let mut older = state.clone();
            older.eternal_v1.as_mut().unwrap().copy_order = Default::default();
            for viewer in BOTH {
                for &(mode, export) in modes(&state, &lists, "two copies") {
                    let at = format!("two copies, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists)).unwrap();
                    let rows = &out.state.eternal_v1.as_ref().unwrap().copy_order.rows;
                    assert_eq!(rows.len(), 1, "{at}");
                    assert_eq!(Some(rows[0].host.object), number(&out, stage), "{at}");
                    let copies = [CopyKindV1::Stage, CopyKindV1::Saheeli];
                    assert_eq!(rows[0].copies, copies, "{at}");
                    assert_export_refused(
                        export(&token_input(&older, viewer, &lists)),
                        RefusalCodeV1::R2,
                        "several copies on one permanent leave its own card open",
                        &format!("{at}, older save"),
                    );
                }
            }
            for (label, mut state) in [("its row", state), ("no row", older)] {
                let label = format!("one copy left, {label}");
                pass_turns(&mut state, 1, &[]);
                assert_eq!(shown(&state, stage), furnace, "{label}");
                float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                check(&state, &lists, &label, Next::Turns(2));
            }
        }
    }

    /// Engineered Explosives was sacrificed for its ability, which waits, or
    /// it is phased out. Both still need its color count, so every export has
    /// it. The count of a Phyrexian Metamorph that was a copy of Engineered
    /// Explosives and went back to the hand stays too.
    #[test]
    fn issue1560_a_color_count_stays_while_something_needs_it() {
        for me in BOTH {
            let [own, _] = By::Metamorph.cards();
            let name = "Engineered Explosives";
            let theirs = ["Lightning Bolt", "Llanowar Elves", "Mox Emerald", name];
            let (mut state, lists) = deal(me, &[own, name], &theirs);
            let [copy, explosives] = [own, name].map(|name| in_hand(&state, me, name));
            let [elves, mox, donor] =
                [theirs[1], theirs[2], name].map(|name| in_hand(&state, me.opponent(), name));
            for card in [elves, mox, donor] {
                put(&mut state, card, Zone::Battlefield);
            }
            play_copy(&mut state, me, copy, donor);
            put(&mut state, copy, Zone::Hand);
            settle(&mut state, &[]);
            cast_explosives(&mut state, me, explosives, &[ManaColor::U]);
            assert_eq!(color_counts(&state), 2);
            let objects = [explosives, elves, mox];
            // The one color destroys the Elves and nothing else.
            let destroyed = |state: &GameState, [_, elves, mox]: [ObjectId; 3], at: &str| {
                let zones = [elves, mox].map(|id| state.objects.get(id).zone);
                assert_eq!(zones, [Zone::Graveyard, Zone::Battlefield], "{at}");
            };

            let mut waiting = state.clone();
            float(&mut waiting, me, &TWO);
            act(&mut waiting, Action::ActivateAbility(explosives, 0)).unwrap();
            advance_until_decision(&mut waiting);
            assert_eq!(waiting.objects.get(explosives).zone, Zone::Graveyard);
            let games = with_loaded_games(&waiting, &lists, "the ability waits", objects);
            for (at, mut game, objects) in games {
                assert_eq!(color_counts(&game), 2, "{at}");
                settle(&mut game, &[]);
                destroyed(&game, objects, &at);
            }

            crate::eternal_e5a_v1::phasing::phase_out(&mut state, explosives);
            assert_eq!(state.objects.get(explosives).zone, Zone::Command);
            advance_until_decision(&mut state);
            let games = with_loaded_games(&state, &lists, "phased out", objects);
            for (at, mut game, objects) in games {
                assert_eq!(color_counts(&game), 2, "{at}");
                pass_turns(&mut game, 2, &[]);
                activate(&mut game, me, objects[0], &TWO, &[]);
                destroyed(&game, objects, &at);
            }
        }
    }

    /// After a first copy, Phantasmal Image or Superior Spider-Man enters, and
    /// its controller has to choose what it copies. The engine finds this
    /// choice, and what triggers on an entry, in the events it hasn't read
    /// yet. Show and Tell puts the opponent's Elves in at the same time, while
    /// Inspector is already on the battlefield so Image can copy it (614.12a).
    #[test]
    fn issue1560_a_later_copy_still_chooses_and_triggers_in_every_export() {
        let [stage, furnace] = By::Stage.cards();
        let inspector = "Thraben Inspector";
        let elves = "Llanowar Elves";
        let [image, show, man] = ["Phantasmal Image", "Show and Tell", "Superior Spider-Man"];
        let four: &[(ManaColor, u8)] = &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
        for me in BOTH {
            for (own, spell, mana, from) in [
                (image, image, &BLUE[..], Zone::Battlefield),
                (image, show, &THREE[..], Zone::Hand),
                (man, man, four, Zone::Graveyard),
            ] {
                let theirs = ["Lightning Bolt", furnace, inspector, elves];
                let (mut state, lists) = deal(me, &[stage, own, show], &theirs);
                let [first, copy, spell] =
                    [stage, own, spell].map(|name| in_hand(&state, me, name));
                let [furnace, donor, entrant] =
                    [furnace, inspector, elves].map(|name| in_hand(&state, me.opponent(), name));
                put(&mut state, furnace, Zone::Battlefield);
                play_copy(&mut state, me, first, furnace);
                let (place, pick) = match from {
                    Zone::Hand => (Zone::Battlefield, entrant),
                    other => (other, donor),
                };
                put(&mut state, donor, place);
                settle(&mut state, &[]);
                cast_to_copy_choice(&mut state, me, spell, mana, &[copy, pick]);
                assert_eq!(state.objects.get(copy).zone, Zone::Battlefield);
                let label = format!("{own} waits for its choice, Inspector from {from:?}");
                check(&state, &lists, &label, Next::Turns(2));
                settle(&mut state, &[]);
                assert_eq!(shown(&state, copy), inspector, "{label}");
                assert_eq!(clues(&state, me), 1, "{label}");
            }
        }
    }

    /// Fractured Identity exiles the opponent's Superior Spider-Man, and its
    /// caster gets a token that is a copy of him. The token enters as a copy
    /// of a creature card in a graveyard. The engine finds that choice in the
    /// token's creation, which it hasn't read yet.
    #[test]
    fn issue1560_a_token_still_chooses_what_it_copies_in_every_export() {
        for me in BOTH {
            let [stage, furnace] = By::Stage.cards();
            let [man, inspector] = ["Superior Spider-Man", "Thraben Inspector"];
            let identity = "Fractured Identity";
            let theirs = ["Lightning Bolt", furnace, man, inspector];
            let (mut state, lists) = deal(me, &[stage, identity], &theirs);
            let [stage, identity] = [stage, identity].map(|name| in_hand(&state, me, name));
            let [furnace, original, donor] =
                [furnace, man, inspector].map(|name| in_hand(&state, me.opponent(), name));
            // He copies nothing himself: no graveyard has a creature card yet.
            for card in [furnace, original] {
                put(&mut state, card, Zone::Battlefield);
            }
            play_copy(&mut state, me, stage, furnace);
            put(&mut state, donor, Zone::Graveyard);
            let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)];
            cast_to_copy_choice(&mut state, me, identity, &mana, &[original]);
            assert_eq!(state.objects.get(original).zone, Zone::Exile);
            let mut unread = state.engine.event_log.iter();
            let token = unread.find_map(|event| match event {
                CommittedEvent::CreateToken { object, .. } => Some(*object),
                _ => None,
            });
            let token = token.expect("the token's creation is unread");
            assert_eq!(shown(&state, token), man);
            let label = format!("a token waits for its choice, {me:?}");
            check(&state, &lists, &label, Next::Turns(2));
            settle(&mut state, &[]);
            assert_eq!(shown(&state, token), inspector, "{label}");
            assert_eq!(clues(&state, me), 1, "{label}");
        }
    }

    /// Two games that look the same to a viewer export the same bytes. The
    /// opponent does not learn which of two cards in hand became the copy, or
    /// how often it had moved. The owner learns nothing of the opponent's
    /// cards. Once one of two equal cards is back in the hand, the opponent's
    /// exports refuse all of these games in the same words.
    #[test]
    fn issue1560_a_copy_shows_neither_player_a_hidden_card() {
        for by in [By::Stage, By::Image] {
            for me in BOTH {
                let [own, other] = by.cards();
                let [petal, mox, show] = ["Lotus Petal", "Mox Emerald", "Show and Tell"];
                let both = [own, own, petal, mox, show];
                let one = [own, show, petal, "Forest", mox, own];
                let [moved, unmoved] = [[own, petal, mox, show], [petal, own, mox, show]];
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
                let single = deal(me, &moved, &theirs).1;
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
                let same_with_one_card = vec![
                    world(&moved, &theirs, true, true),
                    world(&unmoved, &theirs, false, false),
                ];
                let same_to_me = vec![
                    world(&moved, &theirs, true, true),
                    world(&moved, &others, true, true),
                ];
                for (viewer, lists, worlds, equal) in [
                    (me.opponent(), &lists, same_to_opponent, true),
                    (me.opponent(), &single, same_with_one_card, false),
                    (me, &single, same_to_me, false),
                ] {
                    for (position, (when, _)) in worlds[0].iter().enumerate() {
                        let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
                        let label = format!("{by:?}, {when}, owner {me:?}");
                        if equal && *when != "copied" {
                            check_lost(&games, lists, viewer, &label);
                        } else {
                            check_alike(&games, lists, viewer, &label);
                        }
                    }
                }
            }
        }
    }

    /// Thespian's Stage has copied Great Furnace, and then its controller
    /// casts one of two creatures face down. The opponent may not look at it.
    /// Every export refuses both games in the same words.
    #[test]
    fn issue1560_a_copy_shows_no_face_down_creature() {
        let [stage, furnace] = By::Stage.cards();
        let morphs = ["Exalted Angel", "Birchlore Rangers"];
        for me in BOTH {
            for morph in morphs {
                let mine = [stage, morphs[0], morphs[1]];
                let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", furnace]);
                let [stage, creature] = [stage, morph].map(|name| in_hand(&state, me, name));
                let furnace = in_hand(&state, me.opponent(), furnace);
                put(&mut state, furnace, Zone::Battlefield);
                play_copy(&mut state, me, stage, furnace);
                // Three colorless mana pay for no other way to cast it.
                cast(&mut state, me, creature, &[(ManaColor::C, 3)], &[]);
                let creature = state.objects.get(creature);
                assert_eq!(creature.zone, Zone::Battlefield, "{morph}");
                assert!(creature.v4.face_down_v1.is_some(), "{morph}");
                let label = format!("{morph}, owner {me:?}");
                for &(mode, export) in modes(&state, &lists, &label) {
                    assert_export_refused(
                        export(&token_input(&state, me.opponent(), &lists)),
                        RefusalCodeV1::R2,
                        "active face-down object is not representable in infoset v2",
                        &format!("{label}, {mode}"),
                    );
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
                let label = format!("{left:?}, owner {me:?}");
                let [modes, _] = games.each_ref().map(|game| modes(game, &lists, &label));
                for viewer in viewers {
                    for &(mode, export) in modes {
                        let at = format!("{label}, {mode}, {viewer:?}");
                        let [first, second] = games.each_ref().map(|game| {
                            let out = export(&token_input(game, viewer, &lists));
                            out.map(|out| out.sha256)
                        });
                        assert_eq!(first, second, "{at}");
                        let code = first.unwrap_err();
                        let known: &[&str] = if gone == Zone::Hand {
                            &["R2"]
                        } else {
                            &["R1", "R1b"]
                        };
                        assert!(known.contains(&code.code_name()), "{at}: {code:?}");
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
                for &(mode, export) in modes(&games[0].1, &lists, "no Woodland in the list") {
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
}

#[cfg(feature = "standard-magezero-fixtures")]
#[path = "face_down_payment_tests.rs"]
mod face_down_payment_tests;

#[cfg(feature = "eternal-fixtures")]
#[path = "past_rows_tests.rs"]
mod past_rows;

#[cfg(feature = "eternal-fixtures")]
#[path = "waiting_event_tests.rs"]
mod waiting_event_tests;
