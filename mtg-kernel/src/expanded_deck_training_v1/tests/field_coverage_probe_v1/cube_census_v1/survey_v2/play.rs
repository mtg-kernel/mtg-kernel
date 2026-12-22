//! One game: choose at random, confirm, record.
//!
//! `play_game(base, game, ledger)` is the only entry. What the live parts show
//! goes into a `Record` at once, so a panic cannot take it away again. The
//! checks of section 5.4 are the `check` stages, and most of them compare the
//! live parts with that record. Only references to cards are checked earlier,
//! while they are read.

mod tests;

use super::stop_row::{stop_row, Open, Stop};
use super::*;

/// Plays one game to its end. `Err` only if `ledger` failed: that ends the run.
/// Everything that goes wrong in the game itself is a class in the game row.
pub(super) fn play_game(
    base: &FrozenPlayPolicyV1,
    game: &Game,
    ledger: &mut LedgerSink<'_>,
) -> Result<Played, String> {
    play_watched(base, game, ledger, &mut |_, _| {})
}

/// Runs at the start of each stage that has a session, inside its catch. Only
/// tests pass one that does something.
type Probe<'a> = dyn FnMut(&'static str, &mut Live<'_, '_>) + 'a;

fn play_watched(
    base: &FrozenPlayPolicyV1,
    game: &Game,
    ledger: &mut LedgerSink<'_>,
    probe: &mut Probe<'_>,
) -> Result<Played, String> {
    let mut record = Record::new(game);
    let (mut draws, mut session) = (None, None);
    let stop = match play(base, &mut draws, &mut session, &mut record, ledger, probe) {
        Ok(()) => None,
        Err(Halt::Stop(stop)) => Some(stop),
        Err(Halt::Ledger(error)) => return Err(error),
    };
    Ok(record.finish(draws.as_ref(), session.as_ref(), stop))
}

/// What ends the loop, other than a natural ending.
enum Halt {
    Stop(Stop),
    Ledger(String),
}

impl From<Stop> for Halt {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

fn play(
    base: &FrozenPlayPolicyV1,
    draws: &mut Option<Draws>,
    session: &mut Option<FastActorSessionV1>,
    record: &mut Record<'_>,
    ledger: &mut LedgerSink<'_>,
    probe: &mut Probe<'_>,
) -> Result<(), Halt> {
    let episode = &record.game.episode;
    let draws = draws.insert(caught("configure", || Ok(Draws::new(base, episode.seed)))?);
    let decks = caught("configure", || {
        require_opening_feature_identity_v1(episode, &[Some(&draws.policy)])
            .and_then(|()| episode.configurations())
            .map_err(|error| Stop::new("refused_configuration", "configure", error))
    })?;
    let session = session.insert(caught("reset", || {
        episode_session_v1(episode, &decks)
            .map_err(|error| Stop::new("refused_session", "reset", error))
    })?);

    let live = Live {
        draws,
        session,
        record,
    };
    let mut stages = Stages { live, probe };
    stages.run("reset", |live| {
        live.record.opening = opening(live.session);
        live.record.read_opening(live.session);
        Ok(())
    })?;
    let mut response = stages.run("menu", |live| Ok(live.session.current_response()))?;
    stages.run("check", |live| {
        check("counters after the reset", counts(live.session), [0, 0])?;
        live.record.check_opening(false)?;
        match &response {
            FastActorResponseV1::Decision(_) => Ok(()),
            FastActorResponseV1::Terminal(ending) => live.record.check_ending(ending, [0, 0]),
        }
    })?;
    loop {
        response = match response {
            FastActorResponseV1::Decision(decision) => decide(&mut stages, ledger, decision)?,
            FastActorResponseV1::Terminal(ending) => {
                stages.run("terminal", |live| classify(&ending, live.record.rows > 0))?;
                return Ok(());
            }
        };
    }
}

/// Section 5.2 for one open decision, up to its ledger row. Returns the reply.
fn decide(
    stages: &mut Stages<'_, '_>,
    ledger: &mut LedgerSink<'_>,
    decision: FastActorDecisionV1,
) -> Result<FastActorResponseV1, Halt> {
    let width = decision.legal_action_count;
    let seat = usize::from(seat(decision.acting_player));
    stages.live.record.open = Open::new(&decision);
    stages.run("menu", |live| {
        live.record.open.read_menu(live.session)?;
        live.record.open.read_shown(live.session)?;
        live.record.read_opening(live.session);
        Ok(())
    })?;
    stages.run("check", |live| live.record.check_decision(&decision))?;

    let scored = stages.run("score", |live| {
        let policy = &mut live.draws.policy;
        let (choice, scores, _) =
            policy.select_with_training_tensor_offset_typed_v4(live.session, None)?;
        let digest = policy.last_observation_digest_v1();
        live.record.open.input_digest = json!(digest.map_err(SelectionErrorV1::Other)?);
        let pairs = policy.last_scored_pairing_v8();
        let pairs = pairs.map_err(SelectionErrorV1::Other)?.to_vec();
        live.record.scored = Some(Scored {
            choice,
            logit_bits: scores.logits.iter().map(|score| score.to_bits()).collect(),
            value_bits: scores.value.to_bits(),
            pairs,
        });
        Ok(())
    });
    let mut refusal = match scored {
        Err(stop) if stop.class == "panic" => return Err(stop.into()),
        scored => scored.err(),
    };
    // The policy does not tell its word, so a copy of its stream says it.
    let mut due = stages.live.record.due;
    let policy_word = due.policy[seat].next_u64();
    let checked = stages.run("check", |live| {
        // By section 5.3 this is a refusal and not a failed check.
        let scored = live.record.scored.as_ref();
        if scored.is_some_and(|scored| !scored.is_finite()) {
            refusal = Some(Stop::new("refusal_other", "score", "a score is not finite"));
        }
        let current = live.session.current_response();
        let open = FastActorResponseV1::Decision(decision);
        check("decision after scoring", current, open)?;
        live.record.check_score(width)?;
        let (unused, seen) = (live.record.due, live.draws.streams());
        let due = match refusal.as_ref().map(|stop| stop.class) {
            // An encoding error comes before the policy takes its word. Any
            // other refusal can come before or after that.
            Some("refusal_encoding") => unused,
            Some(_) if seen == unused => unused,
            _ => due,
        };
        check("streams after scoring", seen, due)?;
        live.record.due = due;
        Ok(())
    });
    if let Some(refusal) = refusal {
        return Err(unless_broken(refusal, checked).into());
    }
    checked?;

    let (uniform_word, choice) = stages.run("draw", |live| {
        let word = live.draws.uniform.next_u64();
        let choice = (word % u64::from(width)) as u32;
        live.record.open.drawn = Some(choice);
        Ok((word, choice))
    })?;
    due.uniform.next_u64();
    stages.run("check", |live| {
        check("streams after the draw", live.draws.streams(), due)?;
        live.record.due = due;
        Ok(())
    })?;

    stages.live.record.open.submitted = Some(choice);
    let stepped = stages.run("step", |live| {
        let (episode, step) = (decision.episode_id, decision.step);
        let reply = live.session.step(episode, step, choice);
        let reply = reply.map_err(|error| Stop::new("step_error", "step", err(error)))?;
        live.record.read_opening(live.session);
        Ok(reply)
    });
    let reply = match stepped {
        Err(stop) if stop.class == "step_error" => {
            let checked = stages.run("check", |live| live.record.check_step_error(live.session));
            return Err(unless_broken(stop, checked).into());
        }
        stepped => stepped?,
    };
    let [steps, physical] = stages.live.record.after;
    let last_part = decision.substep_index + 1 == decision.substep_count;
    let after = [steps + 1, physical + u64::from(last_part)];
    stages.run("check", |live| {
        check("counters after the step", counts(live.session), after)?;
        let current = live.session.current_response();
        check("response after the step", &current, &reply)?;
        live.record.check_reply(seat, &reply, after)
    })?;

    let record = &mut *stages.live.record;
    record.open.confirmed = Some(choice);
    record.after = after;
    record.part = if last_part {
        [0, 0]
    } else {
        [decision.substep_index + 1, decision.substep_count]
    };
    let scored = record.scored.take().expect("a score");
    let applied = record.open.applied(choice);
    let reply_kind = match reply {
        FastActorResponseV1::Decision(_) => "decision",
        FastActorResponseV1::Terminal(_) => "terminal",
    };
    let row = canonical(&json!({
        "index": record.game.index,
        "decision": record.open.decision,
        "menu": record.open.menu,
        "shown": record.open.shown,
        "pairs": scored.pairs,
        "input_digest": record.open.input_digest,
        "logit_bits": scored.logit_bits,
        "value_bits": scored.value_bits,
        "policy_word": policy_word,
        "policy_choice": scored.choice,
        "uniform_word": uniform_word,
        "choices": record.open.choices(),
        "source": applied["source"]["id"],
        "reply": reply_kind,
        "after": counters(after),
    }));
    if !applied["source"].is_null() {
        record.last[1] = applied.clone();
    }
    record.last[0] = applied;
    if record.rows > 0 {
        record.digest.update(b"\n");
    }
    record.digest.update(&row);
    record.rows += 1;
    ledger(&row).map_err(Halt::Ledger)?;
    Ok(reply)
}

/// The class of an ending. `Ok` is `natural`.
fn classify(ending: &RlSessionTerminalV1, after_choice: bool) -> Result<(), Stop> {
    let class = match ending.terminal_classification {
        _ if !after_choice => "terminal_before_menu",
        TerminalClassificationV1::Natural => return Ok(()),
        TerminalClassificationV1::Truncated => "terminal_limit",
        TerminalClassificationV1::Halted => "terminal_halted",
    };
    Err(Stop::new(class, "terminal", &ending.terminal_reason))
}

/// Runs a part of a stage. A panic in it is the stop.
fn caught<T>(stage: &'static str, run: impl FnOnce() -> Result<T, Stop>) -> Result<T, Stop> {
    catch_unwind(AssertUnwindSafe(run))
        .unwrap_or_else(|payload| Err(Stop::new("panic", stage, panic_message(&*payload))))
}

/// One of the program's own checks, section 5.4.
fn check<T: PartialEq + std::fmt::Debug>(what: &str, seen: T, due: T) -> Result<(), Stop> {
    if seen == due {
        return Ok(());
    }
    let error = format!("{what}: {seen:?}, not {due:?}");
    Err(Stop::new("broken_check", "check", error))
}

/// A failed check gives the class, even after a refusal or a step error. Its
/// text keeps the first one's class and error, so neither is hidden.
fn unless_broken(first: Stop, checked: Result<(), Stop>) -> Stop {
    let Err(mut stop) = checked else {
        return first;
    };
    stop.error = format!("{}; after {}: {}", stop.error, first.class, first.error);
    stop
}

/// A game with a session. A panic may leave the draws and the session half
/// changed.
struct Live<'a, 'g> {
    draws: &'a mut Draws,
    session: &'a mut FastActorSessionV1,
    record: &'a mut Record<'g>,
}

/// Runs the stages of that game, each under its own catch.
struct Stages<'a, 'g> {
    live: Live<'a, 'g>,
    probe: &'a mut Probe<'a>,
}

impl<'g> Stages<'_, 'g> {
    fn run<T>(
        &mut self,
        stage: &'static str,
        run: impl FnOnce(&mut Live<'_, 'g>) -> Result<T, Stop>,
    ) -> Result<T, Stop> {
        caught(stage, || {
            (self.probe)(stage, &mut self.live);
            run(&mut self.live)
        })
    }
}

/// Everything that draws: the policy holds the streams of both seats.
struct Draws {
    policy: FrozenPlayPolicyV1,
    uniform: SplitMix64,
}

impl Draws {
    fn new(base: &FrozenPlayPolicyV1, seed: u64) -> Self {
        let mut policy = base.fork_for_collection_v3().expect("a FlatV9 policy");
        policy.reset_sampling_v1(paired_policy_seeds_v1(seed));
        let uniform = Streams::start(seed).uniform;
        Self { policy, uniform }
    }

    fn streams(&self) -> Streams {
        let policy = self.policy.sampling_stream_snapshot_for_test_v1();
        Streams {
            uniform: self.uniform,
            policy: serde_json::from_slice(&policy).expect("two streams"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Streams {
    uniform: SplitMix64,
    policy: [SplitMix64; 2],
}

impl Streams {
    /// Section 5.1.
    fn start(seed: u64) -> Self {
        Self {
            uniform: SplitMix64::seed(seed ^ UNIFORM_STREAM),
            policy: paired_policy_seeds_v1(seed).map(SplitMix64::seed),
        }
    }

    fn row(&self, end: &Self) -> Value {
        let seat = |seat: usize| stream_row(self.policy[seat], end.policy[seat]);
        json!({"uniform": stream_row(self.uniform, end.uniform), "policy": [seat(0), seat(1)]})
    }
}

/// Each word adds the same odd number to the state, so two states tell how
/// many words lie between them. A panic cannot hide one that was taken.
fn stream_row(start: SplitMix64, end: SplitMix64) -> Value {
    const INVERSE: u64 = 0xf1de_83e1_9937_733d;
    const _: () = assert!(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(INVERSE) == 1);
    let state = |stream: SplitMix64| json!(stream)["state"].as_u64().expect("a state");
    let (start, end) = (state(start), state(end));
    json!({"start": start, "end": end, "draws": end.wrapping_sub(start).wrapping_mul(INVERSE)})
}

/// What scoring gave.
struct Scored {
    choice: u32,
    logit_bits: Vec<u32>,
    value_bits: u32,
    pairs: Vec<i64>,
}

impl Scored {
    fn is_finite(&self) -> bool {
        let mut bits = self.logit_bits.iter().chain([&self.value_bits]);
        bits.all(|&bits| f32::from_bits(bits).is_finite())
    }
}

/// What the game leaves, and what the checks need. It holds copies only, so a
/// panic cannot break it.
struct Record<'a> {
    game: &'a Game,
    /// Null until the reset gives a session.
    opening: Value,
    /// What `opening` must be.
    required: Value,
    /// The choices of each seat in the opening.
    pregame: [u64; 2],
    /// One menu was outside the opening.
    over: bool,
    /// The streams at the last check.
    due: Streams,
    /// The counters after the last confirmed choice.
    after: [u64; 2],
    /// The next `substep` and the `substeps` of an unfinished physical
    /// decision, else zeros.
    part: [u32; 2],
    rows: u64,
    digest: Sha256,
    /// The open decision, or the last one if its choice is confirmed.
    open: Open,
    /// Its score, until its choice is confirmed.
    scored: Option<Scored>,
    /// `last_applied` and `last_sourced`.
    last: [Value; 2],
}

impl<'a> Record<'a> {
    fn new(game: &'a Game) -> Self {
        Self {
            game,
            opening: Value::Null,
            required: required_opening(&game.episode),
            pregame: [0; 2],
            over: false,
            due: Streams::start(game.episode.seed),
            after: [0; 2],
            part: [0; 2],
            rows: 0,
            digest: Sha256::new(),
            open: Open::default(),
            scored: None,
            last: [json!({"state": "none"}), json!({"state": "none"})],
        }
    }

    /// Reads the opening's last two values again. The kernel tells whose turn
    /// is first only during that turn, so later the value stays as it was.
    fn read_opening(&mut self, session: &FastActorSessionV1) {
        let done = session.pauper_opening_record_v1();
        let pregame = done.map(|done| {
            let seats = done.seats.each_ref();
            seats.map(|seat| seat.exposed_pregame_decisions)
        });
        self.opening["pregame_decisions"] = json!(pregame);
        let history = session.game_state().flat_v9_history_v1.as_ref();
        if history.is_none_or(|history| history.turn_sequence < 2) {
            let active = history.and_then(|history| history.current_active);
            self.opening["first_turn"] = json!(active.map(PlayerSeatV1::from));
        }
    }

    /// The rule of section 7.4. Once the opening is over, its last two values
    /// fit its menus and the starting player. Before that they are null.
    fn check_opening(&mut self, over: bool) -> Result<(), Stop> {
        let starter = PlayerSeatV1::from(PlayerId(self.game.episode.starting_player));
        self.required["pregame_decisions"] = json!(over.then_some(self.pregame));
        self.required["first_turn"] = json!(over.then_some(starter));
        check("opening", &self.opening, &self.required)?;
        let silent = over && self.pregame.contains(&0);
        check("a seat made no choice in the opening", silent, false)
    }

    /// An open decision, before it is scored.
    fn check_decision(&mut self, decision: &FastActorDecisionV1) -> Result<(), Stop> {
        let [steps, physical] = self.after;
        let [substep, mut substeps] = self.part;
        if substeps == 0 {
            // The first part says how many there are, at least itself.
            substeps = decision.substep_count.max(1);
        }
        let seen = [
            decision.step,
            decision.environment_revision,
            decision.physical_decision_id,
            decision.substep_index.into(),
            decision.substep_count.into(),
        ];
        let due = [steps, steps, physical, substep.into(), substeps.into()];
        check("numbers of the decision", seen, due)?;

        // Section 7.1: the session opens no decision at the first limit, and no
        // group of substeps that would pass the second one.
        let limit = self.game.episode.max_physical_decisions;
        let what = format!("physical decision {physical} is below the limit {limit}");
        check(&what, physical < limit, true)?;
        let limit = self.game.episode.max_policy_steps;
        let end = steps + u64::from(substeps - substep);
        let what = format!("the {end} steps to the end of this group are within the limit {limit}");
        check(&what, end <= limit, true)?;

        let width = decision.legal_action_count;
        check("menu length", self.open.width(), Some(width as usize))?;
        check("the menu has an action", width > 0, true)?;
        check("the shown menu fits", self.open.shown_fits(), true)?;

        let inside = self.open.in_opening();
        let late = inside && self.over;
        check("a menu of the opening comes after it", late, false)?;
        self.over = !inside;
        self.check_opening(self.over)
    }

    /// The result of scoring, if there is one.
    fn check_score(&self, width: u32) -> Result<(), Stop> {
        let Some(scored) = &self.scored else {
            return Ok(());
        };
        check("number of scores", scored.logit_bits.len(), width as usize)?;
        let what = format!("the policy's choice {} is below {width}", scored.choice);
        check(&what, scored.choice < width, true)?;
        check("length of pairs modulo 2", scored.pairs.len() % 2, 0)
    }

    /// The reply to the submitted choice of `seat`, which counts as the next
    /// ledger row here. That choice may have ended the opening, and a natural
    /// ending needs an opening that is over.
    fn check_reply(
        &mut self,
        seat: usize,
        reply: &FastActorResponseV1,
        after: [u64; 2],
    ) -> Result<(), Stop> {
        self.pregame[seat] += u64::from(!self.over);
        // If only one of the two values is null, this fails either way.
        let mut over = self.over || !self.opening["pregame_decisions"].is_null();
        if let FastActorResponseV1::Terminal(ending) = reply {
            self.check_ending(ending, after)?;
            let class = ending.terminal_classification;
            // Inside a group, a choice leaves the counter of physical decisions alone.
            let inside = class == TerminalClassificationV1::Truncated && after[1] == self.after[1];
            check("a limit ends the game inside a group", inside, false)?;
            over |= class == TerminalClassificationV1::Natural;
        }
        self.check_opening(over)
    }

    /// The session after a step error: the refused choice changed nothing, or
    /// it halted the game.
    fn check_step_error(&mut self, session: &FastActorSessionV1) -> Result<(), Stop> {
        check("counters after the step error", counts(session), self.after)?;
        let before = self.opening.clone();
        self.read_opening(session);
        check("opening after the step error", &self.opening, &before)?;
        self.check_halted(&session.current_response())
    }

    fn check_halted(&self, response: &FastActorResponseV1) -> Result<(), Stop> {
        let FastActorResponseV1::Terminal(ending) = response else {
            return Ok(());
        };
        let halted = TerminalClassificationV1::Halted;
        let seen = ending.terminal_classification;
        check("ending after the step error", seen, halted)?;
        self.check_ending(ending, self.after)
    }

    /// Every rule of section 7.1 for an ending. `after` holds the counters
    /// that belong to it.
    fn check_ending(&self, ending: &RlSessionTerminalV1, after: [u64; 2]) -> Result<(), Stop> {
        let seen = [ending.policy_step_count, ending.physical_decision_count];
        check("counters of the ending", seen, after)?;
        let [steps, physical] = after;
        let max_steps = self.game.episode.max_policy_steps;
        let max_physical = self.game.episode.max_physical_decisions;
        let reason = ending.terminal_reason.as_str();
        let starts = |texts: [&str; 2]| texts.iter().any(|text| reason.starts_with(text));
        let limited = starts(["physical_decision_cap_reached:", "policy_step_cap_reached:"]);
        let halted = starts(["engine_halted:", "fail_closed:"]);
        let (code, fits) = match ending.terminal_classification {
            TerminalClassificationV1::Natural => {
                (TerminalSafeCodeV2::NaturalGameOver, !limited && !halted)
            }
            TerminalClassificationV1::Truncated => {
                let at_physical = physical == max_physical
                    && reason == format!("physical_decision_cap_reached:{max_physical}");
                let at_steps =
                    steps <= max_steps && reason == format!("policy_step_cap_reached:{max_steps}");
                (TerminalSafeCodeV2::DecisionCap, at_physical || at_steps)
            }
            TerminalClassificationV1::Halted => (TerminalSafeCodeV2::FailClosed, halted),
        };
        check("code of the ending", ending.terminal_code, code)?;
        let what = format!("the reason {reason:?} at {after:?} fits the ending");
        check(&what, fits, true)?;
        let result_fits = terminal_tuple_is_valid_v1(
            ending.terminal_outcome,
            ending.terminal_classification,
            ending.winner,
            ending.terminal_reward,
        );
        check("the result fits the ending", result_fits, true)
    }

    /// Makes the rows. Each live part is read once more, under its own catch.
    fn finish(
        self,
        draws: Option<&Draws>,
        session: Option<&FastActorSessionV1>,
        stop: Option<Stop>,
    ) -> Played {
        let ending = session.and_then(|session| caught("terminal", || Ok(ending(session))).ok());
        let streams = draws.and_then(|draws| caught("check", || Ok(draws.streams())).ok());
        let Game { index, episode } = self.game;
        let game = json!({
            "index": index,
            "seed": episode.seed,
            "class": stop.as_ref().map_or("natural", |stop| stop.class),
            "counters": counters(self.after),
            "episode": episode.id,
            "starting_player": episode.starting_player,
            "ending": ending,
            "opening": self.opening,
            "streams": Streams::start(episode.seed).row(&streams.unwrap_or(self.due)),
            "ledger_rows": self.rows,
            "ledger_sha256": hex(&self.digest.finalize()),
        });
        let stop = stop.map(|stop| stop_row(&stop, &game, self.open, self.last));
        Played { game, stop }
    }
}

/// The session's counters: policy steps and physical decisions.
fn counts(session: &FastActorSessionV1) -> [u64; 2] {
    [
        session.policy_step_count(),
        session.physical_decision_count(),
    ]
}

fn counters([policy_steps, physical_decisions]: [u64; 2]) -> Value {
    json!({"policy_steps": policy_steps, "physical_decisions": physical_decisions})
}

/// The session's ending, or null.
fn ending(session: &FastActorSessionV1) -> Value {
    let FastActorResponseV1::Terminal(ending) = session.current_response() else {
        return Value::Null;
    };
    json!({
        "classification": ending.terminal_classification,
        "outcome": ending.terminal_outcome,
        "code": ending.terminal_code,
        "winner": ending.winner,
        "reward": ending.terminal_reward,
        "reason": ending.terminal_reason,
    })
}

/// `opening` as the session shows it right after the reset, but for its last
/// two values.
fn opening(session: &FastActorSessionV1) -> Value {
    let state = session.game_state();
    let libraries = state.players.each_ref().map(|player| {
        let cards = player.hand.iter().chain(&player.library);
        let ids = cards.map(|&card| state.objects.get(card).card_def);
        ids.collect::<Vec<_>>()
    });
    json!({
        "cube_actions": session.is_cube_v1(),
        "hand_knowledge_by_name_v2": state.hand_knowledge_by_name_v2,
        "hand_departures_by_name_v1": state.hand_departures_by_name_v1,
        "mulligan_modes": session.pauper_london_modes_v1(),
        "library_sha256": sha(&canonical(&json!(libraries))),
        "pregame_decisions": null,
        "first_turn": null,
    })
}

/// What those values must be. The library order is written out from section 4,
/// because the kernel's own shuffle would always agree with itself.
fn required_opening(episode: &ExpandedEpisodeV1) -> Value {
    let mut words = SplitMix64::seed(episode.seed);
    let libraries = episode.selected.each_ref().map(|deck| {
        let mut cards = deck.mainboard.clone();
        for i in (1..cards.len()).rev() {
            cards.swap(i, (words.next_u64() % (i as u64 + 1)) as usize);
        }
        cards
    });
    json!({
        "cube_actions": true,
        "hand_knowledge_by_name_v2": true,
        "hand_departures_by_name_v1": false,
        "mulligan_modes": ["learned", "learned"],
        "library_sha256": sha(&canonical(&json!(libraries))),
    })
}
