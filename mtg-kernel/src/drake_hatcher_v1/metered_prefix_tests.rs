//! The metered checked prefix of Drake custody validation (T17 round-10
//! decisions, items 1 to 3). Each game state carries its own metered prefix:
//! a complete, uncrossed metered validation of that copy publishes it, and a
//! later metered validation of the copy skips only the replays of the
//! enclosing rows it proved. Nothing another copy, an unmetered validation,
//! an observation frame or this process remembers changes what a metered
//! validation replays or charges.
use super::custody::{self, metered_probes_v1, JournalV1};
use crate::engine::{self, Decision};
use crate::event::CommittedEvent;
use crate::event_history_v1::{MeteredPrefixV1, StepBudgetV1};
use crate::ids::PlayerId;
use crate::limited_match_v1::{
    deal_pair_v1, play_game_observed_v1, DeckFileV1, GameLimitsV1, GameOutcomeV1, PolicySpecV1,
    RulesAdmissionV1, SessionKindV1,
};
use crate::state::GameState;
use crate::step_bound_v1::{
    steps_since_decision_v1, sweep_v1, take_driver_counts_v1, validate_metered_v1,
    validate_with_meter_v1, with_bound_v1, without_validation_frames_v1, DeferCrossingV1 as _,
    StopV1,
};
use std::sync::OnceLock;

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../data/limited/draftzero_sample_v1"
);
const RULES_ONLY_ALL: SessionKindV1 = SessionKindV1::RulesOnly(RulesAdmissionV1::AllExecutable);

fn split_decks(split: &str) -> Vec<(String, Vec<u16>)> {
    let pool = std::fs::read_to_string(format!("{SAMPLE}/pool.tsv")).unwrap();
    let mut lines = pool.lines();
    assert!(lines.next().unwrap().starts_with("deck\tsplit"));
    lines
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let mut columns = line.split('\t');
            let deck = columns.next().unwrap_or("");
            if columns.next().unwrap_or("") != split {
                return None;
            }
            let text = std::fs::read_to_string(format!("{SAMPLE}/decks/{deck}.json")).ok()?;
            let file: DeckFileV1 = serde_json::from_str(&text).ok()?;
            Some((deck.to_string(), file.resolve_for(RULES_ONLY_ALL).ok()?))
        })
        .collect()
}

/// Recorded train pair 29 (Drake Hatcher cast at decision 581, 948
/// decisions), played with `framed` metered validations or without frames,
/// showing `observe` the state at reset and after every decision.
fn play_pair_29(framed: bool, observe: &mut dyn FnMut(&GameState)) {
    let decks = split_decks("train");
    let (indices, env_seed, starting) = deal_pair_v1(1, 29, decks.len()).unwrap();
    assert_eq!(
        indices.map(|i| decks[i].0.as_str()),
        ["FDN_top_02819_WU", "FDN_top_21341_WU"]
    );
    let limits = GameLimitsV1 {
        max_turns: 100,
        max_decisions: 6000,
        full_validation: false,
        session: RULES_ONLY_ALL,
    };
    let random = PolicySpecV1::Random;
    let mut run = || {
        play_game_observed_v1(
            indices.map(|i| decks[i].1.as_slice()),
            [&random, &random],
            [None, None],
            env_seed,
            starting,
            limits,
            &mut |session| observe(session.game_state()),
        )
    };
    let result = if framed {
        run()
    } else {
        without_validation_frames_v1(run)
    };
    assert_eq!(
        (result.outcome, result.decisions),
        (GameOutcomeV1::Winner(PlayerId::P0), 948)
    );
}

fn rows(state: &GameState) -> u64 {
    state.engine.drake_ledger_v1.issued
}

/// States of pair 29 (played without frames, so each carries a cold metered
/// prefix) at the first decision with at least 12 and 40 journal rows.
/// Tests clone them and never validate the shared copies themselves.
fn samples() -> &'static [GameState; 2] {
    static SAMPLES: OnceLock<[GameState; 2]> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let (mut twelve, mut forty) = (None, None);
        play_pair_29(false, &mut |state| {
            if twelve.is_none() && rows(state) >= 12 {
                twelve = Some(state.clone());
            }
            if forty.is_none() && rows(state) >= 40 {
                forty = Some(state.clone());
            }
        });
        [twelve.unwrap(), forty.unwrap()]
    })
}

/// A copy of a sample with an empty step budget.
fn copy(state: &GameState) -> GameState {
    let mut copy = state.clone();
    copy.engine.event_history.take_step_budget_v1();
    copy
}

fn enclosing(state: &GameState) -> Vec<u64> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(custody::journal)
        .filter(|row| matches!(row.value, JournalV1::Enclosing { .. }))
        .map(|row| row.index)
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum VerdictV1 {
    Accepted,
    Refused(String),
    Crossed,
}

/// One metered validation of `state`, as a driver's preflight runs it: its
/// verdict, its charge and what it did.
fn metered(state: &mut GameState) -> (VerdictV1, u64, metered_probes_v1::ProbesV1) {
    metered_probes_v1::take();
    let before = steps_since_decision_v1(state);
    let verdict = match validate_metered_v1(state, custody::validate) {
        Ok(()) => VerdictV1::Accepted,
        Err(StopV1::Refused(refusal)) => VerdictV1::Refused(refusal),
        Err(StopV1::Crossed(_)) => VerdictV1::Crossed,
    };
    let charge = steps_since_decision_v1(state) - before;
    (verdict, charge, metered_probes_v1::take())
}

fn prefix(state: &GameState) -> MeteredPrefixV1 {
    state.engine.event_history.metered_prefix_v1()
}

fn published(state: &GameState) -> MeteredPrefixV1 {
    let len = state.engine.event_history.len();
    MeteredPrefixV1 {
        covered: len,
        collection_from: len,
    }
}

/// The (row, charge) list of a validation whose every replay passed on its
/// first attempt: exactly one attempt per replayed row.
fn single_attempts(probes: &metered_probes_v1::ProbesV1) -> Vec<(u64, u64)> {
    assert_eq!(
        probes
            .replay_charges
            .iter()
            .map(|&(index, _)| index)
            .collect::<Vec<_>>(),
        probes.replayed,
        "one attempt per replayed row"
    );
    probes.replay_charges.clone()
}

/// The total of `charges` (row, charge) over the rows at or after history
/// position `from`.
fn charged_from(charges: &[(u64, u64)], from: usize) -> u64 {
    charges
        .iter()
        .filter(|&&(index, _)| index >= from as u64)
        .map(|&(_, charge)| charge)
        .sum()
}

/// Plays `state` on with seeded answers until its journal grows, then to
/// the next decision. Without frames no metered prefix is published, so the
/// rows it appends are an unchecked suffix.
fn play_on(state: &mut GameState, framed: bool) {
    let start = rows(state);
    let mut run = || {
        let mut decision = engine::advance_until_decision(state);
        for interval in 0..400 {
            if rows(state) > start {
                return;
            }
            let action = sweep_v1::answer(state, &decision, 7, interval)
                .unwrap_or_else(|| panic!("no seeded answer to {decision:?}"));
            engine::step(state, action).unwrap();
            decision = engine::advance_until_decision(state);
            assert!(
                !matches!(
                    decision,
                    Decision::GameOver { .. } | Decision::Halted { .. }
                ),
                "{decision:?}"
            );
        }
        panic!("the journal did not grow");
    };
    if framed {
        run();
    } else {
        without_validation_frames_v1(run);
    }
    state.engine.event_history.take_step_budget_v1();
}

/// Items 1 and 2: a cold copy (here restored from bytes) replays every
/// enclosing row once and publishes through the history's end; two fresh
/// restores of the same bytes charge identically; an unchanged warm copy
/// replays nothing and still runs the nested-receipt scan; an unmetered
/// warm-up gives no metered saving.
#[test]
fn metered_prefix_recovery_warm_validation_and_unmetered_warm_up() {
    let sample = &samples()[1];
    let bytes = serde_json::to_vec(sample).unwrap();
    let restore = || -> GameState { serde_json::from_slice(&bytes).unwrap() };
    let (mut first, mut second) = (restore(), restore());
    assert_eq!(prefix(&first), MeteredPrefixV1::default(), "restored cold");
    let recovered = metered(&mut first);
    assert_eq!(recovered.0, VerdictV1::Accepted);
    assert_eq!(
        recovered.2.replayed,
        enclosing(sample),
        "the whole family once"
    );
    assert!(recovered.1 > 0);
    assert_eq!(recovered.2.nested_scans, 1);
    assert_eq!(prefix(&first), published(&first));
    assert_eq!(
        metered(&mut second),
        recovered,
        "two restores charge identically"
    );
    // Warm: nothing to replay; every other check runs.
    let mut warm = copy(&first);
    let again = metered(&mut warm);
    assert_eq!(again.0, VerdictV1::Accepted);
    assert!(again.2.replayed.is_empty(), "{:?}", again.2.replayed);
    assert_eq!(again.1, 0);
    assert_eq!(again.2.nested_scans, 1);
    // An unmetered warm-up writes no metered prefix and saves nothing.
    let mut warmed_unmetered = copy(sample);
    custody::validate(&warmed_unmetered).unwrap();
    assert_eq!(prefix(&warmed_unmetered), MeteredPrefixV1::default());
    let mut cold = copy(sample);
    assert_eq!(metered(&mut warmed_unmetered), metered(&mut cold));
}

/// Item 1, fork and replayed rows: a clone continues from its original's
/// position at the fork and charges the same whether or not the other copy
/// validated further; a sibling's advance and drop leave the original's
/// prefix alone; a covered edit keeps the proof only before the edited
/// position, and a later validation replays the rows from there on, each at
/// the charge the cold validation measured for it. The same edit of the last
/// row through `last_mut` keeps exactly the proof the indexed edit keeps.
#[test]
fn metered_prefix_fork_parity_sibling_advance_and_covered_edit() {
    let mut original = copy(&samples()[0]);
    // The cold validation replays every enclosing row once: each row's own
    // charge, for the edits below.
    let cold = metered(&mut original);
    assert_eq!(cold.0, VerdictV1::Accepted);
    let charges = single_attempts(&cold.2);
    let at_fork = copy(&original);
    let covered = prefix(&at_fork).covered;
    // The original moves on: its journal grows and it validates again.
    let mut sibling = copy(&at_fork);
    play_on(&mut original, false);
    assert!(original.engine.event_history.len() > covered);
    let moved_on = metered(&mut original);
    assert_eq!(moved_on.0, VerdictV1::Accepted);
    let new_rows = enclosing(&original)
        .into_iter()
        .filter(|&index| index >= covered as u64)
        .collect::<Vec<_>>();
    assert_eq!(
        moved_on.2.replayed, new_rows,
        "only rows past the fork's proof"
    );
    assert_eq!(prefix(&original), published(&original));
    // The sibling charges exactly what a fresh copy of the fork charges.
    let mut reference = copy(&at_fork);
    let sibling_run = metered(&mut sibling);
    assert_eq!(sibling_run, metered(&mut reference));
    assert!(sibling_run.2.replayed.is_empty());
    // The sibling advances on its own and is dropped: the original's own
    // prefix and its next validation are untouched.
    let mut sibling = copy(&at_fork);
    play_on(&mut sibling, false);
    let sibling_rows = enclosing(&sibling)
        .into_iter()
        .filter(|&index| index >= covered as u64)
        .collect::<Vec<_>>();
    assert_eq!(metered(&mut sibling).2.replayed, sibling_rows);
    drop(sibling);
    let before = prefix(&original);
    let repeated = metered(&mut copy(&original));
    assert!(
        repeated.2.replayed.is_empty(),
        "repeated unchanged validation"
    );
    assert_eq!(prefix(&original), before);
    // A covered edit: an event rewritten in place (to its own value) at an
    // enclosing row's position keeps proof only for rows strictly before it.
    let rows = enclosing(&at_fork);
    let edited_at = rows[rows.len() / 2] as usize;
    let mut edited = copy(&at_fork);
    let same = edited.engine.event_history[edited_at].clone();
    *edited.engine.event_history.get_mut(edited_at).unwrap() = same;
    assert_eq!(
        prefix(&edited),
        MeteredPrefixV1 {
            covered: edited_at,
            collection_from: 0,
        }
    );
    let after_edit = metered(&mut edited);
    assert_eq!(after_edit.0, VerdictV1::Accepted);
    assert_eq!(
        after_edit.2.replayed,
        rows.iter()
            .copied()
            .filter(|&index| index >= edited_at as u64)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        after_edit.1,
        charged_from(&charges, edited_at),
        "the replayed rows, each at its own charge"
    );
    assert_eq!(prefix(&edited), published(&edited));
    // The same covered edit of the last row on the fully proved fork,
    // through `last_mut` and through the index: both keep exactly the proof
    // of every earlier row, with collection restarting at zero, and a later
    // validation replays and is charged the same after either.
    assert_eq!(prefix(&at_fork), published(&at_fork), "fully proved");
    let last = at_fork.engine.event_history.len() - 1;
    let mut by_index = copy(&at_fork);
    let same = by_index.engine.event_history[last].clone();
    *by_index.engine.event_history.get_mut(last).unwrap() = same;
    let mut by_last = copy(&at_fork);
    let same = by_last.engine.event_history.last().unwrap().clone();
    *by_last.engine.event_history.last_mut().unwrap() = same;
    let kept = MeteredPrefixV1 {
        covered: last,
        collection_from: 0,
    };
    assert_eq!(prefix(&by_index), kept, "indexed edit of the last row");
    assert_eq!(prefix(&by_last), kept, "last_mut edit of the last row");
    let by_index_run = metered(&mut by_index);
    assert_eq!(by_index_run.0, VerdictV1::Accepted);
    assert_eq!(
        by_index_run.2.replayed,
        rows.iter()
            .copied()
            .filter(|&index| index >= last as u64)
            .collect::<Vec<_>>()
    );
    assert_eq!(by_index_run.1, charged_from(&charges, last));
    assert_eq!(
        metered(&mut by_last),
        by_index_run,
        "the same replays and charge after either edit"
    );
    assert_eq!(prefix(&by_last), published(&by_last));
}

/// Item 1, frame identity: the nested-receipt scan, and every replay and
/// charge, are the same under an absent observation frame, a primed frame
/// on the validated state's own address, and a foreign frame.
#[test]
fn metered_validation_is_the_same_under_matching_foreign_and_absent_frames() {
    let sample = &samples()[0];
    let run = |frame: &str| {
        let world = copy(sample);
        let other = copy(&samples()[1]);
        let mut meter = StepBudgetV1::default();
        metered_probes_v1::take();
        let verdict = match frame {
            "absent" => validate_with_meter_v1(&world, &mut meter, custody::validate),
            "matching" => custody::with_observation_replay_keys(&world, |state| {
                // An unmetered validation first marks the frame's own state.
                custody::validate(state).unwrap();
                metered_probes_v1::take();
                validate_with_meter_v1(state, &mut meter, custody::validate)
            }),
            "foreign" => custody::with_observation_replay_keys(&other, |_| {
                validate_with_meter_v1(&world, &mut meter, custody::validate)
            }),
            _ => unreachable!(),
        };
        (verdict, meter.steps, metered_probes_v1::take())
    };
    let absent = run("absent");
    assert_eq!(absent.0, Ok(()));
    assert_eq!(absent.2.nested_scans, 1);
    assert_eq!(run("matching"), absent);
    assert_eq!(run("foreign"), absent);
}

/// One alteration of a recorded world, with whether the world had what it alters.
type Alteration = (&'static str, Box<dyn Fn(&mut GameState) -> bool>);

/// Item 1, verdicts: warm validation and full validation agree on altered
/// live state and on altered backward relations, and a covered edit of the
/// covering enclosure gets the full validation's relation verdict. The warm
/// side uses its own prefix: of the rows the full validation replays, it
/// replays exactly those its prefix leaves uncovered, at the charges the full
/// validation measured for them. The states are recorded pair 29 (many
/// enclosing rows, no capture) and, for each seat, a short Drake game right
/// after its combat damage (the capture's trigger held) and one advance later
/// (the trigger on the stack). Each alteration runs where the state has what
/// it alters, and each must apply, and be refused, at least once.
#[test]
fn warm_and_full_metered_validations_agree_on_altered_states() {
    use super::tests::{cast, damage_three};
    let mut states = vec![("pair 29", samples()[1].clone())];
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, drake) = cast(actor);
        damage_three(&mut state, drake, actor);
        states.push(("held capture", state.clone()));
        let _ = engine::advance_until_decision(&mut state);
        states.push(("published capture", state));
    }
    // Each alteration reports whether the state had what it alters.
    let alterations: Vec<Alteration> = vec![
        ("unaltered", Box::new(|_: &mut GameState| true)),
        (
            "ledger",
            Box::new(|s: &mut GameState| {
                s.engine.drake_ledger_v1.issued += 1;
                true
            }),
        ),
        (
            "stack top doubled",
            Box::new(|s: &mut GameState| {
                let Some(top) = s.stack.last().cloned() else {
                    return false;
                };
                s.stack.push(top);
                true
            }),
        ),
        (
            "held triggers cleared",
            Box::new(|s: &mut GameState| {
                let held = !s.engine.pending_triggers.is_empty();
                s.engine.pending_triggers.clear();
                held
            }),
        ),
        (
            "collection appended again",
            Box::new(|s: &mut GameState| {
                let Some(mut row) = s
                    .engine
                    .event_history
                    .iter()
                    .filter_map(custody::journal)
                    .find(|row| matches!(row.value, JournalV1::Collected { .. }))
                    .cloned()
                else {
                    return false;
                };
                row.index = s.engine.event_history.len() as u64;
                s.engine
                    .event_history
                    .push(CommittedEvent::DrakeJournalV1 {
                        record: std::sync::Arc::new(row),
                    })
                    .defer_crossing_v1();
                s.engine.drake_ledger_v1.issued += 1;
                true
            }),
        ),
        (
            "covering enclosure narrowed",
            Box::new(|s: &mut GameState| {
                // The first publication covered by an enclosing row loses it:
                // the row's start moves past the publication.
                let journal = s
                    .engine
                    .event_history
                    .iter()
                    .filter_map(custody::journal)
                    .cloned()
                    .collect::<Vec<_>>();
                let Some((enclosure, publication)) = journal.iter().find_map(|row| {
                    let JournalV1::Enclosing { start, .. } = row.value else {
                        return None;
                    };
                    journal
                        .iter()
                        .find(|other| {
                            matches!(other.value, JournalV1::Published { .. })
                                && start <= other.index
                                && other.index < row.index
                        })
                        .map(|published| (row.index, published.index))
                }) else {
                    return false;
                };
                let CommittedEvent::DrakeJournalV1 { record } =
                    s.engine.event_history.get_mut(enclosure as usize).unwrap()
                else {
                    unreachable!();
                };
                if let JournalV1::Enclosing { start, .. } =
                    &mut std::sync::Arc::make_mut(record).value
                {
                    *start = publication + 1;
                }
                true
            }),
        ),
        (
            "covering enclosure removed",
            Box::new(|s: &mut GameState| {
                let Some(at) = s.engine.event_history.iter().position(|event| {
                    custody::journal(event)
                        .is_some_and(|row| matches!(row.value, JournalV1::Enclosing { .. }))
                }) else {
                    return false;
                };
                s.engine.event_history.remove(at);
                true
            }),
        ),
    ];
    let mut applied = vec![0usize; alterations.len()];
    let mut refused = vec![0usize; alterations.len()];
    let mut skipped = 0;
    for (label, state) in &states {
        // The full side validates a cold copy restored from bytes; the warm
        // side a copy whose own prefix proves the whole history.
        let bytes = serde_json::to_vec(state).unwrap();
        let mut warm = copy(state);
        assert_eq!(metered(&mut warm).0, VerdictV1::Accepted, "{label}");
        let proved = prefix(&warm);
        assert_eq!(proved, published(&warm), "{label}");
        for (at, (name, alter)) in alterations.iter().enumerate() {
            let mut from_warm = copy(&warm);
            let mut from_cold: GameState = serde_json::from_slice(&bytes).unwrap();
            let applies = alter(&mut from_warm);
            assert_eq!(alter(&mut from_cold), applies, "{label}: {name}");
            if !applies {
                continue;
            }
            applied[at] += 1;
            // The warm copy keeps its whole proof unless the alteration edits
            // proved history; then it keeps proof only before the edit, and
            // collection restarts at zero.
            let kept = prefix(&from_warm);
            if name.starts_with("covering enclosure") {
                assert!(
                    kept.covered < proved.covered && kept.collection_from == 0,
                    "{label}: {name}: {kept:?}"
                );
            } else {
                assert_eq!(kept, proved, "{label}: {name}");
            }
            let warm_run = metered(&mut from_warm);
            let full_run = metered(&mut from_cold);
            assert_eq!(warm_run.0, full_run.0, "{label}: {name}");
            assert_eq!(
                warm_run.2.replayed,
                full_run
                    .2
                    .replayed
                    .iter()
                    .copied()
                    .filter(|&index| index >= kept.covered as u64)
                    .collect::<Vec<_>>(),
                "{label}: {name}: only the rows outside the warm prefix"
            );
            assert_eq!(
                warm_run.1,
                charged_from(&full_run.2.replay_charges, kept.covered),
                "{label}: {name}: at the full validation's charges for them"
            );
            if *name == "unaltered" {
                assert_eq!(full_run.0, VerdictV1::Accepted, "{label}");
                assert_eq!(full_run.2.replayed, enclosing(state), "{label}");
                assert!(warm_run.2.replayed.is_empty(), "{label}");
            }
            skipped += full_run.2.replayed.len() - warm_run.2.replayed.len();
            refused[at] += usize::from(warm_run.0 != VerdictV1::Accepted);
        }
    }
    let names = alterations
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>();
    assert!(
        applied.iter().all(|&count| count > 0),
        "applied {applied:?} of {names:?}"
    );
    assert_eq!(refused[0], 0, "unaltered");
    assert!(
        refused[1..].iter().all(|&count| count > 0),
        "refused {refused:?} of {names:?}"
    );
    assert!(skipped >= enclosing(&samples()[1]).len(), "{skipped}");
}

/// Item 1, discarded previews: a staged copy's metered validation charges
/// its caller when the preview is discarded, and the caller's own prefix
/// does not advance with it.
#[test]
fn a_discarded_preview_charges_its_caller_and_leaves_the_caller_prefix() {
    let mut live = copy(&samples()[0]);
    assert_eq!(metered(&mut live).0, VerdictV1::Accepted);
    live.engine.event_history.take_step_budget_v1();
    let before = prefix(&live);
    let mut staged = copy(&live);
    play_on(&mut staged, false);
    let preview = metered(&mut staged);
    assert_eq!(preview.0, VerdictV1::Accepted);
    assert!(preview.1 > 0 && !preview.2.replayed.is_empty());
    assert_eq!(
        prefix(&staged),
        published(&staged),
        "the preview's own prefix"
    );
    // Discarded: its work is carried, its world (and prefix) dropped.
    assert!(!crate::step_bound_v1::carry_staged_work_v1(
        &mut live,
        &mut staged
    ));
    drop(staged);
    assert_eq!(steps_since_decision_v1(&live), preview.1);
    assert_eq!(prefix(&live), before);
}

/// Items 1 and 2, publication: with an unchecked suffix the prior prefix
/// survives a verifying success, a locally owned success and an ordinary
/// failure; with the prefix memo not applying (an origin v1 replay is
/// active) a warm copy replays cold, collection starts at zero, and nothing
/// is published; eligible uncrossed success publishes through the history's
/// end; success with history but no Drake rows publishes nothing.
#[test]
fn metered_prefix_publication_and_collection_start() {
    let mut warm = copy(&samples()[0]);
    assert_eq!(metered(&mut warm).0, VerdictV1::Accepted);
    let before = prefix(&warm);
    let mut suffixed = copy(&warm);
    play_on(&mut suffixed, false);
    assert!(suffixed.engine.event_history.len() > before.covered);
    assert_eq!(prefix(&suffixed), before, "appends keep the prefix");
    // An unmetered validation leaves its own, longer prefix; the collection
    // start is still this copy's own metered prefix.
    custody::validate(&suffixed).unwrap();
    let unmetered = suffixed
        .engine
        .event_history
        .prefix_memo_v1()
        .map(|(covered, _)| covered);
    assert_eq!(unmetered, Some(suffixed.engine.event_history.len()));
    assert!(before.collection_from < suffixed.engine.event_history.len());
    assert_eq!(
        prefix(&suffixed),
        before,
        "an unmetered validation writes none"
    );
    metered_probes_v1::take();
    custody::captures_for_collection(&suffixed, &[]).unwrap();
    assert_eq!(
        metered_probes_v1::take().collection_starts,
        [before.collection_from]
    );
    // A verifying success keeps it.
    let mut verifying = copy(&suffixed);
    let run = custody::while_verifying_for_test(|| metered(&mut verifying));
    assert_eq!(run.0, VerdictV1::Accepted);
    assert!(run.2.replayed.is_empty(), "verifying replays nothing");
    assert_eq!(prefix(&verifying), before);
    // A locally owned success keeps it.
    let mut owned = copy(&suffixed);
    crate::linked_aura_operation_v1::tamper_drake_saved_output_runtime_for_test(&mut owned);
    assert!(crate::linked_aura_operation_v1::locally_owned(&owned));
    let owned_run = metered(&mut owned);
    assert_eq!(owned_run.0, VerdictV1::Accepted, "locally owned");
    assert_eq!(prefix(&owned), before);
    // An ordinary failure keeps it.
    let mut failing = copy(&suffixed);
    failing.engine.drake_ledger_v1.issued += 1;
    assert!(matches!(metered(&mut failing).0, VerdictV1::Refused(_)));
    assert_eq!(prefix(&failing), before);
    // The prefix memo does not apply: cold replay, collection from zero,
    // no publication.
    let mut inapplicable = copy(&suffixed);
    let (verdict, _, probes) = custody::without_prefix_memo_for_test(|| {
        let run = metered(&mut inapplicable);
        custody::captures_for_collection(&inapplicable, &[]).unwrap();
        let collection = metered_probes_v1::take();
        (run.0, run.1, (run.2, collection))
    });
    assert_eq!(verdict, VerdictV1::Accepted);
    assert_eq!(
        probes.0.replayed,
        enclosing(&inapplicable),
        "cold positions"
    );
    assert_eq!(probes.1.collection_starts, [0]);
    assert_eq!(prefix(&inapplicable), before, "nothing published");
    // Eligible uncrossed success publishes through `history.len()`.
    let mut eligible = copy(&suffixed);
    assert_eq!(metered(&mut eligible).0, VerdictV1::Accepted);
    assert_eq!(prefix(&eligible), published(&eligible));
    // History without Drake rows: nothing is published.
    let mut plain = crate::rl_session::RlEpisodeSessionV1::reset(1, 7, 4096)
        .game_state()
        .clone();
    plain.engine.event_history.take_step_budget_v1();
    assert!(!plain.engine.event_history.is_empty() && rows(&plain) == 0);
    assert_eq!(metered(&mut plain).0, VerdictV1::Accepted);
    assert_eq!(prefix(&plain), MeteredPrefixV1::default());
}

/// Covered edits and collection: replacing a covered `Collected` row while
/// keeping its earlier capture restarts collection at zero before any
/// revalidation, and collection then finds the same capture as a full scan.
#[test]
fn a_covered_collection_edit_restarts_collection_at_zero() {
    use super::tests::{cast, damage_three, finish};
    let actor = PlayerId::P0;
    let (mut base, drake) = cast(actor);
    damage_three(&mut base, drake, actor);
    finish(&mut base);
    base.engine.event_history.take_step_budget_v1();
    assert_eq!(metered(&mut base).0, VerdictV1::Accepted);
    assert_eq!(prefix(&base), published(&base));
    let history = &base.engine.event_history;
    let (collected_at, capture_index) = history
        .iter()
        .filter_map(custody::journal)
        .find_map(|row| match &row.value {
            JournalV1::Collected { capture, .. } => Some((row.index as usize, *capture)),
            _ => None,
        })
        .expect("a collected capture");
    let JournalV1::Captured { marker, .. } = &history
        .get(capture_index as usize)
        .and_then(custody::journal)
        .expect("the capture")
        .value
    else {
        panic!("a collection names a capture");
    };
    let events = [history.get(*marker as usize).unwrap().clone()];
    let mut edited = copy(&base);
    *edited.engine.event_history.get_mut(collected_at).unwrap() = events[0].clone();
    assert_eq!(prefix(&edited).collection_from, 0);
    metered_probes_v1::take();
    let found = custody::captures_for_collection(&edited, &events);
    assert_eq!(metered_probes_v1::take().collection_starts, [0]);
    let full = custody::without_prefix_memo_for_test(|| {
        custody::captures_for_collection(&edited, &events)
    });
    assert_eq!(found, full);
    assert_eq!(found, Ok(vec![capture_index]));
}

/// The same Drake trigger waits on the stack through both operations.
/// The first charge of the mana activation belongs to the Island. The
/// next advance's first pass has yet to select an object.
#[test]
fn recovery_distinguishes_a_mana_source_from_an_unowned_advance() {
    use super::tests::{cast, damage_three};
    use crate::engine::Action;
    use crate::ids::ObjectId;
    use crate::linked_aura_operation_v1::OperationV1;
    use crate::policy_observation_v6::tests::put;
    use crate::state::Zone;

    let actor = PlayerId::P0;
    let (mut state, drake) = cast(actor);
    let island = put(&mut state, actor, "Island", Zone::Battlefield);
    assert_ne!(island, ObjectId(0));
    assert_ne!(drake, ObjectId(0));
    assert_ne!(island, drake);
    damage_three(&mut state, drake, actor);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player, .. } if player == actor
    ));
    let tap = Action::ActivateManaAbility(island);
    engine::step(&mut state, tap.clone()).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.objects.get(island).tapped);

    // Measure only where to cross. Each expected source comes from the
    // fixture, independently of the replay's meter and halt selection.
    let bytes = serde_json::to_vec(&state).unwrap();
    let restore = || serde_json::from_slice::<GameState>(&bytes).unwrap();
    let (verdict, _, probes) = metered(&mut restore());
    assert_eq!(verdict, VerdictV1::Accepted);
    let charges = single_attempts(&probes);
    let [.., (activation, _), (advance, _)] = charges.as_slice() else {
        panic!("missing mana activation and advance");
    };
    for (index, expected_operation, source) in [
        (*activation, OperationV1::Step(tap), island),
        (*advance, OperationV1::Advance, ObjectId(0)),
    ] {
        let row = custody::journal(&state.engine.event_history[index as usize]).unwrap();
        let JournalV1::Enclosing {
            original,
            operation,
            ..
        } = &row.value
        else {
            panic!("expected an enclosing row");
        };
        assert_eq!(operation, &expected_operation);
        assert_eq!(original.stack.last().unwrap().source, drake);
        let bound: u64 = charges
            .iter()
            .take_while(|&&(at, _)| at < index)
            .map(|&(_, cost)| cost)
            .sum();
        let mut restored = restore();
        with_bound_v1(bound, || {
            let (verdict, charge, probes) = metered(&mut restored);
            assert_eq!(verdict, VerdictV1::Crossed);
            assert_eq!(charge, bound + 1);
            assert_eq!(probes.replay_charges.last(), Some(&(index, 1)));
            assert_eq!(probes.late_replay_work, 0);
            assert_eq!(prefix(&restored), MeteredPrefixV1::default());
            assert_eq!(
                restored.engine.event_history.step_budget_v1().halt_source,
                Some(source)
            );
            assert_eq!(
                crate::step_bound_v1::crossed_terminal_v1(&mut restored),
                Some(Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::StepBoundExceeded,
                    source,
                })
            );
        });
    }
}

/// A recovery that crosses the limit publishes nothing and skips all
/// remaining replays and comparisons. Starting the same replay with a
/// proven prefix must stop at the same charge with the same source.
#[test]
fn a_crossing_recovery_publishes_nothing_and_stops_its_replays() {
    let sample = &samples()[1];
    let mut warm = copy(sample);
    assert_eq!(metered(&mut warm).0, VerdictV1::Accepted);
    let warm_charge = metered(&mut copy(&warm)).1;
    let bytes = serde_json::to_vec(&warm).unwrap();
    let cold = metered(&mut serde_json::from_slice(&bytes).unwrap());
    let cold_charge = cold.1;
    assert!(cold_charge > warm_charge + 1, "{cold_charge} {warm_charge}");
    let bound = warm_charge + (cold_charge - warm_charge) / 2;
    // Unbounded, the recovery replays each enclosing row once, in history
    // order, and only the replays charge. The crossing row is the first whose
    // replay ends past the bound; the rows before it charge `before`.
    let charges = single_attempts(&cold.2);
    assert_eq!(
        charges.iter().map(|&(_, charge)| charge).sum::<u64>(),
        cold_charge
    );
    let mut before = 0;
    let mut crossing = None;
    for &(index, charge) in &charges {
        if before + charge > bound {
            crossing = Some(index);
            break;
        }
        before += charge;
    }
    let crossing = crossing.expect("a replay passes the bound");
    let run = || {
        let mut restored: GameState = serde_json::from_slice(&bytes).unwrap();
        with_bound_v1(bound, || {
            let result = metered(&mut restored);
            let budget = restored.engine.event_history.step_budget_v1();
            // The settlement the driver's preflight makes of the crossing.
            let settled = crate::step_bound_v1::crossed_terminal_v1(&mut restored);
            (result, budget, settled, prefix(&restored))
        })
    };
    let ((verdict, charge, probes), budget, settled, after) = run();
    assert_eq!(verdict, VerdictV1::Crossed);
    assert_eq!(after, MeteredPrefixV1::default(), "nothing published");
    assert_eq!(
        probes.late_replay_work, 0,
        "no restore or comparison after it"
    );
    assert_eq!((budget.steps, charge), (bound + 1, bound + 1));
    // Every earlier row once, at its own charge, then the crossing row,
    // charged up to the crossing; no later row.
    let mut attempts = charges
        .iter()
        .copied()
        .take_while(|&(index, _)| index < crossing)
        .collect::<Vec<_>>();
    attempts.push((crossing, bound + 1 - before));
    assert_eq!(probes.replay_charges, attempts);
    assert_eq!(
        probes.replayed,
        attempts.iter().map(|&(index, _)| index).collect::<Vec<_>>()
    );
    let source = budget.halt_source.expect("the first source is latched");
    // Pair 29 crosses before the operation has selected a processing object.
    assert_eq!(source, crate::ids::ObjectId(0));
    assert_eq!(
        settled,
        Some(Decision::Halted {
            mechanic: crate::engine::UnsupportedMechanic::StepBoundExceeded,
            source,
        }),
        "the settlement keeps the latched source"
    );
    // The crossing row's replay alone: a warm copy edited at that row (its
    // own value) keeps proof only before it, and enters it at the charge the
    // earlier rows carried in the recovery.
    let mut alone = copy(&warm);
    let same = alone.engine.event_history[crossing as usize].clone();
    *alone
        .engine
        .event_history
        .get_mut(crossing as usize)
        .unwrap() = same;
    assert_eq!(prefix(&alone).covered, crossing as usize);
    alone.engine.event_history.set_step_budget_v1(StepBudgetV1 {
        steps: before,
        ..StepBudgetV1::default()
    });
    let alone_run = with_bound_v1(bound, || metered(&mut alone));
    assert_eq!(alone_run.0, VerdictV1::Crossed);
    assert_eq!(alone_run.1, bound + 1 - before);
    assert_eq!(alone_run.2.replay_charges, [(crossing, bound + 1 - before)]);
    let alone_budget = alone.engine.event_history.step_budget_v1();
    assert_eq!(
        (alone_budget.steps, alone_budget.halt_source),
        (bound + 1, Some(source)),
        "the source the crossing row's replay records at that step"
    );
    // The warm copy completes under the same bound.
    let mut warm_copy = copy(&warm);
    assert_eq!(
        with_bound_v1(bound, || metered(&mut warm_copy)).0,
        VerdictV1::Accepted
    );
    // Deterministic: the same bytes and bound settle identically.
    let ((again, _, _), budget_again, settled_again, _) = run();
    assert_eq!(
        (again, budget_again, settled_again),
        (VerdictV1::Crossed, budget, settled)
    );
}

/// Item 3, failures and retries: every executed replay attempt is charged
/// once, at the charge that replay has when it runs by itself, measured in
/// separate validations rather than read back from the run under test. A
/// replay refused as recorded (origin digest v2) runs once more with v1
/// digests (`linked_aura_operation_v1::as_recorded_in_frame`), and both attempts are
/// charged. An ordinary failure (a saved output changed) charges every
/// replay before it once and the failing replay twice: its v2 attempt and its
/// v1 retry, both refused. A Heraldic Banner entry recorded under origin
/// digest v1 records that digest in its start row, so its replays are refused
/// under v2 and pass under v1: each of those runs twice, every other replay
/// once.
#[test]
fn metered_replay_failures_and_version_retries_are_each_charged_once() {
    use super::tests::{cast, damage_three, finish};
    use crate::linked_aura_operation_v1::with_origin_v1_for_test;
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::put;
    use crate::state::Zone;
    // Each row's single attempt under each digest version: complete cold
    // validations whose every replay passes at once.
    let as_v2 = metered(&mut copy(&samples()[0]));
    assert_eq!(as_v2.0, VerdictV1::Accepted);
    let charges = single_attempts(&as_v2.2);
    assert_eq!(charges.iter().map(|&(_, c)| c).sum::<u64>(), as_v2.1);
    let as_v1 = with_origin_v1_for_test(|| metered(&mut copy(&samples()[0])));
    assert_eq!(as_v1.0, VerdictV1::Accepted);
    let v1_charges = single_attempts(&as_v1.2);
    assert_eq!(as_v1.2.replayed, as_v2.2.replayed);
    // Ordinary failure: the middle row's saved output changed.
    let (failing_index, failing_charge) = charges[charges.len() / 2];
    let (_, retry_charge) = *v1_charges
        .iter()
        .find(|&&(index, _)| index == failing_index)
        .expect("the failing row's v1 attempt");
    let mut altered = copy(&samples()[0]);
    let at = failing_index as usize;
    let CommittedEvent::DrakeJournalV1 { record } = &mut altered.engine.event_history[at] else {
        panic!("an enclosing journal row");
    };
    if let JournalV1::Enclosing { output, .. } = &mut std::sync::Arc::make_mut(record).value {
        let mut changed = (**output).clone();
        changed.turn += 1;
        *output = std::sync::Arc::new(changed);
    }
    let failed = metered(&mut altered);
    assert!(matches!(failed.0, VerdictV1::Refused(_)), "{:?}", failed.0);
    // Every earlier row once at its v2 charge; the failing row's v2 attempt
    // at its v2 charge, then its v1 retry at its v1 charge; nothing after.
    let mut attempts = charges
        .iter()
        .copied()
        .take_while(|&(index, _)| index < failing_index)
        .collect::<Vec<_>>();
    attempts.push((failing_index, failing_charge));
    attempts.push((failing_index, retry_charge));
    assert_eq!(
        failed.2.replay_charges, attempts,
        "each executed attempt, charged once"
    );
    assert_eq!(
        failed.1,
        attempts.iter().map(|&(_, c)| c).sum::<u64>(),
        "the interval carries exactly those charges"
    );
    assert_eq!(
        failed.2.replayed,
        charges
            .iter()
            .map(|&(index, _)| index)
            .take_while(|&index| index <= failing_index)
            .collect::<Vec<_>>()
    );
    // A version retry that passes: a Heraldic Banner entry, cast and answered
    // after the Drake's capture resolved, all recorded under origin digest v1.
    let actor = PlayerId::P0;
    let recorded = with_origin_v1_for_test(|| {
        let (mut state, drake) = cast(actor);
        damage_three(&mut state, drake, actor);
        finish(&mut state);
        state.priority_player = actor;
        let banner = put(&mut state, actor, "Heraldic Banner", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        engine::issue_and_step_for_test(&mut state, engine::Action::CastSpell(banner)).unwrap();
        let mut reached = false;
        for _ in 0..24 {
            match engine::advance_until_decision(&mut state) {
                Decision::ChooseEntryColorV36 { .. } => {
                    reached = true;
                    break;
                }
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(&mut state, engine::Action::Pass).unwrap()
                }
                other => panic!("Drake and Banner: {other:?}"),
            }
        }
        assert!(reached, "the Banner's entry color choice");
        engine::issue_and_step_for_test(&mut state, engine::Action::ChooseEffectOption(1)).unwrap();
        finish(&mut state);
        state.engine.event_history.take_step_budget_v1();
        state
    });
    // Each row's single attempt: validated in v1 mode, every replay runs
    // once, as it was recorded.
    let recorded_v1 = with_origin_v1_for_test(|| metered(&mut copy(&recorded)));
    assert_eq!(recorded_v1.0, VerdictV1::Accepted);
    let single = single_attempts(&recorded_v1.2);
    assert_eq!(recorded_v1.2.replayed, enclosing(&recorded));
    // Validated as recorded: v2 first, v1 only after a v2 refusal.
    let retried = metered(&mut copy(&recorded));
    assert_eq!(retried.0, VerdictV1::Accepted);
    assert_eq!(retried.2.replayed, enclosing(&recorded));
    let attempts = |index: u64| {
        retried
            .2
            .replay_charges
            .iter()
            .filter(|&&(at, _)| at == index)
            .count()
    };
    assert!(
        single.iter().any(|&(index, _)| attempts(index) == 2)
            && single
                .iter()
                .all(|&(index, _)| matches!(attempts(index), 1 | 2)),
        "{:?}",
        retried.2.replay_charges
    );
    // Each attempt is charged once, at its row's single-attempt charge (a
    // refused v2 attempt runs the same operation on the same restored world;
    // only the digest it records differs), and the interval carries their
    // sum.
    let charge_of = |index: u64| {
        single
            .iter()
            .find(|&&(at, _)| at == index)
            .map(|&(_, charge)| charge)
            .expect("a replayed row")
    };
    let expected = retried
        .2
        .replay_charges
        .iter()
        .map(|&(index, _)| (index, charge_of(index)))
        .collect::<Vec<_>>();
    assert_eq!(
        retried.2.replay_charges, expected,
        "each executed attempt, charged once"
    );
    assert_eq!(
        retried.1,
        expected.iter().map(|&(_, c)| c).sum::<u64>(),
        "the interval carries exactly those charges"
    );
}

/// Item 1, separate processes: the same driver and restore sequence charges,
/// records and ends identically in a separate process, which never saw this
/// process's memos. Both restores are in what the processes must agree on:
/// the opening one and the one in the middle, whose first driver call is
/// sampled after the restore. Each recovers the whole Drake family in that
/// call, and the mid-sequence recovery is charged exactly its replays more
/// than the same call on the warm world.
#[test]
fn metered_charges_repeat_in_a_separate_process() {
    const CHILD: &str = "MTG_KERNEL_METERED_PREFIX_CHILD_V1";
    const MARKER: &str = "metered_prefix_child_v1 ";
    // The interval after which the world is restored from bytes.
    const RESTORE_AT: usize = 12;
    let replay_charge = |probes: &metered_probes_v1::ProbesV1| -> u64 {
        probes
            .replay_charges
            .iter()
            .map(|&(_, charge)| charge)
            .sum()
    };
    let sequence = || {
        let mut world: GameState =
            serde_json::from_slice(&serde_json::to_vec(&samples()[0]).unwrap()).unwrap();
        // The restored world's first driver call recovers its whole Drake
        // family, charged to that call: the family it holds when restored
        // (rows the advance then appends are validated as they are made).
        let family = enclosing(&world);
        take_driver_counts_v1();
        metered_probes_v1::take();
        let mut decision = engine::advance_until_decision(&mut world);
        let opening = take_driver_counts_v1();
        let opening_probes = metered_probes_v1::take();
        assert_eq!(opening_probes.replayed, family, "the opening recovery");
        let mut trace = vec![serde_json::json!({
            "opening": opening,
            "recovered": opening_probes.replay_charges,
            "hash": format!("{:?}", world.state_hash()),
            "history": world.engine.event_history.len(),
            "decision": format!("{decision:?}"),
        })];
        let mut restored = false;
        for interval in 0..24 {
            let Some(action) = sweep_v1::answer(&world, &decision, 11, interval) else {
                break;
            };
            take_driver_counts_v1();
            engine::step(&mut world, action).unwrap();
            decision = engine::advance_until_decision(&mut world);
            let calls = take_driver_counts_v1();
            let mut recovery = serde_json::Value::Null;
            if interval == RESTORE_AT {
                // The same decision advanced again, warm and after a restore
                // from bytes (sampled after the restore): the world continues
                // cold, and its first driver call replays the whole family.
                let mut warm = world.clone();
                metered_probes_v1::take();
                let warm_decision = engine::advance_until_decision(&mut warm);
                let warm_calls = take_driver_counts_v1();
                let warm_probes = metered_probes_v1::take();
                world = serde_json::from_slice(&serde_json::to_vec(&world).unwrap()).unwrap();
                let family = enclosing(&world);
                decision = engine::advance_until_decision(&mut world);
                let cold_calls = take_driver_counts_v1();
                let cold_probes = metered_probes_v1::take();
                assert_eq!(decision, warm_decision);
                assert_eq!(cold_probes.replayed, family, "the whole family, once");
                let warm_total = warm_calls.iter().sum::<u64>();
                let cold_total = cold_calls.iter().sum::<u64>();
                assert!(cold_total > warm_total, "{cold_total} {warm_total}");
                assert_eq!(
                    cold_total - replay_charge(&cold_probes),
                    warm_total - replay_charge(&warm_probes),
                    "the recovery adds only its replays"
                );
                recovery = serde_json::json!({
                    "warm": warm_calls,
                    "cold": cold_calls,
                    "recovered": cold_probes.replay_charges,
                });
                restored = true;
            }
            trace.push(serde_json::json!({
                "interval": interval,
                "calls": calls,
                "recovery": recovery,
                "hash": format!("{:?}", world.state_hash()),
                "history": world.engine.event_history.len(),
                "decision": format!("{decision:?}"),
            }));
            if matches!(
                decision,
                Decision::GameOver { .. } | Decision::Halted { .. }
            ) {
                break;
            }
        }
        assert!(restored, "the sequence reaches its restore");
        serde_json::to_string(&trace).unwrap()
    };
    if std::env::var_os(CHILD).is_some() {
        println!("{}{}", MARKER, sequence());
        return;
    }
    // This process has validated other copies and filled its memos first.
    let _ = metered(&mut copy(&samples()[1]));
    custody::validate(&samples()[0].clone()).unwrap();
    let here = sequence();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "drake_hatcher_v1::metered_prefix_tests::metered_charges_repeat_in_a_separate_process",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    // libtest writes the test's name on the same line before its output.
    let child = stdout
        .lines()
        .find_map(|line| line.find(MARKER).map(|at| &line[at + MARKER.len()..]))
        .unwrap_or_else(|| panic!("child output: {stdout}"));
    assert_eq!(child, here);
}

/// Item 6 measurement (lead's planning): recorded pair 29 played metered and
/// unmetered, per decision interval and whole game. Prints one JSON line
/// per run. Heavy: `cargo test --features limited-fdn-fixtures --lib
/// metered_pair_29_whole_game_timing -- --ignored --nocapture`.
#[test]
#[ignore = "measurement: recorded pair 29 metered and unmetered timing"]
fn metered_pair_29_whole_game_timing() {
    use std::time::{Duration, Instant};
    for framed in [false, true] {
        custody::reset_replay_memo_for_test();
        let mut times = Vec::new();
        let mut previous = None::<Instant>;
        let mut row_at = Vec::new();
        let started = Instant::now();
        play_pair_29(framed, &mut |state| {
            if let Some(at) = previous {
                times.push(at.elapsed());
                row_at.push(rows(state));
            }
            previous = Some(Instant::now());
        });
        let whole = started.elapsed();
        let mut sorted = times.clone();
        sorted.sort();
        let quantile =
            |q: f64| sorted[((sorted.len() as f64 - 1.0) * q).round() as usize].as_secs_f64() * 1e3;
        let after_hatcher = times
            .iter()
            .zip(&row_at)
            .filter(|(_, &rows)| rows > 0)
            .map(|(time, _)| *time)
            .sum::<Duration>();
        let mut slowest = times
            .iter()
            .enumerate()
            .map(|(decision, time)| (time.as_secs_f64() * 1e3, decision + 1, row_at[decision]))
            .collect::<Vec<_>>();
        slowest.sort_by(|a, b| b.0.total_cmp(&a.0));
        slowest.truncate(5);
        println!(
            "pair_29_timing_v1 {}",
            serde_json::json!({
                "metered": framed,
                "decisions": times.len(),
                "whole_game_s": whole.as_secs_f64(),
                "after_hatcher_s": after_hatcher.as_secs_f64(),
                "interval_ms": {
                    "mean": times.iter().sum::<Duration>().as_secs_f64() * 1e3 / times.len() as f64,
                    "p50": quantile(0.5),
                    "p90": quantile(0.9),
                    "p99": quantile(0.99),
                    "max": quantile(1.0),
                },
                "slowest_ms_decision_rows": slowest,
            })
        );
    }
}
