//! #1342: one made-up panel game, from the opening to its last decision, under
//! the old hand rule and by name.
//!
//! `play_part_v1` plays it twice from one seed, as `cube-t13-part/v1` and as
//! `/v2`. In the uniform arm the whole FlatV9 encoder and the network run for
//! every decision, but the choice depends only on the seed and the width of
//! the menu. So both modes play the same game for as long as their legal
//! actions agree, and every decision has its twin in the other mode.

use super::*;
use crate::flat_policy_v6::recorder_v1::{
    begin_episode_v1, end_episode_v1, menu_sha256_v1, SESSION_T13_V1,
};
use crate::flat_policy_v6::tests::action_coverage::{
    rebuilt_at_v1, recorded_template_v1, without_hand_rule_v1,
};
use crate::flat_policy_v6::tests::v9_tensors_v1;
use crate::paired_bo1_harness_v1::paired_policy_seeds_v1;
use crate::rl_session::pauper_london_v1::london_pregame_view_v1;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use crate::state::GameState;
use sha2::{Digest, Sha256};
use std::io::BufRead;
use std::path::PathBuf;
use trainer::TensorBitsV1;

/// Both seats play these made-up forty cards.
const DECK: [(&str, usize); 7] = [
    ("Swamp", 16),
    ("Thoughtseize", 4),
    ("Inquisition of Kozilek", 4),
    ("Metamorphosis Fanatic", 4),
    ("Dark Ritual", 4),
    ("Nantuko Shade", 4),
    ("Recurring Nightmare", 4),
];
/// Of 263 games tried, the shortest in which each player meets both kinds
/// of difference that `compare` counts.
const SEED: u64 = 0x1342_0014;
/// `rows_sha256` of the old game, taken at commit 2ac98ccf90bb. If it moves,
/// find out which rows changed, and why, before you write a new one.
const OLD_ROWS: &str = "7d45e1f69697bf8894b7d476547b74e68d46040ce592619b576c0ba2e5554db0";

fn mode(state: &GameState, named: bool) -> bool {
    state.hand_knowledge_by_name_v2 == named && !state.hand_departures_by_name_v1
}

fn request(mut input: Value, deck: &[(&str, usize)], seed: u64) -> Value {
    let cards: Vec<u16> = deck
        .iter()
        .flat_map(|&(name, copies)| vec![crate::card_def::card_id_by_name(name).unwrap(); copies])
        .collect();
    let list = json!({"label": "hand-rule", "mainboard": cards, "sideboard": []});
    let mut game = episode(0);
    for lists in ["registered", "selected"] {
        game[lists] = json!([list, list]);
    }
    game["seed"] = json!(seed);
    input["arm"] = json!("uniform");
    input["episodes"] = json!([game]);
    input
}

/// One decision of the collector's game, read while it was still live.
struct Seen {
    decision: FastActorDecisionV1,
    selected: u32,
    /// SHA-256 of the legal actions in their order.
    menu: String,
    /// The hand cards that the observation names, and SHA-256 of the rest.
    known: Value,
    rest: String,
    /// The session itself while the opening hands are not settled.
    opening: Option<FastActorSessionV1>,
}

struct Row {
    seen: Seen,
    /// What the network was given.
    input: TensorBitsV1,
}

struct Game {
    rows: Vec<Row>,
    /// The encoder's record of the states it was given in `play_part_v1`.
    record: PathBuf,
}

struct Reader {
    named: bool,
    seed: u64,
    seen: Vec<Seen>,
}

impl trainer::CollectionPlayHookV1 for Reader {
    fn started_v1(&mut self, game: &FastActorSessionV1) -> [u64; 2] {
        assert!(mode(game.game_state(), self.named));
        // The collector's own two streams.
        paired_policy_seeds_v1(self.seed)
    }

    fn before_decision_v1(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn submitted_v1(&mut self, game: &FastActorSessionV1, d: &FastActorDecisionV1, selected: u32) {
        assert!(mode(game.game_state(), self.named));
        let menu = game.diagnostic_current_action_semantics().unwrap();
        assert_eq!(menu.len(), d.legal_action_count as usize);
        let mut rest =
            without_hand_rule_v1(&game.flat_v9_observation_json_v1(*d).unwrap(), self.named);
        let known = rest.as_object_mut().unwrap().remove("known_hand_cards");
        let opening = london_pregame_view_v1(game.game_state()).unwrap();
        self.seen.push(Seen {
            decision: *d,
            selected,
            menu: menu_sha256_v1(&menu),
            known: known.unwrap(),
            rest: sha(&bytes(&rest)),
            opening: opening.map(|_| game.clone()),
        });
    }
}

/// Plays `raw` with the panel's own player, while the encoder records every
/// state it is given. Returns the journal's row of the game and the record.
fn panel(root: &Path, raw: &[u8], named: bool) -> (Value, PathBuf) {
    let label = if named { "by-name" } else { "old" };
    let progress = root.join(format!("{label}-progress"));
    let mut journal = Vec::new();
    begin_episode_v1(root, label, SESSION_T13_V1).unwrap();
    let played = play_part_v1(raw, &progress, &mut journal);
    let visits = end_episode_v1("natural");
    played.unwrap();
    let result = journal.split(|&byte| byte == b'\n').nth(1).unwrap();
    let result: Value = serde_json::from_slice(result).unwrap();
    assert_eq!(result["status"], "natural");
    assert_eq!(result["decisions"], visits.unwrap());
    assert_eq!(
        result.get(FLAG),
        named.then_some(Value::Bool(true)).as_ref()
    );
    (result, root.join(format!("{label}.json")))
}

/// Plays `raw` with the collector, called as `play_part_v1` calls it, and
/// reads every decision on the way.
fn collect(raw: &[u8], named: bool) -> (Vec<Seen>, trainer::ExpandedTrajectoryV1) {
    let (part, selection) = check_part(raw).unwrap();
    assert_eq!(selection.is_some(), named);
    let (mut policy, identity) = match selection {
        Some(selection) => {
            let (loaded, _) = load_v2(&part.source, &selection.expected).unwrap();
            (loaded.policy, loaded.identity)
        }
        None => {
            let (policy, identity, _) =
                load_collection_policy_and_identity_v1(&part.source, None).unwrap();
            (policy, identity)
        }
    };
    let math = TrainingMathV1::PortableV1;
    bind_collection_training_math_v1(&part.source, None, math, &mut policy).unwrap();
    CollectionSamplerV1::EncoderCheckedUniformV1
        .apply_to_learner_v1(&mut policy)
        .unwrap();
    let learner = ExpandedSeatBehaviorV1 {
        source: part.source,
        identity,
    };
    let episode = &part.episodes[0];
    let mut reader = Reader {
        named,
        seed: episode.seed,
        seen: Vec::new(),
    };
    let options = CollectionEpisodeOptionsV1 {
        typed_refusals: true,
        play: Some(&mut reader),
        ..Default::default()
    };
    let game =
        collect_episode_hooked_with_options_v1(&mut policy, &learner, None, episode, None, options)
            .unwrap();
    (reader.seen, game)
}

fn play(root: &Path, request: &Value, named: bool) -> Game {
    let raw = bytes(request);
    assert_eq!(std::str::from_utf8(&raw).unwrap().contains(FLAG), named);
    let (result, record) = panel(root, &raw, named);
    let (seen, game) = collect(&raw, named);
    assert_eq!(result["outcome"], json!(game.terminal));
    assert_eq!(result["decisions"], seen.len());
    assert_eq!(seen.len(), game.decisions.len());
    let rows = seen.into_iter().zip(game.decisions).map(|(seen, played)| {
        assert_eq!(
            (played.step, played.selected),
            (seen.decision.step, seen.selected)
        );
        Row {
            seen,
            input: played.tensor,
        }
    });
    Game {
        rows: rows.collect(),
        record,
    }
}

/// How many decisions differ, by viewer: first those where the old rule still
/// shows a card that is gone by name, then those where only the encoder's own
/// switch makes the difference.
type Differs = [[usize; 2]; 2];

/// Compares the two games decision by decision. Returns the counts and the
/// places of the second kind.
fn compare(old: &[Row], new: &[Row]) -> (Differs, Vec<usize>) {
    assert_eq!(old.len(), new.len());
    let mut differs = Differs::default();
    let mut switched = Vec::new();
    for (at, (a, b)) in old.iter().zip(new).enumerate() {
        let step = a.seen.decision.step;
        assert_eq!(a.seen.decision, b.seen.decision);
        assert_eq!(a.seen.menu, b.seen.menu, "step {step}: other legal actions");
        assert_eq!(a.seen.selected, b.seen.selected, "step {step}");
        assert_eq!(
            a.seen.rest, b.seen.rest,
            "step {step}: more than known hands"
        );
        let viewer = usize::from(trainer::seat(a.seen.decision.acting_player));
        let cards = |row: &Row| -> usize {
            let owners = row.seen.known.as_array().unwrap();
            owners
                .iter()
                .map(|hand| hand.as_array().unwrap().len())
                .sum()
        };
        let nodes = |row: &Row| row.input.object_node_ids.len();
        match (a.seen.known == b.seen.known, a.input == b.input) {
            (true, true) => {}
            (true, false) => {
                assert!(nodes(b) > nodes(a), "step {step}: no node of its own");
                differs[viewer][1] += 1;
                switched.push(at);
            }
            (false, false) => {
                assert!(cards(b) < cards(a), "step {step}: no card is gone");
                differs[viewer][0] += 1;
            }
            (false, true) => panic!("step {step}: the network can't tell"),
        }
    }
    (differs, switched)
}

/// One decision of the encoder's record.
#[derive(Deserialize)]
struct Visit {
    step: u64,
    pregame: bool,
    menu_sha256: String,
    substeps: Vec<u32>,
    answer: u32,
    state: GameState,
}

/// The record has one decision on each line between its first and its last.
fn record(path: &Path) -> impl Iterator<Item = String> {
    let file = std::fs::File::open(path).unwrap();
    let mut lines = std::io::BufReader::new(file).lines().map(Result::unwrap);
    assert!(lines.next().unwrap().ends_with("\"visits\":["));
    lines
        .take_while(|line| !line.starts_with(']'))
        .map(|line| line.trim_end_matches(',').to_owned())
}

/// `visit` in a new session with the panel's settings and the old rule, so the
/// mode can only come from the saved state. That state doesn't hold the
/// manager of the opening hands. Until they are settled it goes into a copy of
/// the live session instead.
fn reload(template: &FastActorSessionV1, seen: &Seen, visit: Visit) -> FastActorSessionV1 {
    assert_eq!(visit.pregame, seen.opening.is_some());
    if let Some(live) = &seen.opening {
        let mut game = live.clone();
        *game.kernel_search_state_mut_for_test_v1() = visit.state;
        return game;
    }
    let objects: Vec<_> = (0..u32::try_from(visit.state.objects.len()).unwrap()).collect();
    rebuilt_at_v1(template, visit.state, &objects, &visit.substeps).unwrap()
}

fn input(game: &FastActorSessionV1) -> TensorBitsV1 {
    let (_, tensor, pairs) = v9_tensors_v1(game).unwrap();
    TensorBitsV1::from_tensor_v8(&tensor, &pairs)
}

/// The visit with the other mode's flag, and nothing else changed.
fn swap(line: &str) -> Visit {
    let mut visit: Value = serde_json::from_str(line).unwrap();
    let state = visit["state"].as_object_mut().unwrap();
    if state.remove(FLAG).is_none() {
        state.insert(FLAG.into(), json!(true));
    }
    serde_json::from_value(visit).unwrap()
}

/// Reads every recorded state of both games from its JSON and goes on there
/// for one decision.
fn check_reloads(old: &Game, new: &Game, switched: &[usize]) {
    let template = recorded_template_v1(SESSION_T13_V1).unwrap();
    assert!(mode(template.game_state(), false));
    let mut records = [old, new].map(|game| record(&game.record));
    let mut played_on: [Option<FastActorSessionV1>; 2] = [None, None];
    for (at, (a, b)) in old.rows.iter().zip(&new.rows).enumerate() {
        let lines = records.each_mut().map(|lines| lines.next().unwrap());
        for (index, row) in [a, b].into_iter().enumerate() {
            let (named, line) = (index == 1, &lines[index]);
            let step = row.seen.decision.step;
            // The states of the old game don't even name the flag.
            assert_eq!(line.contains(FLAG), named, "step {step}");
            let visit: Visit = serde_json::from_str(line).unwrap();
            assert!(mode(&visit.state, named), "step {step}");
            assert_eq!(
                (visit.step, &visit.menu_sha256, visit.answer),
                (step, &row.seen.menu, row.seen.selected)
            );
            // One decision after a reload the game is where the live one is.
            if let Some(game) = played_on[index].take() {
                let same = game.game_state() == &visit.state;
                assert!(same, "step {step}: another state");
            }
            let mut game = reload(&template, &row.seen, visit);
            assert!(mode(game.game_state(), named), "step {step}");
            assert!(input(&game) == row.input, "step {step}: another input");
            let FastActorResponseV1::Decision(d) = game.current_response() else {
                panic!("step {step}: no decision after the reload");
            };
            game.step(d.episode_id, d.step, row.seen.selected).unwrap();
            played_on[index] = Some(game);
        }
        if switched.contains(&at) {
            // Only the flag moves, and the other mode's input comes back.
            for ((line, row), other) in lines.iter().zip([a, b]).zip([b, a]) {
                let game = reload(&template, &row.seen, swap(line));
                assert!(input(&game) == other.input, "decision {at}");
            }
        }
    }
    assert!(records.iter_mut().all(|lines| lines.next().is_none()));
    for game in played_on {
        assert!(matches!(
            game.unwrap().current_response(),
            FastActorResponseV1::Terminal(_)
        ));
    }
}

/// SHA-256 over viewer, choice, legal actions and every input value of each
/// decision. It holds no contract digest and nothing that the network
/// calculated.
fn rows_sha256(rows: &[Row]) -> String {
    let mut hasher = Sha256::new();
    for row in rows {
        hasher.update(row_text(row));
    }
    format!("{:x}", hasher.finalize())
}

fn row_text(row: &Row) -> String {
    format!(
        "{} {:?} {} {} {}\n",
        row.seen.decision.step,
        row.seen.decision.acting_player,
        row.seen.selected,
        row.seen.menu,
        sha(&serde_json::to_vec(&row.input).unwrap()),
    )
}

#[test]
fn issue1342_t13_one_whole_game_gives_the_encoder_the_declared_hand_rule() {
    with_genesis(|root, source| {
        let named = request(source, &DECK, SEED);
        let old = play(root, &legacy(named.clone()), false);
        let new = play(root, &named, true);
        let (differs, switched) = compare(&old.rows, &new.rows);
        assert!(
            differs.iter().flatten().all(|&rows| rows > 0),
            "{differs:?}"
        );
        check_reloads(&old, &new, &switched);
        assert_eq!(rows_sha256(&old.rows), OLD_ROWS);
    });
}
