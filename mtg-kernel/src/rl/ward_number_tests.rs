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
/// The one card with disguise. It has a trigger too, and the trigger scan
/// skips a card without a trigger, a printed ward and an attached ward. So a
/// card such as Llanowar Elves would get no ward trigger from disguise.
const DISGUISED: &str = "Flourishing Bloom-Kin";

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

/// The wards that trigger in a copy of the game when the opponent's
/// Lightning Bolt targets `id`: the amounts of ward {N}, smallest first, and
/// how many have another cost.
fn triggered(state: &GameState, id: ObjectId) -> (Vec<u16>, usize) {
    let mut state = state.clone();
    let opponent = state.objects.get(id).controller.opponent();
    put(&mut state, opponent, "Mountain", Zone::Battlefield);
    let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    let target = Action::ChooseTarget(Target::Object(id));
    issue_and_step_for_test(&mut state, target).unwrap();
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
        let mut level_up = ExecCtx::no_targets(talent, actor);
        level_up.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, talent));
        let level_two = crate::standard_cards_v1::gain_level_two();
        crate::effect::execute(&level_two, &level_up, &mut state);
        assert_eq!(crate::standard_cards_v1::class_level(&state, talent), 2);
        check(&state, human, &[1, 1, 1]);
        check(&state, first, &[1]);
        state.objects.get_mut(human).counters.plus1_plus1 = 0;
        check(&state, human, &[1, 1]);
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
        // As after Tishana's Tidebinder countered an ability of it.
        let tidebinder = put(
            &mut state,
            actor.opponent(),
            "Tishana's Tidebinder",
            Zone::Battlefield,
        );
        let source = link(&state, tidebinder);
        let timestamp = crate::engine::next_timestamp(&mut state);
        let upgrade = &mut state.objects.get_mut(terror).v4.creature_upgrade;
        upgrade
            .get_or_insert_with(Default::default)
            .suppressed_by
            .push(TidebinderSuppressionV1 { source, timestamp });
        check(&state, terror, &[]);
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
            let (amounts, others) = triggered(&state, host);
            assert_eq!(others, 0, "{name}, {actor:?}, Aura first: {aura_first}");
            assert_eq!(
                shown(&state, host),
                amounts.iter().sum::<u16>(),
                "{name}, {actor:?}, Aura first: {aura_first}"
            );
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
