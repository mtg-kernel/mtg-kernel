//! Native rules scenarios for the December field sample, lane W03.
#![cfg(feature = "popular-202612-fixtures")]
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A first main phase with P0 active and holding priority. Each library
/// holds twenty Plains, and both hands are empty.
fn plains() -> GameState {
    let ids = vec![id("Plains"); 20];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5033_4700_0001,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    assert!(state.players.iter().all(|seat| seat.hand.is_empty()));
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        Zone::Library => seat.library.insert(0, object),
        _ => panic!("helper zone"),
    }
    object
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}
fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}\npending triggers: {:#?}",
        state.stack,
        state.engine.pending_triggers
    );
    decision
}

fn act(state: &mut GameState, action: Action) {
    // The answer replies to the decision the driver issues for this world.
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Passes priority and orders triggers until the stack and pending triggers
/// are empty, returning the first other decision if one interrupts.
fn settle(state: &mut GameState) -> Option<Decision> {
    for _ in 0..200 {
        match next(state) {
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => return Some(other),
        }
    }
    panic!("did not settle");
}

fn settled(state: &mut GameState) {
    if let Some(other) = settle(state) {
        panic!("unexpected choice: {other:?}");
    }
}
fn priority(state: &mut GameState) -> (Vec<ObjectId>, Vec<(ObjectId, u8)>) {
    match next(state) {
        Decision::CastSpellOrPass {
            castable_spells,
            activatable_abilities,
            ..
        } => (castable_spells, activatable_abilities),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn castable(state: &mut GameState, spell: ObjectId) -> bool {
    priority(state).0.contains(&spell)
}

fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    priority(state).1.contains(&(source, index))
}

fn choose_target(state: &mut GameState, target: Target) {
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(
                legal_targets.contains(&target),
                "{target:?} not in {legal_targets:?}"
            );
            act(state, Action::ChooseTarget(target));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

/// Casts `spell` for its mana cost, answering each target prompt from
/// `targets` in order.
fn cast(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        castable(state, spell),
        "{} not castable",
        state.objects.get(spell).name
    );
    act(state, Action::CastSpell(spell));
    for target in targets {
        choose_target(state, *target);
    }
}

/// Activates `source`'s ability `index` from priority, answering each target
/// prompt from `targets` in order and each cost choice with `cost` when it
/// is offered (or the first candidate).
fn activate_paying(
    state: &mut GameState,
    source: ObjectId,
    index: u8,
    targets: &[Target],
    cost: Option<ObjectId>,
) {
    assert!(
        activatable(state, source, index),
        "{} ability {index} not activatable",
        state.objects.get(source).name
    );
    act(state, Action::ActivateAbility(source, index));
    let mut targets = targets.iter().copied();
    loop {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = targets.next().expect("a target");
                assert!(legal_targets.contains(&target), "{target:?}");
                act(state, Action::ChooseTarget(target));
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                let pick = cost
                    .filter(|object| candidates.contains(object))
                    .unwrap_or(candidates[0]);
                act(state, Action::ChooseCostTarget(pick));
            }
            _ => break,
        }
    }
    assert!(targets.next().is_none(), "unused targets");
}

fn activate(state: &mut GameState, source: ObjectId, index: u8, targets: &[Target]) {
    activate_paying(state, source, index, targets, None);
}

#[test]
fn high_noon_counts_itself_and_releases_both_players_as_a_cost() {
    let mut state = plains();
    let noon = put(&mut state, P0, "High Noon", Zone::Hand);
    let second = put(&mut state, P0, "Jackal Pup", Zone::Hand);
    pool(
        &mut state,
        P0,
        &[ManaColor::W, ManaColor::R, ManaColor::R],
        5,
    );
    cast(&mut state, noon, &[]);
    settled(&mut state);
    assert!(!castable(&mut state, second));
    let reply = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let again = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::R; 2], 0);
    act(&mut state, Action::Pass);
    cast(&mut state, reply, &[Target::Player(P0)]);
    assert!(!castable(&mut state, again));
    settled(&mut state);
    activate(&mut state, noon, 0, &[Target::Player(P1)]);
    assert_eq!(zone(&state, noon), Zone::Graveyard);
    settled(&mut state);
    assert_eq!(life(&state, P1), 15);
    assert!(castable(&mut state, second));
}

#[test]
fn charmaw_counts_tapped_opposing_colorless_sources_and_only_targets_opposing_nonbasics() {
    let mut state = plains();
    let dragon = put(&mut state, P0, "Obsidian Charmaw", Zone::Hand);
    let own = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
    state.objects.get_mut(own).tapped = true;
    put(&mut state, P1, "Mountain", Zone::Battlefield);
    let tomb = put(&mut state, P1, "Ancient Tomb", Zone::Battlefield);
    state.objects.get_mut(tomb).tapped = true;
    pool(&mut state, P0, &[ManaColor::R; 2], 1);
    assert!(
        !castable(&mut state, dragon),
        "two mana from one land only reduces by one"
    );
    let waste = put(&mut state, P1, "Wasteland", Zone::Battlefield);
    cast(&mut state, dragon, &[]);
    let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(&mut state) else {
        panic!("expected Charmaw trigger")
    };
    assert_eq!(legal_targets.len(), 2);
    assert!(legal_targets.contains(&Target::Object(tomb)));
    choose_target(&mut state, Target::Object(waste));
    settled(&mut state);
    assert_eq!(zone(&state, waste), Zone::Graveyard);
    assert_eq!(zone(&state, own), Zone::Battlefield);
}

#[test]
fn sanctifier_protects_sweeps_both_graveyards_and_replaces_later_moves() {
    let mut state = plains();
    let red = put(&mut state, P0, "Jackal Pup", Zone::Graveyard);
    let black = put(&mut state, P1, "Fatal Push", Zone::Graveyard);
    let white = put(&mut state, P1, "Swords to Plowshares", Zone::Graveyard);
    let priest = put(&mut state, P0, "Sanctifier en-Vec", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W; 2], 0);
    cast(&mut state, priest, &[]);
    settled(&mut state);
    assert_eq!(zone(&state, red), Zone::Exile);
    assert_eq!(zone(&state, black), Zone::Exile);
    assert_eq!(zone(&state, white), Zone::Graveyard);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    let push = put(&mut state, P0, "Fatal Push", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B, ManaColor::R], 0);
    assert!(
        !castable(&mut state, push),
        "only creature has protection from black"
    );
    act(&mut state, Action::CastSpell(bolt));
    let Decision::ChooseTargets { legal_targets, .. } = next(&mut state) else {
        panic!("expected bolt targets")
    };
    assert!(!legal_targets.contains(&Target::Object(priest)));
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(zone(&state, bolt), Zone::Exile);
    let pup = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    event::propose_and_commit_batch(
        &mut state,
        vec![priest, pup, push]
            .into_iter()
            .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
            .collect(),
    );
    assert_eq!(zone(&state, priest), Zone::Graveyard);
    assert_eq!(zone(&state, pup), Zone::Exile);
    assert_eq!(zone(&state, push), Zone::Exile);
    let later = put(&mut state, P1, "Jackal Pup", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(later, Zone::Graveyard),
    );
    assert_eq!(zone(&state, later), Zone::Graveyard);
}

#[test]
fn sanctifier_and_voidwalker_pause_the_aura_sweep_after_its_host_leaves() {
    use mtg_kernel::event::popular_exile_v1::{public_menu, PublicOutcomeV1};
    let mut s = plains();
    // Exercise the single-Aura SBA path, independently of ordered death batches.
    assert!(!s.engine.runtime_rules.order_graveyard_batches_v1);
    put(&mut s, P1, "Sanctifier en-Vec", Zone::Battlefield);
    put(&mut s, P1, "Dauthi Voidwalker", Zone::Battlefield);
    let elf = put(&mut s, P0, "Llanowar Elves", Zone::Graveyard);
    let aura = put(&mut s, P0, "Animate Dead", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::B], 1);
    cast(&mut s, aura, &[Target::Object(elf)]);
    settled(&mut s);
    assert_eq!(zone(&s, elf), Zone::Battlefield);
    assert!(s.objects.get(elf).attachments.contains(&aura));

    let swords = put(&mut s, P0, "Swords to Plowshares", Zone::Hand);
    pool(&mut s, P0, &[ManaColor::W], 0);
    cast(&mut s, swords, &[Target::Object(elf)]);
    assert!(matches!(settle(&mut s), Some(Decision::ChooseEffectOption {
        player: P0, source, option_count: 2,
    }) if source == aura));
    assert_eq!(zone(&s, elf), Zone::Exile);
    assert_eq!(zone(&s, aura), Zone::Battlefield);
    assert_eq!(
        public_menu(&s, P0).unwrap().outcomes,
        [
            PublicOutcomeV1::Exile,
            PublicOutcomeV1::ExileWithVoidCounter,
        ]
    );
    for index in [0, 1] {
        let mut answered = s.clone();
        act(&mut answered, Action::ChooseEffectOption(index));
        settled(&mut answered);
        assert_eq!(zone(&answered, aura), Zone::Exile);
        assert_eq!(
            mtg_kernel::eternal_e9b_v1::has_void_counter(&answered, aura),
            index == 1
        );
    }
}

#[test]
fn sanctifier_and_voidwalker_never_publish_a_hidden_library_card() {
    use mtg_kernel::event::popular_exile_v1::{public_menu, PublicOutcomeV1};
    use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
    use mtg_kernel::rl::{self, ActionSemanticV1};
    let fixture = |name: &str, public: bool| {
        let mut s = plains();
        if public {
            rl::enable_public_shroud_v1(&mut s);
        }
        put(&mut s, P0, "Sanctifier en-Vec", Zone::Battlefield);
        let walker = put(&mut s, P0, "Dauthi Voidwalker", Zone::Battlefield);
        let card = put(&mut s, P1, name, Zone::Library);
        // CR 616.1 uses the owner outside the battlefield and stack, even
        // if the physical record still carries a different controller.
        s.objects.get_mut(card).controller = P0;
        event::propose_and_commit(&mut s, ProposedEvent::zone_change(card, Zone::Graveyard));
        (s, walker, card)
    };
    let (legacy, _, _) = fixture("Lightning Bolt", false);
    assert!(rl::observe_policy_v5(&legacy, &PolicySurfaceV5::new(), P1, 0, 0, 0, 1).is_err());

    let mut previous = None;
    for (name, option) in [("Lightning Bolt", 0u16), ("Fatal Push", 1)] {
        let (mut s, walker, card) = fixture(name, true);
        let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
        let decision = surface.next_decision(&mut s).unwrap();
        assert_eq!(decision.actor(&s), Some(P1));
        let visible = rl::observe_policy_v5(&s, &surface, P1, 0, 0, 0, 1).unwrap();
        let menu = visible.projection.exile_order.as_ref().unwrap();
        assert_eq!((menu.player, menu.source), (P1, walker));
        assert_eq!(
            menu.outcomes,
            [
                PublicOutcomeV1::Exile,
                PublicOutcomeV1::ExileWithVoidCounter
            ]
        );
        assert!(public_menu(&s, P0).is_none());
        let actions = rl::policy_legal_action_candidates_v5(&decision, &surface, &s).unwrap();
        assert_eq!(actions.len(), 2);
        let rows = actions.iter().map(|a| a.record.clone()).collect::<Vec<_>>();
        for row in &rows {
            assert!(
                matches!(&row.semantic, ActionSemanticV1::ChooseEffectOption { source, .. }
                if source.arena_id == walker.0 && source.card_db_id == id("Dauthi Voidwalker"))
            );
        }
        let projected = (visible, rows);
        if let Some(expected) = previous.replace(projected.clone()) {
            assert_eq!(expected, projected);
        }
        surface
            .apply(&mut s, actions[usize::from(option)].policy_action.clone())
            .unwrap();
        assert_eq!(zone(&s, card), Zone::Exile);
        assert_eq!(
            mtg_kernel::eternal_e9b_v1::has_void_counter(&s, card),
            option == 1
        );
    }
}

fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..3000 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::Discard { count, choices, .. } => {
                Action::Discard(choices.into_iter().take(count as usize).collect())
            }
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    panic!("condition never held");
}
#[test]
fn roku_chapters_play_until_next_turn_transform_and_firebend_with_dragon() {
    let mut state = plains();
    let saga = put(&mut state, P0, "The Legend of Roku", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R; 2], 10);
    cast(&mut state, saga, &[]);
    settled(&mut state);
    assert!(!activatable(&mut state, saga, 0));
    assert_eq!(state.exile.len(), 3);
    let exiled = state.exile.clone();
    act(&mut state, Action::PlayLand(exiled[0]));
    let next_main = |s: &GameState| s.active_player == P0 && s.step == Step::Main1;
    pass_until(&mut state, |s| s.active_player == P1);
    pass_until(&mut state, next_main);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectOption {
            option_count: 5,
            ..
        })
    ));
    act(&mut state, Action::ChooseEffectOption(1));
    settled(&mut state);
    assert_eq!(state.players[0].mana_pool[ManaColor::U.pool_index()], 1);
    act(&mut state, Action::PlayLand(exiled[1]));
    pass_until(&mut state, |s| s.active_player == P1);
    pass_until(&mut state, next_main);
    settled(&mut state);
    assert!(
        matches!(next(&mut state), Decision::CastSpellOrPass {land_drops,..} if !land_drops.contains(&exiled[2]))
    );
    assert_eq!(engine::effective_name(&state, saga), "Avatar Roku");
    assert!(engine::effective_supertypes(&state, saga)
        .contains(&mtg_kernel::card_def::Supertype::Legendary));
    assert_eq!(engine::object_color_mask(&state, saga), 0);
    pool(&mut state, P0, &[], 8);
    activate(&mut state, saga, 0, &[]);
    settled(&mut state);
    let dragon = *state.players[0]
        .battlefield
        .iter()
        .find(|&&id| state.objects.get(id).v4.is_token)
        .unwrap();
    assert_eq!(
        state.objects.get(dragon).card_def,
        id("Dragon Firebending 4 Token")
    );
    pass_until(&mut state, |s| s.active_player == P1);
    pass_until(&mut state, |s| {
        s.active_player == P0 && s.step == Step::DeclareAttackers
    });
    act(&mut state, Action::DeclareAttackers(vec![saga, dragon]));
    settled(&mut state);
    let red = |s: &GameState| s.players[0].mana_pool[ManaColor::R.pool_index()];
    assert_eq!(red(&state), 8);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    cast(&mut state, bolt, &[Target::Player(P1)]);
    settled(&mut state);
    assert_eq!(red(&state), 7);

    // A spell that empties the pool removes firebending mana too. Adding
    // fresh red afterwards must not let the old units reappear next step.
    let mut drained = state.clone();
    let short = put(&mut drained, P1, "Mana Short", Zone::Hand);
    pool(&mut drained, P1, &[ManaColor::U], 2);
    act(&mut drained, Action::Pass);
    cast(&mut drained, short, &[Target::Player(P0)]);
    settled(&mut drained);
    assert_eq!(red(&drained), 0);
    pool(&mut drained, P0, &[ManaColor::R], 0);
    pass_until(&mut drained, |s| s.step == Step::EndCombat);
    assert_eq!(red(&drained), 0);

    pool(&mut state, P0, &[ManaColor::R], 0);
    pass_until(&mut state, |s| s.step == Step::EndCombat);
    assert_eq!(
        red(&state),
        7,
        "spent firebending and ordinary red both stay gone"
    );
    pass_until(&mut state, |s| s.step == Step::Main2);
    assert_eq!(red(&state), 0);
}

fn exile(state: &mut GameState, id: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(id, Zone::Exile));
}

#[test]
fn ketramose_distinguishes_simultaneous_separate_offturn_and_self_exiles() {
    let mut state = plains();
    let god = put(&mut state, P0, "Ketramose, the New Dawn", Zone::Battlefield);
    let land = put(&mut state, P1, "Mountain", Zone::Battlefield);
    let black = put(&mut state, P0, "Fatal Push", Zone::Graveyard);
    let hand = put(&mut state, P0, "Jackal Pup", Zone::Hand);
    exile(&mut state, hand);
    event::propose_and_commit_batch(
        &mut state,
        [land, black]
            .into_iter()
            .map(|id| ProposedEvent::zone_change(id, Zone::Exile))
            .collect(),
    );
    settled(&mut state);
    assert_eq!((life(&state, P0), state.players[0].hand.len()), (19, 1));
    for _ in 0..2 {
        let card = put(&mut state, P1, "Island", Zone::Graveyard);
        exile(&mut state, card);
    }
    settled(&mut state);
    assert_eq!((life(&state, P0), state.players[0].hand.len()), (17, 3));
    let mut offturn = state.clone();
    pass_until(&mut offturn, |s| {
        s.active_player == P1 && s.step == Step::Main1
    });
    exile(&mut offturn, god);
    settled(&mut offturn);
    assert_eq!(life(&offturn, P0), 17);
    exile(&mut state, god);
    settled(&mut state);
    assert_eq!((life(&state, P0), state.players[0].hand.len()), (16, 4));
}

#[test]
fn ketramose_counts_both_players_exiled_cards_for_attack_and_block() {
    for count in [6, 7] {
        let mut state = plains();
        for n in 0..count {
            let card = put(
                &mut state,
                if n % 2 == 0 { P0 } else { P1 },
                "Plains",
                Zone::Hand,
            );
            exile(&mut state, card);
        }
        let god = put(&mut state, P0, "Ketramose, the New Dawn", Zone::Battlefield);
        let attacker = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
        // An unrestricted creature keeps the declaration open at six.
        put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
        pass_until(&mut state, |s| s.step == Step::DeclareAttackers);
        let Decision::DeclareAttackers { eligible, .. } = next(&mut state) else {
            panic!("attackers")
        };
        assert_eq!(eligible.contains(&god), count == 7);
        act(&mut state, Action::DeclareAttackers(vec![]));
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::DeclareAttackers
        });
        act(&mut state, Action::DeclareAttackers(vec![attacker]));
        pass_until(&mut state, |s| s.step == Step::DeclareBlockers);
        let Decision::DeclareBlockers { legal_blockers, .. } = next(&mut state) else {
            panic!("blockers")
        };
        assert_eq!(
            legal_blockers
                .iter()
                .any(|(id, blockers)| *id == attacker && blockers.contains(&god)),
            count == 7
        );
    }
}

#[test]
fn winter_moon_limits_only_nonbasics_even_tapped_and_defers_to_untapped_orb() {
    for with_orb in [false, true] {
        let mut state = plains();
        let moon = put(&mut state, P0, "Winter Moon", Zone::Battlefield);
        state.objects.get_mut(moon).tapped = true;
        let source = if with_orb {
            put(&mut state, P0, "Winter Orb", Zone::Battlefield)
        } else {
            moon
        };
        let lands = [
            "Plains",
            "Mountain",
            "Ancient Tomb",
            "Wasteland",
            "Rishadan Port",
        ]
        .map(|name| {
            let id = put(&mut state, P1, name, Zone::Battlefield);
            state.objects.get_mut(id).tapped = true;
            id
        });
        state.objects.get_mut(lands[4]).v4.skip_next_untap = true;
        pass_until(&mut state, |s| {
            s.active_player == P1 && s.step == Step::Untap
        });
        let Decision::ChooseEffectOption {
            player,
            source: chooser,
            option_count,
        } = next(&mut state)
        else {
            panic!("choose a land")
        };
        assert_eq!(
            (player, chooser, option_count),
            (P1, source, if with_orb { 4 } else { 2 })
        );
        act(&mut state, Action::ChooseEffectOption(option_count - 1));
        assert_eq!(
            lands.map(|id| state.objects.get(id).tapped),
            [with_orb, with_orb, true, false, true]
        );
    }
}

#[test]
fn claws_of_gix_can_sacrifice_a_land_an_enchantment_or_itself() {
    let mut state = plains();
    let claws = put(&mut state, P0, "Claws of Gix", Zone::Battlefield);
    let land = put(&mut state, P0, "Plains", Zone::Battlefield);
    let noon = put(&mut state, P0, "High Noon", Zone::Battlefield);
    let other = put(&mut state, P1, "Island", Zone::Battlefield);
    pool(&mut state, P0, &[], 3);
    act(&mut state, Action::ActivateAbility(claws, 0));
    let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) else {
        panic!("choose sacrifice")
    };
    assert!(!candidates.contains(&other));
    assert!(
        candidates.contains(&claws) && candidates.contains(&noon) && candidates.contains(&land)
    );
    act(&mut state, Action::ChooseCostTarget(land));
    settled(&mut state);
    activate_paying(&mut state, claws, 0, &[], Some(noon));
    settled(&mut state);
    activate(&mut state, claws, 0, &[]);
    assert_eq!(zone(&state, claws), Zone::Graveyard);
    settled(&mut state);
    assert_eq!(life(&state, P0), 23);
}

fn cast_spree(state: &mut GameState, target: ObjectId, copies: u16) {
    let spell = put(state, P0, "Shattering Spree", Zone::Hand);
    cast(state, spell, &[]);
    for _ in 0..4 {
        match next(state) {
            Decision::ChooseTargets { .. } => choose_target(state, Target::Object(target)),
            Decision::ChooseEffectOption { option_count, .. } => {
                assert_eq!(option_count, copies + 1);
                act(state, Action::ChooseEffectOption(copies));
            }
            Decision::CastSpellOrPass { .. } => return,
            other => panic!("unexpected cast decision {other:?}"),
        }
    }
    panic!("Spree did not finish casting");
}

#[test]
fn shattering_spree_replication_pays_red_and_can_retarget_each_copy() {
    let mut state = plains();
    let artifacts = ["Mind Stone", "Welding Jar", "Claws of Gix"]
        .map(|name| put(&mut state, P1, name, Zone::Battlefield));
    let land = put(&mut state, P1, "Plains", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R; 3], 4);
    cast_spree(&mut state, artifacts[0], 2);
    let mut remaining = artifacts[1..].iter().copied();
    while let Some(decision) = settle(&mut state) {
        let action = match decision {
            Decision::ChooseSpellCopyRetarget { .. } => Action::ChooseSpellCopyRetarget(true),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                assert!(!legal_targets.contains(&Target::Object(land)));
                Action::ChooseEffectTarget(Target::Object(remaining.next().unwrap()))
            }
            Decision::ChooseTargets { .. } => {
                Action::ChooseTarget(Target::Object(remaining.next().unwrap()))
            }
            other => panic!("unexpected replicate decision {other:?}"),
        };
        act(&mut state, action);
    }
    assert!(remaining.next().is_none());
    assert!(artifacts
        .into_iter()
        .all(|id| zone(&state, id) == Zone::Graveyard));
    assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 0);
}

#[test]
fn welding_jar_sacrifices_for_one_regeneration_of_a_noncreature_artifact() {
    let mut state = plains();
    let jar = put(&mut state, P0, "Welding Jar", Zone::Battlefield);
    let stone = put(&mut state, P1, "Mind Stone", Zone::Battlefield);
    activate(&mut state, jar, 0, &[Target::Object(stone)]);
    assert_eq!(zone(&state, jar), Zone::Graveyard);
    settled(&mut state);
    for expected in [Zone::Battlefield, Zone::Graveyard] {
        pool(&mut state, P0, &[ManaColor::R], 0);
        cast_spree(&mut state, stone, 0);
        settled(&mut state);
        assert_eq!(zone(&state, stone), expected);
        if expected == Zone::Battlefield {
            assert!(state.objects.get(stone).tapped);
        }
    }
}

#[test]
fn weapons_manufacturing_ignores_other_players_and_tokens_and_triggers_on_exile() {
    let mut state = plains();
    put(&mut state, P0, "Weapons Manufacturing", Zone::Battlefield);
    let other = put(&mut state, P1, "Mind Stone", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(other, Zone::Battlefield),
    );
    settled(&mut state);
    assert_eq!(state.players[0].battlefield.len(), 1);
    let jar = put(&mut state, P0, "Welding Jar", Zone::Hand);
    cast(&mut state, jar, &[]);
    settled(&mut state);
    let tokens = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| state.objects.get(id).v4.is_token)
        .collect::<Vec<_>>();
    assert_eq!(tokens.len(), 1, "Munitions cannot trigger its own creator");
    assert_eq!(state.objects.get(tokens[0]).card_def, id("Munitions"));
    exile(&mut state, tokens[0]);
    choose_target(&mut state, Target::Player(P1));
    settled(&mut state);
    assert_eq!(life(&state, P1), 18);
}

#[test]
fn salvage_titan_can_pay_mana_or_sacrifice_exactly_three_artifacts() {
    let mut state = plains();
    let titan = put(&mut state, P0, "Salvage Titan", Zone::Hand);
    put(&mut state, P1, "Mind Stone", Zone::Battlefield);
    let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let first = put(&mut state, P0, "Welding Jar", Zone::Battlefield);
    let second = put(&mut state, P0, "Claws of Gix", Zone::Battlefield);
    assert!(!castable(&mut state, titan));
    let third = put(&mut state, P0, "Welding Jar", Zone::Battlefield);
    assert!(castable(&mut state, titan));
    for mode in [engine::CastMode::Normal, engine::CastMode::Alternative] {
        let mut world = state.clone();
        pool(&mut world, P0, &[ManaColor::B; 2], 4);
        cast(&mut world, titan, &[]);
        let Decision::ChooseCastMode { options, .. } = next(&mut world) else {
            panic!("choose Titan cost")
        };
        assert!(options.contains(&mode));
        act(&mut world, Action::ChooseCastMode(mode));
        while let Some(decision) = settle(&mut world) {
            match decision {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(!candidates.contains(&pup));
                    act(&mut world, Action::ChooseCostTarget(candidates[0]));
                }
                other => panic!("unexpected Titan payment {other:?}"),
            }
        }
        assert_eq!(zone(&world, titan), Zone::Battlefield);
        let sacrificed = mode == engine::CastMode::Alternative;
        for artifact in [first, second, third] {
            assert_eq!(zone(&world, artifact) == Zone::Graveyard, sacrificed);
        }
        assert_eq!(
            world.players[0].mana_pool[ManaColor::B.pool_index()],
            if sacrificed { 2 } else { 0 }
        );
    }
}

#[test]
fn salvage_titan_graveyard_cost_accepts_itself_but_only_returns_the_original_card() {
    let mut state = plains();
    let titan = put(&mut state, P0, "Salvage Titan", Zone::Graveyard);
    let junk = put(&mut state, P0, "Plains", Zone::Graveyard);
    put(&mut state, P1, "Welding Jar", Zone::Graveyard);
    put(&mut state, P0, "Mind Stone", Zone::Graveyard);
    assert!(!activatable(&mut state, titan, 0));
    put(&mut state, P0, "Claws of Gix", Zone::Graveyard);
    let mut self_paid = state.clone();
    activate(&mut self_paid, titan, 0, &[]);
    settled(&mut self_paid);
    assert_eq!(zone(&self_paid, titan), Zone::Exile);
    let third = put(&mut state, P0, "Welding Jar", Zone::Graveyard);
    act(&mut state, Action::ActivateAbility(titan, 0));
    while let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) {
        assert!(!candidates.contains(&junk));
        assert!(candidates.contains(&titan));
        act(
            &mut state,
            Action::ChooseCostTarget(*candidates.iter().find(|&&id| id != titan).unwrap()),
        );
    }
    assert_eq!(zone(&state, third), Zone::Exile);
    let mut moved = state.clone();
    exile(&mut moved, titan);
    event::propose_and_commit(
        &mut moved,
        ProposedEvent::zone_change(titan, Zone::Graveyard),
    );
    settled(&mut moved);
    assert_eq!(
        zone(&moved, titan),
        Zone::Graveyard,
        "different incarnation"
    );
    settled(&mut state);
    assert_eq!(zone(&state, titan), Zone::Hand);
}

#[test]
fn arcbound_ravager_can_sacrifice_itself_and_modular_uses_last_known_counters() {
    for accept in [false, true] {
        let mut state = plains();
        let ravager = put(&mut state, P0, "Arcbound Ravager", Zone::Hand);
        let jar = put(&mut state, P0, "Welding Jar", Zone::Battlefield);
        let stone = put(&mut state, P0, "Mind Stone", Zone::Battlefield);
        let pup = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
        let target = put(&mut state, P1, "Myr Enforcer", Zone::Battlefield);
        pool(&mut state, P0, &[], 2);
        cast(&mut state, ravager, &[]);
        settled(&mut state);
        assert_eq!(state.objects.get(ravager).counters.plus1_plus1, 1);
        activate_paying(&mut state, ravager, 0, &[], Some(jar));
        settled(&mut state);
        assert_eq!(state.objects.get(ravager).counters.plus1_plus1, 2);
        act(&mut state, Action::ActivateAbility(ravager, 0));
        let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) else {
            panic!("sacrifice artifact")
        };
        assert!(candidates.contains(&stone) && candidates.contains(&ravager));
        assert!(!candidates.contains(&target) && !candidates.contains(&pup));
        act(&mut state, Action::ChooseCostTarget(ravager));
        let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(&mut state) else {
            panic!("modular target")
        };
        assert_eq!(legal_targets, vec![Target::Object(target)]);
        choose_target(&mut state, Target::Object(target));
        assert_eq!(zone(&state, ravager), Zone::Graveyard);
        // A new incarnation has only one counter and cannot receive the old activation.
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(ravager, Zone::Battlefield),
        );
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseEffectOption {
                option_count: 2,
                ..
            })
        ));
        act(
            &mut state,
            Action::ChooseEffectOption(if accept { 0 } else { 1 }),
        );
        settled(&mut state);
        assert_eq!(
            state.objects.get(target).counters.plus1_plus1,
            if accept { 2 } else { 0 }
        );
        assert_eq!(state.objects.get(ravager).counters.plus1_plus1, 1);
    }
}

#[test]
fn arcbound_ravager_keeps_its_own_counter_if_it_becomes_a_vehicle_in_response() {
    let mut state = plains();
    let ravager = put(&mut state, P0, "Arcbound Ravager", Zone::Hand);
    let jar = put(&mut state, P0, "Welding Jar", Zone::Battlefield);
    pool(&mut state, P0, &[], 2);
    cast(&mut state, ravager, &[]);
    settled(&mut state);
    activate_paying(&mut state, ravager, 0, &[], Some(jar));
    let aura = put(&mut state, P1, "Swift Reconfiguration", Zone::Hand);
    pool(&mut state, P1, &[ManaColor::W], 0);
    act(&mut state, Action::Pass);
    cast(&mut state, aura, &[Target::Object(ravager)]);
    settled(&mut state);
    assert!(!engine::object_has_type(
        &state,
        ravager,
        mtg_kernel::card_def::CardType::Creature
    ));
    assert_eq!(state.objects.get(ravager).counters.plus1_plus1, 2);
}

#[test]
fn charmaw_reflecting_pools_require_an_independent_colorless_source() {
    let mut state = plains();
    let dragon = put(&mut state, P0, "Obsidian Charmaw", Zone::Hand);
    put(&mut state, P1, "Reflecting Pool", Zone::Battlefield);
    put(&mut state, P1, "Reflecting Pool", Zone::Battlefield);
    pool(&mut state, P0, &[ManaColor::R; 2], 0);
    assert!(!castable(&mut state, dragon));
    put(&mut state, P1, "Wasteland", Zone::Battlefield);
    assert!(castable(&mut state, dragon));
}
