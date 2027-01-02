//! Which exiled Meddling Mage gives a step with an empty stack an owner (#1945):
//! one that returns to the battlefield as soon as its holder leaves. A Mage that
//! stays in exile, goes to a hand or returns by a trigger of its own doesn't, so
//! those games run as they did before.
use super::*;
use crate::card_def::{card_id_by_name, CARD_DEFS};
use crate::engine::{advance_until_decision, issue_and_step_for_test};
use crate::ids::ObjectId;
use crate::mana::ManaColor::{self, B, C, G, U, W};
use crate::state::{GameObject, ObjectStateV4, Step};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const SEER: &str = "Thought-Knot Seer";

/// `player`'s first main phase. Both libraries are Islands.
fn world(player: PlayerId) -> GameState {
    let islands = [card_id_by_name("Island").unwrap(); 30];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &islands,
        &islands,
        crate::rl::card_name,
        0x1945,
        player,
    );
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[usize::from(card_def)].object_name.into(),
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
        _ => panic!("helper zone"),
    }
    object
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// `player` casts `name` for `mana`, and it exiles `mage`. Returns the permanent,
/// with an empty stack.
fn exile_with(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: &[ManaColor],
    mage: ObjectId,
) -> ObjectId {
    let source = put(state, player, name, Zone::Hand);
    for color in mana {
        state.players[player.index()].mana_pool[color.pool_index()] += 1;
    }
    let opponent = Target::Player(player.opponent());
    let wanted = Target::Object(mage);
    act(state, Action::CastSpell(source));
    for _ in 0..40 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                assert_eq!(zone(state, mage), Zone::Exile, "{name}");
                assert_eq!(zone(state, source), Zone::Battlefield, "{name}");
                return source;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&wanted) => {
                Action::ChooseTarget(wanted)
            }
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&opponent) => {
                Action::ChooseTarget(opponent)
            }
            Decision::ChooseTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&wanted) =>
            {
                Action::ChooseEffectTarget(wanted)
            }
            other => panic!("{name}: {other:?}"),
        };
        act(state, action);
    }
    panic!("{name} never exiled the Mage");
}

#[test]
fn issue1945_only_a_mage_that_returns_at_once_gives_the_step_an_owner() {
    // The permanent, its mana, where it finds the Mage, and whether the Mage
    // returns to the battlefield as soon as the permanent leaves.
    let cards: [(&str, &[ManaColor], Zone, bool); 9] = [
        (
            "Cloak and Dagger, Entwined",
            &[W, B, C],
            Zone::Battlefield,
            true,
        ),
        ("Brutal Cathar", &[W, C, C], Zone::Battlefield, true),
        ("Lagrella, the Magpie", &[G, W, U], Zone::Battlefield, true),
        (SEER, &[C, C, C, C], Zone::Hand, false),
        ("Tidehollow Sculler", &[W, B], Zone::Hand, false),
        ("Mesmeric Fiend", &[B, C], Zone::Hand, false),
        ("Deep-Cavern Bat", &[B, C], Zone::Hand, false),
        ("Cloak and Dagger, Entwined", &[W, B, C], Zone::Hand, false),
        ("Journey to Nowhere", &[W, C], Zone::Battlefield, false),
    ];
    for player in SEATS {
        for (name, mana, from, returns) in cards {
            let mut state = world(player);
            let mage = put(&mut state, player.opponent(), "Meddling Mage", from);
            // So that each choice has a second answer.
            put(&mut state, player.opponent(), "Llanowar Elves", from);
            exile_with(&mut state, player, name, mana, mage);
            let case = format!("{player:?} {name} {from:?}");
            assert!(mage_entry::potentially_enters(&state), "{case}");
            assert_eq!(mage_entry::held_in_exile(&state), returns, "{case}");
            assert_eq!(potential_operation(&state), returns, "{case}");
        }
    }
}

/// Thought-Knot Seer takes the Mage for good. Then it fights another Seer and both
/// die. No step with an empty stack belongs to an operation, so this combat and the
/// rest of the game go the way they did before #1945.
#[test]
fn issue1945_a_mage_taken_by_thought_knot_seer_changes_no_step() {
    for player in SEATS {
        let other = player.opponent();
        let mut state = world(player);
        let mage = put(&mut state, other, "Meddling Mage", Zone::Hand);
        put(&mut state, other, "Llanowar Elves", Zone::Hand);
        let rival = put(&mut state, other, SEER, Zone::Battlefield);
        let seer = exile_with(&mut state, player, SEER, &[C, C, C, C], mage);
        let record = state.engine.linked_exile_records.clone();
        assert_eq!(record.len(), 1);

        let mut fought = false;
        let mut done = false;
        for _ in 0..400 {
            if state.stack.is_empty() && state.engine.pending_effect.is_none() {
                assert!(!potential_operation(&state), "{player:?} {:?}", state.step);
            }
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } => {
                    let dead = [seer, rival].map(|object| zone(&state, object));
                    if dead == [Zone::Graveyard; 2]
                        && state.stack.is_empty()
                        && state.active_player == other
                    {
                        done = true;
                        break;
                    }
                    Action::Pass
                }
                Decision::DeclareAttackers { eligible, .. } if eligible.contains(&seer) => {
                    Action::DeclareAttackers(vec![seer])
                }
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => {
                    fought = true;
                    Action::DeclareBlockers(vec![(rival, seer)])
                }
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    Action::ChooseTarget(legal_targets[0])
                }
                Decision::Discard { count, choices, .. } => {
                    Action::Discard(choices.into_iter().take(count as usize).collect())
                }
                other => panic!("{player:?}: {other:?}"),
            };
            act(&mut state, action);
        }
        assert!(fought && done, "{player:?}");
        for dead in [seer, rival] {
            let deaths = state.engine.event_history.iter().filter(|event| {
                matches!(
                    event,
                    CommittedEvent::ZoneChange { object, from: Zone::Battlefield, .. }
                        if *object == dead
                )
            });
            assert_eq!(deaths.count(), 1, "{player:?}");
        }
        // The record outlives the Seer, and the Mage stays away.
        assert_eq!(state.engine.linked_exile_records, record, "{player:?}");
        assert_eq!(zone(&state, mage), Zone::Exile, "{player:?}");
        let mut history = state.engine.event_history.iter();
        assert!(
            !history.any(|event| matches!(event, CommittedEvent::MeddlingMageEntryV1 { .. })),
            "{player:?}"
        );
    }
}
