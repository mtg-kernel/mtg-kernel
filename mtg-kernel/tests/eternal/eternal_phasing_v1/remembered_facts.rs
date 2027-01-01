//! #1591. A permanent that phased out is still the same permanent (702.26d), so
//! what an effect made of it lasts: a creature that Ghost Vacuum returned is
//! still a 1/1 flying Spirit. A copy "for as long as" Assimilation Aegis remains
//! attached is different: it ends when the Aegis phases out (702.26f). The cards
//! that Ghost Vacuum and Unlicensed Hearse exiled, what an Invasion Submersible
//! became and used, Eumidian Hatchery's counters and the ability Thief of
//! Existence gained are still forgotten.
use super::*;
use mtg_kernel::card_def::{CardType, Keywords, Subtype};

const SEATS: [PlayerId; 2] = [P0, P1];
const ANGLER: &str = "Gurmag Angler";
const LEVELER: &str = "Cityscape Leveler";

/// `player`'s first main phase.
fn main_of(player: PlayerId) -> GameState {
    let mut state = game(false);
    state.active_player = player;
    state.priority_player = player;
    state
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn has_type(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn power_toughness(state: &GameState, object: ObjectId) -> (i32, i32) {
    (
        engine::effective_power(state, object),
        engine::effective_toughness(state, object),
    )
}

fn flies(state: &GameState, object: ObjectId) -> bool {
    engine::has_effective_keyword(state, object, Keywords::FLYING)
}

fn hand(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()].hand.len()
}

/// Whether `player`, who has priority, may activate this ability.
fn activatable(state: &mut GameState, source: ObjectId, index: u8) -> bool {
    match next(state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } => activatable_abilities.contains(&(source, index)),
        other => panic!("expected priority, got {other:?}"),
    }
}

fn activate(state: &mut GameState, source: ObjectId, index: u8) {
    assert!(activatable(state, source, index), "ability {index}");
    act(state, Action::ActivateAbility(source, index));
}

/// Chooses `target` for the spell or ability that asks for one now.
fn choose(state: &mut GameState, target: ObjectId) {
    let target = Target::Object(target);
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&target), "{legal_targets:?}");
            act(state, Action::ChooseTarget(target));
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&target), "{legal_targets:?}");
            act(state, Action::ChooseEffectTarget(target));
        }
        other => panic!("expected targets, got {other:?}"),
    }
}

/// `player` phases `object` out: a creature with Talon Gates of Madara, an
/// artifact with Vision Charm, and anything else with Vision Charm once
/// Liquimetal Coating has made it an artifact.
fn phase_out(state: &mut GameState, player: PlayerId, object: ObjectId) {
    if has_type(state, object, CardType::Creature) {
        phase_out_with_gates(state, player, object);
    } else {
        if !has_type(state, object, CardType::Artifact) {
            let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
            run_until(state, priority_for(player));
            activate(state, coating, 0);
            choose(state, object);
            settle(state);
        }
        let charm = put(state, player, "Vision Charm", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::U], 0);
        act(state, Action::CastSpell(charm));
        match next(state) {
            Decision::ChooseSpellMode { legal_modes, .. } => assert!(legal_modes.contains(&2)),
            other => panic!("expected Vision Charm's modes, got {other:?}"),
        }
        act(state, Action::ChooseSpellMode(2));
        choose(state, object);
    }
    settle(state);
    assert!(phased_out(state, object));
}

/// Saves and reloads the game, plays the same stretch in both copies, and
/// checks that they are still the same game.
fn live_and_reloaded(mut live: GameState, play: impl Fn(&mut GameState)) {
    next(&mut live);
    let mut reloaded: GameState =
        serde_json::from_slice(&serde_json::to_vec(&live).unwrap()).unwrap();
    assert!(live == reloaded, "the reload changed the game");
    play(&mut live);
    play(&mut reloaded);
    assert_eq!(next(&mut live), next(&mut reloaded));
    assert!(live == reloaded, "the reloaded game went another way");
}

/// `owner`'s opponent phases `object` out in `owner`'s turn, so that it is
/// away during the opponent's whole turn, or in their own. `check` starts at
/// `owner`'s next main phase, with `object` back.
fn phased_in_each_turn(
    start: &GameState,
    owner: PlayerId,
    object: ObjectId,
    check: impl Fn(&mut GameState),
) {
    let other = owner.opponent();
    for turn in [owner, other] {
        let mut state = start.clone();
        if state.active_player != turn {
            to_main_of(&mut state, turn);
        }
        phase_out(&mut state, other, object);
        live_and_reloaded(state, |game| {
            phases_in(game, owner, object);
            check(game);
        });
    }
}

/// `object` phases in as `owner`'s next turn begins, and nobody is asked for
/// a target or a choice on the way to the main phase.
fn phases_in(state: &mut GameState, owner: PlayerId, object: ObjectId) {
    let mut turn_ended = state.active_player != owner;
    for _ in 0..400 {
        let decision = next(state);
        turn_ended |= state.active_player != owner;
        if turn_ended
            && state.active_player == owner
            && state.step == Step::Main1
            && matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.is_empty()
        {
            assert!(!phased_out(state, object));
            assert_eq!(zone(state, object), Zone::Battlefield);
            return;
        }
        assert!(
            matches!(
                decision,
                Decision::CastSpellOrPass { .. }
                    | Decision::DeclareAttackers { .. }
                    | Decision::DeclareBlockers { .. }
                    | Decision::OrderTriggers { .. }
                    | Decision::Discard { .. }
            ),
            "unexpected choice: {decision:?}"
        );
        act(state, routine(decision));
    }
    panic!("{owner:?} never reached their main phase");
}

/// `object` really leaves, unlike by phasing out, and comes back as a new
/// object. Its enters trigger gets no target.
fn leaves_and_returns(state: &mut GameState, object: ObjectId) {
    for to in [Zone::Exile, Zone::Battlefield] {
        propose_and_commit(state, ProposedEvent::zone_change(object, to));
        settle(state);
        assert_eq!(zone(state, object), to);
    }
}

// ---- Thief of Existence ----

/// `owner`'s Thief exiled the opponent's Sol Ring as it was cast, and gained
/// its ability.
fn thief_with_its_ability(owner: PlayerId) -> (GameState, ObjectId) {
    let mut state = main_of(owner);
    let ring = put(&mut state, owner.opponent(), "Sol Ring", Zone::Battlefield);
    let thief = put(&mut state, owner, "Thief of Existence", Zone::Hand);
    pool(&mut state, owner, &[ManaColor::G], 2);
    act(&mut state, Action::CastSpell(thief));
    run_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseTargets { .. })
    });
    choose(&mut state, ring);
    settle(&mut state);
    assert_eq!(zone(&state, ring), Zone::Exile);
    assert_eq!(zone(&state, thief), Zone::Battlefield);
    (state, thief)
}

/// Phasing out is no departure (702.26d), so the ability doesn't trigger.
#[test]
fn issue1591_thief_of_existence_draws_nothing_as_it_phases_out() {
    for owner in SEATS {
        let other = owner.opponent();
        let (mut state, thief) = thief_with_its_ability(owner);
        let cards = hand(&state, other);
        // The opponent's Talon Gates goes through their hand.
        phase_out(&mut state, other, thief);
        assert_eq!(hand(&state, other), cards, "{owner:?}");
    }
}

// ---- What a permanent is, with and without phasing ----

/// What a player sees of one permanent.
#[derive(Debug, PartialEq)]
struct Look {
    name: String,
    size: (i32, i32),
    flies: bool,
    artifact: bool,
    creature: bool,
    spirit: bool,
    elk: bool,
}

fn look(state: &GameState, object: ObjectId) -> Look {
    let subtype = |subtype| engine::has_effective_subtype(state, object, subtype);
    Look {
        name: engine::effective_name(state, object).to_string(),
        size: power_toughness(state, object),
        flies: flies(state, object),
        artifact: has_type(state, object, CardType::Artifact),
        creature: has_type(state, object, CardType::Creature),
        spirit: subtype(Subtype::Spirit),
        elk: subtype(Subtype::Elk),
    }
}

/// `play` starts at `owner`'s next main phase and gives the same looks whether
/// `object` phased out before it, in either player's turn, or not at all.
/// Returns those looks.
fn same_without_phasing(
    start: &GameState,
    owner: PlayerId,
    object: ObjectId,
    play: impl Fn(&mut GameState) -> Vec<Look>,
) -> Vec<Look> {
    let mut stayed = start.clone();
    to_main_of(&mut stayed, owner);
    let looks = play(&mut stayed);
    phased_in_each_turn(start, owner, object, |game| {
        assert_eq!(play(game), looks, "{owner:?}");
    });
    looks
}

/// `player` casts `name` from their hand in their main phase.
fn cast_from_hand(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    colored: &[ManaColor],
    colorless: u8,
) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, colored, colorless);
    act(state, Action::CastSpell(card));
    settle(state);
    assert_eq!(zone(state, card), Zone::Battlefield, "{name}");
    card
}

/// Until end of turn, `player`'s artifact `host` becomes a copy of their
/// `model`, through Saheeli's second ability.
fn becomes_a_copy(state: &mut GameState, player: PlayerId, host: ObjectId, model: ObjectId) {
    let colors = [ManaColor::U, ManaColor::R];
    let saheeli = cast_from_hand(state, player, "Saheeli, Sublime Artificer", &colors, 1);
    activate(state, saheeli, 0);
    choose(state, host);
    choose(state, model);
    settle(state);
    let name = |object| engine::effective_name(state, object);
    assert_eq!(name(host), name(model));
}

/// Oko turns `object` into an Elk without abilities.
fn becomes_an_elk(state: &mut GameState, player: PlayerId, object: ObjectId) {
    let colors = [ManaColor::G, ManaColor::U];
    let oko = cast_from_hand(state, player, "Oko, Thief of Crowns", &colors, 1);
    activate(state, oko, 1);
    choose(state, object);
    settle(state);
}

/// `owner`'s Ghost Vacuum returned `name` from the opponent's graveyard, under
/// `owner`'s control.
fn spirit_of(owner: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = main_of(owner);
    let vacuum = put(&mut state, owner, "Ghost Vacuum", Zone::Battlefield);
    let creature = put(&mut state, owner.opponent(), name, Zone::Graveyard);
    activate(&mut state, vacuum, 0);
    choose(&mut state, creature);
    settle(&mut state);
    assert_eq!(zone(&state, creature), Zone::Exile);
    state.objects.get_mut(vacuum).tapped = false;
    pool(&mut state, owner, &[], 6);
    activate(&mut state, vacuum, 1);
    settle(&mut state);
    assert_eq!(zone(&state, creature), Zone::Battlefield);
    assert_eq!(state.objects.get(creature).controller, owner);
    (state, creature)
}

#[test]
fn issue1591_hearse_counts_its_exiles_after_phasing() {
    for owner in SEATS {
        let mut state = main_of(owner);
        let hearse = put(&mut state, owner, "Unlicensed Hearse", Zone::Battlefield);
        let driver = put(&mut state, owner, ANGLER, Zone::Battlefield);
        let card = put(&mut state, owner.opponent(), "Island", Zone::Graveyard);
        activate(&mut state, hearse, 0);
        choose(&mut state, card);
        settle(&mut state);
        assert_eq!(zone(&state, card), Zone::Exile);
        let crew = |game: &mut GameState| {
            activate(game, hearse, 1);
            choose(game, driver);
            settle(game);
            assert!(has_type(game, hearse, CardType::Creature));
            assert_eq!(power_toughness(game, hearse), (1, 1));
        };
        crew(&mut state);
        phase_out(&mut state, owner.opponent(), hearse);
        live_and_reloaded(state, |game| {
            to_main_of(game, owner.opponent());
            assert!(phased_out(game, hearse));
            assert!(!activatable(game, hearse, 1));
            phases_in(game, owner, hearse);
            assert!(!has_type(game, hearse, CardType::Creature));
            assert_eq!(power_toughness(game, hearse), (1, 1));
            crew(game);
            leaves_and_returns(game, hearse);
            assert_eq!(zone(game, card), Zone::Exile);
            assert_eq!(power_toughness(game, hearse), (0, 0));
        });
    }
}

#[test]
fn issue1591_submersible_stays_animated_and_exhausted_after_phasing() {
    for owner in SEATS {
        let mut state = main_of(owner);
        let sub = put(&mut state, owner, "Invasion Submersible", Zone::Battlefield);
        pool(&mut state, owner, &[], 3);
        activate(&mut state, sub, 0);
        settle(&mut state);
        assert!(has_type(&state, sub, CardType::Creature));
        phased_in_each_turn(&state, owner, sub, |game| {
            assert!(has_type(game, sub, CardType::Creature));
            assert_eq!(power_toughness(game, sub), (3, 3));
            pool(game, owner, &[], 3);
            assert!(!activatable(game, sub, 0));
            leaves_and_returns(game, sub);
            assert!(!has_type(game, sub, CardType::Creature));
            assert!(activatable(game, sub, 0));
        });
    }
}

// ---- Ghost Vacuum's Spirits ----

#[test]
fn issue1591_ghost_vacuums_spirit_stays_one_through_phasing() {
    for owner in SEATS {
        let (state, angler) = spirit_of(owner, ANGLER);
        let mut away = state.clone();
        phase_out(&mut away, owner.opponent(), angler);
        assert!(!flies(&away, angler), "it has no effect while away");
        let looks = same_without_phasing(&state, owner, angler, |game| {
            let back = look(game, angler);
            // Once it left, it is the card again, and the record goes.
            leaves_and_returns(game, angler);
            let anew = look(game, angler);
            to_main_of(game, owner.opponent());
            let eternal = game.eternal_v1.as_ref().unwrap();
            assert!(eternal.s1g.spirits.is_empty());
            vec![back, anew]
        });
        // Without the fix it is a 5/5 without flying.
        assert_eq!(looks[0].size, (1, 1));
        assert!(looks[0].flies && looks[0].spirit);
        assert_eq!(looks[1].size, (5, 5));
        assert!(!looks[1].flies && !looks[1].spirit);
    }
}

/// An artifact creature came back from phasing and then becomes a copy for a
/// turn. During the copy and after it, it is what it would be without phasing.
#[test]
fn issue1591_a_copy_after_phasing_changes_and_ends_as_without_it() {
    for owner in SEATS {
        let (start, object) = spirit_of(owner, "Myr Enforcer");
        let looks = same_without_phasing(&start, owner, object, |game| {
            let before = look(game, object);
            let model = put(game, owner, ANGLER, Zone::Battlefield);
            becomes_a_copy(game, owner, object, model);
            let copied = look(game, object);
            to_main_of(game, owner.opponent());
            vec![before, copied, look(game, object)]
        });
        // Without the fix it is a 4/4 without flying.
        assert_eq!(looks[0].size, (1, 1));
        assert!(looks[0].flies && looks[0].spirit);
        assert_eq!(looks[1].name, ANGLER);
        assert_eq!(looks[2], looks[0], "the copy ended");
    }
}

/// It phases out while it is a copy, which ends while it is away. In the
/// opponent's turn the copy has ended before it phases out.
#[test]
fn issue1591_a_copy_that_ends_during_phasing_leaves_the_change() {
    for owner in SEATS {
        let (mut start, object) = spirit_of(owner, "Myr Enforcer");
        let before = look(&start, object);
        let model = put(&mut start, owner, ANGLER, Zone::Battlefield);
        becomes_a_copy(&mut start, owner, object, model);
        let looks = same_without_phasing(&start, owner, object, |game| vec![look(game, object)]);
        assert_eq!(before.size, (1, 1));
        assert_eq!(looks, [before]);
    }
}

/// An effect that starts after it came back applies as without phasing:
/// Oko's Elk, and Dress Down, which leaves again at the end step.
#[test]
fn issue1591_later_effects_apply_as_without_phasing() {
    for owner in SEATS {
        let (start, object) = spirit_of(owner, "Myr Enforcer");
        let looks = same_without_phasing(&start, owner, object, |game| {
            let before = look(game, object);
            let mut elk = game.clone();
            becomes_an_elk(&mut elk, owner, object);
            let dress = cast_from_hand(game, owner, "Dress Down", &[ManaColor::U], 1);
            let without_abilities = look(game, object);
            to_main_of(game, owner.opponent());
            assert_eq!(zone(game, dress), Zone::Graveyard);
            vec![
                before,
                look(&elk, object),
                without_abilities,
                look(game, object),
            ]
        });
        assert_eq!(looks[0].size, (1, 1));
        assert!(looks[1].elk && looks[1].creature && !looks[1].flies);
        assert!(looks[2].creature && !looks[2].flies);
        assert_eq!(looks[3], looks[0]);
    }
}

// ---- Assimilation Aegis: a copy that ends ----

/// `owner`'s Assimilation Aegis exiled the opponent's Myr Enforcer. Equipped
/// with it, `owner`'s Cityscape Leveler is a copy of that card.
fn leveler_under_aegis(owner: PlayerId) -> (GameState, [ObjectId; 3]) {
    let mut state = main_of(owner);
    let enforcer = put(
        &mut state,
        owner.opponent(),
        "Myr Enforcer",
        Zone::Battlefield,
    );
    let leveler = put(&mut state, owner, LEVELER, Zone::Battlefield);
    let aegis = put(&mut state, owner, "Assimilation Aegis", Zone::Hand);
    pool(&mut state, owner, &[ManaColor::W, ManaColor::U], 1);
    act(&mut state, Action::CastSpell(aegis));
    run_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseTargets { .. })
    });
    choose(&mut state, enforcer);
    settle(&mut state);
    assert_eq!(zone(&state, enforcer), Zone::Exile);
    pool(&mut state, owner, &[], 2);
    activate(&mut state, aegis, 0);
    choose(&mut state, leveler);
    settle(&mut state);
    assert_eq!(engine::effective_name(&state, leveler), "Myr Enforcer");
    assert_eq!(power_toughness(&state, leveler), (4, 4));
    (state, [leveler, aegis, enforcer])
}

/// The Leveler is a copy "for as long as this Equipment remains attached to
/// it". The Aegis phases out with it, and such a duration then ends (702.26f).
/// It phases in attached (702.26g), but it didn't become attached (702.26j).
/// So the Leveler is its own card again and stays it, also if Saheeli made it
/// another copy above the first. This never needed a repair.
#[test]
fn issue1591_assimilation_aegis_copy_ends_as_the_aegis_phases_out() {
    for owner in SEATS {
        for copied_again in [false, true] {
            let (mut state, [leveler, aegis, enforcer]) = leveler_under_aegis(owner);
            if copied_again {
                let model = put(&mut state, owner, ANGLER, Zone::Battlefield);
                becomes_a_copy(&mut state, owner, leveler, model);
            }
            phased_in_each_turn(&state, owner, leveler, |game| {
                assert_eq!(engine::effective_name(game, leveler), LEVELER);
                assert_eq!(power_toughness(game, leveler), (8, 8), "{owner:?}");
                let host = game.objects.get(aegis).v4.attached_to.unwrap();
                assert_eq!(host.object, leveler);
                assert_eq!(zone(game, enforcer), Zone::Exile);
                // Attaching it again starts a new copy.
                let elves = put(game, owner, "Llanowar Elves", Zone::Battlefield);
                run_until(game, priority_for(owner));
                pool(game, owner, &[], 2);
                activate(game, aegis, 0);
                choose(game, elves);
                settle(game);
                assert_eq!(engine::effective_name(game, elves), "Myr Enforcer");
                assert_eq!(engine::effective_name(game, leveler), LEVELER);
            });
        }
    }
}

// ---- Two cards whose players notice nothing ----

/// Echoing Deeps asks what to copy only as it enters. Phasing in is no entry,
/// and the answer stays, whether it was a copy or not.
#[test]
fn issue1591_echoing_deeps_is_not_asked_again_after_phasing() {
    for owner in SEATS {
        for (option, name) in [(0, "Echoing Deeps"), (1, "Bojuka Bog")] {
            let mut state = main_of(owner);
            put(&mut state, owner, "Bojuka Bog", Zone::Graveyard);
            let deeps = put(&mut state, owner, "Echoing Deeps", Zone::Hand);
            next(&mut state);
            act(&mut state, Action::PlayLand(deeps));
            match next(&mut state) {
                Decision::ChooseEffectOption { option_count, .. } => assert_eq!(option_count, 2),
                other => panic!("expected the copy choice, got {other:?}"),
            }
            act(&mut state, Action::ChooseEffectOption(option));
            settle(&mut state);
            // Bojuka Bog's own trigger may have exiled the first one.
            put(&mut state, owner, "Bojuka Bog", Zone::Graveyard);
            assert_eq!(state.objects.get(deeps).name, name);
            phased_in_each_turn(&state, owner, deeps, |game| {
                assert_eq!(game.objects.get(deeps).name, name, "{owner:?}");
            });
        }
    }
}

/// Azure Beastbinder's effect lasts until its controller's next turn. Its
/// target, away in the meantime, phases in before that.
#[test]
fn issue1591_azure_beastbinder_still_binds_a_creature_that_phased_in() {
    for owner in SEATS {
        let other = owner.opponent();
        let mut state = main_of(owner);
        let binder = put(&mut state, owner, "Azure Beastbinder", Zone::Battlefield);
        let griselbrand = put(&mut state, other, "Griselbrand", Zone::Battlefield);
        run_until(&mut state, |_, decision| {
            matches!(decision, Decision::DeclareAttackers { .. })
        });
        act(&mut state, Action::DeclareAttackers(vec![binder]));
        choose(&mut state, griselbrand);
        settle(&mut state);
        assert_eq!(power_toughness(&state, griselbrand), (2, 2));
        phase_out(&mut state, other, griselbrand);
        live_and_reloaded(state, |game| {
            phases_in(game, other, griselbrand);
            assert_eq!(power_toughness(game, griselbrand), (2, 2), "{owner:?}");
            assert!(!flies(game, griselbrand));
            to_main_of(game, owner);
            assert_eq!(power_toughness(game, griselbrand), (7, 7));
            assert!(flies(game, griselbrand));
        });
    }
}
