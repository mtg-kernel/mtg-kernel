//! Small whole games, and positions built by hand. What the rows must say is
//! worked out here from the text, without the functions under test.

mod cards;
mod checks;
mod stops;

use super::*;
use crate::card_def::card_id_by_name;
use crate::event::{propose_and_commit, propose_and_commit_batch, ProposedEvent};
use crate::expanded_deck_training_v1::tests::uniform_selector_tests::flat_v9_policy;
use crate::inference_cache_v1::{observation_digest_v1, ForwardPathV1};
use crate::mana::ManaColor;
use crate::native_flat_tensorizer_v9::encoded_decision_view_v9;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::rl::card_name;
use crate::rl_session::FastActorDecisionKindV1;
use crate::state::{GameState, Zone};

const LEDGER_KEYS: [&str; 15] = [
    "after",
    "choices",
    "decision",
    "index",
    "input_digest",
    "logit_bits",
    "menu",
    "pairs",
    "policy_choice",
    "policy_word",
    "reply",
    "shown",
    "source",
    "uniform_word",
    "value_bits",
];
const GAME_KEYS: [&str; 11] = [
    "class",
    "counters",
    "ending",
    "episode",
    "index",
    "ledger_rows",
    "ledger_sha256",
    "opening",
    "seed",
    "starting_player",
    "streams",
];
const STOP_KEYS: [&str; 19] = [
    "cards",
    "cards_complete",
    "choices",
    "class",
    "counters",
    "decision",
    "ending",
    "error",
    "index",
    "input_digest",
    "last_applied",
    "last_sourced",
    "menu",
    "refs",
    "refusal_kind",
    "seed",
    "shown",
    "stage",
    "streams",
];

/// The opening's last two values: the choices of both seats, and the first turn.
const OPENING_ENDS: [&str; 2] = ["pregame_decisions", "first_turn"];

/// SplitMix64 written out, because the streams must not check themselves.
struct Words(u64);

impl Words {
    fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }
}

/// Section 5.1: the uniform stream, and the policy's streams of both seats.
fn starts(seed: u64) -> (Words, [Words; 2]) {
    let mut pair = Words(seed ^ 0x5041_4952_504f_4c31);
    let policy = [pair.word(), pair.word()].map(Words);
    (Words(seed ^ 0x756e_6966_6f72_6d00), policy)
}

/// `streams` of a game that took this many words.
fn streams(seed: u64, uniform_words: u64, policy_words: [u64; 2]) -> Value {
    let row = |mut stream: Words, words: u64| {
        let start = stream.0;
        for _ in 0..words {
            stream.word();
        }
        json!({"start": start, "end": stream.0, "draws": words})
    };
    let (uniform, [first, second]) = starts(seed);
    let policy = [row(first, policy_words[0]), row(second, policy_words[1])];
    json!({"uniform": row(uniform, uniform_words), "policy": policy})
}

/// The lowest game number with this starting player whose uniform words make
/// these choices. Each one is a menu's width and an index.
fn seed_for(starter: u64, choices: &[(u64, u64)]) -> u64 {
    let fits = |&seed: &u64| {
        let (mut uniform, _) = starts(seed);
        let mut choices = choices.iter();
        seed & 1 == starter && choices.all(|&(width, choice)| uniform.word() % width == choice)
    };
    (0..4096).find(fits).expect("a game number below 4096")
}

fn card(name: &str) -> u16 {
    card_id_by_name(name).expect(name)
}

/// Cheap red cards, in ascending order of their IDs.
fn deck() -> Vec<u16> {
    let spells = [
        "Lightning Bolt",
        "Chain Lightning",
        "Burst Lightning",
        "Firebolt",
        "Monastery Swiftspear",
        "Goblin Bushwhacker",
    ];
    let mut cards: Vec<u16> = spells.iter().flat_map(|name| [card(name); 4]).collect();
    cards.extend([card("Mountain"); 16]);
    cards.sort_unstable();
    cards
}

/// A policy that refuses its own output, because every score is infinite. It
/// does so before it takes its word.
fn endless_policy() -> FrozenPlayPolicyV1 {
    let mut policy = flat_v9_policy();
    let mut parameters = policy.training_parameters_v3();
    for (name, value) in [
        ("scorer.0.weight", 0.0),
        ("scorer.0.bias", 20.0),
        ("scorer.2.weight", f32::MAX),
    ] {
        let mut parameters = parameters.iter_mut();
        let parameter = parameters.find(|parameter| parameter.name == name);
        parameter.expect(name).values.fill(value);
    }
    policy.replace_training_parameters_v3(&parameters).unwrap();
    policy
}

/// The same cards for both seats.
fn lists(cards: &[u16]) -> Value {
    let list = |label: &str| json!({"label": label, "mainboard": cards, "sideboard": []});
    json!([list("made-up-0"), list("made-up-1")])
}

/// An episode as the survey plays it, apart from `changes`.
fn game(seed: u64, changes: Value) -> Game {
    let mut episode = json!({
        "id": format!("cube-census-{seed:016x}"),
        "seed": seed,
        "starting_player": seed & 1,
        "learner_seat": 0,
        "registered": lists(&deck()),
        "selected": lists(&deck()),
        "postboard": false,
        "max_physical_decisions": MAX_PHYSICAL_DECISIONS,
        "max_policy_steps": MAX_POLICY_STEPS,
        "max_stack_objects": MAX_STACK_OBJECTS,
        "opening": "london-v1",
        "mulligan_modes": ["learned", "learned"],
        "deck_format": "limited40-v1",
        "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
        "cube_flat_action_contract": true,
        "flat_v9": true,
        "hand_knowledge_by_name_v2": true,
    });
    for (key, value) in changes.as_object().expect("an object of changes") {
        episode[key] = value.clone();
    }
    Game {
        index: seed + 5,
        episode: serde_json::from_value(episode).expect("an episode"),
    }
}

/// The session of `game` right after its reset.
fn session(game: &Game) -> FastActorSessionV1 {
    let decks = game.episode.configurations().unwrap();
    episode_session_v1(&game.episode, &decks).unwrap()
}

/// Answers the open decision behind the program's back.
fn answer(session: &mut FastActorSessionV1, choice: u32) {
    let FastActorResponseV1::Decision(open) = session.current_response() else {
        panic!("no open decision");
    };
    session.step(open.episode_id, open.step, choice).unwrap();
}

/// Changes what the program has read of the opening's last two values.
fn set_opening(live: &mut Live<'_, '_>, values: &Value) {
    for (i, key) in OPENING_ENDS.iter().enumerate() {
        live.record.opening[key] = values[i].clone();
    }
}

/// The starting player's first main phase, with only the cards that `fill`
/// puts into it.
fn position(seed: u64, fill: impl FnOnce(&mut GameState, PlayerId)) -> Option<GameState> {
    let actor = PlayerId((seed & 1) as u8);
    let mut state = ready_state_for(actor);
    state.enable_hand_knowledge_by_name_v2();
    fill(&mut state, actor);
    crate::flat_v9_history_v1::enable_v1(&mut state);
    Some(state)
}

/// Nothing to do but pass, until the second player has to draw a card from an
/// empty library.
fn passing(seed: u64) -> Option<GameState> {
    position(seed, |state, actor| {
        for player in [actor, actor.opponent()] {
            put(state, player, "Lightning Bolt", Zone::Graveyard);
        }
    })
}

/// The first menu is: cast the Bolt, play the land, pass. The Bolt can then be
/// aimed at seat 0, at seat 1 or at the creature.
fn bolt(seed: u64) -> Option<GameState> {
    position(seed, |state, actor| {
        put(state, actor, "Lightning Bolt", Zone::Hand);
        put(state, actor, "Island", Zone::Hand);
        let other = actor.opponent();
        put(state, other, "Goblin Bushwhacker", Zone::Battlefield);
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    })
}

/// 18 triggers to put in order, from two cards that have gone to the library
/// since. The menu names the cards as they are now, and the player still sees
/// them as they were on the battlefield.
fn hidden_triggers(seed: u64) -> Option<GameState> {
    let actor = PlayerId((seed & 1) as u8);
    let mut state = ready_state_for(actor);
    state.enable_hand_knowledge_by_name_v2();
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let guides = [0, 1].map(|_| put(&mut state, actor, "Guide of Souls", Zone::Battlefield));
    let entering = (0..9)
        .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
        .map(|id| ProposedEvent::zone_change(id, Zone::Battlefield))
        .collect();
    state.engine.event_log.clear();
    propose_and_commit_batch(&mut state, entering);
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), 18);
    state.engine.pending_triggers.extend(triggers);
    for guide in guides {
        propose_and_commit(&mut state, ProposedEvent::zone_change(guide, Zone::Library));
    }
    state.engine.event_log.clear();
    Some(state)
}

/// What one game gave, checked by `watch`.
struct Seen {
    ledger: Vec<u8>,
    rows: Vec<Value>,
    game: Value,
    stop: Option<Value>,
    /// The number of ledger rows of each seat.
    answered: [u64; 2],
}

impl Seen {
    fn stopped(&self, class: &str, stage: &str) -> &Value {
        let stop = self.stop.as_ref().expect("a stop row");
        let seen = [&stop["class"], &stop["stage"]];
        assert_eq!(seen, [class, stage], "{}", stop["error"]);
        stop
    }

    /// The stop of a failed check, whose text begins with `error`.
    fn broken(&self, error: &str) -> &Value {
        let stop = self.stopped("broken_check", "check");
        let text = stop["error"].as_str().unwrap();
        assert!(text.starts_with(error), "{text}");
        stop
    }
}

/// Plays `game` and checks what the text says of every game. `meddle` runs at
/// the start of every stage and is told how often that stage has begun, from 1.
///
/// `position` takes the place of the dealt cards once the program has read the
/// opening. It has none itself, so the program is told that each seat has kept
/// its first hand.
fn watch(
    base: &FrozenPlayPolicyV1,
    game: &Game,
    mut position: Option<GameState>,
    mut meddle: impl FnMut(&str, u32, &mut Live<'_, '_>),
) -> Seen {
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut times = BTreeMap::new();
    let dealt = position.is_none();
    let played = play_watched(
        base,
        game,
        &mut |line| {
            lines.push(line.to_vec());
            Ok(())
        },
        &mut |stage, live| {
            if let Some(state) = position.take_if(|_| stage != "reset") {
                let placed = live
                    .session
                    .rebuilt_with_state_v1(state, &Default::default());
                *live.session = placed;
                live.record.pregame = [1, 1];
            }
            let time = times.entry(stage).or_insert(0);
            *time += 1;
            if !dealt && stage == "check" && *time > 1 {
                let starter = format!("p{}", game.episode.starting_player);
                set_opening(live, &json!([[1, 1], starter]));
            }
            meddle(stage, *time, live);
        },
    );
    let Played { game: row, stop } = played.expect("a ledger that takes every row");
    let ledger = lines.join(&b'\n');
    assert_eq!(row["ledger_sha256"], sha(&ledger));
    let mut rows: Vec<Value> = Vec::new();
    for line in &lines {
        let row: Value = serde_json::from_slice(line).expect("a JSON row");
        assert_eq!(serde_json::to_vec(&row).unwrap(), *line);
        rows.push(row);
    }
    let answered = check_game(game, dealt, &rows, &row, stop.as_ref());
    Seen {
        ledger,
        rows,
        game: row,
        stop,
        answered,
    }
}

/// Plays game 0 as it is dealt. Its first two decisions are its opening: each
/// seat keeps or takes a mulligan, and both keep.
fn dealt(base: &FrozenPlayPolicyV1, meddle: impl FnMut(&str, u32, &mut Live<'_, '_>)) -> Seen {
    watch(base, &game(0, json!({})), None, meddle)
}

/// Meddling that only panics, at this point of the game.
fn panic_at(point: (&'static str, u32)) -> impl FnMut(&str, u32, &mut Live<'_, '_>) {
    move |stage, time, _| assert!((stage, time) != point, "made up")
}

fn keys(row: &Value) -> Vec<&str> {
    row.as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

/// Checks one game's rows against each other and against sections 5 and 7.
/// Only a `dealt` game has an opening. Returns how many choices each seat
/// confirmed.
fn check_game(
    game: &Game,
    dealt: bool,
    rows: &[Value],
    row: &Value,
    stop: Option<&Value>,
) -> [u64; 2] {
    let Game { index, episode } = game;
    let (mut uniform, mut policy) = starts(episode.seed);
    let mut answered = [0; 2];
    let mut physical = 0;
    let mut part = [0, 0];
    let mut after = json!({"policy_steps": 0, "physical_decisions": 0});
    let mut last = [json!({"state": "none"}), json!({"state": "none"})];
    for (step, row) in rows.iter().enumerate() {
        assert_eq!(keys(row), LEDGER_KEYS);
        assert_eq!(row["index"], *index);
        let decision = &row["decision"];
        let number = |key: &str| decision[key].as_u64().expect("a number");
        let at = ["step", "revision", "physical_decision"].map(number);
        assert_eq!(at, [step as u64, step as u64, physical]);
        let [substep, substeps, width] = ["substep", "substeps", "width"].map(number);
        assert!(substep < substeps && substep == part[0]);
        assert!(substep == 0 || substeps == part[1]);
        part = [(substep + 1) % substeps, substeps];
        for key in ["menu", "shown", "logit_bits"] {
            match &row[key] {
                Value::Null => assert_eq!(key, "shown"),
                list => assert_eq!(list.as_array().unwrap().len() as u64, width),
            }
        }
        assert_ne!(row["shown"], row["menu"]);

        let seat = usize::from(decision["actor"] == "p1");
        let word = uniform.word();
        let choice = word % width;
        assert_eq!(row["uniform_word"], word);
        assert_eq!(row["policy_word"], policy[seat].word());
        assert!(row["policy_choice"].as_u64().unwrap() < width);
        let choices = json!({"drawn": choice, "submitted": choice, "confirmed": choice});
        assert_eq!(row["choices"], choices);
        answered[seat] += 1;

        // Every card that a test chooses is one that both players know.
        let action = &row["menu"][choice as usize];
        let id = action["source"]["card_db_id"].as_u64();
        assert_eq!(row["source"], json!(id));
        let source = id.map(|id| {
            let name = card_name(id as u16);
            json!({"id": id, "name": name, "live_name": name})
        });
        let applied = json!({
            "state": "applied",
            "step": step,
            "action": choice,
            "semantic": action,
            "source": source,
        });
        if id.is_some() {
            last[1] = applied.clone();
        }
        last[0] = applied;

        physical += u64::from(substep + 1 == substeps);
        after = json!({"policy_steps": step + 1, "physical_decisions": physical});
        assert_eq!(row["after"], after);
        assert!(row["reply"] == "decision" || step + 1 == rows.len());
    }

    assert_eq!(keys(row), GAME_KEYS);
    for (key, due) in [
        ("index", json!(index)),
        ("seed", json!(episode.seed)),
        ("episode", json!(episode.id)),
        ("starting_player", json!(episode.seed & 1)),
        ("counters", after),
        ("ledger_rows", json!(rows.len())),
    ] {
        assert_eq!(row[key], due, "{key}");
    }
    let class = row["class"].as_str().unwrap();
    let limited = matches!(class, "terminal_limit" | "terminal_halted");
    let unsure = matches!(class, "panic" | "broken_check");
    let ended = rows.last().is_some_and(|row| row["reply"] == "terminal");
    assert!(class == "panic" || ended == (limited || class == "natural"));
    let ending = row["ending"]["classification"].as_str();
    let ending_fits = match class {
        "natural" => ending == Some("natural"),
        "terminal_limit" => ending == Some("truncated"),
        "terminal_halted" => ending == Some("halted"),
        "terminal_before_menu" => ending.is_some(),
        "step_error" => matches!(ending, None | Some("halted")),
        _ => unsure || ending.is_none(),
    };
    assert!(ending_fits, "{class}: {ending:?}");
    if dealt && !unsure && !row["opening"].is_null() {
        let open = stop.filter(|_| !limited).map(|stop| &stop["menu"]);
        check_opening_ends(row, rows, open.unwrap_or(&Value::Null));
    }
    // After the other classes each test says itself what was drawn.
    if !unsure && class != "refusal_other" {
        let mut words = [rows.len() as u64, answered[0], answered[1]];
        if class == "step_error" {
            words[0] += 1;
            words[1 + usize::from(stop.unwrap()["decision"]["actor"] == "p1")] += 1;
        }
        let due = streams(episode.seed, words[0], [words[1], words[2]]);
        assert_eq!(row["streams"], due);
    }

    assert_eq!(stop.is_none(), class == "natural");
    let Some(stop) = stop else {
        return answered;
    };
    assert_eq!(keys(stop), STOP_KEYS);
    for key in ["index", "seed", "class", "counters", "ending", "streams"] {
        assert_eq!(stop[key], row[key], "{key}");
    }
    assert!(stop["error"].is_string());
    let has_kind = stop["refusal_kind"].is_string();
    assert_eq!(has_kind, class == "refusal_encoding");
    if class.starts_with("terminal_") {
        assert_eq!(stop["error"], row["ending"]["reason"]);
    }
    if limited {
        for key in ["decision", "menu", "shown", "input_digest", "choices"] {
            assert_eq!(stop[key], rows.last().unwrap()[key], "{key}");
        }
        let choice = &stop["choices"]["confirmed"];
        let mut refs = stop["refs"].as_array().unwrap().iter();
        let source = refs
            .find(|row| row["in"] == "menu" && row["role"] == "source" && row["action"] == *choice);
        for key in ["id", "name", "live_name"] {
            let due = source.map_or(&Value::Null, |row| &row[key]);
            assert_eq!(stop["last_applied"]["source"][key], *due);
        }
    } else {
        assert!(stop["choices"]["confirmed"].is_null());
        let step = &stop["decision"]["step"];
        assert!(step.is_null() || *step == rows.len());
    }
    if unsure && !stop["choices"]["submitted"].is_null() {
        last = [json!({"state": "unknown"}), json!({"state": "unknown"})];
    }
    assert_eq!(
        [&stop["last_applied"], &stop["last_sourced"]],
        [&last[0], &last[1]]
    );
    check_cards(stop);
    answered
}

/// Section 7.4: what the menus say of the opening's last two values. `open` is
/// the menu of a decision that was never confirmed, or null.
fn check_opening_ends(game: &Value, rows: &[Value], open: &Value) {
    let kinds = ["choose_london_mulligan", "choose_london_bottom"];
    let is_inside = |menu: &Vec<Value>| {
        let mut menu = menu.iter();
        menu.all(|action| kinds.iter().any(|kind| action["action_kind"] == *kind))
    };
    let menus = rows.iter().map(|row| &row["menu"]).chain([open]);
    let inside: Vec<bool> = menus.filter_map(Value::as_array).map(is_inside).collect();
    let count = inside.iter().take_while(|&&inside| inside).count();
    assert!(!inside[count..].contains(&true));

    let [pregame, first_turn] = OPENING_ENDS.map(|key| &game["opening"][key]);
    if pregame.is_null() {
        assert!(first_turn.is_null());
        assert_eq!(count, inside.len());
        assert_ne!(game["class"], "natural");
        return;
    }
    let mut answered = [0; 2];
    for row in &rows[..count] {
        answered[usize::from(row["decision"]["actor"] == "p1")] += 1;
    }
    assert!(!answered.contains(&0));
    assert_eq!(*pregame, json!(answered));
    assert_eq!(*first_turn, format!("p{}", game["starting_player"]));
}

/// Rebuilds `refs`, `cards` and `cards_complete` from the canonical text of
/// the menus. Only the names are taken from the rows. A wrong reference ends
/// the list.
fn check_cards(stop: &Value) {
    let mut refs = stop["refs"].as_array().unwrap().iter();
    let mut cards: BTreeSet<&str> = BTreeSet::new();
    let error = stop["error"].as_str().unwrap();
    let ends_early = error.starts_with("wrong reference: ");
    // A null `shown` breaks this check only if that form could not be read.
    let unread = stop["shown"].is_null() && error.starts_with("the shown menu fits: ");
    let mut complete = !stop["menu"].is_null() && !ends_early && !unread;
    for form in ["menu", "shown"] {
        let actions = stop[form].as_array().into_iter().flatten();
        for (index, action) in actions.enumerate() {
            let text = action.to_string();
            let found = text.match_indices(r#"{"arena_id":"#);
            for (occurrence, (start, _)) in found.enumerate() {
                let rest = serde_json::Deserializer::from_str(&text[start..]);
                let card = rest.into_iter::<Value>().next().unwrap().unwrap();
                assert_eq!(card.as_object().unwrap().len(), 6);
                let Some(row) = refs.next() else {
                    assert!(ends_early);
                    continue;
                };
                let role = row["role"].as_str().unwrap();
                let found = role.split('.').fold(action, |value, key| match value {
                    Value::Array(items) => &items[key.parse::<usize>().unwrap()],
                    value => &value[key],
                });
                assert_eq!(*found, card);
                let due = json!({
                    "in": form,
                    "action": index,
                    "role": role,
                    "occurrence": occurrence,
                    "id": card["card_db_id"],
                    "arena_id": card["arena_id"],
                    "zone_change_count": card["zone_change_count"],
                    "zone": card["zone"],
                    "owner": card["owner"],
                    "controller": card["controller"],
                    "name": row["name"],
                    "live_name": row["live_name"],
                });
                assert_eq!(*row, due);
                cards.extend(row["name"].as_str());
                cards.extend(row["live_name"].as_str());
                complete &= row["name"].is_string();
            }
        }
    }
    assert!(refs.next().is_none());
    assert_eq!(stop["cards"], json!(cards));
    assert_eq!(stop["cards_complete"], complete);
}

/// The ending of a game that `winner` won.
fn won(winner: &str) -> Value {
    let reward = if winner == "p0" { [1, -1] } else { [-1, 1] };
    json!({
        "classification": "natural",
        "outcome": format!("{winner}_win"),
        "code": "natural_game_over",
        "winner": winner,
        "reward": reward,
        "reason": "game_over",
    })
}

/// The ending of a game that nobody won.
fn unfinished(classification: &str, code: &str, reason: &str) -> Value {
    json!({
        "classification": classification,
        "outcome": classification,
        "code": code,
        "winner": null,
        "reward": [0, 0],
        "reason": reason,
    })
}

/// Plays the game a second time with the kernel alone and makes its ledger
/// rows. Also returns how many opening decisions each seat answered.
fn replay(base: &FrozenPlayPolicyV1, game: &Game) -> (Vec<Value>, [u64; 2]) {
    let mut session = session(game);
    let mut scorer = base.fork_for_collection_v3().unwrap();
    let (mut uniform, mut policy) = starts(game.episode.seed);
    let mut rows = Vec::new();
    let mut pregame = [0; 2];
    while let FastActorResponseV1::Decision(d) = session.current_response() {
        let seat = usize::from(d.acting_player == PlayerSeatV1::P1);
        pregame[seat] += u64::from(session.pauper_london_pending_v1());
        let menu = json!(session.diagnostic_current_action_semantics().unwrap());
        let shown = json!(session.actor_visible_semantics_v9().unwrap());
        let shown = (shown != menu).then_some(shown);
        let scores = scorer.score_fast_session_v1(&session).unwrap();
        let logit_bits: Vec<u32> = scores.logits.iter().map(|score| score.to_bits()).collect();
        let (_, tensor, pairs) = crate::flat_policy_v6::tests::v9_tensors_v1(&session).unwrap();
        let input = encoded_decision_view_v9(&tensor, &pairs);
        let input_digest = observation_digest_v1(ForwardPathV1::TransferV9, &input);
        let policy_word = policy[seat].word();
        let policy_choice = WideCategoricalScratchV1::default()
            .sample(&scores.logits, policy_word)
            .unwrap();
        let uniform_word = uniform.word();
        let choice = (uniform_word % u64::from(d.legal_action_count)) as u32;
        let source = session.current_action_source_card_v1(choice);
        let reply = match session.step(d.episode_id, d.step, choice).unwrap() {
            FastActorResponseV1::Decision(_) => "decision",
            FastActorResponseV1::Terminal(_) => "terminal",
        };
        let kind = match d.decision_kind {
            FastActorDecisionKindV1::Surface => "surface",
            FastActorDecisionKindV1::AttackerInclusion => "attacker_inclusion",
            FastActorDecisionKindV1::BlockerInclusion => "blocker_inclusion",
        };
        rows.push(json!({
            "index": game.index,
            "decision": {
                "step": d.step,
                "revision": d.environment_revision,
                "physical_decision": d.physical_decision_id,
                "substep": d.substep_index,
                "substeps": d.substep_count,
                "actor": format!("p{seat}"),
                "kind": kind,
                "width": d.legal_action_count,
            },
            "menu": menu,
            "shown": shown,
            "pairs": pairs,
            "input_digest": input_digest,
            "logit_bits": logit_bits,
            "value_bits": scores.value.to_bits(),
            "policy_word": policy_word,
            "policy_choice": policy_choice,
            "uniform_word": uniform_word,
            "choices": {"drawn": choice, "submitted": choice, "confirmed": choice},
            "source": source,
            "reply": reply,
            "after": {
                "policy_steps": session.policy_step_count(),
                "physical_decisions": session.physical_decision_count(),
            },
        }));
    }
    (rows, pregame)
}

/// One short game for each starting player. The opening takes at most eight
/// announcements and seven cards from each seat, so it ends within the limit.
#[test]
fn issue1342_survey_play_whole_games() {
    let games = || [2, 3].map(|seed| game(seed, json!({"max_physical_decisions": 60})));
    let base = flat_v9_policy();
    let seen = games().map(|game| watch(&base, &game, None, |_, _, _| {}));
    for (game, seen) in games().iter().zip(&seen) {
        let seed = game.episode.seed;
        let (rows, pregame) = replay(&flat_v9_policy(), game);
        assert_eq!(seen.rows, rows);
        seen.stopped("terminal_limit", "terminal");
        let reason = "physical_decision_cap_reached:60";
        let ending = unfinished("truncated", "decision_cap", reason);
        assert_eq!(seen.game["ending"], ending);

        // Section 4: one stream shuffles both decks, seat 0 first.
        let mut words = Words(seed);
        let libraries = [0, 1].map(|_| {
            let mut cards = deck();
            for i in (1..40).rev() {
                cards.swap(i, (words.word() % (i as u64 + 1)) as usize);
            }
            cards
        });
        assert!(pregame.iter().all(|&count| count > 0));
        let opening = json!({
            "cube_actions": true,
            "hand_knowledge_by_name_v2": true,
            "hand_departures_by_name_v1": false,
            "mulligan_modes": ["learned", "learned"],
            "library_sha256": sha(json!(libraries).to_string().as_bytes()),
            "pregame_decisions": pregame,
            "first_turn": format!("p{}", seed & 1),
        });
        assert_eq!(seen.game["opening"], opening);
    }

    // The real entry gives the same bytes, in the other order and on another
    // thread.
    let again = std::thread::spawn(move || {
        let base = flat_v9_policy();
        let [first, second] = games();
        [second, first].map(|game| {
            let mut lines: Vec<Vec<u8>> = Vec::new();
            let played = play_game(&base, &game, &mut |line| {
                lines.push(line.to_vec());
                Ok(())
            });
            let Played { game, stop } = played.unwrap();
            let rows = [game, stop.unwrap()].map(|row| canonical(&row));
            (lines.join(&b'\n'), rows)
        })
    });
    let [second, first] = again.join().unwrap();
    for (seen, again) in seen.iter().zip([first, second]) {
        let rows = [&seen.game, seen.stop.as_ref().unwrap()].map(canonical);
        assert!(again == (seen.ledger.clone(), rows));
    }
}

/// The sample deal of section 11. Its cards do not exist, so only what the
/// program works out before a game is compared.
#[test]
fn issue1342_survey_play_sample_deal() {
    let file = |name: &str| {
        let folder = "tools/cube_v1/tests/fixtures/survey_deal_v1";
        repo_file(&format!("{folder}/{name}"))
    };
    let vectors: Value = serde_json::from_slice(&file("vectors.json")).unwrap();
    let games = vectors["games"].as_array().unwrap();
    let decks = file("decks.jsonl");
    let decks: Vec<&[u8]> = decks.split(|&byte| byte == b'\n').collect();
    assert_eq!([decks.len(), games.len()], [8, 8]);
    for (row, due) in decks.iter().zip(games) {
        let mut row: Value = serde_json::from_slice(row).unwrap();
        let episode: ExpandedEpisodeV1 = serde_json::from_value(row["episode"].take()).unwrap();
        let start = Streams::start(episode.seed);
        let start = start.row(&start);
        assert_eq!(start["uniform"]["start"], due["uniform_start"]);
        for seat in [0, 1] {
            assert_eq!(start["policy"][seat]["start"], due["policy_starts"][seat]);
        }
        let opening = required_opening(&episode);
        assert_eq!(opening["library_sha256"], due["library_sha256"]);
    }
}

/// A menu with one action is scored, drawn and submitted like any other.
#[test]
fn issue1342_survey_play_one_action_menus() {
    for (seed, winner) in [(0, "p0"), (1, "p1")] {
        let game = game(seed, json!({}));
        let seen = watch(&flat_v9_policy(), &game, passing(seed), |_, _, _| {});
        assert_eq!(seen.game["class"], "natural");
        assert_eq!(seen.game["ending"], won(winner));
        assert!(seen.answered.iter().all(|&count| count > 1));
        for row in &seen.rows {
            assert_eq!(row["decision"]["width"], 1);
            assert_eq!(row["policy_choice"], 0);
            assert_eq!(row["choices"]["confirmed"], 0);
        }
    }
}

#[test]
fn issue1342_survey_play_limits() {
    let base = flat_v9_policy();
    for (limit, reason) in [
        ("max_physical_decisions", "physical_decision_cap_reached:3"),
        ("max_policy_steps", "policy_step_cap_reached:3"),
    ] {
        let game = game(0, json!({limit: 3}));
        let seen = watch(&base, &game, passing(0), |_, _, _| {});
        seen.stopped("terminal_limit", "terminal");
        let ending = unfinished("truncated", "decision_cap", reason);
        assert_eq!(seen.game["ending"], ending);
        assert_eq!(seen.rows.len(), 3);
    }

    // Three attackers are three steps of one decision. A limit that falls
    // among them ends the game before the first, below its number.
    let attack = |steps: u64| {
        let limits = json!({"max_policy_steps": steps, "max_physical_decisions": 40});
        let cards = position(0, |state, actor| {
            for _ in 0..3 {
                put(state, actor, "Goblin Bushwhacker", Zone::Battlefield);
            }
        });
        watch(&base, &game(0, limits), cards, |_, _, _| {})
    };
    let free = attack(MAX_POLICY_STEPS);
    assert_eq!(free.game["class"], "natural");
    let mut rows = free.rows.iter();
    let before = rows
        .position(|row| row["decision"]["kind"] == "attacker_inclusion")
        .expect("an attack") as u64;
    assert_eq!(free.rows[before as usize]["decision"]["substeps"], 3);
    for limit in [before + 1, before + 2] {
        let seen = attack(limit);
        seen.stopped("terminal_limit", "terminal");
        let reason = format!("policy_step_cap_reached:{limit}");
        assert_eq!(seen.game["ending"]["reason"], reason);
        assert_eq!(seen.game["counters"]["policy_steps"], before);
    }
}

/// Read, score, draw, submit, each with its check. The row is written once,
/// after the last of these and before the next decision is read. No check
/// comes after the choice that ended the game.
#[test]
fn issue1342_survey_play_order_of_the_steps() {
    let written = std::cell::Cell::new(0);
    let mut stages = Vec::new();
    let played = play_watched(
        &flat_v9_policy(),
        &game(0, json!({"max_physical_decisions": 2})),
        &mut |_| {
            written.set(written.get() + 1);
            Ok(())
        },
        &mut |stage, _| stages.push((stage, written.get())),
    );
    assert!(played.is_ok());
    let one = [
        "menu", "check", "score", "check", "draw", "check", "step", "check",
    ];
    let mut due = vec![("reset", 0), ("menu", 0), ("check", 0)];
    due.extend(one.map(|stage| (stage, 0)));
    due.extend(one.map(|stage| (stage, 1)));
    due.push(("terminal", 2));
    assert_eq!(stages, due);
}

/// A failed ledger ends the run at once, and it is no class of the game.
#[test]
fn issue1342_survey_play_failed_ledger() {
    let mut rows = 0;
    let played = play_game(&flat_v9_policy(), &game(0, json!({})), &mut |_| {
        rows += 1;
        if rows < 3 {
            Ok(())
        } else {
            Err("disk full".into())
        }
    });
    assert_eq!(played.err().as_deref(), Some("disk full"));
    assert_eq!(rows, 3);
}
