//! One game: choose at random, confirm, record.
//!
//! `play_game(base, game, ledger)` is the only entry. What the live parts show
//! goes into a `Record` at once, so a panic cannot take it away again.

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
    play_watched(base, game, ledger, &mut |_, _, _| {})
}

/// Runs at the start of each stage that has a session, inside its catch. Only
/// tests pass one that does something.
type Probe<'a> = dyn FnMut(&'static str, &mut Draws, &mut FastActorSessionV1) + 'a;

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
    record.opening = caught("reset", || Ok(opening(session)))?;

    let mut live = Live {
        draws,
        session,
        probe,
    };
    let mut response = live.stage("menu", |_, session| Ok(session.current_response()))?;
    loop {
        match response {
            FastActorResponseV1::Decision(decision) => {
                response = decide(&mut live, record, ledger, decision)?;
            }
            FastActorResponseV1::Terminal(ending) => {
                live.stage("check", |_, session| record.check_opening(session))?;
                live.stage("terminal", |_, _| classify(&ending, record.rows > 0))?;
                return Ok(());
            }
        }
    }
}

/// Section 5.2 for one open decision, up to its ledger row. Returns the reply.
fn decide(
    live: &mut Live<'_>,
    record: &mut Record<'_>,
    ledger: &mut LedgerSink<'_>,
    decision: FastActorDecisionV1,
) -> Result<FastActorResponseV1, Halt> {
    let width = decision.legal_action_count;
    let seat = usize::from(seat(decision.acting_player));
    record.open = Open::new(&decision);
    live.stage("menu", |_, session| {
        record.open.read_menu(session);
        record.open.read_shown(session);
        Ok(())
    })?;
    live.stage("check", |_, session| {
        record.check_opening(session)?;
        check("menu length", record.open.width(), Some(width as usize))?;
        check("the menu has an action", width > 0, true)
    })?;

    let (policy_choice, logit_bits, value_bits, pairs) =
        live.stage("score", |draws, session| {
            let policy = &mut draws.policy;
            let (choice, scores, _) =
                policy.select_with_training_tensor_offset_typed_v4(session, None)?;
            let digest = policy.last_observation_digest_v1();
            record.open.input_digest = json!(digest.map_err(SelectionErrorV1::Other)?);
            let pairs = policy.last_scored_pairing_v8();
            let pairs = pairs.map_err(SelectionErrorV1::Other)?.to_vec();
            let mut numbers = scores.logits.iter().chain([&scores.value]);
            if !numbers.all(|number| number.is_finite()) {
                return Err(Stop::new("refusal_other", "score", "a score is not finite"));
            }
            let logit_bits: Vec<u32> = scores.logits.iter().map(|score| score.to_bits()).collect();
            Ok((choice, logit_bits, scores.value.to_bits(), pairs))
        })?;
    // The policy does not tell its word, so a copy of its stream says it.
    let mut due = record.due;
    let policy_word = due.policy[seat].next_u64();
    live.stage("check", |draws, session| {
        let open = FastActorResponseV1::Decision(decision);
        check("decision after scoring", session.current_response(), open)?;
        check("number of scores", logit_bits.len(), width as usize)?;
        check("streams after scoring", draws.streams(), due)
    })?;
    record.due = due;

    let (uniform_word, choice) = live.stage("draw", |draws, _| {
        let word = draws.uniform.next_u64();
        let choice = (word % u64::from(width)) as u32;
        record.open.drawn = Some(choice);
        Ok((word, choice))
    })?;
    due.uniform.next_u64();
    live.stage("check", |draws, _| {
        check("streams after the draw", draws.streams(), due)
    })?;
    record.due = due;

    record.open.submitted = Some(choice);
    let reply = live.stage("step", |_, session| {
        session
            .step(decision.episode_id, decision.step, choice)
            .map_err(|error| Stop::new("step_error", "step", err(error)))
    })?;
    let [steps, physical] = record.after;
    let last_part = decision.substep_index + 1 == decision.substep_count;
    let next = [steps + 1, physical + u64::from(last_part)];
    let after = live.stage("check", |_, session| {
        let after = [
            session.policy_step_count(),
            session.physical_decision_count(),
        ];
        check("counters after the step", after, next)?;
        check(
            "response after the step",
            &session.current_response(),
            &reply,
        )?;
        if let FastActorResponseV1::Terminal(ending) = &reply {
            let ending = [ending.policy_step_count, ending.physical_decision_count];
            check("counters of the ending", ending, after)?;
        }
        Ok(after)
    })?;

    record.open.confirmed = Some(choice);
    record.after = after;
    record.answered[seat] += 1;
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
        "pairs": pairs,
        "input_digest": record.open.input_digest,
        "logit_bits": logit_bits,
        "value_bits": value_bits,
        "policy_word": policy_word,
        "policy_choice": policy_choice,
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

/// A game with a session. A panic may leave any part of it half changed.
struct Live<'a> {
    draws: &'a mut Draws,
    session: &'a mut FastActorSessionV1,
    probe: &'a mut Probe<'a>,
}

impl Live<'_> {
    fn stage<T>(
        &mut self,
        name: &'static str,
        run: impl FnOnce(&mut Draws, &mut FastActorSessionV1) -> Result<T, Stop>,
    ) -> Result<T, Stop> {
        caught(name, || {
            (self.probe)(name, self.draws, self.session);
            run(self.draws, self.session)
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

/// What the game leaves. It holds copies only, so a panic cannot break it.
struct Record<'a> {
    game: &'a Game,
    /// Null until the reset gives a session.
    opening: Value,
    /// What `opening` must be.
    required: Value,
    /// The confirmed choices of each seat.
    answered: [u64; 2],
    /// The streams at the last check.
    due: Streams,
    /// The counters after the last confirmed choice.
    after: [u64; 2],
    rows: u64,
    digest: Sha256,
    /// The open decision, or the last one if its choice is confirmed.
    open: Open,
    /// `last_applied` and `last_sourced`.
    last: [Value; 2],
}

impl<'a> Record<'a> {
    fn new(game: &'a Game) -> Self {
        Self {
            game,
            opening: Value::Null,
            required: required_opening(&game.episode),
            answered: [0; 2],
            due: Streams::start(game.episode.seed),
            after: [0; 2],
            rows: 0,
            digest: Sha256::new(),
            open: Open::default(),
            last: [json!({"state": "none"}), json!({"state": "none"})],
        }
    }

    /// Checks `opening`, whose last two values wait for the opening's end.
    fn check_opening(&mut self, session: &FastActorSessionV1) -> Result<(), Stop> {
        if self.opening["pregame_decisions"].is_null() {
            if let Some(done) = session.pauper_opening_record_v1() {
                let history = session.game_state().flat_v9_history_v1.as_ref();
                let first_turn = history
                    .filter(|history| history.turn_sequence == 1)
                    .and_then(|history| history.current_active)
                    .map(PlayerSeatV1::from);
                let pregame = done.seats.each_ref();
                let pregame = pregame.map(|seat| seat.exposed_pregame_decisions);
                self.opening["pregame_decisions"] = json!(pregame);
                self.opening["first_turn"] = json!(first_turn);
                self.required["pregame_decisions"] = json!(self.answered);
                let starter = PlayerId(self.game.episode.starting_player);
                self.required["first_turn"] = json!(PlayerSeatV1::from(starter));
            }
        }
        check("opening", &self.opening, &self.required)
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

/// `opening` as the session shows it right after the reset.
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

/// What it must be. The library order is written out from section 4, because
/// the kernel's own shuffle would always agree with itself.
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
        "pregame_decisions": null,
        "first_turn": null,
    })
}
