//! The ward number of a public card row is the sum of the ward {N} triggers
//! that an opponent's spell gets when it targets the permanent (#1640).

use super::*;
use crate::effect::{EffectOp, ExecCtx};
use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::standard_creatures_v1::TidebinderSuppressionV1;
use crate::state::{AbilitySourceContractV4, FaceDownV1, ObjectLinkV4};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
/// "Enchant creature you control. Enchanted creature ... has ward {2}."
const GHOSTS: &str = "Sheltered by Ghosts";
/// "Enchant artifact you control. Enchanted permanent has ward {1}."
const CONTAINMENT: &str = "Hardlight Containment";
/// "Each other Human you control gets +1/+0 and has ward {1}."
const VANGUARD: &str = "Coppercoat Vanguard";
/// Level 2: "Permanents you control with counters on them have ward {1}."
const TALENT: &str = "Innkeeper's Talent";
/// The one card with disguise. It has a trigger too.
const DISGUISED: &str = "Flourishing Bloom-Kin";
/// A creature without a trigger or a ward of its own.
const PLAIN: &str = "Llanowar Elves";
/// A land without a trigger, from the deck that plays Innkeeper's Talent:
/// "{4}: This land becomes a 3/3 creature ... It's still a land."
const SANCTUARY: &str = "Soulstone Sanctuary";
/// "Whenever this Equipment becomes attached to a creature, ... that creature
/// becomes a copy of a creature card exiled with this Equipment."
const AEGIS: &str = "Assimilation Aegis";

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// `player`'s Aura `name` on `host`. It was put there, so it has no
/// enters trigger.
fn enchant(state: &mut GameState, player: PlayerId, name: &str, host: ObjectId) -> ObjectId {
    let aura = put(state, player, name, Zone::Battlefield);
    let (from, to) = (link(state, aura), link(state, host));
    state
        .attach_object_exact(aura, from.zone_change_count, host, to.zone_change_count)
        .unwrap();
    aura
}

/// Raises Innkeeper's Talent to level 2.
fn to_level_two(state: &mut GameState, talent: ObjectId) {
    let controller = state.objects.get(talent).controller;
    let mut level_up = ExecCtx::no_targets(talent, controller);
    level_up.ability_source_contract = Some(AbilitySourceContractV4::capture(state, talent));
    let level_two = crate::standard_cards_v1::gain_level_two();
    crate::effect::execute(&level_two, &level_up, state);
    assert_eq!(crate::standard_cards_v1::class_level(state, talent), 2);
}

/// Turns `id` face down with disguise: ward {2}, and only its controller may
/// look at it.
fn disguise(state: &mut GameState, id: ObjectId) {
    let controller = state.objects.get(id).controller;
    let live = &mut state.objects.get_mut(id).v4;
    live.face_down_v1 = Some(FaceDownV1 {
        disguised: true,
        lookers: 1 << controller.index(),
        hidden_by: None,
        hidden_by_source: None,
    });
    live.ward_generic = 2;
}

/// Makes `id` a card that manifest dread put there face down: no ward.
#[cfg(feature = "eternal-fixtures")]
fn manifest(state: &mut GameState, id: ObjectId) {
    disguise(state, id);
    state.objects.get_mut(id).v4.ward_generic = 0;
    let manifested = link(state, id);
    let eternal = state.eternal_v1.get_or_insert_with(Default::default);
    eternal.e7a.manifested.push(manifested);
}

/// `player`'s Dress Down enters: "Creatures lose all abilities."
#[cfg(feature = "eternal-fixtures")]
fn dress_down(state: &mut GameState, player: PlayerId) {
    let dress = put(state, player, "Dress Down", Zone::Hand);
    propose_and_commit(state, ProposedEvent::zone_change(dress, Zone::Battlefield));
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
}

/// The number on `id`'s row. Both players see the same one, in the schema 5
/// view and in the one FlatV9 is built from.
fn shown(state: &GameState, id: ObjectId) -> u16 {
    let surface = PolicySurfaceV5::new();
    let mut numbers = Vec::new();
    for viewer in SEATS {
        let schema = observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
        let cube =
            observe_policy_v6_unhashed_for_cube_flat_policy(state, &surface, viewer, 0, 0, 0, 1)
                .unwrap();
        for view in [schema.projection, cube.projection] {
            let mut rows = view.surface.battlefield.iter().flatten();
            let row = rows.find(|row| row.stable.arena_id == id.0).unwrap();
            numbers.push(row.characteristics.effective_keywords.ward_generic);
        }
    }
    assert!(
        numbers.iter().all(|number| *number == numbers[0]),
        "{numbers:?}"
    );
    numbers[0]
}

/// Takes all abilities of `id`, as after Tishana's Tidebinder countered one.
fn lose_abilities(state: &mut GameState, id: ObjectId) {
    let opponent = state.objects.get(id).controller.opponent();
    let tidebinder = put(state, opponent, "Tishana's Tidebinder", Zone::Battlefield);
    let source = link(state, tidebinder);
    let timestamp = crate::engine::next_timestamp(state);
    let upgrade = &mut state.objects.get_mut(id).v4.creature_upgrade;
    upgrade
        .get_or_insert_with(Default::default)
        .suppressed_by
        .push(TidebinderSuppressionV1 { source, timestamp });
}

/// `player` casts Lightning Bolt on `id`, or Ancient Grudge if `id` is no
/// creature. The Mountains for it come first.
fn bolt(state: &mut GameState, player: PlayerId, id: ObjectId) -> ObjectId {
    let creature = crate::engine::object_has_type(state, id, CardType::Creature);
    let (name, mountains) = if creature {
        ("Lightning Bolt", 1)
    } else {
        ("Ancient Grudge", 2)
    };
    for _ in 0..mountains {
        put(state, player, "Mountain", Zone::Battlefield);
    }
    let bolt = put(state, player, name, Zone::Hand);
    if player != state.active_player {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
    issue_and_step_for_test(state, Action::CastSpell(bolt)).unwrap();
    let target = Action::ChooseTarget(Target::Object(id));
    issue_and_step_for_test(state, target).unwrap();
    bolt
}

/// The wards that trigger in a copy of the game when the opponent's `bolt`
/// targets `id`: the amounts of ward {N}, smallest first, and how many have
/// another cost.
fn triggered(state: &GameState, id: ObjectId) -> (Vec<u16>, usize) {
    triggered_by(state, state.objects.get(id).controller.opponent(), id)
}

fn triggered_by(state: &GameState, player: PlayerId, id: ObjectId) -> (Vec<u16>, usize) {
    let mut state = state.clone();
    let bolt = bolt(&mut state, player, id);
    let mut decision = advance_until_decision(&mut state);
    if let Decision::OrderTriggers { pending, .. } = &decision {
        let order = Action::OrderTriggers((0..pending.len()).collect());
        issue_and_step_for_test(&mut state, order).unwrap();
        decision = advance_until_decision(&mut state);
    }
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    assert_eq!(state.objects.get(bolt).zone, Zone::Stack);
    let (mut amounts, mut others) = (Vec::new(), 0);
    for item in state.stack.iter().filter(|item| item.source == id) {
        crate::engine::validated_stack_item_target_spec(item, &state).unwrap();
        match item.inline_effect {
            Some(EffectOp::CounterUnlessPaysGeneric { generic, .. }) => {
                amounts.push(u16::from(generic))
            }
            Some(_) => others += 1,
            None => panic!("a trigger without an effect"),
        }
    }
    amounts.sort_unstable();
    (amounts, others)
}

/// `amounts` trigger, and their sum is on the row.
#[track_caller]
fn check(state: &GameState, id: ObjectId, amounts: &[u16]) {
    assert_eq!(triggered(state, id), (amounts.to_vec(), 0));
    assert_eq!(shown(state, id), amounts.iter().sum::<u16>());
}

/// The amounts that trigger, whatever they are. Their sum is on the row, also
/// for the game saved and loaded.
#[track_caller]
fn check_sum(state: &GameState, id: ObjectId, what: &str) -> Vec<u16> {
    let (amounts, others) = triggered(state, id);
    assert_eq!(others, 0, "{what}");
    assert_eq!(shown(state, id), amounts.iter().sum::<u16>(), "{what}");
    check_reloaded(state, id, &amounts);
    amounts
}

/// `check`, also for the game saved and loaded.
#[track_caller]
fn check_reloaded(state: &GameState, id: ObjectId, amounts: &[u16]) {
    check(state, id, amounts);
    let saved = serde_json::to_vec(state).unwrap();
    let loaded: GameState = serde_json::from_slice(&saved).unwrap();
    assert_eq!(loaded, *state);
    check(&loaded, id, amounts);
}

/// Plays on until the stack is empty. A target is the first of `picks` that
/// is on offer. Without one the choice ends there.
fn settle(state: &mut GameState, picks: &[ObjectId]) {
    let pick = |offered: &[Target]| {
        let mut wanted = picks.iter().map(|&id| Target::Object(id));
        wanted.find(|target| offered.contains(target))
    };
    for _ in 0..32 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseTargets { legal_targets, .. } => {
                pick(&legal_targets).map_or(Action::FinishEffectSelection, Action::ChooseTarget)
            }
            Decision::ChooseEffectTargets { legal_targets, .. } => pick(&legal_targets)
                .map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget),
            other => panic!("{other:?}"),
        };
        issue_and_step_for_test(state, action).unwrap();
    }
    panic!("the stack did not empty");
}

/// What the opponent of `id`'s controller is asked and sees while its
/// Lightning Bolt on `id` waits. It has no mana for a ward, so the Bolt is
/// countered and `id` stays.
fn seen_by_the_opponent(state: &GameState, id: ObjectId) -> Vec<(String, serde_json::Value)> {
    let mut state = state.clone();
    let opponent = state.objects.get(id).controller.opponent();
    let bolt = bolt(&mut state, opponent, id);
    let surface = PolicySurfaceV5::new();
    let mut seen = Vec::new();
    for _ in 0..32 {
        let decision = advance_until_decision(&mut state);
        let (asked, action) = match &decision {
            Decision::CastSpellOrPass { player, .. } if *player == opponent => {
                (format!("{decision:?}"), Action::Pass)
            }
            // What the other player may do can tell the card.
            Decision::CastSpellOrPass { player, .. } => (format!("{player:?}"), Action::Pass),
            Decision::OrderTriggers { pending, .. } => {
                let order = Action::OrderTriggers((0..pending.len()).collect());
                issue_and_step_for_test(&mut state, order).unwrap();
                continue;
            }
            other => panic!("{other:?}"),
        };
        let schema = observe_policy_v5(&state, &surface, opponent, 0, 0, 0, 1).unwrap();
        let cube =
            observe_policy_v6_unhashed_for_cube_flat_policy(&state, &surface, opponent, 0, 0, 0, 1)
                .unwrap();
        let views = serde_json::json!([schema.projection, cube.projection]);
        seen.push((asked, views));
        if state.stack.is_empty() {
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(id).zone, Zone::Battlefield);
            return seen;
        }
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    panic!("the stack did not empty");
}

#[test]
fn the_row_adds_up_the_wards_of_auras_and_the_creatures_own() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        check(&state, elves, &[]);
        let aura = enchant(&mut state, actor, GHOSTS, elves);
        check(&state, elves, &[2]);
        // The grant ends with the Aura.
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(aura, Zone::Graveyard),
        );
        check(&state, elves, &[]);

        // Its own ward {2} and the granted one are two triggers.
        let terror = put(&mut state, actor, "Tolarian Terror", Zone::Battlefield);
        check(&state, terror, &[2]);
        enchant(&mut state, actor, GHOSTS, terror);
        check(&state, terror, &[2, 2]);

        // Two Auras. The other creatures keep their numbers.
        let food = put(&mut state, actor, "Gingerbrute", Zone::Battlefield);
        enchant(&mut state, actor, GHOSTS, food);
        check(&state, food, &[2]);
        enchant(&mut state, actor, CONTAINMENT, food);
        check(&state, food, &[1, 2]);
        check(&state, terror, &[2, 2]);
        check(&state, elves, &[]);
    }
}

#[test]
fn the_row_adds_up_the_wards_other_creatures_and_classes_give() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let human = put(&mut state, actor, "Novice Inspector", Zone::Battlefield);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let theirs = put(
            &mut state,
            actor.opponent(),
            "Novice Inspector",
            Zone::Battlefield,
        );
        let first = put(&mut state, actor, VANGUARD, Zone::Battlefield);
        check(&state, human, &[1]);
        check(&state, first, &[]);
        let second = put(&mut state, actor, VANGUARD, Zone::Battlefield);
        check(&state, human, &[1, 1]);
        check(&state, first, &[1]);
        check(&state, second, &[1]);
        check(&state, elves, &[]);
        assert_eq!(shown(&state, theirs), 0);

        // Innkeeper's Talent gives ward only from level 2, and only to a
        // permanent with a counter.
        let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
        state.objects.get_mut(human).counters.plus1_plus1 = 1;
        check(&state, human, &[1, 1]);
        to_level_two(&mut state, talent);
        check(&state, human, &[1, 1, 1]);
        check(&state, first, &[1]);
        state.objects.get_mut(human).counters.plus1_plus1 = 0;
        check(&state, human, &[1, 1]);
    }
}

/// Two Auras or two Classes of one name are two triggers.
#[test]
fn the_row_counts_each_grant_from_cards_of_one_name() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let [enchanted, other] =
            [PLAIN; 2].map(|name| put(&mut state, actor, name, Zone::Battlefield));
        for wards in [&[2][..], &[2, 2]] {
            enchant(&mut state, actor, GHOSTS, enchanted);
            check_reloaded(&state, enchanted, wards);
        }
        for id in [enchanted, other] {
            state.objects.get_mut(id).counters.plus1_plus1 = 1;
        }
        for wards in [&[1][..], &[1, 1]] {
            let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
            to_level_two(&mut state, talent);
            check_reloaded(&state, other, wards);
            check_reloaded(&state, enchanted, &[wards, &[2, 2]].concat());
        }
    }
}

#[test]
fn an_artifact_that_is_no_creature_shows_its_wards() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let relic = put(&mut state, actor, "Relic of Progenitus", Zone::Battlefield);
        check_reloaded(&state, relic, &[]);
        enchant(&mut state, actor, CONTAINMENT, relic);
        check_reloaded(&state, relic, &[1]);
        let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
        to_level_two(&mut state, talent);
        check_reloaded(&state, relic, &[1]);
        state.objects.get_mut(relic).counters.charge = 1;
        check_reloaded(&state, relic, &[1, 1]);
    }
}

/// An Aura that is phased out gives nothing, and it returns attached.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_phased_out_aura_gives_no_ward_until_it_returns() {
    use crate::eternal_e5a_v1::phasing::{phase_in, phase_out};
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        // Without this the schema 5 view refuses a phased-out permanent.
        state.public_shroud_v1 = true;
        let elves = put(&mut state, actor, PLAIN, Zone::Battlefield);
        let aura = enchant(&mut state, actor, GHOSTS, elves);
        check_reloaded(&state, elves, &[2]);
        phase_out(&mut state, aura);
        check_reloaded(&state, elves, &[]);
        phase_in(&mut state, actor);
        check_reloaded(&state, elves, &[2]);
        // The creature takes its Aura along and brings it back.
        phase_out(&mut state, elves);
        phase_in(&mut state, actor);
        check_reloaded(&state, elves, &[2]);
    }
}

/// The card of the warded permanent needs no trigger of its own.
#[test]
fn innkeepers_talent_gives_ward_to_a_creature_without_a_trigger() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let elves = put(&mut state, actor, PLAIN, Zone::Battlefield);
        state.objects.get_mut(elves).counters.plus1_plus1 = 1;
        // Neither the other player's Talent nor level 1 gives it ward.
        let theirs = put(&mut state, actor.opponent(), TALENT, Zone::Battlefield);
        to_level_two(&mut state, theirs);
        let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
        check_reloaded(&state, elves, &[]);
        to_level_two(&mut state, talent);
        check_reloaded(&state, elves, &[1]);
        // A spell of its own controller triggers nothing.
        assert_eq!(triggered_by(&state, actor, elves), (vec![], 0));
        state.objects.get_mut(elves).counters.plus1_plus1 = 0;
        check_reloaded(&state, elves, &[]);
    }
}

/// Two cards of one deck. The land becomes a creature by its own ability, and
/// level 1 of the Talent puts a counter on it at the beginning of combat.
#[test]
fn innkeepers_talent_gives_ward_to_soulstone_sanctuary() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let land = put(&mut state, actor, SANCTUARY, Zone::Battlefield);
        for _ in 0..4 {
            put(&mut state, actor, "Forest", Zone::Battlefield);
        }
        let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
        to_level_two(&mut state, talent);
        issue_and_step_for_test(&mut state, Action::ActivateAbility(land, 0)).unwrap();
        settle(&mut state, &[]);
        check_reloaded(&state, land, &[]);
        while state.step == crate::state::Step::Main1 {
            issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            advance_until_decision(&mut state);
        }
        settle(&mut state, &[land]);
        assert_eq!(state.step, crate::state::Step::BeginCombat);
        assert_eq!(state.objects.get(land).counters.plus1_plus1, 1);
        check_reloaded(&state, land, &[1]);
    }
}

#[test]
fn a_ward_with_another_cost_is_not_in_the_number() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        // Graveyard Trespasser: "Ward--Discard a card."
        let own = put(&mut state, actor, "Graveyard Trespasser", Zone::Battlefield);
        assert_eq!(triggered(&state, own), (vec![], 1));
        assert_eq!(shown(&state, own), 0);
        enchant(&mut state, actor, GHOSTS, own);
        assert_eq!(triggered(&state, own), (vec![2], 1));
        assert_eq!(shown(&state, own), 2);
    }
}

#[test]
fn a_creature_without_its_abilities_shows_no_ward_from_its_aura() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let terror = put(&mut state, actor, "Tolarian Terror", Zone::Battlefield);
        enchant(&mut state, actor, GHOSTS, terror);
        check(&state, terror, &[2, 2]);
        lose_abilities(&mut state, terror);
        check(&state, terror, &[]);
    }
}

/// Whether Coppercoat Vanguard's ward counts on a creature without its
/// abilities is for the trigger scan to say, and that answer may change. The
/// row always has to show what triggers.
#[test]
fn the_row_shows_what_triggers_beside_coppercoat_vanguard() {
    for (actor, first) in SEATS
        .into_iter()
        .flat_map(|seat| [(seat, true), (seat, false)])
    {
        let what = format!("{actor:?}, Coppercoat Vanguard first: {first}");
        let game = |lose: &dyn Fn(&mut GameState, ObjectId)| {
            let mut state = ready_state_for(actor);
            let human = put(&mut state, actor, "Novice Inspector", Zone::Battlefield);
            let enter = |state: &mut GameState| put(state, actor, VANGUARD, Zone::Battlefield);
            let early = first.then(|| enter(&mut state));
            lose(&mut state, human);
            let vanguard = early.unwrap_or_else(|| enter(&mut state));
            check_sum(&state, human, &what);
            // Then the Vanguard loses its own abilities too.
            lose_abilities(&mut state, vanguard);
            check_sum(&state, human, &what);
            check_sum(&state, vanguard, &what);
        };
        game(&lose_abilities);
        #[cfg(feature = "eternal-fixtures")]
        game(&|state, _| dress_down(state, actor));
    }
}

#[test]
fn a_face_down_creature_shows_its_auras_ward_beside_its_own() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let hidden = put(&mut state, actor, DISGUISED, Zone::Battlefield);
        // Disguise gives ward {2}.
        disguise(&mut state, hidden);
        check(&state, hidden, &[2]);
        enchant(&mut state, actor, GHOSTS, hidden);
        check(&state, hidden, &[2, 2]);

        // Manifest dread doesn't.
        #[cfg(feature = "eternal-fixtures")]
        {
            manifest(&mut state, hidden);
            check(&state, hidden, &[2]);
        }
    }
}

/// The opponent doesn't see which card lies there. So the wards, what the
/// opponent is asked and all it sees are the same for a card without a trigger
/// and for one with a trigger.
#[test]
fn the_wards_of_a_face_down_creature_dont_tell_its_card() {
    for actor in SEATS {
        let [plain, other] = [PLAIN, DISGUISED].map(|card| {
            let mut state = ready_state_for(actor);
            let hidden = put(&mut state, actor, card, Zone::Battlefield);
            disguise(&mut state, hidden);
            check_reloaded(&state, hidden, &[2]);
            let mut seen = seen_by_the_opponent(&state, hidden);
            let mut with_aura = state.clone();
            enchant(&mut with_aura, actor, GHOSTS, hidden);
            check_reloaded(&with_aura, hidden, &[2, 2]);
            seen.extend(seen_by_the_opponent(&with_aura, hidden));

            let talent = put(&mut state, actor, TALENT, Zone::Battlefield);
            to_level_two(&mut state, talent);
            state.objects.get_mut(hidden).counters.plus1_plus1 = 1;
            check_reloaded(&state, hidden, &[1, 2]);
            seen.extend(seen_by_the_opponent(&state, hidden));
            // Manifest dread gives no ward, the Talent does.
            #[cfg(feature = "eternal-fixtures")]
            {
                manifest(&mut state, hidden);
                check_reloaded(&state, hidden, &[1]);
                seen.extend(seen_by_the_opponent(&state, hidden));
            }
            seen
        });
        assert_eq!(plain.len(), other.len(), "{actor:?}");
        for (at, (one, two)) in plain.iter().zip(&other).enumerate() {
            assert!(one == two, "{actor:?}, step {at}: {} or {}", one.0, two.0);
        }
    }
}

/// Assimilation Aegis makes a disguised creature a copy of a card without a
/// trigger. The creature stays face down and keeps its ward {2} (708.10).
#[test]
fn a_disguised_creature_keeps_its_ward_as_a_copy() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        let hidden = put(&mut state, actor, DISGUISED, Zone::Battlefield);
        disguise(&mut state, hidden);
        let copied = put(&mut state, actor.opponent(), PLAIN, Zone::Battlefield);
        for _ in 0..2 {
            put(&mut state, actor, "Plains", Zone::Battlefield);
        }
        let aegis = put(&mut state, actor, AEGIS, Zone::Hand);
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(aegis, Zone::Battlefield),
        );
        settle(&mut state, &[copied]);
        assert_eq!(state.objects.get(copied).zone, Zone::Exile);
        check(&state, hidden, &[2]);
        issue_and_step_for_test(&mut state, Action::ActivateAbility(aegis, 0)).unwrap();
        settle(&mut state, &[hidden, copied]);
        let copy = state.objects.get(hidden);
        assert_eq!(copy.card_def, state.objects.get(copied).card_def);
        assert!(copy.v4.face_down_v1.is_some());
        check_reloaded(&state, hidden, &[2]);
    }
}

/// Which wards still count under Dress Down is for the trigger scan to say,
/// and that answer may change. The row always has to show what triggers.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn the_row_shows_what_triggers_under_dress_down_in_both_orders() {
    for (actor, aura_first) in SEATS
        .into_iter()
        .flat_map(|seat| [(seat, true), (seat, false)])
    {
        // A creature with a ward of its own, a disguised creature card and a
        // manifested card that is no creature card.
        for name in ["Tolarian Terror", DISGUISED, "Lightning Bolt"] {
            let mut state = ready_state_for(actor);
            let host = put(&mut state, actor, name, Zone::Battlefield);
            match name {
                DISGUISED => disguise(&mut state, host),
                "Lightning Bolt" => manifest(&mut state, host),
                _ => {}
            }
            if aura_first {
                enchant(&mut state, actor, GHOSTS, host);
                let wards: &[u16] = if name == "Lightning Bolt" {
                    &[2]
                } else {
                    &[2, 2]
                };
                check(&state, host, wards);
            }
            dress_down(&mut state, actor);
            if !aura_first {
                enchant(&mut state, actor, GHOSTS, host);
            }
            let what = format!("{name}, {actor:?}, Aura first: {aura_first}");
            let amounts = check_sum(&state, host, &what);
            // Two answers are settled: a creature card loses the wards it had,
            // and the manifested card has a later one (613.7).
            if aura_first && name != "Lightning Bolt" {
                assert!(amounts.is_empty(), "{name}, {actor:?}: {amounts:?}");
            } else if !aura_first && name == "Lightning Bolt" {
                assert_eq!(amounts, [2], "{actor:?}");
            }
        }
    }
}
