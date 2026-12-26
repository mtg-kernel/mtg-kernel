//! Phased-out permanents in a Vintage training game
//! (`docs/design/vintage_training_start_v1.md`): each is a row of the exile
//! group whose zone is the battlefield, every reference to it resolves, and
//! it leaves no trace after it phases in. The games are real Vintage
//! sessions with Talon Gates of Madara. Every decision on the way goes
//! through both the native encoder and the export for the reference.

use super::vintage_start_tests::{
    choose, decision, id, keep_both, list, main_state, menu, numbers, position, rows, start,
    start_unregistered, take, tensor, vintage,
};
use crate::eternal_e5a_v1::phasing::{any, phase_out, phased_out};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::flat_policy_v2::{FlatObjectGroupV2 as Group, FlatRelationRoleV2 as Role};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
use crate::policy_observation_v6::tests::put;
use crate::rl::{ActionSemanticV1 as Action, TargetRefV1};
use crate::rl_session::pauper_london_v1::PauperOpeningV1;
use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
use crate::state::{GameState, ObjectLinkV4, SplitMix64, Step, Zone};

const GATES: &str = "Talon Gates of Madara";
const ELF: &str = "Llanowar Elves";
const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
/// The object columns for the zones battlefield and exile.
const ZONES: [usize; 2] = [8, 11];
/// The explicit state columns, before the 96-column digest of the ordered
/// canonical observation.
const STATE_HEAD: usize = 123;
/// The object column for `visible_ordinal`, which records a permanent's index
/// inside its battlefield list.
const VISIBLE_ORDINAL: usize = 97;

/// `actor`'s first main phase in a real Vintage session, with Talon Gates in
/// hand, four colorless mana, and what `set` adds.
fn at_main<T>(
    actor: PlayerId,
    set: impl FnOnce(&mut GameState) -> T,
) -> (FastActorSessionV1, ObjectId, T) {
    let plains = || list("plains", &[("Plains", 60)], &[]);
    let mut spec = vintage([plains(), plains()]);
    spec.starting_player = u8::try_from(actor.index()).unwrap();
    let mut game = start(&spec);
    keep_both(&mut game);
    let mut state = main_state(&game, actor);
    let gates = put(&mut state, actor, GATES, Zone::Hand);
    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 4;
    let set = set(&mut state);
    (game.vintage_with_state_for_test_v1(state), gates, set)
}

/// The numbers of the pending decision. The reference's input exists as
/// well and has no phased-out list.
fn encoded(game: &FastActorSessionV1) -> NativeFlatDecisionTensorV2 {
    let export = game.flat_v9_observation_json_v1(decision(game)).unwrap();
    assert!(export["projection"].get("phased_out").is_none());
    let result = crate::flat_policy_v6::tests::v9_tensors_v1(game);
    result
        .unwrap_or_else(|error| panic!("{error:?} at {:?}", menu(game)))
        .1
}

fn pick(game: &mut FastActorSessionV1, select: impl Fn(&Action) -> bool) {
    encoded(game);
    choose(game, select);
}

fn pass(game: &mut FastActorSessionV1) {
    pick(game, |row| matches!(row, Action::Pass { .. }));
}

/// Both players pass, so the top of the stack resolves.
fn resolve(game: &mut FastActorSessionV1) {
    pass(game);
    pass(game);
}

fn target(game: &mut FastActorSessionV1, object: ObjectId) {
    pick(game, |row| {
        matches!(row,
            Action::ChooseTarget { target: TargetRefV1::Object { object: card }, .. }
            | Action::ChooseEffectTarget { target: TargetRefV1::Object { object: card }, .. }
                if card.arena_id == object.0)
    });
}

fn cast(game: &mut FastActorSessionV1, card: ObjectId) {
    pick(
        game,
        |row| matches!(row, Action::CastSpell { source, .. } if source.arena_id == card.0),
    );
}

fn activate(game: &mut FastActorSessionV1, card: ObjectId, index: u8) {
    pick(game, |row| {
        matches!(row, Action::ActivateAbility { source, ability_index, .. }
            if source.arena_id == card.0 && *ability_index == index)
    });
}

/// Talon Gates enters, from the hand for four mana (in response to
/// something) or as the land of the turn, and its target choice opens.
fn enter_gates(game: &mut FastActorSessionV1, gates: ObjectId, respond: bool) {
    if respond {
        activate(game, gates, 0);
        resolve(game);
    } else {
        pick(
            game,
            |row| matches!(row, Action::PlayLand { source, .. } if source.arena_id == gates.0),
        );
    }
}

fn phase(game: &mut FastActorSessionV1, gates: ObjectId, creature: ObjectId, respond: bool) {
    enter_gates(game, gates, respond);
    target(game, creature);
    resolve(game);
    assert!(phased_out(game.game_state(), creature));
}

/// Passes, attacks with nothing and takes the first row of any other
/// choice, until `stop`.
fn until(game: &mut FastActorSessionV1, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..200 {
        if stop(game.game_state()) {
            return;
        }
        encoded(game);
        let quiet = position(game, |row| match row {
            Action::Pass { .. } | Action::ChooseAttackerInclusion { include: false, .. } => true,
            Action::DeclareAttackers { attackers, .. } => attackers.is_empty(),
            _ => false,
        });
        take(game, quiet.unwrap_or(0));
    }
    panic!("the fixture game did not reach its position");
}

/// The one row of `name` in `group`.
fn row(tensor: &NativeFlatDecisionTensorV2, group: Group, name: &str) -> Vec<f32> {
    assert_eq!(rows(tensor, group, name), 1, "{name} in {group:?}");
    let token = i64::from(id(name)) + 1;
    let node = tensor
        .object_card_ids
        .iter()
        .zip(&tensor.object_groups)
        .position(|(&card, &row)| card == token && row == i64::from(group as u8))
        .unwrap();
    let width = tensor.object_features.len() / tensor.object_card_ids.len();
    tensor.object_features[node * width..(node + 1) * width].to_vec()
}

fn battlefield_of(owner: PlayerId, viewer: PlayerId) -> Group {
    if owner == viewer {
        Group::SelfBattlefield
    } else {
        Group::OpponentBattlefield
    }
}

fn differing(left: &[f32], right: &[f32]) -> Vec<usize> {
    assert_eq!(left.len(), right.len());
    (0..left.len())
        .filter(|&column| left[column].to_bits() != right[column].to_bits())
        .collect()
}

/// Every number of a decision except the order of its rows: the state, then
/// the objects, the edges and the actions, each sorted.
fn unordered(game: &FastActorSessionV1) -> [Vec<Vec<i64>>; 4] {
    let tensor = encoded(game);
    let row = |features: &[f32], count: usize, index: usize| -> Vec<i64> {
        let width = features.len() / count;
        features[index * width..(index + 1) * width]
            .iter()
            .map(|x| i64::from(x.to_bits()))
            .collect()
    };
    let nodes = tensor.object_card_ids.len();
    let node = |index: i64| -> Vec<i64> {
        let Ok(index) = usize::try_from(index) else {
            return vec![index];
        };
        let mut facts = vec![tensor.object_groups[index], tensor.object_card_ids[index]];
        let mut features = row(&tensor.object_features, nodes, index);
        features[VISIBLE_ORDINAL] = 0;
        facts.extend(features);
        facts
    };
    let objects = (0..nodes).map(|index| node(index as i64)).collect();
    let count = tensor.edge_source_indices.len();
    let edges = (0..count)
        .map(|index| {
            let mut facts = row(&tensor.edge_features, count, index);
            facts.extend(node(tensor.edge_source_indices[index]));
            facts.extend(node(tensor.edge_target_indices[index]));
            facts
        })
        .collect();
    let refs = tensor.action_ref_action_indices.len();
    let count = menu(game).len();
    let actions = (0..count)
        .map(|action| {
            let mut facts = row(&tensor.action_features, count, action);
            for index in 0..refs {
                if tensor.action_ref_action_indices[index] == action as i64 {
                    facts.push(tensor.action_ref_card_ids[index]);
                    facts.extend(row(&tensor.action_ref_features, refs, index));
                    facts.extend(node(tensor.action_ref_node_indices[index]));
                }
            }
            facts
        })
        .collect();
    let state = vec![tensor.state[..STATE_HEAD]
        .iter()
        .map(|x| i64::from(x.to_bits()))
        .collect()];
    let mut parts: [Vec<Vec<i64>>; 4] = [state, objects, edges, actions];
    for part in &mut parts {
        part.sort_unstable();
    }
    parts
}

/// The edges between permanents of `names`: relation, source and target card.
fn links(tensor: &NativeFlatDecisionTensorV2, names: &[&str]) -> Vec<(usize, i64, i64)> {
    const ROLES: usize = 14;
    let tokens: Vec<i64> = names.iter().map(|name| i64::from(id(name)) + 1).collect();
    let count = tensor.edge_source_indices.len();
    let width = tensor.edge_features.len() / count.max(1);
    let card = |index: i64| tensor.object_card_ids[usize::try_from(index).unwrap()];
    let mut found: Vec<_> = (0..count)
        .map(|edge| {
            let roles = &tensor.edge_features[edge * width..edge * width + ROLES];
            (
                roles.iter().position(|&role| role == 1.0).unwrap(),
                card(tensor.edge_source_indices[edge]),
                card(tensor.edge_target_indices[edge]),
            )
        })
        .filter(|(_, source, target)| tokens.contains(source) && tokens.contains(target))
        .collect();
    found.sort_unstable();
    found
}

/// Both players see a phased-out creature as one row that is neither an
/// exiled card's nor a battlefield card's. Once it is back, and from then
/// on, every number is the one of the game where the Gates chose nothing.
/// When it shares its battlefield with the Gates, only its place at the end
/// of the list (and the order-sensitive state digest) differs.
#[test]
fn vintage_start_a_phased_out_creature_is_a_row_until_it_returns() {
    for actor in SEATS {
        for owner in SEATS {
            let (game, gates, elf) = at_main(actor, |state| {
                let elf = put(state, owner, ELF, Zone::Battlefield);
                state.objects.get_mut(elf).counters.plus1_plus1 = 2;
                elf
            });
            let before = encoded(&game);
            assert_eq!(rows(&before, Group::Exile, ELF), 0);
            let there = row(&before, battlefield_of(owner, actor), ELF);
            let exiled = {
                let mut state = game.game_state().clone();
                propose_and_commit(&mut state, ProposedEvent::zone_change(elf, Zone::Exile));
                let game = game.vintage_with_state_for_test_v1(state);
                row(&encoded(&game), Group::Exile, ELF)
            };

            let mut phased = game.clone();
            phase(&mut phased, gates, elf, false);
            for viewer in [actor, actor.opponent()] {
                assert_eq!(decision(&phased).acting_player, viewer.into());
                let now = encoded(&phased);
                for seat in SEATS {
                    assert_eq!(rows(&now, battlefield_of(seat, viewer), ELF), 0);
                }
                let out = row(&now, Group::Exile, ELF);
                if viewer == actor {
                    // The same facts as on the battlefield: its group alone
                    // tells it apart.
                    assert_eq!(differing(&out, &there), [0; 0]);
                    // An exiled card in the same group has another zone.
                    let columns = differing(&out, &exiled);
                    assert!(
                        ZONES.iter().all(|zone| columns.contains(zone)),
                        "{columns:?}"
                    );
                    assert_eq!(ZONES.map(|zone| out[zone]), [1.0, 0.0]);
                    assert_eq!(ZONES.map(|zone| exiled[zone]), [0.0, 1.0]);
                }
                if viewer == actor {
                    pass(&mut phased);
                }
            }

            let mut declined = game.clone();
            enter_gates(&mut declined, gates, false);
            pick(&mut declined, |row| {
                matches!(row, Action::FinishTargetSelection { .. })
            });
            resolve(&mut declined);
            assert!(!any(declined.game_state()));
            for turns in 0..3 {
                let back = |state: &GameState| {
                    state.active_player == owner
                        && state.step == Step::Main1
                        && state.turn > 1 + turns
                        && !any(state)
                };
                for game in [&mut phased, &mut declined] {
                    until(game, back);
                }
                if actor != owner {
                    // Alone on its battlefield, the creature keeps its place
                    // too, so the ordered observation digest also matches.
                    assert!(
                        numbers(&encoded(&phased)) == numbers(&encoded(&declined)),
                        "{actor:?} {owner:?}: a trace of phasing {turns} turns later"
                    );
                }
                let [now, never] = [&phased, &declined].map(unordered);
                for (part, (now, never)) in ["state", "objects", "edges", "actions"]
                    .into_iter()
                    .zip(now.iter().zip(&never))
                {
                    let traces: Vec<_> = now
                        .iter()
                        .zip(never)
                        .map(|(now, never)| {
                            (0..now.len().max(never.len()))
                                .filter(|&at| now.get(at) != never.get(at))
                                .collect::<Vec<_>>()
                        })
                        .filter(|columns| !columns.is_empty())
                        .collect();
                    assert!(
                        now.len() == never.len() && traces.is_empty(),
                        "{actor:?} {owner:?}: a trace of phasing {turns} turns later in the {part}, \
                         {} and {} rows: {traces:?}",
                        now.len(),
                        never.len()
                    );
                }
                row(&encoded(&phased), battlefield_of(owner, owner), ELF);
            }
        }
    }
}

/// The entity graph and the search refuse a phased-out permanent in a
/// Vintage game too. Another Cube session with the same permanent refuses it
/// everywhere, as before.
#[test]
fn vintage_start_phasing_is_refused_outside_the_vintage_encoder() {
    use crate::flat_policy_v6::tests::{
        assert_phasing_refusal, assert_phasing_refusal_outside_scoring,
    };
    for actor in SEATS {
        let (mut game, gates, elf) =
            at_main(actor, |state| put(state, actor, ELF, Zone::Battlefield));
        phase(&mut game, gates, elf, false);
        encoded(&game);
        assert_phasing_refusal_outside_scoring(&game);

        let plains = || list("plains", &[("Plains", 60)], &[]);
        let mut spec = vintage([plains(), plains()]);
        spec.opening = Some(PauperOpeningV1::LondonV1);
        spec.starting_player = u8::try_from(actor.index()).unwrap();
        let mut london = start(&spec);
        keep_both(&mut london);
        let mut state = main_state(&london, actor);
        let elf = put(&mut state, actor, ELF, Zone::Battlefield);
        tensor(&london.rebuilt_with_state_v1(state.clone(), &Default::default()));
        phase_out(&mut state, elf);
        let london = london.rebuilt_with_state_v1(state, &Default::default());
        assert!(!london.vintage_session_v1());
        assert_phasing_refusal(&london);
        let raw = london
            .flat_v9_observation_json_v1(decision(&london))
            .unwrap();
        assert!(raw["projection"]["phased_out"].is_array());
    }
}

/// An ability on the stack whose source phased out, and a spell whose target
/// did.
#[test]
fn vintage_start_the_stack_names_phased_out_sources_and_targets() {
    for actor in SEATS {
        let (mut game, gates, (ballista, elf)) = at_main(actor, |state| {
            let ballista = put(state, actor, "Walking Ballista", Zone::Battlefield);
            state.objects.get_mut(ballista).counters.plus1_plus1 = 3;
            (
                ballista,
                put(state, actor.opponent(), ELF, Zone::Battlefield),
            )
        });
        activate(&mut game, ballista, 1);
        target(&mut game, elf);
        phase(&mut game, gates, ballista, true);
        assert_eq!(rows(&encoded(&game), Group::Exile, "Walking Ballista"), 1);
        resolve(&mut game);
        assert_eq!(game.game_state().objects.get(elf).zone, Zone::Graveyard);

        let (mut game, gates, (bolt, elf)) = at_main(actor, |state| {
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            (
                put(state, actor, "Lightning Bolt", Zone::Hand),
                put(state, actor.opponent(), ELF, Zone::Battlefield),
            )
        });
        cast(&mut game, bolt);
        target(&mut game, elf);
        phase(&mut game, gates, elf, true);
        assert_eq!(rows(&encoded(&game), Group::Exile, ELF), 1);
        resolve(&mut game);
        assert!(phased_out(game.game_state(), elf));
        until(&mut game, |state| !any(state));
    }
}

/// A creature with Equipment of both players: all three phase out together,
/// stay attached, and return attached.
fn equipped(actor: PlayerId) -> (FastActorSessionV1, ObjectId, ObjectId) {
    at_main(actor, |state| {
        let elf = put(state, actor, ELF, Zone::Battlefield);
        let link = ObjectLinkV4 {
            object: elf,
            zone_change_count: state.objects.get(elf).zone_change_count,
        };
        for (seat, name) in [(actor.opponent(), "Umezawa's Jitte"), (actor, "Nettlecyst")] {
            let child = put(state, seat, name, Zone::Battlefield);
            state.objects.get_mut(elf).attachments.push(child);
            state.objects.get_mut(child).v4.attached_to = Some(link);
        }
        elf
    })
}

#[test]
fn vintage_start_attached_permanents_phase_out_with_their_creature() {
    for actor in SEATS {
        let (mut game, gates, elf) = equipped(actor);
        let names = [ELF, "Umezawa's Jitte", "Nettlecyst"];
        let attached = links(&encoded(&game), &names);
        let attachment_roles = [Role::Attachment as usize, Role::AttachedTo as usize];
        let attachments: Vec<_> = attached
            .iter()
            .copied()
            .filter(|(role, _, _)| attachment_roles.contains(role))
            .collect();
        assert_eq!(attachments.len(), 4, "{attached:?}");
        assert!(attached.len() > attachments.len(), "{attached:?}");
        phase(&mut game, gates, elf, false);
        let out = encoded(&game);
        for name in names {
            assert_eq!(rows(&out, Group::Exile, name), 1, "{name}");
        }
        // Attachment links hold while phased out; continuous effects stop
        // (702.26b) and return once the group phases back in.
        assert_eq!(links(&out, &names), attachments);
        until(&mut game, |state| !any(state));
        assert_eq!(game.game_state().objects.get(elf).attachments.len(), 2);
        assert_eq!(links(&encoded(&game), &names), attached);

        // An Aura that its creature came back with.
        let (mut game, gates, (elf, aura)) = at_main(actor, |state| {
            state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
            (
                put(state, actor, ELF, Zone::Graveyard),
                put(state, actor, "Animate Dead", Zone::Hand),
            )
        });
        cast(&mut game, aura);
        target(&mut game, elf);
        until(&mut game, |state| {
            state.stack.is_empty() && state.objects.get(elf).zone == Zone::Battlefield
        });
        phase(&mut game, gates, elf, false);
        assert_eq!(rows(&encoded(&game), Group::Exile, "Animate Dead"), 1);
        until(&mut game, |state| !any(state));
        assert_eq!(game.game_state().objects.get(elf).attachments, [aura]);
    }
}

/// Deep-Cavern Bat phases out with its enter ability on the stack. The game
/// returned stands at the choice that ability makes: its source is phased
/// out.
fn phased_source_chooses(actor: PlayerId) -> (FastActorSessionV1, ObjectId) {
    let (mut game, gates, (bat, ponder)) = at_main(actor, |state| {
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        (
            put(state, actor, "Deep-Cavern Bat", Zone::Hand),
            put(state, actor.opponent(), "Ponder", Zone::Hand),
        )
    });
    cast(&mut game, bat);
    resolve(&mut game);
    let player = |row: &Action| {
        matches!(row, Action::ChooseTarget { target: TargetRefV1::Player { player }, .. }
            if *player == actor.opponent().into())
    };
    if position(&game, player).is_some() {
        pick(&mut game, player);
    }
    phase(&mut game, gates, bat, true);
    resolve(&mut game);
    (game, ponder)
}

#[test]
fn vintage_start_a_phased_out_source_still_makes_its_choice() {
    for actor in SEATS {
        let (mut game, ponder) = phased_source_chooses(actor);
        target(&mut game, ponder);
        assert_eq!(game.game_state().objects.get(ponder).zone, Zone::Exile);
        // The card it exiled names it while it is away.
        assert!(any(game.game_state()));
        encoded(&game);
        until(&mut game, |state| !any(state));
        assert_eq!(game.game_state().objects.get(ponder).zone, Zone::Exile);
    }
}

/// Tishana's Tidebinder may choose the ability of a phased-out creature.
#[test]
fn vintage_start_an_ability_of_a_phased_out_creature_can_be_chosen() {
    for actor in SEATS {
        let (mut game, gates, (ballista, elf, tidebinder)) = at_main(actor, |state| {
            state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 7;
            let ballista = put(state, actor, "Walking Ballista", Zone::Battlefield);
            state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
            (
                ballista,
                put(state, actor.opponent(), ELF, Zone::Battlefield),
                put(state, actor, "Tishana's Tidebinder", Zone::Hand),
            )
        });
        activate(&mut game, ballista, 1);
        target(&mut game, elf);
        phase(&mut game, gates, ballista, true);
        cast(&mut game, tidebinder);
        resolve(&mut game);
        pick(&mut game, |row| {
            matches!(row,
                Action::ChooseTarget { target: TargetRefV1::StackItem { source, .. }, .. }
                    if source.arena_id == ballista.0)
        });
        resolve(&mut game);
        assert_eq!(game.game_state().objects.get(elf).zone, Zone::Battlefield);
    }
}

/// Two delayed triggers of phased-out creatures wait for their order.
#[test]
fn vintage_start_waiting_triggers_name_their_phased_out_sources() {
    for actor in SEATS {
        let (mut game, gates, elf) = at_main(actor, |state| {
            let mystic = put(state, actor, "Elvish Mystic", Zone::Battlefield);
            let elf = put(state, actor, ELF, Zone::Battlefield);
            let link = |object| ObjectLinkV4 {
                object,
                zone_change_count: 0,
            };
            phase_out(state, mystic);
            let eternal = state.eternal_v1.as_mut().unwrap();
            eternal.c5c.dance_exiles.push((link(mystic), actor));
            eternal.c9c.breach_sacrifices.push((link(elf), actor));
            elf
        });
        phase(&mut game, gates, elf, false);
        until(&mut game, |state| !state.engine.pending_triggers.is_empty());
        assert_eq!(menu(&game).len(), 2);
        while !game.game_state().engine.pending_triggers.is_empty() {
            pick(&mut game, |row| {
                matches!(
                    row,
                    Action::OrderTriggers { .. } | Action::ChooseTriggerOrderNext { .. }
                )
            });
        }
        assert_eq!(game.game_state().stack.len(), 2);
        until(&mut game, |state| !any(state));
    }
}

/// A face-down creature that phases out shows the other player nothing new.
#[test]
fn vintage_start_a_phased_out_face_down_creature_stays_hidden() {
    for actor in SEATS {
        let seen = [ELF, "Lightning Bolt"].map(|name| {
            let (mut game, gates, creature) = at_main(actor, |state| {
                let creature = put(state, actor, name, Zone::Battlefield);
                state.objects.get_mut(creature).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
                    disguised: true,
                    lookers: 1 << actor.index(),
                    hidden_by: None,
                    hidden_by_source: None,
                });
                creature
            });
            phase(&mut game, gates, creature, false);
            pass(&mut game);
            assert_eq!(decision(&game).acting_player, actor.opponent().into());
            numbers(&encoded(&game))
        });
        assert!(seen[0] == seen[1], "{actor:?}");
    }
}

/// Random play with many Gates and creatures: every decision encodes, and a
/// good part of them with something phased out.
#[test]
fn vintage_start_random_games_with_talon_gates_always_encode() {
    let deck = |label: &str| {
        list(
            label,
            &[
                (GATES, 16),
                ("Forest", 14),
                (ELF, 8),
                ("Walking Ballista", 6),
                ("Lightning Bolt", 4),
                ("Mox Ruby", 4),
                ("Mox Emerald", 4),
                ("Lotus Petal", 4),
            ],
            &[],
        )
    };
    let mut away = 0;
    for seed in 0..8 {
        let mut spec = vintage([deck("a"), deck("b")]);
        spec.seed = seed;
        spec.starting_player = u8::try_from(seed % 2).unwrap();
        let mut game = start_unregistered(&spec);
        let mut picks = SplitMix64::seed(seed);
        for _ in 0..400 {
            let FastActorResponseV1::Decision(d) = game.current_response() else {
                break;
            };
            encoded(&game);
            away += usize::from(any(game.game_state()));
            take(
                &mut game,
                (picks.next_u64() % u64::from(d.legal_action_count)) as usize,
            );
        }
    }
    assert!(away > 100, "{away} decisions with a phased-out permanent");
}

/// Decisions with a phased-out permanent for the comparison with the Python
/// reference (`test_cube_rust_cases_match_bit_for_bit`).
pub(crate) fn parity_cases_v1(mut record: impl FnMut(&FastActorSessionV1, &str)) {
    for actor in SEATS {
        let (mut game, gates, elf) = equipped(actor);
        phase(&mut game, gates, elf, false);
        record(&game, &format!("phased-group-own-{}", actor.index()));
        pass(&mut game);
        record(&game, &format!("phased-group-other-{}", actor.index()));
        let (game, _) = phased_source_chooses(actor);
        record(&game, &format!("phased-source-{}", actor.index()));
    }
}
