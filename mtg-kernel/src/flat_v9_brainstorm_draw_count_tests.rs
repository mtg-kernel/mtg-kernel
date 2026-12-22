//! #1177: a response that draws, resolved above Brainstorm, owns its own draw
//! attempts and their results. A save made during Brainstorm must keep
//! playing after a reload, also when its stack identities are renumbered and
//! Brainstorm ends up with the highest one.
//!
//! The starting zones and mana are synthetic. Every cast, activation,
//! priority pass and answer goes through the engine's driver.

use super::*;
use crate::effect::validate_pending_effect_choice;
use crate::event::CommittedEvent;
use crate::state::Target;
use std::collections::BTreeMap;

const OMITTED: &str = "draw journal omitted an earlier released attempt";

/// What happens above Brainstorm before it resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Response {
    /// The opponent's Ancestral Recall on Brainstorm's caster.
    Recall,
    /// The caster's own Mind Stone draw. An ability records no cast.
    MindStone,
    /// The caster's own One Ring draw, which keeps a native draw record.
    OneRing,
    /// Ancestral Recall draws three cards before Hullbreacher arrives. Those
    /// draws need no choice, so they record no attempts.
    RecallThenHullbreacher,
    /// The opponent's Lightning Bolt on Brainstorm's caster.
    Bolt,
    Nothing,
}

/// A game and the cards the checks name, under its current numbering.
#[derive(Clone)]
struct Game {
    state: GameState,
    actor: PlayerId,
    brainstorm: ObjectId,
    islands: [ObjectId; 2],
    /// The number each arena object had before any renumbering.
    original: Vec<u32>,
}

/// One decision, with its objects under their original numbers.
#[derive(Debug, PartialEq, Eq)]
struct Stop {
    player: PlayerId,
    source: u32,
    legal: Vec<u32>,
    options: u16,
    can_finish: bool,
}

/// A renumbering: its name, the arena ids and the stack identities.
type Relabeling = (String, Vec<u32>, BTreeMap<u64, u64>);

impl Game {
    fn name(&self, object: ObjectId) -> u32 {
        self.original
            .get(object.0 as usize)
            .copied()
            .unwrap_or(object.0)
    }

    fn names(&self, objects: &[ObjectId]) -> Vec<u32> {
        objects.iter().map(|&object| self.name(object)).collect()
    }

    fn act(&mut self, action: Action) {
        engine::issue_and_step_for_test(&mut self.state, action.clone())
            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }

    fn reload(&mut self) {
        self.state = serde_json::from_slice(&serde_json::to_vec(&self.state).unwrap()).unwrap();
    }

    fn relabeled(&self, objects: &[u32], items: &BTreeMap<u64, u64>) -> Self {
        let map = |object: ObjectId| ObjectId(objects[object.0 as usize]);
        let mut original = vec![0; objects.len()];
        for (old, &new) in objects.iter().enumerate() {
            original[new as usize] = self.name(ObjectId(u32::try_from(old).unwrap()));
        }
        Self {
            state: relabeled_state_v1(&self.state, objects, items),
            actor: self.actor,
            brainstorm: map(self.brainstorm),
            islands: self.islands.map(map),
            original,
        }
    }

    /// The same save after `edit` changes its recorded history.
    fn edited(&self, edit: impl FnOnce(&mut Vec<serde_json::Value>)) -> Self {
        let mut saved = serde_json::to_value(&self.state).unwrap();
        edit(saved["engine"]["event_history"].as_array_mut().unwrap());
        Self {
            state: serde_json::from_value(saved).unwrap(),
            ..self.clone()
        }
    }

    fn resolving_id(&self) -> u64 {
        let pending = self.state.engine.pending_effect.as_ref().unwrap();
        pending.resolving_item.v4.stack_item_id.0
    }

    /// The Treasures of the opponent, whose Hullbreacher makes them.
    fn treasures(&self) -> usize {
        self.state.players[self.actor.opponent().index()]
            .battlefield
            .iter()
            .filter(|&&object| self.state.objects.get(object).name.starts_with("Treasure"))
            .count()
    }
}

/// The exchange of the resolving spell's stack identity with the highest one
/// handed out, which the save itself may not name.
fn highest_exchange(state: &GameState) -> BTreeMap<u64, u64> {
    let pending = state.engine.pending_effect.as_ref().unwrap();
    let spell = pending.resolving_item.v4.stack_item_id.0;
    let highest = state.engine.next_stack_item_id;
    BTreeMap::from([(spell, highest), (highest, spell)])
}

/// Seeds 1 to 3, then the full reversal of the stack identities the save
/// names and the direct exchange of the resolving spell's with the highest.
/// A save that names a single identity has nothing to reverse.
fn relabelings(state: &GameState) -> Vec<Relabeling> {
    let mut all: Vec<Relabeling> = (1..=3)
        .map(|seed| {
            let (objects, items) = renumbering_v1(state, seed);
            (format!("seed {seed}"), objects, items)
        })
        .collect();
    let ids: Vec<u64> = all[0].2.keys().copied().collect();
    if ids.len() > 1 {
        let objects = renumbering_v1(state, 0).0;
        let reversal = ids.iter().copied().zip(ids.iter().rev().copied()).collect();
        all.push(("full reversal".into(), objects.clone(), reversal));
        all.push(("direct exchange".into(), objects, highest_exchange(state)));
    }
    all
}

/// Plays until Brainstorm's first replacement choice. Every choice of the
/// response declines Jace, so Hullbreacher replaces its draw.
fn brainstorm_choice(actor: PlayerId, riddler: bool, response: Response) -> Game {
    let opponent = actor.opponent();
    let mut state = ready_state_for(actor);
    put(&mut state, opponent, "Island", Zone::Library);
    let jace = put(
        &mut state,
        actor,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 4);
    if riddler {
        put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
    }
    let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    let late = response == Response::RecallThenHullbreacher;
    let hullbreacher_zone = if late { Zone::Hand } else { Zone::Battlefield };
    let hullbreacher = put(&mut state, opponent, "Hullbreacher", hullbreacher_zone);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    let target = Some(Target::Player(actor));
    let mut plays: Vec<(PlayerId, ObjectId, Option<Target>)> = match response {
        Response::Recall | Response::RecallThenHullbreacher => {
            let recall = put(&mut state, opponent, "Ancestral Recall", Zone::Hand);
            add_mana_v1(&mut state, opponent, &[(ManaColor::U, 1)]);
            vec![(opponent, recall, target)]
        }
        Response::Bolt => {
            let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
            add_mana_v1(&mut state, opponent, &[(ManaColor::R, 1)]);
            vec![(opponent, bolt, target)]
        }
        Response::MindStone => {
            let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
            add_mana_v1(&mut state, actor, &[(ManaColor::C, 1)]);
            vec![(actor, stone, None)]
        }
        Response::OneRing => {
            let ring = put(&mut state, actor, "The One Ring", Zone::Battlefield);
            vec![(actor, ring, None)]
        }
        Response::Nothing => Vec::new(),
    };
    if late {
        for _ in 0..3 {
            put(&mut state, actor, "Forest", Zone::Library);
        }
        add_mana_v1(
            &mut state,
            opponent,
            &[(ManaColor::U, 1), (ManaColor::C, 2)],
        );
        plays.push((opponent, hullbreacher, None));
    }
    let original = (0..u32::try_from(state.objects.len()).unwrap()).collect();
    let mut game = Game {
        state,
        actor,
        brainstorm,
        islands,
        original,
    };
    respond(&mut game, plays, None);
    game
}

/// Casts Brainstorm and makes each of `plays` once everything above
/// Brainstorm has resolved. Stops at Brainstorm's own first choice. A choice
/// of a response takes `answer` where it can, and declines otherwise.
fn respond(
    game: &mut Game,
    plays: Vec<(PlayerId, ObjectId, Option<Target>)>,
    answer: Option<Target>,
) {
    respond_from(game, plays, answer, false);
}

/// `respond`, with a reload before each decision if `reload`.
fn respond_from(
    game: &mut Game,
    mut plays: Vec<(PlayerId, ObjectId, Option<Target>)>,
    answer: Option<Target>,
    reload: bool,
) {
    game.act(Action::CastSpell(game.brainstorm));
    for _ in 0..64 {
        if reload {
            game.reload();
        }
        match engine::advance_until_decision(&mut game.state) {
            Decision::ChooseEffectTargets { source, .. } if source == game.brainstorm => {
                assert_eq!(plays, Vec::new(), "every response was played");
                return;
            }
            Decision::ChooseEffectOption { .. } => {
                assert_eq!(plays, Vec::new(), "every response was played");
                return;
            }
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                let chosen = answer.filter(|target| legal_targets.contains(target));
                game.act(chosen.map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget));
            }
            // Ancestral Recall in Brainstorm's place draws for its caster.
            Decision::ChooseTargets { .. } => {
                game.act(Action::ChooseTarget(Target::Player(game.actor)));
            }
            Decision::Discard { choices, .. } => {
                let card = choices
                    .into_iter()
                    .find(|&card| answer == Some(Target::Object(card)));
                game.act(Action::Discard(vec![card.expect("a card to discard")]));
            }
            Decision::CastSpellOrPass {
                player,
                castable_spells,
                activatable_abilities,
                ..
            } => {
                let due = plays
                    .first()
                    .is_some_and(|play| play.0 == player && game.state.stack.len() == 1);
                if !due {
                    game.act(Action::Pass);
                    continue;
                }
                let (_, card, target) = plays.remove(0);
                let ability = activatable_abilities
                    .iter()
                    .find(|(source, _)| *source == card);
                match ability {
                    Some(&(source, index)) => game.act(Action::ActivateAbility(source, index)),
                    None => {
                        assert!(castable_spells.contains(&card), "{castable_spells:?}");
                        game.act(Action::CastSpell(card));
                    }
                }
                if let Some(target) = target {
                    game.act(Action::ChooseTarget(target));
                }
            }
            other => panic!("unexpected decision before Brainstorm draws: {other:?}"),
        }
    }
    panic!("Brainstorm never reached its first choice");
}

/// Finishes Brainstorm: decline each replacement or reveal, then put the two
/// Islands back. Returns every decision on the way.
#[track_caller]
fn finish(game: &mut Game, reload: bool) -> Vec<Stop> {
    let mut stops = Vec::new();
    for _ in 0..32 {
        if reload {
            game.reload();
        }
        let decision = engine::advance_until_decision(&mut game.state);
        let action = match &decision {
            Decision::ChooseEffectTargets {
                player,
                source,
                legal_targets,
                can_finish,
                ..
            } => {
                let mut legal: Vec<u32> = legal_targets
                    .iter()
                    .map(|target| match target {
                        Target::Object(object) => game.name(*object),
                        other => panic!("unexpected target {other:?}"),
                    })
                    .collect();
                // The hand is listed in arena order, which a renumbering moves.
                legal.sort_unstable();
                stops.push(Stop {
                    player: *player,
                    source: game.name(*source),
                    legal,
                    options: 0,
                    can_finish: *can_finish,
                });
                if *can_finish {
                    Action::FinishEffectSelection
                } else {
                    let island = game
                        .islands
                        .into_iter()
                        .map(Target::Object)
                        .find(|island| legal_targets.contains(island))
                        .expect("an Island can still be put back");
                    Action::ChooseEffectTarget(island)
                }
            }
            Decision::ChooseEffectOption {
                player,
                source,
                option_count,
            } => {
                stops.push(Stop {
                    player: *player,
                    source: game.name(*source),
                    legal: Vec::new(),
                    options: *option_count,
                    can_finish: false,
                });
                // Option 0 keeps a drawn Miracle card hidden.
                Action::ChooseEffectOption(0)
            }
            Decision::CastSpellOrPass { .. } if game.state.stack.is_empty() => return stops,
            other => panic!("unexpected decision while Brainstorm resolves: {other:?}"),
        };
        game.act(action);
    }
    panic!("Brainstorm never finished");
}

/// Finishes `saved` live, from plain JSON and under every renumbering, with a
/// reload before each decision of the last two. All must agree. `check` looks
/// at each finished game. Returns the live decisions and how many
/// renumberings ran.
#[track_caller]
fn continues_alike(label: &str, saved: &Game, check: impl Fn(&str, &Game)) -> (Vec<Stop>, usize) {
    let mut live = saved.clone();
    let expected = finish(&mut live, false);
    check(&format!("{label}: live"), &live);
    let library = |game: &Game| game.names(&game.state.players[game.actor.index()].library);
    let relabelings = relabelings(&saved.state);
    let count = relabelings.len();
    let mut rebuilds = vec![("plain JSON".to_owned(), saved.clone())];
    for (name, objects, items) in &relabelings {
        rebuilds.push((name.clone(), saved.relabeled(objects, items)));
    }
    for (name, mut game) in rebuilds {
        let label = format!("{label}: {name}");
        assert_eq!(
            validate_pending_effect_choice(&game.state),
            Ok(()),
            "{label}"
        );
        assert_eq!(finish(&mut game, true), expected, "{label}");
        assert_eq!(library(&game), library(&live), "{label}");
        check(&label, &game);
    }
    if items_named(saved) > 1 {
        let (name, objects, items) = &relabelings[count - 1];
        let exchanged = saved.relabeled(objects, items);
        assert_eq!(
            exchanged.resolving_id(),
            exchanged.state.engine.next_stack_item_id,
            "{label}: the {name} gives Brainstorm the highest identity"
        );
    }
    (expected, count)
}

fn items_named(game: &Game) -> usize {
    renumbering_v1(&game.state, 1).1.len()
}

/// Brainstorm with Jace, Hullbreacher and an empty library: three declined
/// replacements make three Treasures, then the two Islands go back. Checks a
/// save at each of those three choices. Returns the renumberings that ran at
/// the first.
fn check_brainstorm(actor: PlayerId, riddler: bool, response: Response) -> usize {
    let game = brainstorm_choice(actor, riddler, response);
    let result = match response {
        Response::Recall => (3, 0, 20),
        Response::MindStone | Response::OneRing => (1, 0, 20),
        Response::RecallThenHullbreacher => (0, 3, 20),
        Response::Bolt => (0, 0, 17),
        Response::Nothing => (0, 0, 20),
    };
    let name = format!("{actor:?} {response:?} Riddler {riddler}");
    check_draws(&name, game, result, 1)
}

/// `check_brainstorm` on a game at Brainstorm's first choice. The response
/// left `treasures`, `drawn` cards and `life`, and each draw Brainstorm
/// declines makes `each` more Treasures.
fn check_draws(
    name: &str,
    mut game: Game,
    (treasures, drawn, life): (usize, u32, i32),
    each: usize,
) -> usize {
    let actor = game.actor;
    let mut at_first = 0;
    for made in 0..3 {
        let label = format!("{name}, {made} declined");
        assert_eq!(game.treasures(), treasures + made * each, "{label}");
        let (stops, count) = continues_alike(&label, &game, |label, game| {
            let state = &game.state;
            let seat = &state.players[game.actor.index()];
            assert_eq!(game.treasures(), treasures + 3 * each, "{label}");
            assert_eq!(seat.draws_this_turn, drawn, "{label}");
            assert_eq!(seat.life, life, "{label}");
            assert_eq!(seat.hand.len(), drawn as usize, "{label}");
            assert_eq!(seat.library.len(), 2, "{label}");
            for island in game.islands {
                assert_eq!(state.objects.get(island).zone, Zone::Library, "{label}");
            }
            let spell = state.objects.get(game.brainstorm);
            assert_eq!(spell.zone, Zone::Graveyard, "{label}");
            for (_, object) in state.objects.iter() {
                let zone = match object.name.as_str() {
                    "Ancestral Recall" | "Lightning Bolt" | "Mind Stone" | "Mogg Fanatic"
                    | "Aang's Iceberg" => Zone::Graveyard,
                    // She doubles Brainstorm's Treasures only while she is there.
                    "Elspeth, Storm Slayer" if each == 1 => Zone::Graveyard,
                    "Jace, Wielder of Mysteries"
                    | "Hullbreacher"
                    | "The One Ring"
                    | "Quantum Riddler"
                    | "Griselbrand"
                    | "Karakas"
                    | "Elspeth, Storm Slayer" => Zone::Battlefield,
                    "Forest" => Zone::Hand,
                    _ => continue,
                };
                assert_eq!(object.zone, zone, "{label}: {}", object.name);
            }
        });
        let choices: Vec<_> = stops.iter().filter(|stop| stop.can_finish).collect();
        assert_eq!(choices.len(), 3 - made, "{label}");
        for stop in choices {
            assert_eq!(stop.player, actor, "{label}");
            assert_eq!(stop.source, game.name(game.brainstorm), "{label}");
            assert_eq!(stop.legal.len(), 1, "{label}: Jace alone");
        }
        if made == 0 {
            at_first = count;
        }
        game.act(Action::FinishEffectSelection);
        engine::advance_until_decision(&mut game.state);
    }
    at_first
}

fn with_highest_identity(game: &Game) -> Game {
    let objects = renumbering_v1(&game.state, 0).0;
    game.relabeled(&objects, &highest_exchange(&game.state))
}

fn owned_draw<'a>(row: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    &row["EternalOwnedDrawV1"]["journal"][kind]
}

#[test]
fn issue1177_recall_response_keeps_its_own_treasures_when_renumbered() {
    for actor in SEATS {
        assert_eq!(check_brainstorm(actor, true, Response::Recall), 5);
    }
}

#[test]
fn issue1177_mind_stone_response_keeps_its_own_treasure_when_renumbered() {
    for actor in SEATS {
        assert_eq!(check_brainstorm(actor, true, Response::MindStone), 5);
    }
}

/// The One Ring's draw is recorded as a started native instruction with its
/// completed attempts, not as charged attempts.
#[test]
fn issue1177_one_ring_response_keeps_its_own_treasure_when_renumbered() {
    for actor in SEATS {
        let saved = brainstorm_choice(actor, true, Response::OneRing);
        let journal = serde_json::to_value(&saved.state).unwrap();
        let rows = journal["engine"]["event_history"].as_array().unwrap();
        assert!(rows
            .iter()
            .any(|row| owned_draw(row, "Completed").is_object()));
        assert!(!rows
            .iter()
            .any(|row| owned_draw(row, "DrawAttemptV1").is_object()));
        assert_eq!(check_brainstorm(actor, true, Response::OneRing), 5);
    }
}

/// Recall's three ordinary draws leave no attempt records. Its cast above
/// Brainstorm and its later departure from the stack show they came first.
#[test]
fn issue1177_unrecorded_recall_draws_end_with_its_own_departure() {
    for actor in SEATS {
        let saved = brainstorm_choice(actor, true, Response::RecallThenHullbreacher);
        let history = &saved.state.engine.event_history;
        let draws = history
            .iter()
            .filter(|row| matches!(row, CommittedEvent::Draw { player, .. } if *player == actor))
            .count();
        assert_eq!(draws, 3);
        let journal = serde_json::to_value(&saved.state).unwrap();
        let rows = journal["engine"]["event_history"].as_array().unwrap();
        assert!(!rows
            .iter()
            .any(|row| owned_draw(row, "DrawAttemptV1").is_object()));
        let count = check_brainstorm(actor, true, Response::RecallThenHullbreacher);
        assert_eq!(count, 5);
    }
}

/// The 13 renumbered controls: a response that draws nothing, no response,
/// and no Quantum Riddler, so that Brainstorm keeps no draw record.
#[test]
fn issue1177_controls_without_a_counted_response_continue() {
    for actor in SEATS {
        let mappings = check_brainstorm(actor, true, Response::Bolt)
            + check_brainstorm(actor, true, Response::Nothing)
            + check_brainstorm(actor, false, Response::Recall);
        assert_eq!(mappings, 13);
    }
}

/// Choosing Jace for Brainstorm's first draw from an empty library wins.
#[test]
fn issue1177_jace_still_wins_after_a_renumbered_response() {
    for actor in SEATS {
        for response in [Response::Recall, Response::MindStone] {
            let saved = brainstorm_choice(actor, true, response);
            for mut game in [saved.clone(), with_highest_identity(&saved)] {
                game.reload();
                let Decision::ChooseEffectTargets { legal_targets, .. } =
                    engine::advance_until_decision(&mut game.state)
                else {
                    panic!("{actor:?} {response:?}: lost Brainstorm's choice");
                };
                game.act(Action::ChooseEffectTarget(legal_targets[0]));
                assert_eq!(
                    engine::advance_until_decision(&mut game.state),
                    Decision::GameOver {
                        winner: Some(actor)
                    },
                    "{actor:?} {response:?}"
                );
            }
        }
    }
}

/// Only a recorded attempt and its own result are the response's. A result
/// that no attempt explains still counts against Brainstorm, and neither a
/// draw marker nor the departure of a card never cast explains one.
#[test]
fn issue1177_results_no_response_owns_are_still_refused() {
    let treasure = |rows: &[serde_json::Value]| {
        rows.iter()
            .rposition(|row| row.get("CreateToken").is_some())
            .unwrap()
    };
    for actor in SEATS {
        let [recall, stone, ring] = [Response::Recall, Response::MindStone, Response::OneRing]
            .map(|response| with_highest_identity(&brainstorm_choice(actor, true, response)));
        let after_departure = recall.edited(|rows| {
            let extra = rows[treasure(rows)].clone();
            let left = rows
                .iter()
                .rposition(|row| row["ZoneChange"]["from"] == "Stack")
                .unwrap();
            rows.insert(left + 1, extra);
        });
        let second_result = stone.edited(|rows| {
            let at = treasure(rows);
            let extra = rows[at].clone();
            rows.insert(at + 1, extra);
        });
        let after_native = ring.edited(|rows| {
            let extra = rows[treasure(rows)].clone();
            let done = rows
                .iter()
                .rposition(|row| owned_draw(row, "Completed").is_object())
                .unwrap();
            rows.insert(done + 1, extra);
        });
        let remove_attempt = |rows: &mut Vec<serde_json::Value>| {
            let at = rows
                .iter()
                .position(|row| owned_draw(row, "DrawAttemptV1").is_object())
                .unwrap();
            rows.remove(at);
        };
        let marker_only = stone.edited(remove_attempt);
        let (card, _) = stone
            .state
            .objects
            .iter()
            .find(|(_, object)| object.name == "Mind Stone")
            .unwrap();
        let unrelated_departure = stone.edited(|rows| {
            remove_attempt(rows);
            let left = CommittedEvent::ZoneChange {
                object: card,
                from: Zone::Stack,
                to: Zone::Graveyard,
                controller_before: actor,
            };
            let at = treasure(rows);
            rows.insert(at + 1, serde_json::to_value(left).unwrap());
        });
        for (name, game) in [
            ("a Treasure after Recall left", after_departure),
            ("a second Treasure for one attempt", second_result),
            ("a Treasure after the Ring's last attempt", after_native),
            ("a draw marker without its attempt", marker_only),
            ("the departure of an uncast card", unrelated_departure),
        ] {
            let error = validate_pending_effect_choice(&game.state).unwrap_err();
            assert!(error.contains(OMITTED), "{actor:?}: {name}: {error}");
        }
    }
}

/// Mind Stone's draw becomes a dredge, so Brainstorm's first draw is the
/// turn's first and shows a Miracle card. The dredge belongs to Mind Stone,
/// in uninterrupted play as well as after a reload.
#[test]
fn issue1177_a_dredged_response_leaves_brainstorm_its_miracle_stop() {
    for actor in SEATS {
        let mut state = ready_state_for(actor);
        put(&mut state, actor.opponent(), "Island", Zone::Library);
        for name in ["Forest", "Terminus", "Forest", "Forest", "Forest"] {
            put(&mut state, actor, name, Zone::Library);
        }
        let dredger = put(&mut state, actor, "Shenanigans", Zone::Graveyard);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        let terminus = state.players[actor.index()].library[1];
        let original = (0..u32::try_from(state.objects.len()).unwrap()).collect();
        let mut saved = Game {
            state,
            actor,
            brainstorm,
            islands,
            original,
        };
        respond(
            &mut saved,
            vec![(actor, stone, None)],
            Some(Target::Object(dredger)),
        );
        assert_eq!(saved.state.players[actor.index()].draws_this_turn, 1);
        let label = format!("{actor:?}");
        let (stops, count) = continues_alike(&label, &saved, |label, game| {
            let seat = &game.state.players[game.actor.index()];
            assert_eq!(seat.draws_this_turn, 3, "{label}");
            // Shenanigans, Terminus and two Forests stay in hand.
            assert_eq!(seat.hand.len(), 4, "{label}");
            assert_eq!(seat.library.len(), 3, "{label}");
            for island in game.islands {
                assert!(seat.library[..2].contains(&island), "{label}");
            }
            // The milled Forest, Mind Stone and Brainstorm.
            assert_eq!(seat.graveyard.len(), 3, "{label}");
        });
        assert_eq!(count, 5);
        assert_eq!(
            stops[0],
            Stop {
                player: actor,
                source: terminus.0,
                legal: Vec::new(),
                options: 2,
                can_finish: false,
            }
        );
    }
}

// ---- Elspeth, Storm Slayer doubles Hullbreacher's Treasures --------------------

/// What happens above Brainstorm while the opponent controls Elspeth, Storm
/// Slayer as well as Hullbreacher: one replaced draw makes two Treasures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doubled {
    Recall,
    MindStone,
    OneRing,
    /// Seven draws of one ability, each with its own recorded attempt.
    Griselbrand,
    /// Quantum Riddler adds a draw to The One Ring's, made with one card in
    /// hand. Karakas then returns a second card, so Brainstorm draws three.
    RiddlerRing,
    /// Mogg Fanatic kills Elspeth between Mind Stone's draw and Brainstorm's.
    ElspethDies,
    /// Elspeth returns from exile between Mind Stone's draw and Brainstorm's.
    ElspethReturns,
}

/// Plays until Brainstorm's first replacement choice, as `brainstorm_choice`
/// does. Only Recall is a cast. After an ability, Brainstorm's draws are
/// counted from its own cast, over the response's Treasures.
fn doubled_choice(actor: PlayerId, response: Doubled) -> Game {
    let opponent = actor.opponent();
    let mut state = ready_state_for(actor);
    put(&mut state, opponent, "Island", Zone::Library);
    let jace = put(
        &mut state,
        actor,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 4);
    put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
    put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
    let elspeth = put(
        &mut state,
        opponent,
        "Elspeth, Storm Slayer",
        Zone::Battlefield,
    );
    let dies = response == Doubled::ElspethDies;
    let loyalty = if dies { 1 } else { 5 };
    crate::planeswalker_v1::add_loyalty_counters(&mut state, elspeth, loyalty);
    let mut plays = Vec::new();
    match response {
        Doubled::Recall => {
            let recall = put(&mut state, opponent, "Ancestral Recall", Zone::Hand);
            add_mana_v1(&mut state, opponent, &[(ManaColor::U, 1)]);
            plays.push((opponent, recall, Some(Target::Player(actor))));
        }
        Doubled::Griselbrand => {
            let demon = put(&mut state, actor, "Griselbrand", Zone::Battlefield);
            plays.push((actor, demon, None));
        }
        Doubled::OneRing | Doubled::RiddlerRing => {
            let ring = put(&mut state, actor, "The One Ring", Zone::Battlefield);
            plays.push((actor, ring, None));
        }
        Doubled::MindStone | Doubled::ElspethDies | Doubled::ElspethReturns => {
            let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
            plays.push((actor, stone, None));
        }
    }
    let island = put(&mut state, actor, "Island", Zone::Hand);
    let other = if response == Doubled::RiddlerRing {
        let ragavan = put(
            &mut state,
            actor,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        );
        let karakas = put(&mut state, actor, "Karakas", Zone::Battlefield);
        plays.push((actor, karakas, Some(Target::Object(ragavan))));
        ragavan
    } else {
        put(&mut state, actor, "Island", Zone::Hand)
    };
    if dies {
        let fanatic = put(&mut state, actor, "Mogg Fanatic", Zone::Battlefield);
        plays.push((actor, fanatic, Some(Target::Object(elspeth))));
    }
    if response == Doubled::ElspethReturns {
        let iceberg = exile_under_iceberg(&mut state, actor, elspeth);
        plays.push((actor, iceberg, None));
    }
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    // One for Mind Stone and three for the Iceberg's ability, if they are here.
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 4)]);
    let original = (0..u32::try_from(state.objects.len()).unwrap()).collect();
    let mut game = Game {
        state,
        actor,
        brainstorm,
        islands: [island, other],
        original,
    };
    respond(&mut game, plays, None);
    let zone = if dies {
        Zone::Graveyard
    } else {
        Zone::Battlefield
    };
    assert_eq!(game.state.objects.get(elspeth).zone, zone);
    game
}

/// Casts Aang's Iceberg, which exiles `target` until its own sacrifice.
fn exile_under_iceberg(state: &mut GameState, actor: PlayerId, target: ObjectId) -> ObjectId {
    let iceberg = put(state, actor, "Aang's Iceberg", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
    engine::issue_and_step_for_test(state, Action::CastSpell(iceberg)).unwrap();
    for _ in 0..8 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                assert_eq!(state.objects.get(target).zone, Zone::Exile);
                return iceberg;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected decision for the Iceberg: {other:?}"),
        };
        engine::issue_and_step_for_test(state, action).unwrap();
    }
    panic!("the Iceberg never resolved");
}

/// `check_draws` after `response`, for both seats. It left `treasures` and
/// `life`, and each of Brainstorm's draws makes `each` more Treasures.
fn check_doubled(response: Doubled, treasures: usize, life: i32, each: usize) {
    for actor in SEATS {
        let name = format!("{actor:?} doubled {response:?}");
        let game = doubled_choice(actor, response);
        assert_eq!(check_draws(&name, game, (treasures, 0, life), each), 5);
    }
}

#[test]
fn issue1177_a_doubled_recall_keeps_all_its_treasures_when_renumbered() {
    check_doubled(Doubled::Recall, 6, 20, 2);
}

#[test]
fn issue1177_a_doubled_mind_stone_keeps_both_treasures_when_renumbered() {
    check_doubled(Doubled::MindStone, 2, 20, 2);
}

#[test]
fn issue1177_a_doubled_one_ring_keeps_both_treasures_when_renumbered() {
    check_doubled(Doubled::OneRing, 2, 20, 2);
}

/// One response makes several draws, and each one is doubled.
#[test]
fn issue1177_each_doubled_draw_of_a_response_keeps_both_treasures() {
    check_doubled(Doubled::Griselbrand, 14, 13, 2);
    check_doubled(Doubled::RiddlerRing, 4, 20, 2);
}

/// Mind Stone's draw was doubled although Elspeth is gone when the save is
/// made. Brainstorm's own draws are not.
#[test]
fn issue1177_doubled_treasures_outlast_the_elspeth_that_made_them() {
    check_doubled(Doubled::ElspethDies, 2, 20, 1);
}

/// Mind Stone's draw was not doubled although Elspeth is back when the save
/// is made. Brainstorm's own draws are.
#[test]
fn issue1177_an_elspeth_that_returns_doubles_only_later_draws() {
    check_doubled(Doubled::ElspethReturns, 1, 20, 2);
}

/// Only the tokens of one doubled creation share an attempt. A Treasure
/// beyond them, one that repeats a token, one from another creation and one
/// made while no Elspeth was there still count against Brainstorm.
#[test]
fn issue1177_only_one_doubled_creation_shares_an_attempt() {
    // Brainstorm's first draw is over, so its own last Treasure is a real
    // token that Mind Stone did not make.
    let after_one_draw = |mut game: Game| {
        game.act(Action::FinishEffectSelection);
        engine::advance_until_decision(&mut game.state);
        with_highest_identity(&game)
    };
    let made = |rows: &[serde_json::Value]| -> Vec<usize> {
        (0..rows.len())
            .filter(|&at| rows[at].get("CreateToken").is_some())
            .collect()
    };
    // Mogg Fanatic's records, all later than the new row, store their own
    // places in the history. Those move with it, or the save is refused for
    // them and the count is never checked.
    let with_one_more = |game: &Game, responses: usize| {
        let mut forged = game.edited(|rows| {
            let all = made(rows);
            let extra = rows[*all.last().unwrap()].clone();
            rows.insert(all[responses - 1] + 1, extra);
        });
        for row in forged.state.engine.event_history.iter_mut() {
            match row {
                CommittedEvent::FixedDamageDepartureV3 { departure } => {
                    departure.history_index += 1;
                }
                CommittedEvent::FixedDamagePaidV3 { payment } => {
                    payment.departure += 1;
                    payment.history_index += 1;
                    payment.item.v4.fixed_damage_paid_v3.0 = Some(payment.history_index);
                }
                CommittedEvent::FixedDamageRemovedV3 { removal } => {
                    removal.payment += 1;
                    removal.history_index += 1;
                    removal.item.v4.fixed_damage_paid_v3.0 = Some(removal.payment);
                }
                _ => {}
            }
        }
        forged
    };
    for actor in SEATS {
        let [doubled, riddler, dies, returns] = [
            Doubled::MindStone,
            Doubled::RiddlerRing,
            Doubled::ElspethDies,
            Doubled::ElspethReturns,
        ]
        .map(|response| after_one_draw(doubled_choice(actor, response)));
        let alone = after_one_draw(brainstorm_choice(actor, true, Response::MindStone));
        for game in [&doubled, &riddler, &dies, &returns, &alone] {
            assert_eq!(validate_pending_effect_choice(&game.state), Ok(()));
        }
        let repeated = doubled.edited(|rows| {
            let all = made(rows);
            rows[all[1]] = rows[all[0]].clone();
        });
        let apart = doubled.edited(|rows| {
            let second = made(rows)[1];
            let between = rows
                .iter()
                .find(|row| row["ZoneChange"]["from"] == "Battlefield")
                .unwrap()
                .clone();
            rows.insert(second, between);
        });
        for (name, game) in [
            ("a third Treasure", with_one_more(&doubled, 2)),
            (
                "a third Treasure beside Riddler",
                with_one_more(&riddler, 2),
            ),
            (
                "a third Treasure, Elspeth now gone",
                with_one_more(&dies, 2),
            ),
            ("a repeated Treasure", repeated),
            ("two separate Treasures", apart),
            (
                "a second Treasure before Elspeth",
                with_one_more(&returns, 1),
            ),
            (
                "a second Treasure without Elspeth",
                with_one_more(&alone, 1),
            ),
        ] {
            let error = validate_pending_effect_choice(&game.state).unwrap_err();
            assert!(error.contains(OMITTED), "{actor:?}: {name}: {error}");
        }
    }
}

// ---- Quantum Riddler adds a draw to Mind Stone's (#1504) ----------------------

/// Brainstorm's caster has Quantum Riddler and one card in hand, so Mind
/// Stone's draw above Brainstorm is two draws, both replaced by Treasures. If
/// `returned`, Karakas then gives them a second card. Stops at Brainstorm's
/// first choice.
fn riddler_stone_choice(actor: PlayerId, returned: bool, reload: bool) -> Game {
    let opponent = actor.opponent();
    let mut state = ready_state_for(actor);
    put(&mut state, opponent, "Island", Zone::Library);
    let name = "Jace, Wielder of Mysteries";
    let jace = put(&mut state, actor, name, Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 4);
    put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
    put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
    let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    let mut plays = vec![(actor, stone, None)];
    let island = put(&mut state, actor, "Island", Zone::Hand);
    let mut islands = [island; 2];
    if returned {
        let name = "Ragavan, Nimble Pilferer";
        let ragavan = put(&mut state, actor, name, Zone::Battlefield);
        let karakas = put(&mut state, actor, "Karakas", Zone::Battlefield);
        plays.push((actor, karakas, Some(Target::Object(ragavan))));
        islands[1] = ragavan;
    }
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    let original = (0..u32::try_from(state.objects.len()).unwrap()).collect();
    let mut game = Game {
        state,
        actor,
        brainstorm,
        islands,
        original,
    };
    respond_from(&mut game, plays, None, reload);
    game
}

/// Riddler's extra draw belongs to Mind Stone (#1504), and neither of Mind
/// Stone's two draws counts against Brainstorm (#1177). With two cards in
/// hand Brainstorm then makes its three draws. With one card Riddler adds a
/// fourth. Each choice continues alike live, reloaded and renumbered.
#[test]
fn issue1177_riddlers_extra_mind_stone_draw_stays_out_of_brainstorms_count() {
    for actor in SEATS {
        for (returned, draws, put_back) in [(true, 3, 2), (false, 4, 1)] {
            let name = format!("{actor:?}, card returned {returned}");
            let mut game = riddler_stone_choice(actor, returned, false);
            let reloaded = riddler_stone_choice(actor, returned, true);
            assert_eq!(
                reloaded.state.diagnostic_state_hash(),
                game.state.diagnostic_state_hash(),
                "{name}: a reload at each of Mind Stone's choices"
            );
            // Mind Stone recorded one printed draw, Riddler's, and both ends.
            let journal = serde_json::to_value(&game.state).unwrap();
            let rows = journal["engine"]["event_history"].as_array().unwrap();
            let counts: Vec<_> = rows
                .iter()
                .map(|row| owned_draw(row, "StartedWithRiddlerV1"))
                .filter(|draw| draw.is_object())
                .map(|draw| (draw["started"]["total"].as_u64(), draw["extra"].as_u64()))
                .collect();
            assert_eq!(counts, [(Some(1), Some(1))], "{name}");
            let ends = rows
                .iter()
                .filter(|row| owned_draw(row, "Completed").is_object())
                .count();
            assert_eq!(ends, 2, "{name}");

            for made in 0..draws {
                let label = format!("{name}, {made} declined");
                assert_eq!(game.treasures(), 2 + made, "{label}");
                let (stops, renumberings) = continues_alike(&label, &game, |label, game| {
                    let state = &game.state;
                    let seat = &state.players[game.actor.index()];
                    assert_eq!(game.treasures(), 2 + draws, "{label}");
                    assert_eq!(seat.draws_this_turn, 0, "{label}");
                    assert!(seat.hand.is_empty(), "{label}");
                    assert_eq!(seat.library.len(), put_back, "{label}");
                    for card in game.islands {
                        assert!(seat.library.contains(&card), "{label}");
                    }
                    let spell = state.objects.get(game.brainstorm);
                    assert_eq!(spell.zone, Zone::Graveyard, "{label}");
                });
                assert_eq!(renumberings, 5, "{label}");
                let choices: Vec<_> = stops.iter().filter(|stop| stop.can_finish).collect();
                assert_eq!(choices.len(), draws - made, "{label}");
                for stop in choices {
                    assert_eq!(stop.player, actor, "{label}");
                    assert_eq!(stop.source, game.name(game.brainstorm), "{label}");
                    assert_eq!(stop.legal.len(), 1, "{label}: Jace alone");
                }
                // Jace can still win with any of these draws.
                let mut renumbered = with_highest_identity(&game);
                renumbered.reload();
                for (kind, mut game) in [("live", game.clone()), ("renumbered", renumbered)] {
                    let Decision::ChooseEffectTargets { legal_targets, .. } =
                        engine::advance_until_decision(&mut game.state)
                    else {
                        panic!("{label}, {kind}: lost Brainstorm's choice");
                    };
                    game.act(Action::ChooseEffectTarget(legal_targets[0]));
                    let winner = Some(actor);
                    assert_eq!(
                        engine::advance_until_decision(&mut game.state),
                        Decision::GameOver { winner },
                        "{label}, {kind}"
                    );
                }
                game.act(Action::FinishEffectSelection);
                engine::advance_until_decision(&mut game.state);
            }
        }
    }
}

// ---- Whose attempt a result closes --------------------------------------------

/// The game before Brainstorm is cast.
fn game_before(
    state: GameState,
    actor: PlayerId,
    brainstorm: ObjectId,
    islands: [ObjectId; 2],
) -> Game {
    let original = (0..u32::try_from(state.objects.len()).unwrap()).collect();
    Game {
        state,
        actor,
        brainstorm,
        islands,
        original,
    }
}

fn put_jace(state: &mut GameState, owner: PlayerId) {
    let name = "Jace, Wielder of Mysteries";
    let jace = put(state, owner, name, Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(state, jace, 4);
}

/// How many attempts the save charged one at a time, and how many a native
/// draw completed.
fn recorded_attempts(game: &Game) -> (usize, usize) {
    let saved = serde_json::to_value(&game.state).unwrap();
    let rows = saved["engine"]["event_history"].as_array().unwrap();
    let count = |kind| {
        let of_kind = rows.iter().filter(|row| owned_draw(row, kind).is_object());
        of_kind.count()
    };
    (count("DrawAttemptV1"), count("Completed"))
}

/// The same save with one more draw of the caster, which nothing explains,
/// before the row that `at` finds.
fn with_one_more_draw(game: &Game, at: impl Fn(&serde_json::Value) -> bool) -> Game {
    let draw = CommittedEvent::Draw {
        player: game.actor,
        object: Some(game.islands[0]),
    };
    game.edited(|rows| {
        let at = rows.iter().rposition(at).unwrap();
        rows.insert(at, serde_json::to_value(draw).unwrap());
    })
}

#[track_caller]
fn assert_refused(game: &Game, reason: &str, label: &str) {
    let error = validate_pending_effect_choice(&game.state).expect_err(label);
    assert!(error.contains(reason), "{label}: {error}");
}

/// The save loads with Brainstorm's identity as the highest one. One more draw
/// after every response has resolved is refused.
#[track_caller]
fn assert_later_draws_count(game: &Game, label: &str) {
    let renumbered = with_highest_identity(game);
    let loaded = validate_pending_effect_choice(&renumbered.state);
    assert_eq!(loaded, Ok(()), "{label}");
    let marker = |row: &serde_json::Value| owned_draw(row, "GeneratedDrawV1").is_object();
    assert_refused(&with_one_more_draw(&renumbered, marker), OMITTED, label);
}

/// What the opponent's Mind Stone draw above Brainstorm becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpponentDraw {
    Card,
    Dredge,
    /// Brainstorm's caster controls a Hullbreacher too.
    Treasure,
}

/// The opponent's Quantum Riddler and dredge card make their Mind Stone record
/// its attempt. Stops at Brainstorm's first choice.
fn opponent_stone_choice(actor: PlayerId, draw: OpponentDraw) -> Game {
    let opponent = actor.opponent();
    let mut state = ready_state_for(actor);
    put_jace(&mut state, actor);
    put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
    if draw == OpponentDraw::Treasure {
        put(&mut state, actor, "Hullbreacher", Zone::Battlefield);
    }
    for seat in SEATS {
        put(&mut state, seat, "Quantum Riddler", Zone::Battlefield);
        add_mana_v1(&mut state, seat, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    }
    let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
    let dredger = put(&mut state, opponent, "Shenanigans", Zone::Graveyard);
    for (name, zone) in [("Island", Zone::Library), ("Forest", Zone::Hand)] {
        for _ in 0..2 {
            put(&mut state, opponent, name, zone);
        }
    }
    let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    let mut game = game_before(state, actor, brainstorm, islands);
    let answer = (draw == OpponentDraw::Dredge).then_some(Target::Object(dredger));
    respond(&mut game, vec![(opponent, stone, None)], answer);
    game
}

/// The result of an attempt ends it, whoever drew. After the opponent's Mind
/// Stone drew, dredged or made a Treasure, one more draw of Brainstorm's
/// caster has no attempt to belong to.
#[test]
fn issue1177_the_opponents_draw_ends_its_own_attempt() {
    for actor in SEATS {
        for (draw, zones) in [
            (OpponentDraw::Card, [3, 1, 0]),
            (OpponentDraw::Dredge, [3, 1, 0]),
            (OpponentDraw::Treasure, [2, 2, 1]),
        ] {
            let name = format!("{actor:?}, the opponent's {draw:?}");
            let game = opponent_stone_choice(actor, draw);
            assert_eq!(recorded_attempts(&game), (1, 0), "{name}");
            let seat = &game.state.players[actor.opponent().index()];
            let own_treasures = game.state.players[actor.index()]
                .battlefield
                .iter()
                .filter(|&&object| game.state.objects.get(object).name.starts_with("Treasure"))
                .count();
            let found = [seat.hand.len(), seat.library.len(), own_treasures];
            assert_eq!(found, zones, "{name}");
            assert_later_draws_count(&game, &name);
            assert_eq!(check_draws(&name, game, (0, 0, 20), 1), 5);
        }
    }
}

/// The caster's Ancestral Recall takes Brainstorm's place. Chandra, Hope's
/// Beacon copies it, and the copy draws for the opponent, whose dredge card
/// makes it record three attempts. The copy leaves no cast and no zone change.
#[test]
fn issue1177_a_copys_attempts_end_with_the_copy() {
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = ready_state_for(actor);
        put_jace(&mut state, actor);
        let chandra = put(
            &mut state,
            actor,
            "Chandra, Hope's Beacon",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, chandra, 5);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        for seat in SEATS {
            put(&mut state, seat, "Quantum Riddler", Zone::Battlefield);
        }
        put(&mut state, opponent, "Shenanigans", Zone::Graveyard);
        for _ in 0..4 {
            put(&mut state, opponent, "Island", Zone::Library);
        }
        for _ in 0..2 {
            put(&mut state, opponent, "Forest", Zone::Hand);
        }
        let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
        let recall = put(&mut state, actor, "Ancestral Recall", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
        let mut game = game_before(state, actor, recall, islands);
        respond(&mut game, Vec::new(), Some(Target::Player(opponent)));

        let name = format!("{actor:?}, a copy for the opponent");
        assert_eq!(recorded_attempts(&game), (3, 0), "{name}");
        assert_later_draws_count(&game, &name);
        let (_, count) = continues_alike(&name, &game, |label, game| {
            let drawer = &game.state.players[opponent.index()];
            assert_eq!((drawer.hand.len(), drawer.library.len()), (5, 1), "{label}");
            assert_eq!(game.treasures(), 3, "{label}");
            assert_eq!(game.state.players[actor.index()].hand.len(), 2, "{label}");
        });
        assert_eq!(count, 5, "{name}");
    }
}

/// A spell above the resolving one whose three draws left no attempt records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unrecorded {
    /// Chandra, Hope's Beacon copies the caster's own Ancestral Recall, which
    /// takes Brainstorm's place.
    ChandrasCopy,
    /// The Ancestral Recall that Emeritus of Ideation prepared.
    PreparedRecall,
}

/// Three cards are drawn above the resolving spell. Only then does Psychic
/// Frog discard Shenanigans, so its first draw is the first that could be a
/// dredge. Stops at that choice.
fn unrecorded_choice(actor: PlayerId, above: Unrecorded) -> Game {
    let mut state = ready_state_for(actor);
    put(&mut state, actor.opponent(), "Island", Zone::Library);
    for _ in 0..7 {
        put(&mut state, actor, "Forest", Zone::Library);
    }
    put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
    let frog = put(&mut state, actor, "Psychic Frog", Zone::Battlefield);
    let mut plays = Vec::new();
    let name = match above {
        Unrecorded::ChandrasCopy => {
            let name = "Chandra, Hope's Beacon";
            let chandra = put(&mut state, actor, name, Zone::Battlefield);
            crate::planeswalker_v1::add_loyalty_counters(&mut state, chandra, 5);
            "Ancestral Recall"
        }
        Unrecorded::PreparedRecall => {
            let recall = prepare_recall(&mut state, actor);
            add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
            plays.push((actor, recall, Some(Target::Player(actor))));
            "Brainstorm"
        }
    };
    plays.push((actor, frog, None));
    let dredger = put(&mut state, actor, "Shenanigans", Zone::Hand);
    let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
    let spell = put(&mut state, actor, name, Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    let mut game = game_before(state, actor, spell, islands);
    respond(&mut game, plays, Some(Target::Object(dredger)));
    game
}

/// Casts Emeritus of Ideation and returns the Ancestral Recall it prepares.
fn prepare_recall(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let emeritus = put(state, actor, "Emeritus of Ideation", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
    engine::issue_and_step_for_test(state, Action::CastSpell(emeritus)).unwrap();
    for _ in 0..8 {
        match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                let e7b = crate::eternal_vintage_e7b_v1::read_state(state).unwrap();
                let [(_, recall)] = e7b.prepared.as_slice() else {
                    panic!("Emeritus of Ideation enters prepared");
                };
                return *recall;
            }
            Decision::CastSpellOrPass { .. } => {
                engine::issue_and_step_for_test(state, Action::Pass).unwrap();
            }
            other => panic!("unexpected decision for the Emeritus: {other:?}"),
        }
    }
    panic!("Emeritus of Ideation never resolved");
}

/// A copy and a prepared spell leave the stack without a zone change. Their
/// own records show that their draws were over before the spell below drew.
#[test]
fn issue1177_a_ceased_spells_unrecorded_draws_stay_its_own() {
    for actor in SEATS {
        for (above, hand, library) in [
            (Unrecorded::ChandrasCopy, 8, 1),
            (Unrecorded::PreparedRecall, 6, 3),
        ] {
            let name = format!("{actor:?} {above:?}");
            let game = unrecorded_choice(actor, above);
            assert_eq!(recorded_attempts(&game), (0, 0), "{name}");
            let drawn = game.state.players[actor.index()].draws_this_turn;
            assert_eq!(drawn, 3, "{name}");
            assert_later_draws_count(&game, &name);
            let (stops, count) = continues_alike(&name, &game, |label, game| {
                let seat = &game.state.players[actor.index()];
                assert_eq!(seat.draws_this_turn, 6, "{label}");
                assert_eq!(seat.hand.len(), hand, "{label}");
                assert_eq!(seat.library.len(), library, "{label}");
            });
            let choices = stops.iter().filter(|stop| stop.can_finish).count();
            assert_eq!((choices, count), (3, 5), "{name}");
        }
    }
}

// ---- Two results of one attempt ------------------------------------------------

/// Hullbreacher replaces the draws of two Mind Stones above Brainstorm while
/// the caster's library still holds a card, so neither offers Jace. The first
/// is made with one card in hand: it charges one attempt, to which Quantum
/// Riddler adds a second Treasure. Karakas returns a second card before the
/// other Mind Stone. Polluted Delta then takes the library's last card, so
/// Brainstorm's draws offer Jace.
#[test]
fn issue1177_one_recorded_attempt_can_own_two_results() {
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = ready_state_for(actor);
        put(&mut state, opponent, "Island", Zone::Library);
        let last = put(&mut state, actor, "Island", Zone::Library);
        put_jace(&mut state, actor);
        put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let [first, second] =
            [(); 2].map(|()| put(&mut state, actor, "Mind Stone", Zone::Battlefield));
        let name = "Ragavan, Nimble Pilferer";
        let ragavan = put(&mut state, actor, name, Zone::Battlefield);
        let karakas = put(&mut state, actor, "Karakas", Zone::Battlefield);
        let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Hand);
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
        let plays = vec![
            (actor, first, None),
            (actor, karakas, Some(Target::Object(ragavan))),
            (actor, second, None),
            (actor, delta, None),
        ];
        let mut game = game_before(state, actor, brainstorm, [island, ragavan]);
        respond(&mut game, plays, Some(Target::Object(last)));

        let name = format!("{actor:?}");
        assert_eq!(recorded_attempts(&game), (2, 0), "{name}");
        // An added draw also makes the second attempt's hand look one card
        // smaller, as if Riddler had added a draw to it. Hullbreacher would
        // have replaced that one too, so the draw is not the attempt's.
        assert_later_draws_count(&game, &name);
        let renumbered = with_highest_identity(&game);
        let right_after = renumbered.edited(|rows| {
            let made = |row: &serde_json::Value| row.get("CreateToken").is_some();
            let last = rows.iter().rposition(made).unwrap();
            let draw = CommittedEvent::Draw {
                player: actor,
                object: Some(renumbered.islands[0]),
            };
            rows.insert(last + 1, serde_json::to_value(draw).unwrap());
        });
        let label = format!("{name}: a draw right after the last Treasure");
        assert_refused(&right_after, OMITTED, &label);
        // The first attempt's second Treasure does not pass to the second
        // attempt, which was made with two cards in hand.
        let moved = renumbered.edited(|rows| {
            let made: Vec<_> = (0..rows.len())
                .filter(|&at| rows[at].get("CreateToken").is_some())
                .collect();
            assert_eq!(made.len(), 3);
            let extra = rows.remove(made[1]);
            rows.insert(made[2], extra);
        });
        assert_refused(&moved, OMITTED, &format!("{name}: a moved Treasure"));
        assert_eq!(check_draws(&name, game, (3, 0, 19), 1), 5);
    }
}

// ---- A draw whose first attempt offered no choice --------------------------------

/// The first turn's draw step has no draw. Mind Stone's draw there is dredged,
/// so Brainstorm's first draw is the one Hullbreacher leaves alone, and it
/// takes the library's last card. Its second offers Jace. Only Mind Stone's
/// first attempt was a choice, so it alone has a marker. The save shows
/// Brainstorm's first attempt right after the dredge, which is Mind Stone's in
/// every numbering.
#[test]
fn issue1177_a_response_before_an_unmarked_first_draw_keeps_its_dredge() {
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = ready_state_for(actor);
        state.step = Step::Draw;
        put(&mut state, opponent, "Island", Zone::Library);
        for _ in 0..2 {
            put(&mut state, actor, "Forest", Zone::Library);
        }
        put_jace(&mut state, actor);
        put(&mut state, actor, "Quantum Riddler", Zone::Battlefield);
        put(&mut state, opponent, "Hullbreacher", Zone::Battlefield);
        let dredger = put(&mut state, actor, "Shenanigans", Zone::Graveyard);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let islands = [(); 2].map(|()| put(&mut state, actor, "Island", Zone::Hand));
        let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        let mut game = game_before(state, actor, brainstorm, islands);
        let answer = Some(Target::Object(dredger));
        respond(&mut game, vec![(actor, stone, None)], answer);

        let name = format!("{actor:?}");
        // Mind Stone's attempt and Brainstorm's first. Only Mind Stone's draw
        // has a marker.
        assert_eq!(recorded_attempts(&game), (2, 0), "{name}");
        let journal = serde_json::to_value(&game.state).unwrap();
        let rows = journal["engine"]["event_history"].as_array().unwrap();
        let markers: Vec<_> = rows
            .iter()
            .map(|row| owned_draw(row, "GeneratedDrawV1"))
            .filter(|marker| marker.is_object())
            .collect();
        assert_eq!(markers.len(), 1, "{name}");
        assert_ne!(markers[0]["item"], game.resolving_id(), "{name}");
        for (kind, game) in [
            ("as saved", game.clone()),
            ("renumbered", with_highest_identity(&game)),
        ] {
            let loaded = validate_pending_effect_choice(&game.state);
            assert_eq!(loaded, Ok(()), "{name}, {kind}");
            let first_charge =
                |row: &serde_json::Value| owned_draw(row, "DrawAttemptV1").is_object();
            assert_refused(
                &with_one_more_draw(&game, first_charge),
                "restored draw lost its original replacement offer",
                &format!("{name}, {kind}"),
            );
        }
        let (stops, count) = continues_alike(&name, &game, |label, game| {
            let seat = &game.state.players[actor.index()];
            assert_eq!(game.treasures(), 2, "{label}");
            assert_eq!(seat.draws_this_turn, 1, "{label}");
            // Shenanigans and the drawn Forest.
            assert_eq!(seat.hand.len(), 2, "{label}");
            assert_eq!(seat.library.len(), 2, "{label}");
        });
        let choices = stops.iter().filter(|stop| stop.can_finish).count();
        assert_eq!((choices, count), (2, 5), "{name}");
    }
}

// ---- The released printed save -----------------------------------------------

/// Restages the paused draw with `outstanding` attempts left, as
/// `forge_outstanding` in `tests/eternal/eternal_sideboard_s1b_v1.rs` does.
fn forge_outstanding(state: &GameState, outstanding: u32) -> Option<GameState> {
    use crate::effect::{
        EffectFrame, EffectOp, EffectTargetSelectionPurpose, PendingEffectChoice, PlayerRef,
    };
    use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
    use crate::eternal_vintage_e7b_v1::E7bChoiceV1;
    let mut forged = state.clone();
    let pending = forged.engine.pending_effect.as_mut()?;
    if let Some(EffectFrame::MiracleDrawRemainderV1 { remaining, .. }) = pending.frames.last_mut() {
        *remaining = outstanding;
        let at = forged
            .engine
            .event_history
            .iter()
            .rposition(|row| matches!(row, CommittedEvent::MiracleDrawSuspendedV1 { .. }))?;
        let CommittedEvent::MiracleDrawSuspendedV1 { remaining, .. } =
            &mut forged.engine.event_history[at]
        else {
            unreachable!()
        };
        *remaining = outstanding;
        return Some(forged);
    }
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.as_mut()
    else {
        return None;
    };
    if outstanding == 0
        || !matches!(
            choice.kind,
            E3ChoiceKindV1::E7bV1(E7bChoiceV1::DredgeV1 | E7bChoiceV1::JaceOrHullbreacherV1)
        )
    {
        return None;
    }
    let path = choice.path.clone();
    for frames in [&mut pending.frames, &mut choice.remaining] {
        if matches!(frames.last(), Some(EffectFrame::Program { op: EffectOp::DrawCards { .. }, path: site }) if *site == path)
        {
            frames.pop();
        }
        if outstanding > 1 {
            frames.push(EffectFrame::Program {
                op: EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: outstanding - 1,
                },
                path: path.clone(),
            });
        }
    }
    Some(forged)
}

/// Why a restore of `state` refuses `action`, if it does.
fn restore_error(state: &GameState, action: &Action) -> Option<String> {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    validate_pending_effect_choice(&restored)
        .and_then(|()| engine::step(&mut restored, action.clone()))
        .err()
}

/// `restore_error` on the original numbering and under every renumbering.
fn restore_errors(state: &GameState, action: &Action) -> Vec<Option<String>> {
    let mut errors = vec![restore_error(state, action)];
    for (_, objects, items) in relabelings(state) {
        let action = match action {
            Action::ChooseEffectTarget(Target::Object(object)) => {
                Action::ChooseEffectTarget(Target::Object(ObjectId(objects[object.0 as usize])))
            }
            other => other.clone(),
        };
        errors.push(restore_error(
            &relabeled_state_v1(state, &objects, &items),
            &action,
        ));
    }
    errors
}

fn accepted_counts(state: &GameState, action: &Action) -> Vec<u32> {
    (0..=8)
        .filter(|&outstanding| {
            forge_outstanding(state, outstanding)
                .is_some_and(|forged| restore_error(&forged, action).is_none())
        })
        .collect()
}

/// The released `printed` save completed one dredge of Brainstorm before the
/// engine kept draw records. That dredge has no other owner: a marker put
/// before or after it still leaves an unexplained attempt, whatever the
/// count and the numbering.
#[test]
fn issue1177_the_released_printed_dredge_stays_brainstorms_own() {
    let mut saves: BTreeMap<String, GameState> =
        serde_json::from_reader(flate2::read::GzDecoder::new(
            &include_bytes!("../tests/fixtures/draw_choices_51a72f253.json.gz")[..],
        ))
        .unwrap();
    let mut state = saves.remove("printed").unwrap();
    let refused = |state: &GameState, action: &Action, reason: &str| {
        let errors = restore_errors(state, action);
        assert_eq!(errors.len(), 4, "seeds 1 to 3 move the only identity");
        for error in errors {
            let error = error.expect("a changed save is refused");
            assert!(error.contains(reason), "{error}");
        }
    };
    let mut accepted = Vec::new();
    loop {
        let action = match engine::advance_until_decision(&mut state) {
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                Action::ChooseEffectTarget(legal_targets[0])
            }
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                continue;
            }
            other => panic!("unexpected stop {other:?}"),
        };
        assert_eq!(restore_errors(&state, &action), vec![None; 4]);
        let counts = accepted_counts(&state, &action);
        let offer =
            state.engine.event_history.iter().position(|row| {
                matches!(row, CommittedEvent::ResolutionDrawChoiceOfferedV1 { .. })
            });
        if counts == [2] {
            // The first stop, before any choice is recorded.
            assert_eq!(offer, None);
            let forged = forge_outstanding(&state, 3).unwrap();
            refused(
                &forged,
                &action,
                "released draw choice changed its remaining draw count",
            );
        }
        if let (Some(at), [outstanding]) = (offer, counts.as_slice()) {
            let mut stripped = serde_json::to_value(&state).unwrap();
            let rows = stripped["engine"]["event_history"].as_array_mut().unwrap();
            let retained = rows.remove(at);
            let retained = &retained["ResolutionDrawChoiceOfferedV1"];
            let marker = serde_json::json!({
                "EternalOwnedDrawV1": {"journal": {"GeneratedDrawV1": {
                    "item": retained["stack_item_id"], "path": retained["path"]
                }}}
            });
            let cast = rows
                .iter()
                .rposition(|row| row.get("SpellCast").is_some())
                .unwrap();
            for position in [at, cast + 1] {
                let mut marked = stripped.clone();
                marked["engine"]["event_history"]
                    .as_array_mut()
                    .unwrap()
                    .insert(position, marker.clone());
                let marked: GameState = serde_json::from_value(marked).unwrap();
                for count in [*outstanding, outstanding + 1] {
                    let forged = forge_outstanding(&marked, count).unwrap();
                    refused(&forged, &action, OMITTED);
                }
            }
            let stripped: GameState = serde_json::from_value(stripped).unwrap();
            assert_eq!(accepted_counts(&stripped, &action), Vec::<u32>::new());
            let forged = forge_outstanding(&stripped, *outstanding).unwrap();
            assert!(restore_error(&forged, &action)
                .unwrap()
                .contains("lost its original replacement offer"));
        }
        accepted.push(counts);
        engine::issue_and_step_for_test(&mut state, action).unwrap();
        state = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    }
    assert_eq!(accepted, [vec![2], vec![1], vec![1], vec![], vec![]]);
    // The remaining attempts drew cards 4 and 5; 24 and 4 went back on top.
    let zones = [4, 5, 24].map(|card| state.objects.get(ObjectId(card)).zone);
    assert_eq!(zones, [Zone::Library, Zone::Hand, Zone::Library]);
}
