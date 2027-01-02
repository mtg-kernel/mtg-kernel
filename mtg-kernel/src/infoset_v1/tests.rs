//! Smoke and determinism checks of the export on engine games. The AC1 to
//! AC3 harnesses live in `harness`.

use super::*;
use crate::ids::PlayerId;
use crate::rl::PlayerSeatV1;
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1};
use crate::runtime_decks::runtime_deck_by_id;
use crate::state::SplitMix64;

#[cfg(feature = "eternal-fixtures")]
mod chandra_copy;
#[cfg(feature = "eternal-fixtures")]
mod painter_color;
#[cfg(feature = "eternal-fixtures")]
mod phased_spirits;
#[cfg(feature = "eternal-fixtures")]
mod returning_aura;
#[cfg(feature = "standard-magezero-fixtures")]
mod standard_rows;

/// Writes `value` to `W1_DUMP_DIR/<name>.json` when that variable is set
/// (diagnostics for failing harness cases).
pub(crate) fn dump(name: &str, value: &impl serde::Serialize) {
    if let Ok(dir) = std::env::var("W1_DUMP_DIR") {
        let path = std::path::Path::new(&dir).join(format!("{name}.json"));
        let _ = std::fs::write(path, serde_json::to_vec(value).unwrap_or_default());
    }
}

/// Up to `limit` paths at which two values differ.
pub(crate) fn diffs(
    a: &serde_json::Value,
    b: &serde_json::Value,
    path: String,
    limit: usize,
) -> Vec<String> {
    use serde_json::Value;
    let mut out = Vec::new();
    match (a, b) {
        _ if a == b => {}
        (Value::Object(x), Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                if out.len() >= limit {
                    break;
                }
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) => {
                        out.extend(diffs(p, q, format!("{path}.{k}"), limit - out.len()))
                    }
                    (p, q) => out.push(format!("{path}.{k}: {p:?} vs {q:?}")),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                if out.len() >= limit {
                    break;
                }
                out.extend(diffs(p, q, format!("{path}[{i}]"), limit - out.len()));
            }
        }
        _ => out.push(
            format!("{path}: {} vs {}", a, b)
                .chars()
                .take(300)
                .collect(),
        ),
    }
    out
}

/// The path of the first difference between two values.
pub(crate) fn first_diff(a: &serde_json::Value, b: &serde_json::Value, path: String) -> String {
    use serde_json::Value;
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()) {
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) if p == q => {}
                    (Some(p), Some(q)) => return first_diff(p, q, format!("{path}.{k}")),
                    (p, q) => return format!("{path}.{k}: {p:?} vs {q:?}"),
                }
            }
            path
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                if p != q {
                    return first_diff(p, q, format!("{path}[{i}]"));
                }
            }
            format!("{path}: lengths {} vs {}", x.len(), y.len())
        }
        _ => format!("{path}: {a} vs {b}"),
    }
}

pub(crate) fn decklists(s: &FastActorSessionV1) -> [Vec<u16>; 2] {
    let ids = s.deck_ids_v1();
    [0, 1].map(|i| {
        runtime_deck_by_id(&ids[i])
            .expect("registered deck")
            .card_ids
            .to_vec()
    })
}

pub(crate) fn export_at(
    s: &FastActorSessionV1,
    viewer: PlayerId,
    options: ExportOptionsV1,
) -> Result<InfosetV1, ExportErrorV1> {
    let lists = decklists(s);
    let state = s.game_state();
    export_v1(
        &ExportInputV1 {
            state,
            journal: state.observation_journal.notes(),
            viewer,
            decklists: [&lists[0], &lists[1]],
            marks: Some(&s.infoset_marks_v1(viewer)),
        },
        options,
    )
}

fn seat(p: PlayerSeatV1) -> PlayerId {
    match p {
        PlayerSeatV1::P0 => PlayerId::P0,
        PlayerSeatV1::P1 => PlayerId::P1,
    }
}

#[test]
fn paid_ninjutsu_keeps_the_waiting_hand_source_pristine_for_opponent_infoset() {
    use crate::card_def::{card_id_by_name, CARD_DEFS};
    use crate::engine::{advance_until_decision, Action, CostKind, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::mana::ManaColor;
    use crate::state::{GameState, Step, Zone};

    for actor in [PlayerId::P0, PlayerId::P1] {
        for (ninja_name, blue_mana) in [("Ninja of the Deep Hours", 2), ("Moon-Circuit Hacker", 1)]
        {
            let viewer = actor.opponent();
            let actor_cards = [ninja_name, "Faerie Miscreant", "Spellstutter Sprite"]
                .map(|name| card_id_by_name(name).unwrap());
            let viewer_cards = [card_id_by_name("Snap").unwrap()];
            let lists = [PlayerId::P0, PlayerId::P1].map(|player| {
                if player == actor {
                    actor_cards.as_slice()
                } else {
                    viewer_cards.as_slice()
                }
            });
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                lists[0],
                lists[1],
                |id| CARD_DEFS[usize::from(id)].name.to_string(),
                1,
                actor,
            );
            state.engine.spellbench_neutral_v1.choices = true;
            let ninja = state.players[actor.index()].library[0];
            let attacker = state.players[actor.index()].library[1];
            let other_attacker = state.players[actor.index()].library[2];
            let snap = state.players[viewer.index()].library[0];
            propose_and_commit(&mut state, ProposedEvent::draw(actor));
            propose_and_commit(&mut state, ProposedEvent::draw(viewer));
            for attacking in [attacker, other_attacker] {
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change_to_battlefield_tapped(attacking),
                );
            }
            state.step = Step::DeclareBlockers;
            state.engine.combat.attackers_declared = true;
            state.engine.combat.blockers_declared = true;
            state.engine.combat.attackers = vec![attacker, other_attacker];
            state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = blue_mana;
            state.players[viewer.index()].mana_pool[ManaColor::U.pool_index()] = 2;

            crate::engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(ninja, 0))
                .unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::ChooseCostTargets {
                    player,
                    source,
                    cost_kind: CostKind::ReturnPermanentsToHand,
                    remaining: 1,
                    candidates,
                } if player == actor && source == ninja && candidates.contains(&attacker)
            ));
            crate::engine::issue_and_step_for_test(&mut state, Action::ChooseCostTarget(attacker))
                .unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, .. } if player == actor
            ));
            assert_eq!(state.objects.get(attacker).zone, Zone::Hand);
            assert_eq!(state.objects.get(ninja).zone, Zone::Hand);
            assert_eq!(
                state.players[actor.index()].mana_pool[ManaColor::U.pool_index()],
                0
            );
            let source = state
                .stack
                .last()
                .unwrap()
                .v4
                .ability_source_contract
                .unwrap();
            assert_eq!(source.source, ninja);
            assert_eq!(source.zone, Zone::Hand);
            assert_eq!(source.card_def, actor_cards[0]);

            crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, castable_spells, .. }
                    if player == viewer && castable_spells.contains(&snap)
            ));
            let result = export_v1(
                &ExportInputV1 {
                    state: &state,
                    journal: state.observation_journal.notes(),
                    viewer,
                    decklists: lists,
                    marks: None,
                },
                ExportOptionsV1::default(),
            );
            // The hidden-hand reference can still safely refuse. It must not
            // turn this real response decision into a fatal engine fault.
            if let Err(ExportErrorV1::Fault { code, detail }) = result {
                panic!("{ninja_name} in seat {actor:?}: {code:?} {detail}");
            }
            assert!(state
                .objects
                .get(ninja)
                .v4
                .ability_uses_this_turn
                .is_empty());

            crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, .. } if player == actor
            ));
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(ninja).zone, Zone::Battlefield);
            assert!(state.objects.get(ninja).tapped);
            assert!(state.engine.combat.attackers.contains(&ninja));
        }
    }
}

/// One export mode under test: v1 with default options, v2, v3 or reveal v4.
type ExportModeV1 = fn(&ExportInputV1<'_>) -> Result<InfosetV1, ExportErrorV1>;

fn export_v1_default(input: &ExportInputV1<'_>) -> Result<InfosetV1, ExportErrorV1> {
    export_v1(input, ExportOptionsV1::default())
}

/// Every export mode, by name.
const EXPORT_MODES: [(&str, ExportModeV1); 4] = [
    ("v1", export_v1_default),
    ("v2", export_v2),
    ("v3", export_v3),
    ("reveal_v4", export_reveal_v4),
];

#[cfg(feature = "eternal-fixtures")]
fn check_mox_export_refusal(game: &crate::state::GameState, lists: &[Vec<u16>; 2]) {
    let expected = ExportErrorV1::refuse(
        RefusalCodeV1::R3,
        "Pending entry discard is unavailable in this infoset export",
    );
    for viewer in [PlayerId::P0, PlayerId::P1] {
        let input = token_input(game, viewer, lists);
        for (mode, export) in EXPORT_MODES {
            assert_eq!(export(&input).unwrap_err(), expected, "{mode} {viewer:?}");
        }
        // The bridge can supply its own journal. Refuse before reading it.
        assert_eq!(
            export_reveal_v4_from_journal(&input, &Default::default()).unwrap_err(),
            expected
        );
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1764_mox_export_refusal_follows_the_question_across_entry_checkpoints() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};

    let mox = card_id_by_name("Mox Diamond").unwrap();
    let lists = [(); 2].map(|_| vec![mox, card_id_by_name("Island").unwrap()]);
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut game = copy_game_starting(&lists, &[actor], actor);
        let card = hand_card(&game, actor, mox);
        issue_and_step_for_test(&mut game, Action::CastSpell(card)).unwrap();
        for _ in 0..2 {
            issue_and_step_for_test(&mut game, Action::Pass).unwrap();
        }
        assert!(matches!(
            advance_until_decision(&mut game),
            Decision::ChooseEffectOption { player, source, option_count: 1 }
                if player == actor && source == card
        ));
        check_mox_export_refusal(&game, &lists);

        // Banner of Kinship's entry rule is Limited-only. Move the actual
        // question to the two other slots for the export check alone.
        let owner = &mut game.engine.linked_aura_operation_v1;
        let pending = owner.pending_meddling_mage_v1.take().unwrap();
        owner.pending_kinship_v1 =
            Some(Box::new(crate::banner_of_kinship_v1::entry::CheckpointV1 {
                original: pending.original,
                operation: pending.operation,
                answers: pending.answers,
                choice: pending.choice,
                operation_history_index: 0,
                used_banner: pending.used_banner,
            }));
        check_mox_export_refusal(&game, &lists);

        let owner = &mut game.engine.linked_aura_operation_v1;
        let pending = owner.pending_kinship_v1.take().unwrap();
        owner.pending_token_attachment_v48 = Some(Box::new(
            crate::season_token_attachment_v48::CheckpointV48 {
                original: pending.original,
                operation: pending.operation,
                answers: pending.answers,
                choice: pending.choice,
                input: 0,
                used_banner: pending.used_banner,
            },
        ));
        check_mox_export_refusal(&game, &lists);
    }
}

#[cfg(feature = "eternal-fixtures")]
fn check_mox_discard_exports(
    game: &mut crate::state::GameState,
    lists: &[Vec<u16>; 2],
    actor: PlayerId,
    mox: crate::ids::ObjectId,
    source_zone: crate::state::Zone,
    options: u16,
) {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::state::Zone;

    assert!(matches!(
        advance_until_decision(game),
        Decision::ChooseEffectOption { player, source, option_count }
            if player == actor && source == mox && option_count == options
    ));
    assert_eq!(game.objects.get(mox).zone, source_zone);
    if source_zone == Zone::Battlefield {
        // Tinker has finished. This is the ordinary public entry question,
        // with no pending discard in any of the three replay checkpoints.
        assert!(game.engine.pending_effect.is_none());
        assert!(crate::copy_entry_v1::printed_mox_menu(game).is_none());
        for viewer in [actor, actor.opponent()] {
            let input = token_input(game, viewer, lists);
            for (mode, export) in EXPORT_MODES {
                export(&input).unwrap_or_else(|e| panic!("{mode} {actor:?} {viewer:?}: {e:?}"));
            }
            export_reveal_v4_from_journal(&input, &game.reveal_meaning_v3).unwrap();
        }
    } else {
        check_mox_export_refusal(game, lists);
    }
    for index in 0..options {
        let mut answered = game.clone();
        issue_and_step_for_test(&mut answered, Action::ChooseEffectOption(index)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut answered),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(answered.stack.is_empty());
        assert_eq!(
            answered.objects.get(mox).zone,
            if index == 0 {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            }
        );
        for viewer in [actor, actor.opponent()] {
            let input = token_input(&answered, viewer, lists);
            for (mode, export) in EXPORT_MODES {
                // The entry refusal is gone. As with other effect discards,
                // v1 cannot export the paid land's row until the next turn.
                if mode == "v1" && index != 0 {
                    assert_eq!(
                        export(&input).unwrap_err(),
                        ExportErrorV1::refuse(
                            RefusalCodeV1::R2,
                            "an unregistered tuple holds an object and numbers under `resolution_effect_discards`",
                        ),
                        "{mode} {actor:?} {viewer:?} answer {index}"
                    );
                    continue;
                }
                export(&input).unwrap_or_else(|e| {
                    panic!("{mode} {actor:?} {viewer:?} answer {index}: {e:?}")
                });
            }
            export_reveal_v4_from_journal(&input, &answered.reveal_meaning_v3).unwrap();
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1764_printed_mox_refuses_export_only_while_the_discard_is_pending() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{issue_and_step_for_test, Action};
    use crate::state::Zone;

    let id = |name: &str| card_id_by_name(name).unwrap();
    for actor in [PlayerId::P0, PlayerId::P1] {
        // Same public lists, with one or two lands in the chooser's hand.
        let lists = [PlayerId::P0, PlayerId::P1].map(|seat| {
            if seat == actor {
                vec![id("Mox Diamond"), id("Forest"), id("Island"), id("Snap")]
            } else {
                vec![id("Mountain"), id("Swamp")]
            }
        });
        for options in [3, 2] {
            let mut dealt = lists.clone();
            if options == 2 {
                dealt[actor.index()].swap(2, 3);
            }
            let mut game =
                copy_game_starting(&dealt, &[actor, actor, actor, actor.opponent()], actor);
            let mox = hand_card(&game, actor, id("Mox Diamond"));
            issue_and_step_for_test(&mut game, Action::CastSpell(mox)).unwrap();
            for _ in 0..2 {
                issue_and_step_for_test(&mut game, Action::Pass).unwrap();
            }
            check_mox_discard_exports(&mut game, &lists, actor, mox, Zone::Stack, options);
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1764_tinker_exports_follow_the_search_and_the_mox_discard() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::mana::ManaColor;
    use crate::state::{Target, Zone};

    let id = |name: &str| card_id_by_name(name).unwrap();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let lists = [PlayerId::P0, PlayerId::P1].map(|seat| {
            if seat == actor {
                vec![
                    id("Sol Ring"),
                    id("Tinker"),
                    id("Forest"),
                    id("Mox Diamond"),
                    id("Island"),
                ]
            } else {
                vec![id("Mountain"), id("Swamp")]
            }
        });
        let mut game = copy_game_starting(&lists, &[actor, actor, actor, actor.opponent()], actor);
        let ring = hand_card(&game, actor, id("Sol Ring"));
        let tinker = hand_card(&game, actor, id("Tinker"));
        let mox = game.players[actor.index()].library[0];
        assert_eq!(game.objects.get(mox).card_def, id("Mox Diamond"));

        game.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        issue_and_step_for_test(&mut game, Action::CastSpell(ring)).unwrap();
        pass_until_stack_empty(&mut game);
        let pool = &mut game.players[actor.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = 2;
        issue_and_step_for_test(&mut game, Action::CastSpell(tinker)).unwrap();
        loop {
            match advance_until_decision(&mut game) {
                Decision::ChooseCostTargets { .. } => {
                    issue_and_step_for_test(&mut game, Action::ChooseCostTarget(ring)).unwrap();
                }
                Decision::CastSpellOrPass { .. } if !game.stack.is_empty() => {
                    issue_and_step_for_test(&mut game, Action::Pass).unwrap();
                }
                Decision::ChooseEffectTargets {
                    player,
                    legal_targets,
                    ..
                } if player == actor && legal_targets.contains(&Target::Object(mox)) => break,
                other => panic!("unexpected Tinker decision {other:?}"),
            }
        }

        // Before the pick, each viewer still gets the usual search refusal.
        for viewer in [actor, actor.opponent()] {
            let input = token_input(&game, viewer, &lists);
            let expected = if viewer == actor {
                ExportErrorV1::refuse(RefusalCodeV1::R3b, super::export::R3B_OWN_DETAIL)
            } else {
                ExportErrorV1::refuse(RefusalCodeV1::R3, super::export::R3_OPPONENT_DETAIL)
            };
            for (mode, export) in EXPORT_MODES {
                assert_eq!(export(&input).unwrap_err(), expected, "{mode} {viewer:?}");
            }
            assert_eq!(
                export_reveal_v4_from_journal(&input, &game.reveal_meaning_v3).unwrap_err(),
                expected
            );
        }
        issue_and_step_for_test(&mut game, Action::ChooseEffectTarget(Target::Object(mox)))
            .unwrap();
        check_mox_discard_exports(&mut game, &lists, actor, mox, Zone::Battlefield, 2);
    }
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn limited_refuses_every_export_before_reading_history_or_reveal_evidence() {
    let mut checked = false;
    play(["Burn", "Burn"], 41, 200, |session, _| {
        let state = session.game_state();
        if checked
            || state.turn < 4
            || !state.engine.event_history.iter().any(|event| {
                matches!(
                    event,
                    crate::event::CommittedEvent::ProtectionSourceColorDepartureV1 { .. }
                )
            })
        {
            return;
        }
        let lists = decklists(session);
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let input = token_input(state, viewer, &lists);
            let check = |mode: &str, result: Result<InfosetV1, ExportErrorV1>| {
                let Err(error) = result else {
                    panic!("Limited must not publish a payload");
                };
                assert_eq!(
                    crate::agent_bridge_infoset_v1::export_refusal_subclass_v1(&error),
                    "limited_catalog",
                    "{mode} {viewer:?}"
                );
                assert_eq!(
                    error,
                    ExportErrorV1::refuse(
                        RefusalCodeV1::R2,
                        "Limited history has no viewer-safe infoset projection",
                    ),
                    "{mode} {viewer:?}"
                );
            };
            for (mode, export) in EXPORT_MODES {
                check(mode, export(&input));
            }
            // Missing journal provenance would normally produce R8.
            check(
                "journal",
                export_reveal_v4_from_journal(&input, &Default::default()),
            );
        }
        checked = true;
    });
    assert!(
        checked,
        "expected a live decision with Limited departure history"
    );
}

/// Some history rows hold a whole object as text, with its zone change count
/// and the numbers of its attachments. The export doesn't renumber text
/// (#1624). Only cards of the Limited file can write such rows, and Limited
/// builds refuse every export. The engine knows three of them by name. The
/// others show in their effects, or in the fields that make each departure
/// store the object that left. No other build may load that file. The back face
/// of a card has no effect of its own to look at.
/// Involuntary Employment beside Eternal cards also makes #1588 (phasing) and
/// #1642 (echo and suspend) real.
#[test]
fn issue1624_no_card_in_an_exporting_build_stores_an_object_as_text() {
    use crate::card_def::CARD_DEFS;
    use crate::effect::EffectOp;
    let by_name = [
        "Frenzied Goblin",
        "Involuntary Employment",
        "Sower of Chaos",
    ];
    let control = EffectOp::GainControlOfTargetCreatureUntilEndOfTurn { target_index: 0 };
    let ops = [control, EffectOp::BindAuthorityEntryGainLifeV1]
        .map(|op| format!("{op:?}").replace(" { target_index: 0 }", ""));
    let mut writers = Vec::new();
    for (id, def) in (0u16..)
        .zip(CARD_DEFS.iter())
        .filter(|(_, def)| def.is_executable())
    {
        let modes = 0..3 + def.additional_modes.len();
        let modes = modes.filter_map(|mode| def.printed_mode_effect(mode as u8));
        let abilities = def.activated_abilities.iter().map(|a| (a.effect)());
        let triggers = crate::trigger::triggers_for(id)
            .iter()
            .map(|t| (t.effect)());
        let omen = def.omen.iter().map(|omen| (omen.effect)());
        let adventure = def.adventure.iter().map(|adventure| (adventure.effect)());
        let sagas = def.saga.iter().flat_map(|saga| saga.chapter_effects);
        let equipment = def.equipment.iter();
        let granted = equipment.filter_map(|equipment| equipment.granted_activated_ability);
        let effects: Vec<_> = modes
            .chain(abilities)
            .chain(triggers)
            .chain(omen)
            .chain(adventure)
            .chain(sagas.map(|chapter| chapter()))
            .chain(granted.map(|ability| (ability.effect)()))
            .collect();
        let effects = format!("{effects:?}");
        if by_name.contains(&def.name)
            || ops.iter().any(|op| effects.contains(op))
            || def.controlled_creature_grant.is_some()
            || def.source_type_hexproof_v1.is_some()
        {
            writers.push(def.name);
        }
    }
    writers.sort_unstable();
    if cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) {
        for name in by_name.into_iter().chain([
            "Akroma's Memorial",
            "Authority of the Consuls",
            "Elenda, Saint of Dusk",
        ]) {
            assert!(writers.contains(&name), "{name} is not found: {writers:?}");
        }
    } else {
        assert!(
            writers.is_empty(),
            "#1624: {writers:?} can store an object as text in the history. First make the \
             export renumber that text, or refuse it, and show it in a test. Involuntary \
             Employment also needs #1588 and #1642."
        );
    }
}

/// The export input of `viewer` at `state`, without decision marks.
fn token_input<'a>(
    state: &'a crate::state::GameState,
    viewer: PlayerId,
    lists: &'a [Vec<u16>; 2],
) -> ExportInputV1<'a> {
    ExportInputV1 {
        state,
        journal: state.observation_journal.notes(),
        viewer,
        decklists: [&lists[0], &lists[1]],
        marks: None,
    }
}

/// A two-player game whose `owner` holds Faerie Miscreant, Spellstutter
/// Sprite and Snap and whose other player holds Snap and two Islands, with
/// `starting` taking the first turn and the reveal journal on (reveal v4
/// reads it).
fn token_game(owner: PlayerId, starting: PlayerId) -> (crate::state::GameState, [Vec<u16>; 2]) {
    use crate::card_def::{card_id_by_name, CARD_DEFS};
    let ids = |names: [&str; 3]| -> Vec<u16> {
        names
            .iter()
            .map(|name| card_id_by_name(name).unwrap())
            .collect()
    };
    let mut lists = [
        ids(["Snap", "Island", "Island"]),
        ids(["Snap", "Island", "Island"]),
    ];
    lists[owner.index()] = ids(["Faerie Miscreant", "Spellstutter Sprite", "Snap"]);
    let mut state = crate::state::GameState::new_from_libraries_with_starting_player_v1(
        &lists[0],
        &lists[1],
        |id| CARD_DEFS[usize::from(id)].name.to_string(),
        1,
        starting,
    );
    state.reveal_meaning_v3.enable();
    (state, lists)
}

/// Creates a Human Soldier token for `owner` on the battlefield.
fn create_token(state: &mut crate::state::GameState, owner: PlayerId) -> crate::ids::ObjectId {
    use crate::card_def::card_id_by_name;
    use crate::event::{propose_and_commit, ProposedEvent};
    let token_def = card_id_by_name("Human Soldier Token").unwrap();
    propose_and_commit(state, ProposedEvent::create_token(token_def, owner));
    let token = *state.players[owner.index()].battlefield.last().unwrap();
    assert!(state.objects.get(token).v4.is_token);
    token
}

/// Issue 713: Snap returns an opposing token to its owner's hand and its land
/// untap then poses a decision before the next state-based sweep removes the
/// token. Returns the state at that decision, the decklists and the token.
fn bounced_token_state(
    actor: PlayerId,
) -> (crate::state::GameState, [Vec<u16>; 2], crate::ids::ObjectId) {
    use crate::engine::{advance_until_decision, Action, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::mana::ManaColor;
    use crate::state::{Target, Zone};

    let owner = actor.opponent();
    let (mut state, lists) = token_game(owner, actor);
    let snap = state.players[actor.index()].library[0];
    let land = state.players[actor.index()].library[1];
    propose_and_commit(&mut state, ProposedEvent::draw(actor));
    propose_and_commit(&mut state, ProposedEvent::draw(owner));
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change_to_battlefield_tapped(land),
    );
    let token = create_token(&mut state, owner);
    assert!(state.objects.get(land).tapped);

    let first = advance_until_decision(&mut state);
    assert!(
        matches!(&first, Decision::CastSpellOrPass { player, .. } if *player == actor),
        "{first:?}"
    );
    // Snap is cast from the pool: the land stays tapped for its untap.
    state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 2;
    crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(snap)).unwrap();
    let mut guard = 0;
    loop {
        guard += 1;
        assert!(guard < 12, "Snap never reached its land-untap choice");
        match advance_until_decision(&mut state) {
            Decision::ChooseTargets {
                player,
                legal_targets,
                ..
            } if player == actor => {
                assert!(legal_targets.contains(&Target::Object(token)));
                crate::engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseTarget(Target::Object(token)),
                )
                .unwrap();
            }
            Decision::ChooseEffectTargets { player, .. } if player == actor => break,
            Decision::CastSpellOrPass { .. } => {
                crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision before the land untap: {other:?}"),
        }
    }
    // The token sits in its owner's hand; no sweep has removed it yet.
    assert_eq!(state.objects.get(token).zone, Zone::Hand);
    assert!(state.players[owner.index()].hand.contains(&token));
    (state, lists, token)
}

/// Exports the bounced-token decision of [`bounced_token_state`] under
/// `export` for both seats as the Snap player and both viewers, then the
/// next decision after the state-based sweep.
fn check_bounced_token(mode: &str, export: ExportModeV1) {
    use crate::engine::{advance_until_decision, Action, Decision};

    for actor in [PlayerId::P0, PlayerId::P1] {
        let owner = actor.opponent();
        let (mut state, lists, token) = bounced_token_state(actor);
        for viewer in [actor, owner] {
            let at = format!("{mode}, actor {actor:?}, viewer {viewer:?}");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let hand = &exported.state.players[owner.index()].hand;
            assert_eq!(
                hand.len(),
                state.players[owner.index()].hand.len(),
                "{at}: the exported hand keeps its size"
            );
            let tokens_in_hand = hand
                .iter()
                .filter(|id| exported.state.objects.get(**id).v4.is_token)
                .count();
            assert_eq!(tokens_in_hand, 1, "{at}: the token is placed by handle");
            let placed = *hand
                .iter()
                .find(|id| exported.state.objects.get(**id).v4.is_token)
                .unwrap();
            assert!(
                matches!(exported.handles[placed.0 as usize], HandleV1::C { .. }),
                "{at}: the token has a tracked handle"
            );
            assert_eq!(
                exported.state.objects.get(placed).card_def,
                state.objects.get(token).card_def,
                "{at}"
            );
            if viewer != owner {
                // No hand knowledge row names the public token.
                for row in exported.state.known_hand_cards(viewer, owner) {
                    assert!(!exported.state.objects.get(row.object).v4.is_token, "{at}");
                }
            }
            for player in [PlayerId::P0, PlayerId::P1] {
                assert_eq!(
                    exported.state.players[player.index()].library.len(),
                    state.players[player.index()].library.len(),
                    "{at}"
                );
            }
        }

        // After the next state-based sweep the token is gone and the export
        // does not change shape for either seat.
        crate::engine::issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(!state.players[owner.index()].hand.contains(&token));
        for viewer in [actor, owner] {
            let at = format!("{mode}, actor {actor:?}, viewer {viewer:?}, after the sweep");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            assert_eq!(
                exported.state.players[owner.index()].hand.len(),
                state.players[owner.index()].hand.len(),
                "{at}"
            );
            // The token is in no exported hand or library vector. (The
            // engine keeps `zone == Hand` on a ceased token, so a viewer's own
            // tracked token object may still carry that zone; the zone
            // vectors are what the export places.)
            for player in [PlayerId::P0, PlayerId::P1] {
                let placed = &exported.state.players[player.index()];
                for id in placed.hand.iter().chain(&placed.library) {
                    assert!(
                        !exported.state.objects.get(*id).v4.is_token,
                        "{at}: a token is still placed for {player:?}"
                    );
                }
            }
        }
    }
}

/// Issue 713: Snap returns an opposing token to its owner's hand and its land
/// untap then poses a decision before the next state-based sweep removes the
/// token. Both seats export that decision.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn bounced_token_in_hand_exports_for_both_seats() {
    check_bounced_token("v1", export_v1_default);
}

/// Issue 713 under the other export modes: they share the tracking and the
/// placement of v1, after v2's event-time visibility checks.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn bounced_token_in_hand_exports_in_every_later_mode() {
    for (mode, export) in &EXPORT_MODES[1..] {
        check_bounced_token(mode, *export);
    }
}

/// A two-player game at P0's first decision in its first main phase, after
/// the players drew in `draws` order (each draw takes the top of that
/// player's list).
fn copy_game(lists: &[Vec<u16>; 2], draws: &[PlayerId]) -> crate::state::GameState {
    copy_game_starting(lists, draws, PlayerId::P0)
}

/// The starting player's first main phase, after the specified draws.
fn copy_game_starting(
    lists: &[Vec<u16>; 2],
    draws: &[PlayerId],
    starting: PlayerId,
) -> crate::state::GameState {
    use crate::card_def::CARD_DEFS;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    let mut state = crate::state::GameState::new_from_libraries_with_starting_player_v1(
        &lists[0],
        &lists[1],
        |id| CARD_DEFS[usize::from(id)].name.to_string(),
        1,
        starting,
    );
    state.reveal_meaning_v3.enable();
    for player in draws {
        propose_and_commit(&mut state, ProposedEvent::draw(*player));
    }
    let mut decision = advance_until_decision(&mut state);
    while state.step != crate::state::Step::Main1 {
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        decision = advance_until_decision(&mut state);
    }
    assert!(
        matches!(
            decision,
            Decision::CastSpellOrPass { player, .. } if player == starting
        ),
        "{decision:?}"
    );
    state
}

/// Only the audited Pauper pool can forget an entry that differs from
/// the land-play count. Either player's public list can introduce Blaze.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn landfall_survives_export_when_either_deck_can_use_it() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};

    let island = card_id_by_name("Island").unwrap();
    let blaze = card_id_by_name("Searing Blaze").unwrap();
    for holder in [None, Some(PlayerId::P0), Some(PlayerId::P1)] {
        let mut lists = [vec![island; 4], vec![island; 4]];
        if let Some(player) = holder {
            lists[player.index()][3] = blaze;
        }
        let mut state = copy_game(&lists, &[PlayerId::P0]);
        // P1 receives a land by effect, then P0 plays one normally.
        let placed = state.players[1].library[0];
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change_to_battlefield_tapped(placed),
        );
        let played = hand_card(&state, PlayerId::P0, island);
        issue_and_step_for_test(&mut state, Action::PlayLand(played)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.land_entries_this_turn_v1(), [true, true]);
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{mode}, viewer {viewer:?}, Blaze in {holder:?}");
                let out = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|e| panic!("{at}: {e:?}"));
                assert_eq!(
                    out.state.land_entries_this_turn_v1.is_some(),
                    holder.is_some(),
                    "{at}"
                );
                assert_eq!(
                    out.state.land_entries_this_turn_v1(),
                    [true, holder.is_some()],
                    "{at}"
                );
                assert_eq!(out.state.players[0].lands_played_this_turn, 1, "{at}");
                assert_eq!(out.state.players[1].lands_played_this_turn, 0, "{at}");
            }
        }
        assert_eq!(state.land_entries_this_turn_v1(), [true, true]);
    }
}

/// The export gives a saved copy order the new numbers of its permanent and
/// of an Assimilation Aegis, and the Aegis copy's new timestamp. The order
/// itself stays.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn copy_order_is_exported_with_new_numbers() {
    use super::rewrite::{has_tag, tagged_value, ClassV1, RefV1, WalkerV1};
    use crate::copy_order_v1::{CopyKindV1, CopyOrderV1, CopyRowV1};
    use crate::ids::ObjectId;
    use crate::state::ObjectLinkV4;

    let link = |object, zone_change_count| ObjectLinkV4 {
        object: ObjectId(object),
        zone_change_count,
    };
    let order = |host, aegis, attachment_timestamp| CopyOrderV1 {
        rows: vec![CopyRowV1 {
            host,
            copies: vec![
                CopyKindV1::Stage,
                CopyKindV1::Aegis {
                    aegis,
                    attachment_timestamp,
                },
                CopyKindV1::Woodland,
            ],
        }],
    };
    let mut value = tagged_value(&order(link(7, 3), link(9, 2), 40));
    let mut resolve = |found: RefV1| {
        let (object, generation) = match (found.object.0, found.generations.as_slice()) {
            (7, [3]) => (1, 1),
            (9, [2]) => (2, 0),
            other => panic!("unexpected reference {other:?}"),
        };
        Ok(Some((object, vec![generation])))
    };
    let mut timestamp = |old: u64| (old == 40).then_some(5);
    WalkerV1 {
        resolve: &mut resolve,
        timestamp: &mut timestamp,
        slot: 0,
        check_pairs: true,
        self_object: None,
        item_self_paid: None,
        container: None,
        container_seq: None,
        seq_next: 0,
        membership: false,
        turn_scoped: false,
        announcing: false,
        in_cast_origin_route: false,
    }
    .walk(&mut value, ClassV1::Live, "copy_order")
    .unwrap_or_else(|error| panic!("{error:?}"));
    assert!(!has_tag(&value));
    assert_eq!(
        serde_json::from_value::<CopyOrderV1>(value).unwrap(),
        order(link(1, 1), link(2, 0), 5)
    );
}

/// A cleanup discard binds the complete current hand. Its projected copy
/// must name the exported hand, including anonymous opponent slots.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn cleanup_discard_rebinds_the_exported_hand_for_both_viewers() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{
        advance_until_decision, issue_and_step_for_test, ordinary_cleanup_v1, Action, Decision,
    };
    use crate::event::{install_color_damage_prevention, propose_and_commit, ProposedEvent};
    use crate::mana::ManaColor;
    use crate::state::{GameState, Zone};

    fn play_discard(state: &mut GameState, actor: PlayerId, at: &str) {
        let decision = advance_until_decision(state);
        let Decision::Discard {
            player,
            count: 1,
            choices,
        } = decision
        else {
            panic!("{at}: expected cleanup discard, got {decision:?}")
        };
        assert_eq!(player, actor, "{at}");
        assert_eq!(choices, state.players[actor.index()].hand, "{at}");
        assert_eq!(choices.len(), 8, "{at}");
        assert_eq!(state.engine.active_replacements.len(), 1, "{at}");
        issue_and_step_for_test(state, Action::Discard(vec![choices[0]])).unwrap();
        assert_eq!(state.players[actor.index()].hand.len(), 7, "{at}");
        assert!(
            matches!(
                advance_until_decision(state),
                Decision::CastSpellOrPass { .. }
            ),
            "{at}"
        );
        assert!(state.engine.active_replacements.is_empty(), "{at}");
    }

    let island = card_id_by_name("Island").unwrap();
    let snap = card_id_by_name("Snap").unwrap();
    let strands = card_id_by_name("Prismatic Strands").unwrap();
    let lists = [(); 2].map(|()| {
        vec![
            island, snap, island, snap, island, snap, island, snap, strands, island,
        ]
    });
    for actor in [PlayerId::P0, PlayerId::P1] {
        for cast_from_hand in [false, true] {
            let draws = if cast_from_hand { 9 } else { 8 };
            let mut state = copy_game_starting(&lists, &[actor; 9][..draws], actor);
            let source = if cast_from_hand {
                let id = hand_card(&state, actor, strands);
                state.players[actor.index()].mana_pool[ManaColor::W.pool_index()] = 3;
                issue_and_step_for_test(&mut state, Action::CastSpell(id)).unwrap();
                id
            } else {
                // Isolate the hidden-hand binding from the shield's epochless
                // source. Put Strands straight into public view without a hand
                // transition and install the same red prevention effect.
                let id = state.players[actor.index()].library[0];
                assert_eq!(state.objects.get(id).card_def, strands);
                propose_and_commit(&mut state, ProposedEvent::zone_change(id, Zone::Graveyard));
                install_color_damage_prevention(&mut state, id, ManaColor::R).unwrap();
                id
            };
            for _ in 0..32 {
                let answer = match advance_until_decision(&mut state) {
                    Decision::ChooseEffectOption {
                        source: id,
                        option_count: 5,
                        ..
                    } if id == source => Action::ChooseEffectOption(3),
                    Decision::Discard {
                        player, count: 1, ..
                    } if player == actor => break,
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![]),
                    Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![]),
                    decision => panic!("unexpected decision before cleanup: {decision:?}"),
                };
                issue_and_step_for_test(&mut state, answer).unwrap();
            }
            assert!(!state.engine.ordinary_cleanup_v1.is_empty());
            assert_eq!(state.engine.active_replacements.len(), 1);
            // A real cast must resume through the native save in every catalog,
            // including the FDN stack-departure snapshot.
            let mut restored =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            play_discard(&mut restored, actor, "native restore");
            let mut stale = state.clone();
            stale.players[actor.index()].hand.swap(0, 1);
            for (mode, export) in EXPORT_MODES {
                for viewer in [actor, actor.opponent()] {
                    let at = format!(
                        "{mode}, actor {actor:?}, viewer {viewer:?}, cast {cast_from_hand}"
                    );
                    if cast_from_hand && viewer != actor {
                        // The active replacement names the spell that left the
                        // opponent's hand. Rebinding the discard must never
                        // authorize that separate live reference.
                        assert_export_refused(
                            export(&token_input(&state, viewer, &lists)),
                            RefusalCodeV1::R1,
                            super::export::R1_SAME_NAME_HAND_DETAIL,
                            &at,
                        );
                        continue;
                    }
                    assert_export_refused(
                        export(&token_input(&stale, viewer, &lists)),
                        RefusalCodeV1::R2,
                        "ordinary cleanup discard lost its exact current hand obligation",
                        &at,
                    );
                    let result = export(&token_input(&state, viewer, &lists));
                    let exported = result.unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let mut projected = exported.state;
                    let hand = &projected.players[actor.index()].hand;
                    assert_eq!(hand.len(), 8, "{at}");
                    if viewer != actor {
                        for id in hand {
                            assert!(
                                matches!(
                                    exported.handles[id.0 as usize],
                                    HandleV1::U { owner, pinned: false, known_name: false, .. }
                                        if owner == actor.0
                                ),
                                "{at}: disclosed an anonymous hand slot"
                            );
                        }
                    }
                    let pending = projected.engine.pending_discard.as_ref().unwrap();
                    assert_eq!((pending.player, pending.count), (actor, 1), "{at}");
                    ordinary_cleanup_v1::validate_discard(&projected, pending).unwrap();
                    play_discard(&mut projected, actor, &at);
                }
            }
        }
    }
}

/// Three draws each, alternating from P0.
const ALTERNATE_THREE: [PlayerId; 6] = [
    PlayerId::P0,
    PlayerId::P1,
    PlayerId::P0,
    PlayerId::P1,
    PlayerId::P0,
    PlayerId::P1,
];

/// The card of `def` in `player`'s hand.
fn hand_card(state: &crate::state::GameState, player: PlayerId, def: u16) -> crate::ids::ObjectId {
    *state.players[player.index()]
        .hand
        .iter()
        .find(|id| state.objects.get(**id).card_def == def)
        .expect("the card is in hand")
}

/// Passes priority until the stack is empty, and returns the decision the
/// last resolution left.
#[cfg(not(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
)))]
fn pass_until_stack_empty(state: &mut crate::state::GameState) -> crate::engine::Decision {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    loop {
        let decision = advance_until_decision(state);
        if state.stack.is_empty() {
            return decision;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => {
                issue_and_step_for_test(state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision while the stack resolves: {other:?}"),
        }
    }
}

/// Asserts that the export refuses with exactly `code` and `detail`, and
/// publishes no payload.
fn assert_export_refused(
    result: Result<InfosetV1, ExportErrorV1>,
    code: RefusalCodeV1,
    detail: &str,
    at: &str,
) {
    match result {
        Err(ExportErrorV1::Refused { code: c, detail: d }) if c == code && d == detail => {}
        other => panic!("{at}: {:?}", other.map(|exported| exported.sha256)),
    }
}

/// A session to configure imports with (`PayloadV1::import` builds the same
/// kind from a payload's deck ids).
#[cfg(not(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
)))]
fn import_template() -> FastActorSessionV1 {
    FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
        1,
        1,
        2_000,
        20_000,
        ["Wildfire".into(), "Wildfire".into()],
    )
    .expect("a template session")
}

/// The payload of `exported`, made from a session over `native`'s position,
/// round-trips through its bytes, imports, presents a decision, and steps
/// its first legal action without a halt (`resume_with`): the published
/// payload loads and play resumes.
#[cfg(not(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
)))]
fn import_and_resume(
    template: &FastActorSessionV1,
    native: &crate::state::GameState,
    exported: &InfosetV1,
    viewer: PlayerId,
    at: &str,
) {
    let live =
        FastActorSessionV1::import_infoset_with_surface_v1(template, native.clone(), 0, None);
    let payload = PayloadV1::new(exported, &live, viewer, 0)
        .unwrap_or_else(|| panic!("{at}: the position makes a payload"));
    let payload = PayloadV1::from_bytes(&payload.to_bytes())
        .unwrap_or_else(|error| panic!("{at}: the payload round-trips: {error}"));
    let mut imported = payload
        .import()
        .unwrap_or_else(|error| panic!("{at}: the payload imports: {error}"));
    resume_with(&mut imported, 0).unwrap_or_else(|error| panic!("{at}: {error}"));
}

/// Steps candidate `index` of `session`'s current decision. Play must go on:
/// a halt comes back from `step` as a terminal classified `Halted`
/// (rl.rs:1884-1888), not as an error, so it is refused here too.
#[cfg(not(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
)))]
fn resume_with(
    session: &mut FastActorSessionV1,
    index: u32,
) -> Result<FastActorResponseV1, String> {
    let FastActorResponseV1::Decision(decision) = session.current_response() else {
        return Err(format!(
            "the current response is not a decision: {:?}",
            session.current_response()
        ));
    };
    let response = session
        .step(decision.episode_id, decision.step, index)
        .map_err(|error| format!("the decision does not step: {error:?}"))?;
    match &response {
        FastActorResponseV1::Terminal(terminal)
            if terminal.terminal_classification == crate::rl::TerminalClassificationV1::Halted =>
        {
            Err(format!(
                "play halts after the decision: {}",
                terminal.terminal_reason
            ))
        }
        _ => Ok(response),
    }
}

#[cfg(feature = "eternal-fixtures")]
fn check_glint_hawk_after_removal(
    removal: &str,
    color: crate::mana::ManaColor,
    generic: u8,
    destination: crate::state::Zone,
) {
    use crate::card_def::card_id_by_name;
    use crate::engine::{
        advance_until_decision, issue_and_step_for_test, Action, Decision, OptionalCostChoice,
    };
    use crate::event::CommittedEvent;
    use crate::mana::ManaColor;
    use crate::state::{GameState, StackItemKind, Target, Zone};

    let id = |name| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Lotus Petal"),
            id("Mental Note"),
            id("Unearth"),
            id("Glint Hawk"),
            id("Mountain"),
            id("Plains"),
        ],
        vec![id(removal), id("Island"), id("Forest")],
    ];
    let mut state = copy_game(&lists, &ALTERNATE_THREE);
    let hawk = state.players[0].library[0];
    assert_eq!(state.objects.get(hawk).card_def, id("Glint Hawk"));
    let artifact = hand_card(&state, PlayerId::P0, id("Lotus Petal"));
    let note = hand_card(&state, PlayerId::P0, id("Mental Note"));
    let unearth = hand_card(&state, PlayerId::P0, id("Unearth"));
    let spell = hand_card(&state, PlayerId::P1, id(removal));
    let pass_both = |state: &mut GameState| {
        for player in [PlayerId::P0, PlayerId::P1] {
            assert!(matches!(
                advance_until_decision(state),
                Decision::CastSpellOrPass { player: actor, .. } if actor == player
            ));
            issue_and_step_for_test(state, Action::Pass).unwrap();
        }
    };
    issue_and_step_for_test(&mut state, Action::CastSpell(artifact)).unwrap();
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(artifact).zone, Zone::Battlefield);

    // Bring Hawk in from the graveyard so its offer can name it in the
    // opponent's export. Casting it from hand would cause a hand refusal.
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(note)).unwrap();
    pass_both(&mut state);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectTargets { player: PlayerId::P0, legal_targets, .. }
            if legal_targets.contains(&Target::Object(hawk))
    ));
    issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(Target::Object(hawk))).unwrap();
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(hawk).zone, Zone::Graveyard);

    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(unearth)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(hawk))).unwrap();
    pass_both(&mut state);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P0,
            ..
        }
    ));
    assert_eq!(state.objects.get(hawk).zone, Zone::Battlefield);
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].kind, StackItemKind::TriggeredAbility);
    assert_eq!(state.stack[0].source, hawk);

    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P1,
            ..
        }
    ));
    state.players[1].mana_pool[color.pool_index()] = 1;
    state.players[1].mana_pool[ManaColor::C.pool_index()] = generic;
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(hawk))).unwrap();
    let offer = pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(hawk).zone, destination);
    assert_eq!(
        offer,
        Decision::ChooseOptionalCost {
            player: PlayerId::P0,
            discard_payable: false,
            sacrifice_payable: false,
            return_permanent_payable: true,
        }
    );
    let pending = state.engine.pending_optional_cost.as_ref().unwrap();
    assert_eq!(pending.source, hawk);
    assert_eq!(pending.spell_resume, None);

    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(advance_until_decision(&mut restored), offer);
    issue_and_step_for_test(
        &mut restored,
        Action::ChooseOptionalCost(OptionalCostChoice::ReturnPermanent),
    )
    .unwrap();
    assert_eq!(restored.objects.get(artifact).zone, Zone::Hand);
    assert_eq!(restored.objects.get(hawk).zone, destination);

    let entry = state
        .engine
        .event_history
        .iter()
        .position(|event| {
            matches!(event, CommittedEvent::ZoneChange { object, to: Zone::Battlefield, .. }
                if *object == hawk)
        })
        .expect("Hawk entered before its trigger resolved");
    let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
    for viewer in [PlayerId::P0, PlayerId::P1] {
        let at = format!("{removal}, viewer {viewer:?}");
        let exported = export_v3(&token_input(&state, viewer, &lists));
        if destination == Zone::Hand && viewer == PlayerId::P1 {
            assert_export_refused(
                exported,
                RefusalCodeV1::R1,
                super::export::R1_SAME_NAME_HAND_DETAIL,
                &at,
            );
            continue;
        }
        let exported = exported.unwrap_or_else(|error| panic!("{at}: {error:?}"));
        let pending = exported
            .state
            .engine
            .pending_optional_cost
            .as_ref()
            .unwrap();
        let CommittedEvent::ZoneChange {
            object,
            to: Zone::Battlefield,
            ..
        } = &exported.state.engine.event_history[entry]
        else {
            panic!("{at}: expected Hawk's entry");
        };
        assert_ne!(
            *object, pending.source,
            "{at}: the entry names the earlier object"
        );
        assert!(matches!(
            exported.handles[object.0 as usize],
            HandleV1::H { .. }
        ));

        let payload = PayloadV1::new(&exported, &live, viewer, 0).unwrap();
        let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
        let mut imported = payload
            .import()
            .unwrap_or_else(|error| panic!("{at}: {error}"));
        // Decline is the first choice and returning the artifact is the second.
        let response =
            resume_with(&mut imported, 1).unwrap_or_else(|error| panic!("{at}: {error}"));
        assert!(
            matches!(response, FastActorResponseV1::Decision(_)),
            "{at}: {response:?}"
        );
        let resumed = imported.game_state();
        assert!(resumed.engine.pending_optional_cost.is_none());
        assert_eq!(resumed.objects.get(pending.source).zone, destination);
        hand_card(resumed, PlayerId::P0, id("Lotus Petal"));
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn destroyed_glint_hawk_optional_cost_restores_and_exports() {
    check_glint_hawk_after_removal(
        "Cast Down",
        crate::mana::ManaColor::B,
        1,
        crate::state::Zone::Graveyard,
    );
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn exiled_glint_hawk_optional_cost_restores_and_exports() {
    check_glint_hawk_after_removal(
        "Swords to Plowshares",
        crate::mana::ManaColor::W,
        0,
        crate::state::Zone::Exile,
    );
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn bounced_glint_hawk_optional_cost_restores_and_exports_for_owner() {
    check_glint_hawk_after_removal(
        "Snap",
        crate::mana::ManaColor::U,
        1,
        crate::state::Zone::Hand,
    );
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn retraced_highway_robbery_exports_after_relic_exiles_the_discarded_land() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
    use crate::mana::ManaColor;
    use crate::rl::ActionSemanticV1;
    use crate::state::{GameState, SpellCastRouteV4, Zone};

    fn alter_offer(state: &mut GameState, offer_index: usize) {
        let Some(CommittedEvent::SpellResolutionOptionalCostOfferedV1 { item, .. }) =
            state.engine.event_history.get_mut(offer_index)
        else {
            panic!("missing Highway Robbery offer");
        };
        item.v4.paid_cost_refs[0].zone_change_count += 1;
    }

    const DIFFERENT_OFFER: &str = "resolving spell row differs from the row its offer kept";
    let p0 = PlayerId::P0;
    let p1 = PlayerId::P1;
    let id = |name| card_id_by_name(name).unwrap();
    let lists = [
        [
            "Wrenn and Six",
            "Mountain",
            "Plains",
            "Highway Robbery",
            "Forest",
            "Swamp",
        ]
        .map(id)
        .to_vec(),
        [id("Relic of Progenitus"), id("Island"), id("Island")].to_vec(),
    ];
    let mut state = copy_game(&lists, &[p0, p1, p0, p0]);
    let wrenn = hand_card(&state, p0, id("Wrenn and Six"));
    let land = hand_card(&state, p0, id("Mountain"));
    let relic = hand_card(&state, p1, id("Relic of Progenitus"));
    // Highway Robbery goes to the graveyard without passing through a hand.
    let robbery = state.players[0].library[0];
    assert_eq!(state.objects.get(robbery).card_def, id("Highway Robbery"));
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(robbery, Zone::Graveyard),
    );
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(relic, Zone::Battlefield),
    );

    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(wrenn)).unwrap();
    pass_until_stack_empty(&mut state);
    crate::planeswalker_v1::change_loyalty(&mut state, wrenn, 4);
    // #1070 (round 20): the direct loyalty edit follows the driver's
    // issued decision, which the issued-world fingerprint cannot see.
    // Re-issue at the same point (same turn, step and priority holder, no
    // game action) so the edited loyalty's ability is offered.
    let point = (state.turn, state.step, state.priority_player);
    let history = state.engine.event_history.len();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player, .. } if player == point.2
    ));
    assert_eq!((state.turn, state.step, state.priority_player), point);
    assert_eq!(state.engine.event_history.len(), history);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(wrenn, 2)).unwrap();
    pass_until_stack_empty(&mut state);

    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(robbery)).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::ChooseCostTargets { ref candidates, .. }
        if candidates.contains(&land)),
        "{decision:?}"
    );
    issue_and_step_for_test(&mut state, Action::ChooseCostTarget(land)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P0,
            ..
        }
    ));
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, robbery);
    assert_eq!(
        item.v4
            .source_contract
            .unwrap()
            .spell_cast_origin
            .unwrap()
            .route,
        SpellCastRouteV4::RetraceV1,
    );
    let [paid] = item.v4.paid_cost_refs.as_slice() else {
        panic!("retrace should have one land payment");
    };
    assert_eq!(paid.object, land);
    assert_eq!(paid.zone, Zone::Graveyard);
    assert_eq!(
        paid.zone_change_count,
        state.objects.get(land).zone_change_count
    );

    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass {
            player: PlayerId::P1,
            ..
        }
    ));
    state.players[1].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::ActivateAbility(relic, 1)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(state.stack.len(), 2);
    let offer = loop {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            decision => break decision,
        }
    };
    assert!(
        matches!(
            offer,
            Decision::ChooseOptionalCost {
                player: PlayerId::P0,
                discard_payable: true,
                ..
            }
        ),
        "{offer:?}"
    );
    assert_eq!(state.objects.get(land).zone, Zone::Exile);
    let item = state.stack.last().unwrap();
    assert!(
        item.v4.paid_cost_refs[0].zone_change_count < state.objects.get(land).zone_change_count
    );
    let offer_index = state.engine.event_history.iter().position(|event| {
        matches!(event, CommittedEvent::SpellResolutionOptionalCostOfferedV1 { item: offered, .. } if offered.as_ref() == item)
    }).expect("the genuine offer kept the resolving spell row");

    let template = import_template();
    let mut altered = state.clone();
    alter_offer(&mut altered, offer_index);
    for viewer in [p0, p1] {
        for (mode, export) in EXPORT_MODES {
            let at = format!("{viewer:?} {mode}");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let payload = PayloadV1::new(&exported, &template, viewer, 0).expect("payload");
            let mut imported = PayloadV1::from_bytes(&payload.to_bytes())
                .and_then(|payload| payload.import())
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            let imported_state = imported.game_state();
            let item = imported_state.stack.last().unwrap();
            let source = item.source;
            let paid = item.v4.paid_cost_refs[0];
            let exiled = imported_state.objects.get(paid.object);
            assert_eq!(exiled.card_def, id("Mountain"), "{at}");
            assert_eq!(exiled.zone, Zone::Exile, "{at}");
            assert_eq!(paid.zone, Zone::Graveyard, "{at}");
            assert!(paid.zone_change_count < exiled.zone_change_count, "{at}");
            let decline = imported
                .diagnostic_current_action_semantics()
                .unwrap()
                .iter()
                .position(|action| {
                    matches!(
                        action,
                        ActionSemanticV1::ChooseOptionalCostUse {
                            use_cost: false,
                            ..
                        }
                    )
                })
                .expect("decline Highway Robbery's offer");
            let after = resume_with(&mut imported, decline as u32)
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            assert!(
                matches!(after, FastActorResponseV1::Decision(_)),
                "{at}: {after:?}"
            );
            let resumed = imported.game_state();
            assert!(
                resumed.stack.is_empty() && resumed.engine.pending_optional_cost.is_none(),
                "{at}"
            );
            assert_eq!(resumed.objects.get(source).zone, Zone::Graveyard, "{at}");
            assert_eq!(resumed.objects.get(paid.object).zone, Zone::Exile, "{at}");

            assert_export_refused(
                export(&token_input(&altered, viewer, &lists)),
                RefusalCodeV1::R2,
                &format!(
                    "the export's stack continuation does not authenticate: {DIFFERENT_OFFER}"
                ),
                &at,
            );
            if viewer == p0 && mode == "v1" {
                let mut altered = exported.state;
                alter_offer(&mut altered, offer_index);
                let mut payload = payload;
                payload.state = serde_json::to_value(&altered).unwrap();
                payload.state_sha256 = super::export::canonical_digest_with_schema(
                    &altered,
                    &payload.handles,
                    &payload.schema,
                );
                payload.sha256 = payload.envelope_digest();
                assert_eq!(
                    payload.import().err(),
                    Some(format!("payload stack spell: {DIFFERENT_OFFER}"))
                );
            }
        }
    }
}

/// #1552: the engine keeps loyalty in a map keyed by the planeswalker, and
/// each entry names that planeswalker again. With one on the battlefield, or
/// one on each side, both viewers export in every mode. In the original game
/// and in each imported one, Oko then goes up to six and makes a Food.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1552_games_with_planeswalkers_export_and_resume() {
    use crate::card_def::{card_id_by_name, CARD_DEFS};
    use crate::engine::{advance_until_decision, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::planeswalker_v1::loyalty;
    use crate::rl::ActionSemanticV1;
    use crate::state::Zone;

    const OKO: &str = "Oko, Thief of Crowns";
    const WRENN: &str = "Wrenn and Six";
    let id = |name: &str| card_id_by_name(name).unwrap();
    // Uses Oko's first ability, then lists every permanent of both
    // players with its loyalty.
    let go_up = |session: &mut FastActorSessionV1, player: PlayerId, at: &str| {
        let oko = *session.game_state().players[player.index()]
            .battlefield
            .iter()
            .find(|&&card| session.game_state().objects.get(card).card_def == id(OKO))
            .unwrap_or_else(|| panic!("{at}: Oko is in play"));
        let mut answer = |wanted: &dyn Fn(&ActionSemanticV1) -> bool| {
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let index = menu
                .iter()
                .position(wanted)
                .unwrap_or_else(|| panic!("{at}: {menu:?}"));
            resume_with(session, index as u32).unwrap_or_else(|error| panic!("{at}: {error}"));
            session.game_state().stack.is_empty()
        };
        let mut resolved = answer(&|action| {
            matches!(action, ActionSemanticV1::ActivateAbility { source, ability_index: 0, .. }
                if source.arena_id == oko.0)
        });
        while !resolved {
            resolved = answer(&|action| matches!(action, ActionSemanticV1::Pass { .. }));
        }
        let state = session.game_state();
        assert_eq!(loyalty(state, oko), Some(6), "{at}");
        [PlayerId::P0, PlayerId::P1].map(|player| {
            let mut seen: Vec<_> = state.players[player.index()]
                .battlefield
                .iter()
                .map(|&card| {
                    let def = usize::from(state.objects.get(card).card_def);
                    (CARD_DEFS[def].name, loyalty(state, card))
                })
                .collect();
            seen.sort_unstable();
            seen
        })
    };
    let template = import_template();
    for me in [PlayerId::P0, PlayerId::P1] {
        let opponent = me.opponent();
        let mut lists = [Vec::new(), Vec::new()];
        lists[me.index()] = vec![id(OKO), id("Island"), id("Island")];
        lists[opponent.index()] = vec![id(WRENN), id("Island"), id("Island")];
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        for (player, name) in [(me, OKO), (opponent, WRENN)] {
            let walker = hand_card(&state, player, id(name));
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(walker, Zone::Battlefield),
            );
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { player, .. } if player == me
            ));
            let at = format!("{me:?}, after {name}");
            let mut original = FastActorSessionV1::import_infoset_with_surface_v1(
                &template,
                state.clone(),
                0,
                None,
            );
            let expected = go_up(&mut original, me, &at);
            assert_eq!(expected[me.index()].len(), 2, "{at}: Oko and the Food");
            let wrenn = (name == WRENN).then_some((WRENN, Some(3)));
            assert!(expected[opponent.index()].iter().copied().eq(wrenn), "{at}");
            for (mode, export) in EXPORT_MODES {
                for viewer in [PlayerId::P0, PlayerId::P1] {
                    let at = format!("{at}, {mode}, {viewer:?}");
                    let exported = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload =
                        PayloadV1::new(&exported, &template, viewer, 0).expect("a payload");
                    let mut imported = PayloadV1::from_bytes(&payload.to_bytes())
                        .and_then(|payload| payload.import())
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                    assert_eq!(go_up(&mut imported, me, &at), expected, "{at}");
                }
            }
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
const REANIMATED_HAWK_OFFER: crate::engine::Decision =
    crate::engine::Decision::ChooseOptionalCost {
        player: PlayerId::P1,
        discard_payable: false,
        sacrifice_payable: false,
        return_permanent_payable: true,
    };

/// P1 reanimates P0's Hawk, then P0 regains it with Dominate before its
/// enters ability resolves. P1 can still return an artifact to pay for it.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn reanimated_glint_hawk_offer() -> (crate::state::GameState, [Vec<u16>; 2]) {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::CommittedEvent;
    use crate::mana::ManaColor;
    use crate::state::{GameState, StackItemKind, Target, Zone};
    const P0: PlayerId = PlayerId::P0;
    const P1: PlayerId = PlayerId::P1;

    let [p0, p1] = [
        ["Mental Note", "Dominate", "Glint Hawk", "Island", "Plains"],
        ["Lotus Petal", "Reanimate", "Swamp", "Island", "Forest"],
    ]
    .map(|cards| cards.map(|name| card_id_by_name(name).unwrap()));
    let lists = [p0.to_vec(), p1.to_vec()];
    let mut state = copy_game_starting(&lists, &[P0, P1, P0, P1], P1);
    let note = hand_card(&state, P0, p0[0]);
    let dominate = hand_card(&state, P0, p0[1]);
    let hawk = state.players[P0.index()].library[0];
    assert_eq!(state.objects.get(hawk).card_def, p0[2]);
    let petal = hand_card(&state, P1, p1[0]);
    let reanimate = hand_card(&state, P1, p1[1]);

    let pass = |state: &mut GameState, expected| {
        let decision = advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { player, .. } if player == expected),
            "{decision:?}"
        );
        issue_and_step_for_test(state, Action::Pass).unwrap();
    };
    issue_and_step_for_test(&mut state, Action::CastSpell(petal)).unwrap();
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(petal).zone, Zone::Battlefield);

    // Mill Hawk into a public graveyard without moving it through hand.
    pass(&mut state, P1);
    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(note)).unwrap();
    pass(&mut state, P0);
    pass(&mut state, P1);
    let mill = advance_until_decision(&mut state);
    assert!(matches!(
        mill,
        Decision::ChooseEffectTargets { player: P0, legal_targets, .. }
            if legal_targets.contains(&Target::Object(hawk))
    ));
    issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(Target::Object(hawk))).unwrap();
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(hawk).zone, Zone::Graveyard);

    state.players[P1.index()].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(reanimate)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(hawk))).unwrap();
    pass(&mut state, P1);
    pass(&mut state, P0);
    pass(&mut state, P1);
    let [trigger] = state.stack.as_slice() else {
        panic!("only Hawk's enters ability should be on the stack");
    };
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!(trigger.source, hawk);
    assert_eq!(trigger.controller, P1);
    assert_eq!(state.objects.get(hawk).controller, P1);

    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 2;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(dominate)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(hawk))).unwrap();
    assert_eq!(pass_until_stack_empty(&mut state), REANIMATED_HAWK_OFFER);
    let permanent = state.objects.get(hawk);
    assert_eq!(
        (permanent.owner, permanent.controller, permanent.zone),
        (P0, P0, Zone::Battlefield)
    );
    assert!(state.engine.event_history.iter().all(|event| !matches!(
        event,
        CommittedEvent::ZoneChange { object, from: Zone::Battlefield, .. } if *object == hawk
    )));
    let pending = state.engine.pending_optional_cost.as_ref().unwrap();
    assert_eq!(
        (pending.source, pending.player, pending.spell_resume),
        (hawk, P1, None)
    );
    (state, lists)
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn reanimated_glint_hawk_offer_restores_after_control_changes() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{
        advance_until_decision, issue_and_step_for_test, Action, Decision, OptionalCostChoice,
    };
    use crate::state::{GameState, Zone};

    let (native, _) = reanimated_glint_hawk_offer();
    let hawk = native.engine.pending_optional_cost.as_ref().unwrap().source;
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&native).unwrap()).unwrap();
    assert_eq!(advance_until_decision(&mut restored), REANIMATED_HAWK_OFFER);
    issue_and_step_for_test(
        &mut restored,
        Action::ChooseOptionalCost(OptionalCostChoice::ReturnPermanent),
    )
    .unwrap();
    assert!(restored.engine.pending_optional_cost.is_none());
    assert_eq!(restored.objects.get(hawk).zone, Zone::Battlefield);
    assert_eq!(restored.objects.get(hawk).controller, PlayerId::P0);
    hand_card(
        &restored,
        PlayerId::P1,
        card_id_by_name("Lotus Petal").unwrap(),
    );
    assert!(matches!(
        advance_until_decision(&mut restored),
        Decision::CastSpellOrPass { .. }
    ));
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn reanimated_glint_hawk_offer_exports_after_control_changes() {
    use crate::card_def::card_id_by_name;
    use crate::engine::OptionalCostChoice;
    use crate::rl::ActionSemanticV1;
    use crate::state::Zone;

    let (native, lists) = reanimated_glint_hawk_offer();
    let live = FastActorSessionV1::from_v3_fixture_state(native.clone());
    for (mode, export) in EXPORT_MODES {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let at = format!("{mode}, viewer {viewer:?}");
            let exported = export(&token_input(&native, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let payload = PayloadV1::new(&exported, &live, viewer, 0).unwrap();
            let mut imported = PayloadV1::from_bytes(&payload.to_bytes())
                .and_then(|payload| payload.import())
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            let hawk = imported
                .game_state()
                .engine
                .pending_optional_cost
                .as_ref()
                .unwrap()
                .source;
            let pay = imported
                .diagnostic_current_action_semantics()
                .unwrap()
                .iter()
                .position(|action| {
                    matches!(
                        action,
                        ActionSemanticV1::ChooseOptionalCostWhich {
                            actor: PlayerSeatV1::P1,
                            choice: OptionalCostChoice::ReturnPermanent,
                        }
                    )
                })
                .expect("P1 can return the artifact");
            assert!(
                matches!(
                    resume_with(&mut imported, pay as u32)
                        .unwrap_or_else(|error| panic!("{at}: {error}")),
                    FastActorResponseV1::Decision(_)
                ),
                "{at}"
            );
            let resumed = imported.game_state();
            assert!(resumed.engine.pending_optional_cost.is_none(), "{at}");
            assert_eq!(resumed.objects.get(hawk).zone, Zone::Battlefield, "{at}");
            assert_eq!(resumed.objects.get(hawk).controller, PlayerId::P0, "{at}");
            hand_card(
                resumed,
                PlayerId::P1,
                card_id_by_name("Lotus Petal").unwrap(),
            );
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn resolved_retrace_offer_exports_after_reclamation_shuffles_the_discarded_land() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{
        advance_until_decision, issue_and_step_for_test, Action, Decision, OptionalCostChoice,
    };
    use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
    use crate::mana::ManaColor;
    use crate::state::{SpellCastRouteV4, Target, Zone};

    let p0 = PlayerId::P0;
    let p1 = PlayerId::P1;
    let id = |name| card_id_by_name(name).unwrap();
    let lists = [
        [
            "Wrenn and Six",
            "Mountain",
            "Plains",
            "Highway Robbery",
            "Forest",
            "Swamp",
        ]
        .map(id)
        .to_vec(),
        ["Krosan Reclamation", "Island", "Forest"].map(id).to_vec(),
    ];
    let mut state = copy_game(&lists, &[p0, p1, p0, p0]);
    let wrenn = hand_card(&state, p0, id("Wrenn and Six"));
    let land = hand_card(&state, p0, id("Mountain"));
    let reclamation = hand_card(&state, p1, id("Krosan Reclamation"));
    let robbery = state.players[0].library[0];
    assert_eq!(state.objects.get(robbery).card_def, id("Highway Robbery"));
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(robbery, Zone::Graveyard),
    );

    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(wrenn)).unwrap();
    pass_until_stack_empty(&mut state);
    crate::planeswalker_v1::change_loyalty(&mut state, wrenn, 4);
    // #1070 (round 20): the direct loyalty edit follows the driver's
    // issued decision, which the issued-world fingerprint cannot see.
    // Re-issue at the same point (same turn, step and priority holder, no
    // game action) so the edited loyalty's ability is offered.
    let point = (state.turn, state.step, state.priority_player);
    let history = state.engine.event_history.len();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player, .. } if player == point.2
    ));
    assert_eq!((state.turn, state.step, state.priority_player), point);
    assert_eq!(state.engine.event_history.len(), history);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(wrenn, 2)).unwrap();
    pass_until_stack_empty(&mut state);

    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(robbery)).unwrap();
    let choice = advance_until_decision(&mut state);
    assert!(
        matches!(choice, Decision::ChooseCostTargets { ref candidates, .. } if candidates.contains(&land)),
        "{choice:?}"
    );
    issue_and_step_for_test(&mut state, Action::ChooseCostTarget(land)).unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::CastSpellOrPass { player, .. } if player == p0)
    );
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, robbery);
    assert_eq!(
        item.v4
            .source_contract
            .unwrap()
            .spell_cast_origin
            .unwrap()
            .route,
        SpellCastRouteV4::RetraceV1
    );
    assert_eq!(item.v4.paid_cost_refs[0].object, land);
    assert_eq!(state.objects.get(land).zone, Zone::Graveyard);

    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::CastSpellOrPass { player, .. } if player == p1)
    );
    state.players[1].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[1].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(reclamation)).unwrap();
    for target in [Target::Player(p0), Target::Object(land)] {
        let choice = advance_until_decision(&mut state);
        assert!(
            matches!(choice, Decision::ChooseTargets { ref legal_targets, .. } if legal_targets.contains(&target)),
            "{choice:?}"
        );
        issue_and_step_for_test(&mut state, Action::ChooseTarget(target)).unwrap();
    }
    let offer = loop {
        match advance_until_decision(&mut state) {
            Decision::ChooseTargets {
                can_finish: true, ..
            } => {
                issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            decision => break decision,
        }
    };
    assert!(
        matches!(offer, Decision::ChooseOptionalCost { player, discard_payable: true, .. } if player == p0),
        "{offer:?}"
    );
    assert_eq!(state.objects.get(land).zone, Zone::Library);
    issue_and_step_for_test(
        &mut state,
        Action::ChooseOptionalCost(OptionalCostChoice::Decline),
    )
    .unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.stack.is_empty() && state.engine.pending_optional_cost.is_none());
    assert_eq!(state.objects.get(robbery).zone, Zone::Graveyard);
    let offer_index = state
        .engine
        .event_history
        .iter()
        .position(|event| {
            matches!(event, CommittedEvent::SpellResolutionOptionalCostOfferedV1 { item, .. }
            if item.source == robbery && item.v4.paid_cost_refs[0].object == land)
        })
        .expect("the finished spell kept its offer in history");

    let template = import_template();
    for viewer in [p0, p1] {
        for (mode, export) in EXPORT_MODES {
            let at = format!("{viewer:?} {mode}");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let CommittedEvent::SpellResolutionOptionalCostOfferedV1 { item, .. } =
                &exported.state.engine.event_history[offer_index]
            else {
                panic!("{at}: missing historical offer");
            };
            let paid = item.v4.paid_cost_refs[0];
            assert!(
                matches!(exported.handles[paid.object.0 as usize], HandleV1::H { e, named: false, .. } if e as usize == offer_index),
                "{at}"
            );
            import_and_resume(&template, &state, &exported, viewer, &at);
        }
    }
}

#[cfg(feature = "standard-magezero-fixtures")]
fn cast_robbery_to_offer(state: &mut crate::state::GameState, robbery: crate::ids::ObjectId) {
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::mana::ManaColor;

    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(state, Action::CastSpell(robbery)).unwrap();
    loop {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                issue_and_step_for_test(state, Action::Pass).unwrap();
            }
            Decision::ChooseOptionalCost {
                player: PlayerId::P0,
                discard_payable: true,
                ..
            } => break,
            other => panic!("expected Highway Robbery's offer, got {other:?}"),
        }
    }
}

/// Decline Highway Robbery, then check the retained offer after the card has
/// left the stack. Its two source fields each need an anonymous handle. The
/// cast and permission epochs inherit their object and need no extra handle.
#[cfg(feature = "standard-magezero-fixtures")]
fn check_archived_robbery_offer(mut state: crate::state::GameState, lists: &[Vec<u16>; 2]) {
    use crate::engine::{
        advance_until_decision, issue_and_step_for_test, Action, Decision, OptionalCostChoice,
    };
    use crate::event::CommittedEvent::SpellResolutionOptionalCostOfferedV1;
    use crate::state::{SpellCastRouteV4, Zone};

    let spell = state.stack.last().unwrap();
    let source = spell.source;
    let id = spell.v4.stack_item_id;
    let mut route = spell
        .v4
        .source_contract
        .unwrap()
        .spell_cast_origin
        .unwrap()
        .route;
    if let SpellCastRouteV4::ExilePermission {
        permission_zone_change_count,
        ..
    } = &mut route
    {
        *permission_zone_change_count = 0;
    }
    issue_and_step_for_test(
        &mut state,
        Action::ChooseOptionalCost(OptionalCostChoice::Decline),
    )
    .unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.stack.is_empty() && state.engine.pending_optional_cost.is_none());
    assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
    let index = state
        .engine
        .event_history
        .iter()
        .position(|event| {
            matches!(event, SpellResolutionOptionalCostOfferedV1 { stack_item_id, .. } if *stack_item_id == id)
        })
        .unwrap();
    let template = import_template();
    for viewer in [PlayerId::P0, PlayerId::P1] {
        for (mode, export) in EXPORT_MODES {
            let at = format!("{viewer:?} {mode} {route:?}");
            let exported = export(&token_input(&state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let SpellResolutionOptionalCostOfferedV1 {
                stack_item_id,
                item,
            } = &exported.state.engine.event_history[index]
            else {
                panic!("{at}: missing historical offer");
            };
            assert_eq!((*stack_item_id, item.v4.stack_item_id), (id, id), "{at}");
            let contract = item.v4.source_contract.unwrap();
            let origin = contract.spell_cast_origin.unwrap();
            assert_eq!(origin.origin_zone_change_count, 0, "{at}");
            assert_eq!(origin.route, route, "{at}");
            let handles: Vec<_> = exported
                .handles
                .iter()
                .enumerate()
                .filter_map(|(i, h)| match h {
                    HandleV1::H { e, j, named } if *e as usize == index => {
                        Some((i as u32, *j, *named))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                handles,
                [(item.source.0, 0, false), (contract.source.0, 1, false)],
                "{at}"
            );
            import_and_resume(&template, &state, &exported, viewer, &at);
        }
    }
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn resolved_hand_offer_exports_only_referenced_handles() {
    use crate::card_def::card_id_by_name;

    let p0 = PlayerId::P0;
    let p1 = PlayerId::P1;
    let id = |name| card_id_by_name(name).unwrap();
    let lists = [
        ["Highway Robbery", "Mountain", "Plains", "Forest"]
            .map(id)
            .to_vec(),
        vec![id("Island"); 4],
    ];
    let mut state = copy_game(&lists, &[p0, p1, p0, p1]);
    let robbery = hand_card(&state, p0, id("Highway Robbery"));
    cast_robbery_to_offer(&mut state, robbery);
    check_archived_robbery_offer(state, &lists);
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn reckless_impulse_optional_cost_offer_exports_and_resumes() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{issue_and_step_for_test, Action};
    use crate::event::CommittedEvent;
    use crate::mana::ManaColor;
    use crate::rl::ActionSemanticV1;
    use crate::state::{GameState, SpellCastRouteV4, Zone};

    fn alter_offer(state: &mut GameState) {
        let history = &mut state.engine.event_history;
        let at = history
            .iter()
            .position(|event| {
                matches!(
                    event,
                    CommittedEvent::SpellResolutionOptionalCostOfferedV1 { .. }
                )
            })
            .expect("the genuine offer is in the history");
        let Some(CommittedEvent::SpellResolutionOptionalCostOfferedV1 { item, .. }) =
            history.get_mut(at)
        else {
            panic!("missing offer at {at}");
        };
        let origin = item
            .v4
            .source_contract
            .as_mut()
            .unwrap()
            .spell_cast_origin
            .as_mut()
            .unwrap();
        let SpellCastRouteV4::ExilePermission {
            permission_zone_change_count,
            ..
        } = &mut origin.route
        else {
            panic!("expected Reckless Impulse's permission");
        };
        *permission_zone_change_count += 1;
    }

    const DIFFERENT_OFFER: &str = "resolving spell row differs from the row its offer kept";
    let id = |name| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Reckless Impulse"),
            id("Mountain"),
            id("Highway Robbery"),
            id("Plains"),
            id("Forest"),
        ],
        vec![id("Island"); 5],
    ];
    let mut state = copy_game(
        &lists,
        &[PlayerId::P0, PlayerId::P1, PlayerId::P0, PlayerId::P1],
    );
    let impulse = hand_card(&state, PlayerId::P0, id("Reckless Impulse"));
    let robbery = state.players[0].library[0];
    assert_eq!(state.objects.get(robbery).card_def, id("Highway Robbery"));
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(impulse)).unwrap();
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(robbery).zone, Zone::Exile);
    let permission_zone_change_count = state.objects.get(robbery).zone_change_count;

    cast_robbery_to_offer(&mut state, robbery);
    assert_eq!(
        state
            .objects
            .get(robbery)
            .v4
            .spell_cast_origin
            .unwrap()
            .route,
        SpellCastRouteV4::ExilePermission {
            holder: PlayerId::P0,
            permission_zone_change_count
        },
    );

    // This is the engine's first offer, before either viewer has taken a
    // surface action. The template gives the importer a fresh surface.
    let template = import_template();
    let mut before_offer_records = state.clone();
    before_offer_records.engine.event_history.retain(|event| {
        !matches!(
            event,
            CommittedEvent::SpellResolutionOptionalCostOfferedV1 { .. }
        )
    });
    // Package both layouts before a live surface opens the payer's reshape.
    for (offer_recorded, saved) in [(true, &state), (false, &before_offer_records)] {
        for viewer in [PlayerId::P0, PlayerId::P1] {
            for (mode, export) in EXPORT_MODES {
                let at = format!("{viewer:?} {mode}, offer recorded: {offer_recorded}");
                let exported = export(&token_input(saved, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let payload = PayloadV1::new(&exported, &template, viewer, 0).expect("payload");
                let mut imported = PayloadV1::from_bytes(&payload.to_bytes())
                    .and_then(|payload| payload.import())
                    .unwrap_or_else(|error| panic!("{at}: {error}"));
                let source = imported.game_state().stack.last().unwrap().source;
                let decline = imported
                    .diagnostic_current_action_semantics()
                    .unwrap()
                    .iter()
                    .position(|action| {
                        matches!(
                            action,
                            ActionSemanticV1::ChooseOptionalCostUse {
                                use_cost: false,
                                ..
                            }
                        )
                    })
                    .expect("decline the offer");
                let after = resume_with(&mut imported, decline as u32)
                    .unwrap_or_else(|error| panic!("{at}: {error}"));
                assert!(
                    matches!(after, FastActorResponseV1::Decision(_)),
                    "{at}: {after:?}"
                );
                let resumed = imported.game_state();
                assert!(
                    resumed.stack.is_empty() && resumed.engine.pending_optional_cost.is_none(),
                    "{at}"
                );
                assert_eq!(resumed.objects.get(source).zone, Zone::Graveyard, "{at}");

                if offer_recorded && mode == "v1" && viewer == PlayerId::P0 {
                    let mut altered = exported.state;
                    alter_offer(&mut altered);
                    let mut payload = payload;
                    payload.state = serde_json::to_value(&altered).unwrap();
                    payload.state_sha256 = super::export::canonical_digest_with_schema(
                        &altered,
                        &payload.handles,
                        &payload.schema,
                    );
                    payload.sha256 = payload.envelope_digest();
                    assert_eq!(
                        payload.import().err(),
                        Some(format!("payload stack spell: {DIFFERENT_OFFER}"))
                    );
                }
            }
        }
    }

    check_archived_robbery_offer(state.clone(), &lists);
    alter_offer(&mut state);
    assert_export_refused(
        export_v1_default(&token_input(&state, PlayerId::P0, &lists)),
        RefusalCodeV1::R2,
        &format!("the export's stack continuation does not authenticate: {DIFFERENT_OFFER}"),
        "altered offer",
    );
}

/// #1065 round 10, the lead's item 1: a spell copy's creation and departure
/// records. P0 casts Lightning Bolt, then Weather the Storm, whose Storm
/// trigger makes one copy; it gains life and ceases. A ceased copy that no
/// other event names exports for both viewers in every mode, with Weather
/// the Storm still waiting and after the stack resolved, and each exported
/// state passes the restore checks again: the copy is not part of the
/// export, and its records name tombstones. Each payload imports and takes
/// its first decision (`import_and_resume`). (811bff98 refused these
/// positions: the records named an object V does not track.) The position
/// where the copy still waits also exports and plays on (#1127). FDN builds
/// alone cannot place the Storm trigger.
#[cfg(not(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
)))]
#[test]
fn spell_copy_positions_export_and_restore() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::mana::ManaColor;
    use crate::state::{Target, Zone};

    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Lightning Bolt"),
            id("Weather the Storm"),
            id("Mountain"),
        ],
        vec![id("Lightning Bolt"), id("Island"), id("Island")],
    ];
    let template = import_template();
    let mut state = copy_game(&lists, &ALTERNATE_THREE);
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
    let weather = hand_card(&state, PlayerId::P0, id("Weather the Storm"));
    let bolt = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::R.pool_index()] = 1;
    pool[ManaColor::G.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(
        &mut state,
        Action::ChooseTarget(Target::Player(PlayerId::P1)),
    )
    .unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    issue_and_step_for_test(&mut state, Action::CastSpell(weather)).unwrap();
    let copies = |state: &crate::state::GameState| -> Vec<crate::ids::ObjectId> {
        state
            .objects
            .iter()
            .filter(|(_, object)| {
                object
                    .spell_copy_origin
                    .is_some_and(|origin| origin.parent == weather)
            })
            .map(|(id, _)| id)
            .collect()
    };
    // Pass until the Storm copy has resolved and ceased.
    loop {
        let decision = advance_until_decision(&mut state);
        let made = copies(&state);
        if made.len() == 1 && state.stack.iter().any(|row| made.contains(&row.source)) {
            continuation_tests::check(
                &state,
                &lists,
                "Storm copy",
                continuation_tests::Next::Priority,
            );
        }
        if made.len() == 1 && !state.stack.iter().any(|row| made.contains(&row.source)) {
            break;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => {
                issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision while the copies resolve: {other:?}"),
        }
    }
    assert_eq!(state.stack.last().unwrap().source, weather);
    for copy in copies(&state) {
        assert_eq!(state.objects.get(copy).zone, Zone::Stack);
    }
    let check = |state: &crate::state::GameState, at: &str| {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{at}, {mode}, viewer {viewer:?}");
                let exported = export(&token_input(state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                assert!(
                    exported.state.stack.iter().all(|row| !row.is_copy),
                    "{at}: no copy row"
                );
                let mut restored: crate::state::GameState =
                    serde_json::from_slice(&serde_json::to_vec(&exported.state).unwrap()).unwrap();
                restored.restored_cast_receipts_v1.0 = true;
                crate::engine::validate_restored_cast_receipts_v1(&mut restored)
                    .unwrap_or_else(|error| panic!("{at}: the export restores: {error:?}"));
                import_and_resume(&template, state, &exported, viewer, &at);
            }
        }
    };
    check(&state, "a ceased copy, its parent waits");
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(weather).zone, Zone::Graveyard);
    check(&state, "a ceased copy after the stack resolved");
}

/// #1165 round 4: a targeted Storm spell's records. P0 casts Lightning
/// Bolt, then Brain Freeze at P1; its Storm trigger's placement record
/// entitles it to one copy, which keeps its target (its finalization
/// record) and ceases. Both viewers' exports in every mode, with Brain
/// Freeze waiting and after the stack resolved, keep the entitlement and
/// the finalization record naming the batch's copy, restore, and import.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn storm_copy_finalizations_export_and_restore() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::CommittedEvent;
    use crate::event_history_v1::EventKindV1;
    use crate::mana::ManaColor;
    use crate::state::{Target, Zone};

    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![id("Lightning Bolt"), id("Brain Freeze"), id("Island")],
        vec![id("Island"), id("Island"), id("Island")],
    ];
    let template = import_template();
    let mut state = copy_game(&lists, &ALTERNATE_THREE);
    let freeze = hand_card(&state, PlayerId::P0, id("Brain Freeze"));
    let bolt = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::R.pool_index()] = 1;
    pool[ManaColor::U.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    for spell in [bolt, freeze] {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        issue_and_step_for_test(
            &mut state,
            Action::ChooseTarget(Target::Player(PlayerId::P1)),
        )
        .unwrap();
    }
    let copies = |state: &crate::state::GameState| -> Vec<crate::ids::ObjectId> {
        state
            .objects
            .iter()
            .filter(|(_, object)| {
                object
                    .spell_copy_origin
                    .is_some_and(|origin| origin.parent == freeze)
            })
            .map(|(id, _)| id)
            .collect()
    };
    // The copy keeps its target, resolves and ceases.
    loop {
        let decision = advance_until_decision(&mut state);
        let made = copies(&state);
        if made.len() == 1 && !state.stack.iter().any(|row| made.contains(&row.source)) {
            break;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            other => panic!("unexpected decision while the copy resolves: {other:?}"),
        };
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert_eq!(state.stack.last().unwrap().source, freeze);
    let records = |state: &crate::state::GameState| {
        let mut entitled = Vec::new();
        let mut batches = Vec::new();
        let mut finalized = Vec::new();
        for (_, event) in state.engine.event_history.of_kinds_v2(&[
            EventKindV1::StormTriggerPlacedV1,
            EventKindV1::StormCopiesCreatedV1,
            EventKindV1::StormCopyTargetsFinalizedV1,
        ]) {
            match event {
                CommittedEvent::StormTriggerPlacedV1 { entitled: e, .. } => entitled.push(*e),
                CommittedEvent::StormCopiesCreatedV1 { copies, .. } => batches.push(copies.clone()),
                CommittedEvent::StormCopyTargetsFinalizedV1 { copy } => finalized.push(*copy),
                _ => unreachable!(),
            }
        }
        (entitled, batches, finalized)
    };
    let (entitled, batches, finalized) = records(&state);
    assert_eq!(entitled, [1]);
    assert_eq!((batches.len(), batches[0].len()), (1, 1));
    assert_eq!(finalized, batches[0]);
    let check = |state: &crate::state::GameState, at: &str| {
        for (mode, export) in EXPORT_MODES {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let at = format!("{at}, {mode}, viewer {viewer:?}");
                let exported = export(&token_input(state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let mut restored: crate::state::GameState =
                    serde_json::from_slice(&serde_json::to_vec(&exported.state).unwrap()).unwrap();
                let (entitled, batches, finalized) = records(&restored);
                assert_eq!(entitled, [1], "{at}: the entitlement is exported");
                assert_eq!(batches.len(), 1, "{at}");
                assert_eq!(finalized, batches[0], "{at}: the finalization is exported");
                restored.restored_cast_receipts_v1.0 = true;
                crate::engine::validate_storm_cast_receipts_v1(&restored)
                    .unwrap_or_else(|error| panic!("{at}: the Storm records restore: {error}"));
                crate::engine::validate_restored_cast_receipts_v1(&mut restored)
                    .unwrap_or_else(|error| panic!("{at}: the export restores: {error:?}"));
                import_and_resume(&template, state, &exported, viewer, &at);
            }
        }
    };
    check(&state, "a finalized, ceased copy, its parent waits");
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(freeze).zone, Zone::Graveyard);
    check(&state, "a finalized, ceased copy after the stack resolved");
}

/// #1172: Misdirection changes the original while Storm waits. The copy
/// inherits that change even when Counterspell then removes the original.
#[cfg(feature = "eternal-fixtures")]
mod redirected_storm {
    use super::{copy_game, hand_card, token_input, FastActorSessionV1, PayloadV1, EXPORT_MODES};
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::CommittedEvent;
    use crate::event_history_v1::EventKindV1;
    use crate::flat_policy_v6::tests::action_coverage::{relabeled_state_v1, renumbering_v1};
    use crate::ids::{ObjectId, PlayerId, StackItemId};
    use crate::mana::ManaColor;
    use crate::state::{GameState, StackItemKind, Target, Zone};

    const P0: PlayerId = PlayerId::P0;
    const P1: PlayerId = PlayerId::P1;

    fn pass_both(state: &mut GameState) {
        for _ in 0..2 {
            issue_and_step_for_test(state, Action::Pass).unwrap();
        }
    }

    fn waiting(countered: bool) -> (GameState, [Vec<u16>; 2]) {
        let id = |name: &str| card_id_by_name(name).unwrap();
        let mut lists = [
            vec![id("Lightning Bolt"), id("Brain Freeze"), id("Counterspell")],
            vec![id("Misdirection")],
        ];
        for list in &mut lists {
            list.extend([id("Island"); 6]);
        }
        let mut state = copy_game(&lists, &[P0, P1, P0, P0]);
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 4;
        state.players[1].mana_pool[ManaColor::U.pool_index()] = 5;
        let cast = |state: &mut GameState, player, name, target| {
            let spell = hand_card(state, player, id(name));
            issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
            issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
            spell
        };
        cast(&mut state, P0, "Lightning Bolt", Target::Player(P1));
        let freeze = cast(&mut state, P0, "Brain Freeze", Target::Player(P1));
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        let [_, original, trigger] = state.stack.as_slice() else {
            panic!("expected Bolt, Brain Freeze and its Storm trigger");
        };
        assert_eq!(original.targets, [Target::Player(P1)]);
        assert_eq!(
            (trigger.kind, trigger.source),
            (StackItemKind::TriggeredAbility, freeze)
        );
        let trigger_id = trigger.v4.stack_item_id;
        cast(&mut state, P1, "Misdirection", Target::Object(freeze));
        pass_both(&mut state);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { player: P1, legal_targets, .. }
                if legal_targets == [Target::Player(P0)]
        ));
        issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(Target::Player(P0)))
            .unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        assert_eq!(state.stack[1].targets, [Target::Player(P0)]);
        if countered {
            cast(&mut state, P0, "Counterspell", Target::Object(freeze));
            pass_both(&mut state);
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.objects.get(freeze).zone, Zone::Graveyard);
            assert_eq!(state.stack.len(), 2);
        }
        assert_eq!(state.stack.last().unwrap().v4.stack_item_id, trigger_id);
        (state, lists)
    }

    /// A returned original is no longer a public object. In particular a
    /// zero-copy batch leaves no public copy requiring the physical card.
    #[test]
    fn a_returned_original_does_not_pin_the_opponents_hand_after_storm() {
        use crate::eternal_cards_v1::e3::storm_cast_records_v1;
        use crate::infoset_v1::HandleV1;

        let id = |name: &str| card_id_by_name(name).unwrap();
        let template = super::import_template();
        for (response, pip) in [("Remand", ManaColor::U), ("Reprieve", ManaColor::W)] {
            for before_trigger in [true, false] {
                let lists = [
                    vec![
                        id("Brain Freeze"),
                        id("Lotus Petal"),
                        id("Island"),
                        id("Island"),
                    ],
                    vec![id(response), id("Island"), id("Island")],
                ];
                let mut state = copy_game(&lists, &[P0, P1, P0]);
                let freeze = hand_card(&state, P0, id("Brain Freeze"));
                let petal = hand_card(&state, P0, id("Lotus Petal"));
                let bounce = hand_card(&state, P1, id(response));
                state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
                state.players[1].mana_pool[pip.pool_index()] = 2;
                issue_and_step_for_test(&mut state, Action::CastSpell(freeze)).unwrap();
                issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1)))
                    .unwrap();
                if !before_trigger {
                    pass_both(&mut state);
                }
                issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                assert_eq!(state.stack.len(), if before_trigger { 2 } else { 1 });
                issue_and_step_for_test(&mut state, Action::CastSpell(bounce)).unwrap();
                issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(freeze)))
                    .unwrap();
                super::pass_until_stack_empty(&mut state);
                assert_eq!(state.objects.get(freeze).zone, Zone::Hand);
                assert!(storm_cast_records_v1(&state).is_empty());
                // The game keeps the payment for the last spell until the next
                // cast. That is history too, and no export needs the card.
                let has_payment = |game: &GameState| {
                    game.eternal_v1
                        .as_ref()
                        .unwrap()
                        .vintage
                        .cast_mana
                        .iter()
                        .any(|paid| paid.spell.object == freeze)
                };
                let check = |state: &GameState| {
                    for (mode, export) in EXPORT_MODES {
                        let at = format!("{response}, before trigger {before_trigger}, {mode}");
                        let exported = export(&token_input(state, P1, &lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                        for slot in &exported.state.players[0].hand {
                            assert!(
                                matches!(
                                    exported.handles[slot.0 as usize],
                                    HandleV1::U {
                                        owner: 0,
                                        pinned: false,
                                        ..
                                    }
                                ),
                                "{at}"
                            );
                        }
                        super::import_and_resume(&template, state, &exported, P1, &at);
                    }
                };
                assert!(has_payment(&state));
                check(&state);
                issue_and_step_for_test(&mut state, Action::CastSpell(petal)).unwrap();
                super::pass_until_stack_empty(&mut state);
                assert_eq!(state.objects.get(petal).zone, Zone::Battlefield);
                assert_eq!(state.players[0].hand, [freeze]);
                assert!(!has_payment(&state));
                check(&state);
            }
        }
    }

    /// Changing targets after a zero-copy trigger has finished must not
    /// turn a creature later returned to hand into a live public reference.
    #[test]
    fn a_finished_trigger_does_not_retain_a_redirected_target_in_hand() {
        use crate::eternal_cards_v1::e3::{e3_mut, storm_cast_records_v1};
        use crate::event::{propose_and_commit, ProposedEvent};
        let id = |name: &str| card_id_by_name(name).unwrap();
        let lists = [
            vec![
                id("Grapeshot"),
                id("Llanowar Elves"),
                id("Snap"),
                id("Island"),
            ],
            vec![id("Misdirection"), id("Island"), id("Island")],
        ];
        let mut state = copy_game(&lists, &[P0, P1, P0, P0]);
        let elves = hand_card(&state, P0, id("Llanowar Elves"));
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(elves, Zone::Battlefield),
        );
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 2;
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 3;
        state.players[1].mana_pool[ManaColor::U.pool_index()] = 5;
        let cast = |state: &mut GameState, player, name, target| {
            let spell = hand_card(state, player, id(name));
            issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
            issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
            spell
        };
        let shot = cast(&mut state, P0, "Grapeshot", Target::Player(P1));
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        let mut old_record = storm_cast_records_v1(&state)[0].clone();
        old_record.original_v1 = None;
        pass_both(&mut state);
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        assert!(storm_cast_records_v1(&state).is_empty());
        // Older saves kept the cast-time player target even after Storm
        // finished and even if the original was later redirected.
        let reload_legacy = |mut game: GameState| -> GameState {
            e3_mut(&mut game).storm_casts.push(old_record.clone());
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
            crate::engine::validate_storm_cast_receipts_v1(&restored).unwrap();
            // The observer keeps these journals outside the saved game. Carry
            // the actual observations forward across the legacy reload.
            restored.observation_journal = game.observation_journal;
            restored.reveal_meaning_v3 = game.reveal_meaning_v3;
            restored
        };
        let template = super::import_template();
        for reload in ["current", "before redirect", "after redirect"] {
            let mut game = state.clone();
            if reload == "before redirect" {
                game = reload_legacy(game);
            }
            cast(&mut game, P1, "Misdirection", Target::Object(shot));
            pass_both(&mut game);
            let aim = Target::Object(elves);
            issue_and_step_for_test(&mut game, Action::ChooseEffectTarget(aim)).unwrap();
            assert!(matches!(
                advance_until_decision(&mut game),
                Decision::CastSpellOrPass { player: P0, .. }
            ));
            assert_eq!(game.stack[0].targets, [aim]);
            assert!(storm_cast_records_v1(&game).is_empty());
            if reload == "after redirect" {
                game = reload_legacy(game);
            }
            cast(&mut game, P0, "Snap", aim);
            super::pass_until_stack_empty(&mut game);
            assert_eq!(game.objects.get(elves).zone, Zone::Hand);
            assert_eq!(game.objects.get(shot).zone, Zone::Graveyard);
            assert!(storm_cast_records_v1(&game).is_empty());
            for (mode, export) in EXPORT_MODES {
                let at = format!("{reload}, {mode}");
                let exported = export(&token_input(&game, P1, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                super::import_and_resume(&template, &game, &exported, P1, &at);
            }
        }
    }

    fn resolve_trigger(mut state: GameState) -> GameState {
        // Import advances HarnessV2 through priority windows with no actions.
        // When Counterspell emptied the last hand, the trigger is still on
        // top but is already asking whether to retarget the copy below it.
        let mut decision = advance_until_decision(&mut state);
        if matches!(decision, Decision::CastSpellOrPass { player: P0, .. }) {
            pass_both(&mut state);
            decision = advance_until_decision(&mut state);
        }
        assert!(
            matches!(
                decision,
                Decision::ChooseEffectTargets { player: P0, can_finish: true, ref legal_targets, .. }
                    if legal_targets.contains(&Target::Player(P1))
            ),
            "expected the Storm copy's retarget choice, got {decision:?}"
        );
        state
    }

    /// Check the copy before answering, then resolve just that copy on
    /// each branch so the original cannot account for the cards milled.
    fn check_choices(
        prompt: &GameState,
        freeze: ObjectId,
        trigger: StackItemId,
        countered: bool,
    ) -> StackItemId {
        let mut copies = prompt.stack.iter().filter(|row| row.is_copy);
        let copy = copies.next().expect("one spell preceded Brain Freeze");
        assert!(copies.next().is_none());
        let origin = prompt.objects.get(copy.source).spell_copy_origin.unwrap();
        assert_eq!(origin.parent, freeze);
        assert_eq!(copy.targets, [Target::Player(P0)]);
        let copy_id = copy.v4.stack_item_id;
        let mut batches = prompt
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::StormCopiesCreatedV1]);
        assert!(matches!(
            batches.next(),
            Some((_, CommittedEvent::StormCopiesCreatedV1 { trigger: recorded, copies, .. }))
                if *recorded == trigger && copies.as_slice() == [copy_id]
        ));
        assert!(batches.next().is_none());

        for (action, target) in [
            (Action::FinishEffectSelection, P0),
            (Action::ChooseEffectTarget(Target::Player(P1)), P1),
        ] {
            let mut state = prompt.clone();
            issue_and_step_for_test(&mut state, action).unwrap();
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            let top = state.stack.last().unwrap();
            assert_eq!(top.v4.stack_item_id, copy_id);
            assert_eq!(top.targets, [Target::Player(target)]);
            assert!(crate::eternal_cards_v1::e3::storm_cast_records_v1(&state).is_empty());
            pass_both(&mut state);
            // The owner may have to order the three cards in the graveyard.
            for _ in 0..3 {
                let Decision::ChooseEffectTargets {
                    player,
                    legal_targets,
                    ..
                } = advance_until_decision(&mut state)
                else {
                    break;
                };
                assert_eq!(player, target);
                issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(legal_targets[0]))
                    .unwrap();
            }
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert!(!state.stack.iter().any(|row| row.is_copy));
            if countered {
                assert_eq!(state.objects.get(freeze).zone, Zone::Graveyard);
                assert_eq!(state.stack.len(), 1, "only Bolt remains");
            } else {
                let original = state.stack.last().unwrap();
                assert_eq!(original.source, freeze);
                assert_eq!(original.targets, [Target::Player(P0)]);
            }
            for player in [P0, P1] {
                let seat = player.index();
                let milled = prompt.players[seat].library.len() - state.players[seat].library.len();
                assert_eq!(milled, if player == target { 3 } else { 0 });
            }
        }
        copy_id
    }

    #[test]
    fn brain_freeze_inherits_misdirection_after_infoset_reload() {
        for countered in [false, true] {
            let (state, lists) = waiting(countered);
            let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
            for (mode, export) in EXPORT_MODES {
                for viewer in [P0, P1] {
                    let at = format!("{mode}, {viewer:?}, countered {countered}");
                    let exported = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload = PayloadV1::new(&exported, &live, viewer, 0).unwrap();
                    let imported = PayloadV1::from_bytes(&payload.to_bytes())
                        .unwrap()
                        .import()
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                    let restored = imported.game_state();
                    if countered {
                        assert!(
                            restored.stack.iter().any(|row| row.is_copy),
                            "{at}: import should pass both empty priority windows"
                        );
                    }
                    let trigger = restored.stack.last().unwrap();
                    let Some(crate::effect::EffectOp::CreateStormCopies { binding }) =
                        &trigger.inline_effect
                    else {
                        panic!("{at}: expected the waiting Storm trigger");
                    };
                    let marker = binding.spell_cast_event_index as usize;
                    assert_eq!(
                        restored.engine.event_history.get(marker),
                        Some(&CommittedEvent::SpellCast {
                            spell: trigger.source,
                            controller: P0
                        }),
                        "{at}"
                    );
                    if countered && viewer == P1 {
                        assert!(
                            matches!(
                                restored.engine.event_history.get(marker - 1),
                                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                                    if receipt.spell != trigger.source
                                        && receipt.origin_zone_change_count == 0
                                        && receipt.stack_zone_change_count == 0
                            ),
                            "{at}: the original hand receipt remains projected"
                        );
                    }
                    check_choices(
                        &resolve_trigger(restored.clone()),
                        trigger.source,
                        trigger.v4.stack_item_id,
                        countered,
                    );
                }
            }
        }
    }

    #[test]
    fn brain_freeze_inherits_misdirection_after_b21_renumbering() {
        for countered in [false, true] {
            let (state, _) = waiting(countered);
            let trigger = state.stack.last().unwrap();
            let prompt = resolve_trigger(state.clone());
            let copy = check_choices(&prompt, trigger.source, trigger.v4.stack_item_id, countered);
            // Renumber once before creation and separately at the choice,
            // when the copy itself already has an identity to remap.
            for (before_creation, world) in [(true, &state), (false, &prompt)] {
                for (seed, reverse) in [(1, false), (2, false), (3, false), (1, true)] {
                    let (objects, mut stack) = renumbering_v1(world, seed);
                    if reverse {
                        stack = stack
                            .keys()
                            .copied()
                            .zip(stack.keys().rev().copied())
                            .collect();
                    }
                    let map = |id: StackItemId| StackItemId(stack[&id.0]);
                    let rebuilt = relabeled_state_v1(world, &objects, &stack);
                    crate::engine::validate_storm_cast_receipts_v1(&rebuilt).unwrap();
                    let offered = if before_creation {
                        resolve_trigger(rebuilt)
                    } else {
                        rebuilt
                    };
                    let freeze = ObjectId(objects[trigger.source.0 as usize]);
                    assert_eq!(
                        check_choices(&offered, freeze, map(trigger.v4.stack_item_id), countered),
                        if before_creation { copy } else { map(copy) },
                        "seed {seed}, reverse {reverse}, before creation {before_creation}, countered {countered}"
                    );
                }
            }
        }
    }
}

/// #1214: Tishana's Tidebinder takes a permanent's abilities and phases out,
/// and the permanent then goes back to its owner's hand. What the game keeps
/// about the ended effect must not name that hidden card, or a player who
/// cannot see it gets no export.
#[cfg(feature = "eternal-fixtures")]
mod phased_out_tidebinder {
    use super::continuation_tests::{check_exports, Next};
    use super::timestamps::{each_export, imported, link, FIRST};
    use super::{assert_export_refused, copy_game, copy_game_starting, hand_card};
    use super::{token_input, EXPORT_MODES};
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
    use crate::ids::{ObjectId, PlayerId};
    use crate::infoset_v1::RefusalCodeV1;
    use crate::mana::ManaColor;
    use crate::state::{GameState, ObjectLinkV4, Target, Zone};

    const P0: PlayerId = PlayerId::P0;
    const P1: PlayerId = PlayerId::P1;

    fn id(name: &str) -> u16 {
        card_id_by_name(name).unwrap()
    }

    fn act(state: &mut GameState, action: Action) {
        issue_and_step_for_test(state, action.clone())
            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }

    /// Passes, and makes no optional choice, until `player` has priority and
    /// `waiting` spells and abilities are on the stack.
    fn wait_for(state: &mut GameState, player: PlayerId, waiting: usize) {
        for _ in 0..40 {
            match advance_until_decision(state) {
                Decision::CastSpellOrPass { player: now, .. }
                    if now == player && state.stack.len() == waiting =>
                {
                    return
                }
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                Decision::ChooseTargets {
                    can_finish: true, ..
                }
                | Decision::ChooseEffectTargets {
                    can_finish: true, ..
                } => act(state, Action::FinishEffectSelection),
                other => panic!("unexpected decision: {other:?}"),
            }
        }
        panic!("{waiting} waiting at {player:?}'s priority never came");
    }

    fn choose(state: &mut GameState, target: Target) {
        match advance_until_decision(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("expected a target, got {other:?}"),
        }
    }

    fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
        let pool = &mut state.players[player.index()].mana_pool;
        for color in colored {
            pool[color.pool_index()] += 1;
        }
        pool[ManaColor::C.pool_index()] += colorless;
    }

    /// Puts `name` from `player`'s hand onto the battlefield, ready to act.
    fn enters(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
        let object = hand_card(state, player, id(name));
        propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
        state.objects.get_mut(object).summoning_sick = false;
        object
    }

    /// `player` casts Tishana's Tidebinder, whose trigger counters the only
    /// ability on the stack. P0 has priority afterwards.
    fn counter_with_tidebinder(state: &mut GameState, player: PlayerId) -> ObjectId {
        let tidebinder = hand_card(state, player, id("Tishana's Tidebinder"));
        wait_for(state, player, 1);
        let ability = state.stack[0].v4.stack_item_id;
        pool(state, player, &[ManaColor::U], 2);
        act(state, Action::CastSpell(tidebinder));
        for _ in 0..2 {
            act(state, Action::Pass);
        }
        choose(state, Target::StackItem(ability));
        wait_for(state, P0, 0);
        assert_eq!(state.objects.get(tidebinder).zone, Zone::Battlefield);
        tidebinder
    }

    /// P0 plays Talon Gates of Madara, or pays {4} to put it onto the
    /// battlefield while a spell waits, and `tidebinder` phases out.
    fn phase_out(state: &mut GameState, tidebinder: ObjectId) {
        let waiting = state.stack.len();
        let gates = hand_card(state, P0, id("Talon Gates of Madara"));
        if waiting == 0 {
            act(state, Action::PlayLand(gates));
        } else {
            pool(state, P0, &[], 4);
            act(state, Action::ActivateAbility(gates, 0));
            for _ in 0..2 {
                act(state, Action::Pass);
            }
        }
        choose(state, Target::Object(tidebinder));
        wait_for(state, P0, waiting);
        assert!(crate::state::object_is_phased_out(state, tidebinder));
    }

    /// P0 casts Snap, which returns `creature` to its owner's hand.
    fn snap(state: &mut GameState, creature: ObjectId) {
        let waiting = state.stack.len();
        let card = hand_card(state, P0, id("Snap"));
        pool(state, P0, &[ManaColor::U], 1);
        act(state, Action::CastSpell(card));
        choose(state, Target::Object(creature));
        wait_for(state, P0, waiting);
        assert_eq!(state.objects.get(creature).zone, Zone::Hand);
    }

    fn records(state: &GameState) -> usize {
        crate::eternal_e5a_v1::phasing::ended_suppressions(state).len()
    }

    /// Passes until the stack is empty, in a game a player could be in.
    fn plays_on(mut state: GameState) {
        wait_for(&mut state, P0, 0);
    }

    /// Walking Ballista pays {4} for a counter and loses its abilities to the
    /// Tidebinder, the Tidebinder phases out, and Snap returns Ballista to P0's
    /// hand. P1 does not know that hand, and can still export the game.
    #[test]
    fn a_returned_ballista_does_not_stop_the_opponents_export() {
        let lists = [
            vec![
                id("Walking Ballista"),
                id("Talon Gates of Madara"),
                id("Snap"),
                id("Island"),
                id("Island"),
            ],
            vec![id("Tishana's Tidebinder"), id("Island"), id("Island")],
        ];
        let mut state = copy_game(&lists, &[P0, P1, P0, P0]);
        let ballista = enters(&mut state, P0, "Walking Ballista");
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        pool(&mut state, P0, &[], 4);
        act(&mut state, Action::ActivateAbility(ballista, 0));
        let tidebinder = counter_with_tidebinder(&mut state, P1);
        phase_out(&mut state, tidebinder);
        snap(&mut state, ballista);
        assert!(state.stack.is_empty());
        for viewer in [P0, P1] {
            for (mode, export) in EXPORT_MODES {
                let at = format!("{viewer:?}, {mode}");
                let exported = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                assert_eq!(records(&exported.state), 0, "{at}");
                plays_on(exported.state);
            }
        }
    }

    /// The decks of a game in which `owner` has the Bloodletter, and how many
    /// cards each player draws. Nobody ever plays the Mountain they draw.
    fn covenant_decks(owner: PlayerId) -> ([Vec<u16>; 2], [usize; 2]) {
        let mut lists = [
            vec![
                id("Mountain"),
                id("Fire Covenant"),
                id("Talon Gates of Madara"),
                id("Snap"),
                id("Llanowar Elves"),
            ],
            vec![id("Mountain"), id("Tishana's Tidebinder")],
        ];
        lists[owner.index()].extend([id("Bloodletter of Aclazotz"), id("Viridian Longbow")]);
        let drawn = lists.each_ref().map(Vec::len);
        for list in &mut lists {
            list.extend([id("Island"), id("Island"), id("Island"), id("Forest")]);
        }
        (lists, drawn)
    }

    /// The same decks, dealt so that the game looks the same to `viewer`: the
    /// other player holds the Forest in place of the Mountain, and all cards
    /// that `viewer` cannot see lie in another order.
    fn other_hidden_cards(
        lists: &[Vec<u16>; 2],
        drawn: [usize; 2],
        viewer: PlayerId,
    ) -> [Vec<u16>; 2] {
        let mut dealt = lists.clone();
        let (mine, theirs) = (viewer.index(), viewer.opponent().index());
        let last = dealt[theirs].len() - 1;
        dealt[theirs].swap(0, last);
        dealt[theirs][..drawn[theirs]].reverse();
        dealt[mine][drawn[mine]..].reverse();
        dealt
    }

    /// On `active`'s turn, P0 pays 1 life for Fire Covenant while the
    /// Tidebinder binds `owner`'s Bloodletter of Aclazotz, and then the
    /// Tidebinder phases out. Fire Covenant still waits. Returns the
    /// Bloodletter too.
    fn paid_while_bound(
        dealt: &[Vec<u16>; 2],
        drawn: [usize; 2],
        owner: PlayerId,
        active: PlayerId,
    ) -> (GameState, ObjectId) {
        let draws = [vec![P0; drawn[0]], vec![P1; drawn[1]]].concat();
        let mut state = copy_game_starting(dealt, &draws, active);
        let elves = enters(&mut state, P0, "Llanowar Elves");
        let letter = enters(&mut state, owner, "Bloodletter of Aclazotz");
        let bow = enters(&mut state, owner, "Viridian Longbow");
        let host = ObjectLinkV4 {
            object: letter,
            zone_change_count: state.objects.get(letter).zone_change_count,
        };
        state.objects.get_mut(letter).attachments.push(bow);
        state.objects.get_mut(bow).v4.attached_to = Some(host);

        wait_for(&mut state, owner, 0);
        act(&mut state, Action::ActivateAbility(letter, 0));
        choose(&mut state, Target::Player(owner.opponent()));
        let tidebinder = counter_with_tidebinder(&mut state, P1);

        let covenant = hand_card(&state, P0, id("Fire Covenant"));
        pool(&mut state, P0, &[ManaColor::B, ManaColor::R], 1);
        act(&mut state, Action::CastSpell(covenant));
        choose(&mut state, Target::Object(elves));
        wait_for(&mut state, P0, 1);
        assert_eq!(state.players[0].life, 19);

        phase_out(&mut state, tidebinder);
        assert_eq!(state.stack[0].source, covenant);
        (state, letter)
    }

    /// The history holds one life payment: P0 paid 1 life, lost 1, and no
    /// Bloodletter doubled it. It names the spell that waits.
    fn assert_one_payment(state: &GameState, at: &str) {
        let paid: Vec<_> = state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::CastLifeXPaidV1 { .. }))
            .collect();
        let [CommittedEvent::CastLifeXPaidV1 {
            spell,
            stack_item,
            player: PlayerId::P0,
            amount: 1,
            loss: Some((_, 1)),
            bloodletters,
        }] = paid[..]
        else {
            panic!("{at}: {paid:?}");
        };
        assert!(bloodletters.is_empty(), "{at}");
        let waiting = &state.stack[0];
        assert_eq!(
            (*spell, *stack_item),
            (waiting.source, waiting.v4.stack_item_id),
            "{at}"
        );
    }

    /// The Tidebinder that bound a Bloodletter phases out, and Snap returns
    /// the Bloodletter to its owner's hand, all while Fire Covenant waits.
    /// Both players can export the game before and after Snap (#1532), and it
    /// goes on from each export like the original. An export has the record
    /// of the Tidebinder when the game has it, which is only before Snap, and
    /// it shows nothing of the cards that its player has not seen. Version 1
    /// keeps the two refusals it always had.
    #[test]
    fn a_returned_bloodletter_adds_no_refusal_while_the_paid_spell_waits() {
        for owner in [P0, P1] {
            let (lists, drawn) = covenant_decks(owner);
            let mut games = [
                lists.clone(),
                other_hidden_cards(&lists, drawn, P0),
                other_hidden_cards(&lists, drawn, P1),
            ]
            .map(|dealt| paid_while_bound(&dealt, drawn, owner, P0));
            for kept in [1, 0] {
                if kept == 0 {
                    for (state, letter) in &mut games {
                        snap(state, *letter);
                    }
                }
                let at = format!("{owner:?}'s Bloodletter, {kept} records");
                let game = &games[0].0;
                assert_eq!(records(game), kept, "{at}");
                check_exports(game, &lists, &at, Next::Settle, |mode, _| mode != "v1");
                for (viewer, v1_refusal) in [
                    (
                        P0,
                        "the export's stack continuation does not authenticate: \
                         spell X disagrees with its additional life payment",
                    ),
                    (P1, "a CastLifeXPaidV1 event names a hidden object"),
                ] {
                    for (mode, export) in EXPORT_MODES {
                        let at = format!("{at}, {viewer:?}, {mode}");
                        if mode == "v1" {
                            let result = export(&token_input(game, viewer, &lists));
                            assert_export_refused(result, RefusalCodeV1::R2, v1_refusal, &at);
                            continue;
                        }
                        let exported = |game: &GameState| {
                            export(&token_input(game, viewer, &lists))
                                .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                        };
                        let out = exported(game);
                        assert_eq!(records(&out.state), kept, "{at}");
                        assert_one_payment(&out.state, &at);
                        let same = exported(&games[1 + viewer.index()].0);
                        assert!(out.bytes == same.bytes, "{at}: a hidden card shows");
                    }
                }
            }
        }
    }

    /// On their own turn, P1's Bloodletter would double what P0 loses, but the
    /// Tidebinder had bound it when P0 paid 1 life. Every export after version 1
    /// keeps the record of the Tidebinder. An exported game that lacks it plays
    /// on as well: no payment needs the record any more (#1533).
    #[test]
    fn an_export_keeps_the_record_of_the_tidebinder() {
        let (lists, drawn) = covenant_decks(P1);
        let (state, _) = paid_while_bound(&lists, drawn, P1, P1);
        assert_eq!(records(&state), 1);
        for viewer in [P0, P1] {
            for (mode, export) in &EXPORT_MODES[1..] {
                let at = format!("{viewer:?}, {mode}");
                let out = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                assert_eq!(records(&out.state), 1, "{at}");
                assert_one_payment(&out.state, &at);
                let mut without = out.state.clone();
                without.restored_cast_receipts_v1.0 = true;
                let eternal = without.eternal_v1.as_mut().unwrap();
                eternal.e5a.ended_suppressions = Default::default();
                crate::engine::validate_restored_cast_receipts_v1(&mut without)
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                plays_on(without);
                plays_on(out.state);
            }
        }
    }

    fn in_play(state: &GameState, player: PlayerId, name: &str) -> ObjectId {
        *state.players[player.index()]
            .battlefield
            .iter()
            .find(|object| state.objects.get(**object).card_def == id(name))
            .unwrap_or_else(|| panic!("{name} is in play"))
    }

    /// `player` casts `name` for one `color` mana at `target` and pays for each
    /// ward. Returns how many asked.
    fn cast_through_wards(
        state: &mut GameState,
        player: PlayerId,
        name: &str,
        color: ManaColor,
        target: ObjectId,
    ) -> usize {
        wait_for(state, player, 0);
        let spell = hand_card(state, player, id(name));
        pool(state, player, &[color], 0);
        act(state, Action::CastSpell(spell));
        choose(state, Target::Object(target));
        pay_wards(state, player)
    }

    /// Plays on until the stack is empty while `player` pays for each ward.
    /// Returns how many asked.
    fn pay_wards(state: &mut GameState, player: PlayerId) -> usize {
        let mut asked = 0;
        loop {
            match advance_until_decision(state) {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return asked,
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                Decision::ChooseEffectBoolean { player: payer, .. } => {
                    assert_eq!(payer, player);
                    asked += 1;
                    act(state, Action::ChooseEffectBoolean(true));
                }
                other => panic!("unexpected decision: {other:?}"),
            }
        }
    }

    /// How many wards a Lightning Bolt from `player` meets at `target`.
    fn wards_of_a_bolted(mut state: GameState, player: PlayerId, target: ObjectId) -> usize {
        let name = "Lightning Bolt";
        let asked = cast_through_wards(&mut state, player, name, ManaColor::R, target);
        assert_eq!(state.objects.get(target).zone, Zone::Graveyard);
        asked
    }

    /// Walking Ballista loses its abilities to Unable to Scream or to Azure
    /// Beastbinder. Only a Hexing Squelcher that entered later gives it ward
    /// (#1600). An export numbers all effect times anew, and must keep the
    /// order of the removal and the Squelcher. It must also still show that
    /// the Aura was cast and never a target.
    #[test]
    fn issue1600_an_export_keeps_the_order_of_a_removal_and_a_ward() {
        for owner in [P0, P1] {
            for by_aura in [true, false] {
                for squelcher_is_newer in [true, false] {
                    check_ward_after_an_export(owner, by_aura, squelcher_is_newer);
                }
            }
        }
    }

    fn check_ward_after_an_export(owner: PlayerId, by_aura: bool, squelcher_is_newer: bool) {
        const LANDS: [&str; 3] = ["Plains", "Swamp", "Forest"];
        let rival = owner.opponent();
        let mut lists = [Vec::new(), Vec::new()];
        lists[owner.index()] = vec![id("Walking Ballista"), id("Hexing Squelcher")];
        lists[owner.index()].extend(LANDS.map(id));
        lists[rival.index()] = vec![id("Unable to Scream"), id("Lightning Bolt")];
        let mut draws = Vec::new();
        for player in [P0, P1] {
            draws.extend(vec![player; lists[player.index()].len()]);
        }
        for list in &mut lists {
            list.extend([id("Island"); 4]);
        }
        let mut state = copy_game_starting(&lists, &draws, rival);
        // The times of these entries are gone when the export is made.
        for name in LANDS {
            let land = enters(&mut state, owner, name);
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(land, Zone::Graveyard),
            );
        }
        let ballista = enters(&mut state, owner, "Walking Ballista");
        state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
        if !squelcher_is_newer {
            enters(&mut state, owner, "Hexing Squelcher");
        }
        let removed_at = if by_aura {
            let name = "Unable to Scream";
            let asked = cast_through_wards(&mut state, rival, name, ManaColor::U, ballista);
            assert_eq!(asked, usize::from(!squelcher_is_newer));
            let aura = in_play(&state, rival, name);
            state.objects.get(aura).v4.layer_timestamp.unwrap()
        } else {
            // The record that Azure Beastbinder's attack trigger makes.
            let host = ObjectLinkV4 {
                object: ballista,
                zone_change_count: state.objects.get(ballista).zone_change_count,
            };
            let timestamp = crate::engine::next_timestamp(&mut state);
            crate::eternal_sideboard_s1e_v1::s1e_state(&mut state)
                .bound
                .push(crate::eternal_sideboard_s1e_v1::BoundV1 {
                    host,
                    holder: rival,
                    timestamp,
                    creature: true,
                });
            timestamp
        };
        if squelcher_is_newer {
            enters(&mut state, owner, "Hexing Squelcher");
        }
        wait_for(&mut state, rival, 0);

        let wards = crate::eternal_lurrus_v1::granted_life_wards;
        let expected = usize::from(squelcher_is_newer);
        let at = format!("{owner:?}, Aura {by_aura}, newer {squelcher_is_newer}");
        assert_eq!(wards(&state, ballista), expected, "{at}");
        let asked = wards_of_a_bolted(state.clone(), rival, ballista);
        assert_eq!(asked, expected, "{at}");
        for viewer in [P0, P1] {
            for (mode, export) in EXPORT_MODES {
                let at = format!("{at}, {viewer:?}, {mode}");
                let exported = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                    .state;
                let ballista = in_play(&exported, owner, "Walking Ballista");
                assert_eq!(wards(&exported, ballista), expected, "{at}");
                if squelcher_is_newer {
                    // With its old time the removal would look newer.
                    let squelcher = in_play(&exported, owner, "Hexing Squelcher");
                    let entered_at = exported.objects.get(squelcher).v4.layer_timestamp;
                    assert!(entered_at.unwrap() < removed_at, "{at}");
                }
                // The other viewer doesn't know that hand.
                if viewer == rival {
                    let asked = wards_of_a_bolted(exported, rival, ballista);
                    assert_eq!(asked, expected, "{at}");
                }
            }
        }
    }

    const TIDEBINDER: &str = "Tishana's Tidebinder";
    const WASP: &str = "The Wondrous Wasp";
    const OKO: &str = "Oko, Thief of Crowns";

    #[test]
    fn issue1600_an_export_keeps_the_order_of_tishanas_tidebinder_and_a_ward() {
        check_record_after_an_export(TIDEBINDER);
    }

    #[test]
    fn issue1600_an_export_keeps_the_order_of_the_wondrous_wasp_and_a_ward() {
        check_record_after_an_export(WASP);
    }

    #[test]
    fn issue1600_an_export_keeps_the_order_of_okos_elk_and_a_ward() {
        check_record_after_an_export(OKO);
    }

    /// Every record that takes the abilities of a creature: the card that did
    /// it, that permanent, and the creature. The record of an Elk has no source.
    fn removals(
        state: &GameState,
        host: ObjectId,
    ) -> Vec<(&'static str, Option<ObjectLinkV4>, ObjectLinkV4)> {
        let mut all = Vec::new();
        if let Some(upgrade) = &state.objects.get(host).v4.creature_upgrade {
            let bound = upgrade.suppressed_by.iter();
            all.extend(bound.map(|by| (TIDEBINDER, Some(by.source), link(state, host))));
        }
        if let Some(eternal) = &state.eternal_v1 {
            let stings = eternal.c7c.wasp_stings.iter();
            all.extend(stings.map(|sting| (WASP, Some(sting.wasp), sting.target)));
            all.extend(eternal.e5a.elks.iter().map(|(elk, _)| (OKO, None, *elk)));
        }
        all
    }

    /// Recruitment Officer loses its abilities to `remover`. A Hexing Squelcher
    /// is older than that, or newer, or there is one of each. In the game, in
    /// its save, and in the game rebuilt from every export of both, a Lightning
    /// Bolt meets only the ward of the newer one (#1600).
    fn check_record_after_an_export(remover: &str) {
        for owner in [P0, P1] {
            for (older, newer) in [(1, 0), (1, 1), (0, 1)] {
                let at = format!("{owner:?}, {remover}, {older} older, {newer} newer");
                let (state, lists) = game_with_record(owner, remover, older, newer);
                let meets = |state: GameState, at: &str| {
                    let officer = in_play(&state, owner, "Recruitment Officer");
                    let source = (remover != OKO)
                        .then(|| link(&state, in_play(&state, owner.opponent(), remover)));
                    let removal = (remover, source, link(&state, officer));
                    assert_eq!(removals(&state, officer), [removal], "{at}");
                    let asked = wards_of_a_bolted(state, owner.opponent(), officer);
                    assert_eq!(asked, newer, "{at}");
                };
                let mut saved: GameState =
                    serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                assert_eq!(saved.state_hash(), state.state_hash(), "{at}");
                // The observer keeps these outside the saved game.
                saved.observation_journal = state.observation_journal.clone();
                saved.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
                for (game, from) in [(state, "live"), (saved, "saved")] {
                    let at = format!("{at}, {from}");
                    meets(game.clone(), &at);
                    each_export(&game, &lists, |out, viewer, mode| {
                        let at = format!("{at}, {mode}");
                        meets(imported(out, viewer, &at), &at);
                    });
                }
            }
        }
    }

    /// The game of that check, at the priority of the Officer's opponent.
    fn game_with_record(
        owner: PlayerId,
        remover: &str,
        older: usize,
        newer: usize,
    ) -> (GameState, [Vec<u16>; 2]) {
        let rival = owner.opponent();
        let mut lists = [Vec::new(), Vec::new()];
        lists[owner.index()] = vec![id("Recruitment Officer")];
        lists[owner.index()].extend(vec![id("Hexing Squelcher"); older + newer]);
        let holder = if remover == OKO { owner } else { rival };
        lists[holder.index()].push(id(remover));
        lists[rival.index()].push(id("Lightning Bolt"));
        let drawn = lists.each_ref().map(Vec::len);
        let draws = [vec![P0; drawn[0]], vec![P1; drawn[1]]].concat();
        lists[owner.index()].extend([id("Island"); 4]);
        // Whatever an export puts in the rival's hidden hand, it is a Bolt.
        lists[rival.index()].extend([id("Lightning Bolt"); 4]);
        let mut state = copy_game_starting(&lists, &draws, owner);
        // A removal that kept its old time would look newer in an export.
        state.engine.next_effect_timestamp = FIRST;

        let officer = enters(&mut state, owner, "Recruitment Officer");
        for _ in 0..older {
            enters(&mut state, owner, "Hexing Squelcher");
        }
        match remover {
            TIDEBINDER => {
                pool(&mut state, owner, &[ManaColor::W], 3);
                act(&mut state, Action::ActivateAbility(officer, 0));
                counter_with_tidebinder(&mut state, rival);
            }
            WASP => {
                wait_for(&mut state, rival, 0);
                let wasp = hand_card(&state, rival, id(WASP));
                pool(&mut state, rival, &[ManaColor::U], 1);
                act(&mut state, Action::CastSpell(wasp));
                for _ in 0..2 {
                    act(&mut state, Action::Pass);
                }
                choose(&mut state, Target::Object(officer));
                assert_eq!(pay_wards(&mut state, rival), older);
            }
            _ => {
                let oko = enters(&mut state, owner, OKO);
                act(&mut state, Action::ActivateAbility(oko, 1));
                choose(&mut state, Target::Object(officer));
                wait_for(&mut state, owner, 0);
            }
        }
        for _ in 0..newer {
            enters(&mut state, owner, "Hexing Squelcher");
        }
        wait_for(&mut state, rival, 0);
        (state, lists)
    }

    /// `player` casts Dominate ({X}{1}{U}{U}, X = 4) on the Bloodletter, which
    /// waits above `waiting` spells. `player` has priority afterwards.
    fn dominates(state: &mut GameState, player: PlayerId, letter: ObjectId) {
        let waiting = state.stack.len();
        wait_for(state, player, waiting);
        let card = hand_card(state, player, id("Dominate"));
        pool(state, player, &[ManaColor::U, ManaColor::U], 5);
        act(state, Action::CastSpell(card));
        choose(state, Target::Object(letter));
        wait_for(state, player, waiting + 1);
        assert_eq!(state.stack.last().unwrap().source, card);
    }

    /// #1533, comment of December 22. `caster` stole the Bloodletter of
    /// Aclazotz with Dominate and then paid 1 life for Fire Covenant on
    /// `active`'s turn, so nothing doubled it. `active` takes the Bloodletter
    /// back with their own Dominate while Fire Covenant waits. An export shows
    /// both Dominates under other names once they have left the stack. The game
    /// exports while the second one waits and after it has resolved, and goes on
    /// from each export like the original.
    #[test]
    fn issue1533_exports_go_on_when_a_bloodletter_is_taken_back() {
        for active in [P0, P1] {
            let caster = active.opponent();
            let mut lists = [vec![id("Mountain")], vec![id("Mountain")]];
            lists[caster.index()].extend([id("Fire Covenant"), id("Dominate")]);
            lists[active.index()].extend([
                id("Bloodletter of Aclazotz"),
                id("Sacred Cat"),
                id("Dominate"),
            ]);
            let drawn = lists.each_ref().map(Vec::len);
            for list in &mut lists {
                list.extend([id("Island"), id("Island"), id("Island"), id("Forest")]);
            }
            let draws = [vec![P0; drawn[0]], vec![P1; drawn[1]]].concat();
            let mut state = copy_game_starting(&lists, &draws, active);
            // A mana creature would give the second Dominate an extra X choice.
            let victim = enters(&mut state, active, "Sacred Cat");
            let letter = enters(&mut state, active, "Bloodletter of Aclazotz");

            dominates(&mut state, caster, letter);
            wait_for(&mut state, active, 0);
            assert_eq!(state.objects.get(letter).controller, caster);

            wait_for(&mut state, caster, 0);
            let covenant = hand_card(&state, caster, id("Fire Covenant"));
            pool(&mut state, caster, &[ManaColor::B, ManaColor::R], 1);
            act(&mut state, Action::CastSpell(covenant));
            choose(&mut state, Target::Object(victim));
            wait_for(&mut state, active, 1);
            assert_eq!(state.players[caster.index()].life, 19);

            dominates(&mut state, active, letter);
            for resolved in [false, true] {
                if resolved {
                    wait_for(&mut state, active, 1);
                    assert_eq!(state.objects.get(letter).controller, active);
                }
                assert_eq!(state.stack[0].source, covenant);
                let at = format!("{active:?}'s turn, resolved: {resolved}");
                check_exports(&state, &lists, &at, Next::Settle, |mode, _| mode != "v1");
            }
            plays_on(state);
        }
    }
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[path = "continuation_tests.rs"]
mod continuation_tests;

#[cfg(feature = "eternal-fixtures")]
#[path = "timestamps.rs"]
mod timestamps;

/// Review of round 11: the resume check refuses play that halts. `step`
/// returns a halt as a terminal classified `Halted`, not as an error, so a
/// check of step errors alone passes it. Here a Sage of the Skies token's
/// origin names a parent incarnation no cast made, as an exported token's
/// did before #1128. The position loads, and P0 casts Lightning Bolt; aiming it
/// at the token halts play, and `resume_with` reports that.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn resume_check_refuses_play_that_halts() {
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::mana::ManaColor;
    use crate::rl::{ActionSemanticV1, TargetRefV1};
    use crate::state::Target;

    let id = |name: &str| card_id_by_name(name).unwrap();
    let lists = [
        vec![
            id("Lightning Bolt"),
            id("Sage of the Skies"),
            id("Lightning Bolt"),
        ],
        vec![id("Lightning Bolt"), id("Island"), id("Island")],
    ];
    let mut state = copy_game(&lists, &ALTERNATE_THREE);
    let bolt = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
    let sage = hand_card(&state, PlayerId::P0, id("Sage of the Skies"));
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(
        &mut state,
        Action::ChooseTarget(Target::Player(PlayerId::P1)),
    )
    .unwrap();
    pass_until_stack_empty(&mut state);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(sage)).unwrap();
    let token = loop {
        let decision = advance_until_decision(&mut state);
        if let Some(token) = state.players[0]
            .battlefield
            .iter()
            .copied()
            .find(|id| state.objects.get(*id).spell_copy_origin.is_some())
        {
            break token;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => {
                issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            other => panic!("unexpected decision while the copy resolves: {other:?}"),
        }
    };
    let second = hand_card(&state, PlayerId::P0, id("Lightning Bolt"));
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    let origin = state.objects.get(token).spell_copy_origin.unwrap();
    state.objects.get_mut(token).spell_copy_origin = Some(crate::state::SpellCopyOriginV4 {
        parent_stack_zone_change_count: 0,
        ..origin
    });
    let mut session =
        FastActorSessionV1::import_infoset_with_surface_v1(&import_template(), state, 0, None);
    let offered = |session: &FastActorSessionV1, wanted: &dyn Fn(&ActionSemanticV1) -> bool| {
        let semantics = session.diagnostic_current_action_semantics().unwrap();
        let index = semantics
            .iter()
            .position(wanted)
            .unwrap_or_else(|| panic!("the action is offered: {semantics:?}"));
        u32::try_from(index).unwrap()
    };
    let cast = offered(
        &session,
        &|semantic| matches!(semantic, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == second.0),
    );
    resume_with(&mut session, cast).expect("casting the Bolt goes on");
    let aim = offered(&session, &|semantic| {
        matches!(
            semantic,
            ActionSemanticV1::ChooseTarget {
                target: TargetRefV1::Object { object },
                ..
            } if object.arena_id == token.0
        )
    });
    let error = resume_with(&mut session, aim).unwrap_err();
    assert!(error.contains("play halts after the decision"), "{error}");
}

/// Issue 751: the state of [`bounced_token_state`] after the state-based
/// sweep has made the token cease to exist in its owner's hand, after which
/// the owner draws a card, cycles another through the graveyard back to the
/// hand (so the Snap player knows it there), puts that card back on top of
/// the library unidentified, scries 1 (which latches R8 for the Snap player:
/// an informative put-back was scried), shuffles the library (which retires
/// the put-back) and finally moves the last hand card to the graveyard. The
/// owner's hand is then empty. Returns the state and the decklists.
fn ceased_hand_token_then_an_empty_hand(
    actor: PlayerId,
) -> (crate::state::GameState, [Vec<u16>; 2]) {
    use crate::engine::{advance_until_decision, Action, Decision};
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    let owner = actor.opponent();
    let (mut state, lists, token) = bounced_token_state(actor);
    crate::engine::issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(!state.players[owner.index()].hand.contains(&token));
    assert_eq!(state.objects.get(token).zone, Zone::Hand);

    propose_and_commit(&mut state, ProposedEvent::draw(owner));
    let hand = state.players[owner.index()].hand.clone();
    assert_eq!(hand.len(), 2);
    let (known, last) = (hand[0], hand[1]);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(known, Zone::Graveyard),
    );
    propose_and_commit(&mut state, ProposedEvent::zone_change(known, Zone::Hand));
    propose_and_commit(&mut state, ProposedEvent::zone_change(known, Zone::Library));
    assert_eq!(state.players[owner.index()].library[0], known);
    let bound = crate::state::ObjectLinkV4 {
        object: known,
        zone_change_count: state.objects.get(known).zone_change_count,
    };
    state
        .apply_scry_result(owner, &[bound], &[known], &[])
        .unwrap();
    state.shuffle_library(owner).unwrap();
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(last, Zone::Graveyard),
    );
    assert!(state.players[owner.index()].hand.is_empty());
    (state, lists)
}

/// Issue 751: a token that ceased to exist in the opponent's hand leaves no
/// phantom card in the Snap player's walk. Once the opponent's hand is empty
/// the R8 latch (set by an informative put-back that was scried) is released,
/// so the harness mutant L12, which reads the latch, does not refuse R8. Every
/// released mode exports both views with the native (empty) hand.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn a_hand_token_that_ceased_releases_the_latch_once_the_hand_is_empty() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let owner = actor.opponent();
        let (state, lists) = ceased_hand_token_then_an_empty_hand(actor);
        let journal = state.observation_journal.notes();
        for (name, projection) in [
            ("v1", super::projection::project_v1(&state, journal, actor)),
            ("v2", super::projection::project_v2(&state, journal, actor)),
        ] {
            assert!(
                !projection.r8_latch,
                "projection {name}, actor {actor:?}: the latch is released"
            );
        }
        let at = format!("L12, actor {actor:?}, viewer {actor:?}");
        let options = ExportOptionsV1 {
            mutant: Some(MutantV1::L12),
        };
        if let Err(error) = export_v1(&token_input(&state, actor, &lists), options) {
            assert!(
                !matches!(error.code_name(), "R8" | "R8b"),
                "{at}: {error:?}"
            );
        }
        for (mode, export) in &EXPORT_MODES {
            for viewer in [actor, owner] {
                let at = format!("{mode}, actor {actor:?}, viewer {viewer:?}");
                let exported = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                assert!(
                    exported.state.players[owner.index()].hand.is_empty(),
                    "{at}"
                );
            }
        }
    }
}

/// Issue 751: the fix changes only the walk's count of the opponent's hand,
/// which the released export modes do not read. This pins a digest of every
/// released mode's export (or refusal), for both viewers, at every decision
/// of a seeded game in which no token or spell copy ever enters a hand, and
/// at the end of the issue's own scenario in both seats. The digests were
/// recorded on the parent commit of the fix; a deliberate change to the
/// export elsewhere must record them again.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn released_exports_are_unchanged_by_the_hand_token_fix() {
    use crate::event::CommittedEvent;
    use crate::state::Zone;
    use sha2::Digest as _;

    fn fold(hasher: &mut sha2::Sha256, result: &Result<InfosetV1, ExportErrorV1>) {
        match result {
            Ok(x) => {
                hasher.update(b"ok");
                hasher.update((x.bytes.len() as u64).to_le_bytes());
                hasher.update(x.bytes.as_slice());
            }
            Err(e) => {
                let text = format!("{e:?}");
                hasher.update(b"err");
                hasher.update((text.len() as u64).to_le_bytes());
                hasher.update(text.as_bytes());
            }
        }
    }

    // Standard and Eternal builds record the start of each precombat main
    // phase in the history, and an export keeps that record.
    let main_phases = |state: &crate::state::GameState| {
        let mut count = 0;
        for event in &state.engine.event_history {
            count += usize::from(matches!(
                event,
                CommittedEvent::BeginningPrecombatMainV1 { .. }
            ));
        }
        count
    };
    let mut game = sha2::Sha256::new();
    let mut decisions = 0;
    let mut marked = 0;
    play(["CawGates", "Faeries"], 3, 300, |s, _| {
        let state = s.game_state();
        for event in &state.engine.event_history {
            if let CommittedEvent::ZoneChange {
                object,
                to: Zone::Hand,
                ..
            } = event
            {
                let o = state.objects.get(*object);
                assert!(
                    !o.v4.is_token && o.spell_copy_origin.is_none(),
                    "a token or spell copy entered a hand: pick another seed"
                );
            }
        }
        let lists = decklists(s);
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let marks = s.infoset_marks_v1(viewer);
            let input = ExportInputV1 {
                state,
                journal: state.observation_journal.notes(),
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: Some(&marks),
            };
            for (mode, export) in &EXPORT_MODES {
                let result = export(&input);
                if let Ok(x) = &result {
                    let kept = main_phases(&x.state);
                    assert_eq!(kept, main_phases(state), "{mode}: main phases");
                    marked += usize::from(kept > 0);
                }
                fold(&mut game, &result);
            }
        }
        decisions += 1;
    });
    let game = format!("{:x}", game.finalize());

    assert!(decisions > 20, "{decisions} decisions");
    if cfg!(feature = "standard-magezero-fixtures") {
        // The digests were recorded in the default build. An export with a
        // main phase record has other bytes, so they can't match here. The
        // test above checks the issue's own scenario in this build: every
        // mode exports both views, with the token's owner holding no cards.
        assert!(marked > 0, "an export keeps a main phase record");
        assert_ne!(game, RELEASED_GAME_DIGEST_751);
        return;
    }
    assert_eq!(marked, 0, "the default build records no main phase");

    let mut scenario = sha2::Sha256::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (state, lists) = ceased_hand_token_then_an_empty_hand(actor);
        for viewer in [actor, actor.opponent()] {
            for (_, export) in &EXPORT_MODES {
                fold(&mut scenario, &export(&token_input(&state, viewer, &lists)));
            }
        }
    }
    let scenario = format!("{:x}", scenario.finalize());
    assert_eq!(
        (game.as_str(), scenario.as_str()),
        (RELEASED_GAME_DIGEST_751, RELEASED_SCENARIO_DIGEST_751),
        "released export digests ({decisions} decisions)"
    );
}

/// See [`released_exports_are_unchanged_by_the_hand_token_fix`].
const RELEASED_GAME_DIGEST_751: &str =
    "5937bf54620f8f8fab8eb3c9adc409dec1973e0fb7703495a41ba26d401f2d11";
const RELEASED_SCENARIO_DIGEST_751: &str =
    "0df1e20f3da03335e7a2cf95041155481805aec83a05402f17ff4aafd83328b2";

/// A token of `owner` put on top of `owner`'s library, where no state-based
/// sweep has removed it yet. Returns the state, the decklists and the token.
fn library_token_state(
    owner: PlayerId,
) -> (crate::state::GameState, [Vec<u16>; 2], crate::ids::ObjectId) {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    let (mut state, lists) = token_game(owner, owner);
    let token = create_token(&mut state, owner);
    propose_and_commit(&mut state, ProposedEvent::zone_change(token, Zone::Library));
    assert!(state.players[owner.index()].library.contains(&token));
    assert_eq!(state.objects.get(token).zone, Zone::Library);
    (state, lists, token)
}

/// The exported library of `owner` and the position in it of the one token,
/// after checking that it is the only token there and has a tracked handle.
fn library_token_position(exported: &InfosetV1, owner: PlayerId, at: &str) -> usize {
    let library = &exported.state.players[owner.index()].library;
    let positions: Vec<usize> = (0..library.len())
        .filter(|&i| exported.state.objects.get(library[i]).v4.is_token)
        .collect();
    assert_eq!(positions.len(), 1, "{at}: one token in the library");
    assert!(
        matches!(
            exported.handles[library[positions[0]].0 as usize],
            HandleV1::C { .. }
        ),
        "{at}: the token has a tracked handle"
    );
    positions[0]
}

/// Issue 713, library side: a token that sits in a library list is placed by
/// handle in both seats' exports, at its position (V saw where it went), and
/// takes no hidden slot.
fn check_library_token(mode: &str, export: ExportModeV1) {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let (state, lists, token) = library_token_state(owner);
        let position = state.players[owner.index()]
            .library
            .iter()
            .position(|id| *id == token)
            .unwrap();
        for viewer in [owner, owner.opponent()] {
            let at = format!("{mode}, owner {owner:?}, viewer {viewer:?}");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            assert_eq!(
                exported.state.players[owner.index()].library.len(),
                state.players[owner.index()].library.len(),
                "{at}"
            );
            assert_eq!(
                library_token_position(&exported, owner, &at),
                position,
                "{at}: the token keeps its known position"
            );
        }
    }
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn token_in_a_library_exports_for_both_seats() {
    check_library_token("v1", export_v1_default);
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn token_in_a_library_exports_in_every_later_mode() {
    for (mode, export) in &EXPORT_MODES[1..] {
        check_library_token(mode, *export);
    }
}

/// Issue 713, library position: the token's library is shuffled before the
/// sweep, so neither viewer can know where the shuffle put it. Every mode
/// places it at the top-most position the viewer cannot rule out, whatever
/// its true position, and two worlds that differ only in that position
/// export the same bytes. A card then put on top of the library, at a public
/// position, moves the token down one. No engine path is known to shuffle a
/// library that holds a token, so the test builds the state directly.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn shuffled_library_token_exports_no_true_position() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    for owner in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists, token) = library_token_state(owner);
        // A real card leaves the library in public view, to return later.
        let card = *state.players[owner.index()]
            .library
            .iter()
            .find(|id| **id != token)
            .unwrap();
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(card, Zone::Graveyard),
        );
        state.shuffle_library(owner).unwrap();
        let position = |s: &crate::state::GameState| {
            s.players[owner.index()]
                .library
                .iter()
                .position(|id| *id == token)
                .unwrap()
        };
        // The other world: the shuffle put the token elsewhere.
        let mut other = state.clone();
        let true_position = position(&other);
        let swap_with = if true_position == 0 { 1 } else { 0 };
        other.players[owner.index()]
            .library
            .swap(true_position, swap_with);
        assert_ne!(position(&state), position(&other));

        let check = |worlds: [&crate::state::GameState; 2], expected: usize, phase: &str| {
            for (mode, export) in &EXPORT_MODES {
                for viewer in [owner, owner.opponent()] {
                    let at = format!("{mode}, owner {owner:?}, viewer {viewer:?}, {phase}");
                    let [a, b] = worlds.map(|world| {
                        export(&token_input(world, viewer, &lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                    });
                    assert_eq!(library_token_position(&a, owner, &at), expected, "{at}");
                    assert_eq!(library_token_position(&b, owner, &at), expected, "{at}");
                    assert_eq!(
                        a.bytes, b.bytes,
                        "{at}: the export does not show where the shuffle put the token"
                    );
                }
            }
        };
        check([&state, &other], 0, "after the shuffle");

        for world in [&mut state, &mut other] {
            propose_and_commit(world, ProposedEvent::zone_change(card, Zone::Library));
            assert_eq!(world.players[owner.index()].library[0], card);
        }
        assert_ne!(position(&state), position(&other));
        check([&state, &other], 1, "after a card is put on top");
    }
}

/// Creates a token for `owner`, puts it on top of `owner`'s library and runs
/// the state-based sweep, which makes it cease to exist there: the engine
/// drops it from the library list with a removal note and no event, and
/// leaves its zone as it was. Returns the token.
fn ceased_library_token(
    state: &mut crate::state::GameState,
    owner: PlayerId,
) -> crate::ids::ObjectId {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    let token = create_token(state, owner);
    propose_and_commit(state, ProposedEvent::zone_change(token, Zone::Library));
    assert!(state.players[owner.index()].library.contains(&token));
    crate::trigger::sba_fixed_point(state);
    assert!(!state.players[owner.index()].library.contains(&token));
    assert_eq!(state.objects.get(token).zone, Zone::Library);
    token
}

/// `owner` scries 1 and puts the top card of their library on the bottom.
/// Returns that card.
fn scry_top_to_bottom(
    state: &mut crate::state::GameState,
    owner: PlayerId,
) -> crate::ids::ObjectId {
    let top = state.players[owner.index()].library[0];
    let bound = crate::state::ObjectLinkV4 {
        object: top,
        zone_change_count: state.objects.get(top).zone_change_count,
    };
    state
        .apply_scry_result(owner, &[bound], &[], &[top])
        .unwrap();
    top
}

/// Issue 744: a token put into its owner's library ceases to exist at the
/// next state-based sweep. The projection stops counting it there, so when
/// the owner then scries a card to the bottom, the owner's library fact sits
/// at the true last position, and every mode exports both views with no
/// token placed.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn ceased_library_token_leaves_the_library_count() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists) = token_game(owner, owner);
        ceased_library_token(&mut state, owner);
        let scried = scry_top_to_bottom(&mut state, owner);
        check_scried_to_the_bottom(&state, &lists, owner, scried, "a scry after the cease");
    }
}

/// Exports `state` under every mode for both viewers and checks that no
/// export refuses, that `owner`'s exported library has its native length and
/// no token, and that the owner knows a card at the last position, where
/// `scried` (a card the owner scried to the bottom) natively sits.
fn check_scried_to_the_bottom(
    state: &crate::state::GameState,
    lists: &[Vec<u16>; 2],
    owner: PlayerId,
    scried: crate::ids::ObjectId,
    phase: &str,
) {
    let length = state.players[owner.index()].library.len();
    assert_eq!(state.players[owner.index()].library[length - 1], scried);
    for (mode, export) in &EXPORT_MODES {
        for viewer in [owner, owner.opponent()] {
            let at = format!("{mode}, owner {owner:?}, viewer {viewer:?}, {phase}");
            let exported = export(&token_input(state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let library = &exported.state.players[owner.index()].library;
            assert_eq!(library.len(), length, "{at}");
            assert!(
                library
                    .iter()
                    .all(|id| !exported.state.objects.get(*id).v4.is_token),
                "{at}: no token is placed"
            );
            if viewer == owner {
                let rows = exported.state.known_library_cards(owner, owner);
                assert!(
                    rows.iter().any(|row| row.position as usize == length - 1),
                    "{at}: the scried card is known at the bottom"
                );
            }
        }
    }
}

/// Issue 744: an ordinary removal from a library (a card leaves it with its
/// own zone change) while a token sits there is claimed by that event, so the
/// token stays counted until it ceases. The owner then scries 2, keeping the
/// token on top and putting the other card on the bottom, and the token
/// ceases: the owner's fact for the bottom card must sit at the true last
/// position. If the ordinary removal took the token out of the count, the
/// scry would read a library one card short and the fact would be one
/// position too high.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn an_ordinary_library_removal_keeps_the_token_counted_until_it_ceases() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    for owner in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists) = token_game(owner, owner);
        let token = create_token(&mut state, owner);
        propose_and_commit(&mut state, ProposedEvent::zone_change(token, Zone::Library));
        assert_eq!(state.players[owner.index()].library[0], token);
        let card = state.players[owner.index()].library[2];
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(card, Zone::Graveyard),
        );
        let second = state.players[owner.index()].library[1];
        let bound = |id: crate::ids::ObjectId| crate::state::ObjectLinkV4 {
            object: id,
            zone_change_count: state.objects.get(id).zone_change_count,
        };
        let prefix = [bound(token), bound(second)];
        state
            .apply_scry_result(owner, &prefix, &[token], &[second])
            .unwrap();
        crate::trigger::sba_fixed_point(&mut state);
        assert!(!state.players[owner.index()].library.contains(&token));
        let phase = "an ordinary removal, a scry of 2, then the cease";
        check_scried_to_the_bottom(&state, &lists, owner, second, phase);
    }
}

/// A token of `owner` in `owner`'s library after a real card of that library
/// has gone to the graveyard and the library was shuffled, with no sweep
/// since. When `ceased` is set, another token of `owner` has first ceased to
/// exist in that library. Returns the state, the decklists and the token.
fn shuffled_library_token_state(
    owner: PlayerId,
    ceased: bool,
) -> (crate::state::GameState, [Vec<u16>; 2], crate::ids::ObjectId) {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    let (mut state, lists) = token_game(owner, owner);
    if ceased {
        ceased_library_token(&mut state, owner);
    }
    let token = create_token(&mut state, owner);
    propose_and_commit(&mut state, ProposedEvent::zone_change(token, Zone::Library));
    let card = *state.players[owner.index()]
        .library
        .iter()
        .find(|id| **id != token)
        .unwrap();
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(card, Zone::Graveyard),
    );
    state.shuffle_library(owner).unwrap();
    assert_eq!(state.players[owner.index()].library.len(), 3);
    (state, lists, token)
}

/// Exports `worlds` for `viewer` under every mode, checks that the token of
/// `owner` sits at `expected[w]` in world `w` and, when `same_bytes` is set,
/// that the two exports are equal.
fn check_library_token_worlds(
    worlds: [&crate::state::GameState; 2],
    lists: &[Vec<u16>; 2],
    owner: PlayerId,
    viewer: PlayerId,
    expected: [usize; 2],
    same_bytes: bool,
    phase: &str,
) {
    for (mode, export) in &EXPORT_MODES {
        let at = format!("{mode}, owner {owner:?}, viewer {viewer:?}, {phase}");
        let [a, b] = worlds.map(|world| {
            export(&token_input(world, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"))
        });
        assert_eq!(library_token_position(&a, owner, &at), expected[0], "{at}");
        assert_eq!(library_token_position(&b, owner, &at), expected[1], "{at}");
        if same_bytes {
            assert_eq!(
                a.bytes, b.bytes,
                "{at}: the export shows which world the token is in"
            );
        }
    }
}

/// Issue 744, owed by the review of issue 713 (finding 4 a): after a shuffle
/// of a library that holds a token, its owner looks at the top card and it is
/// not the token. In two worlds that differ only in where the shuffle put the
/// token below the top, the owner's view places it at position 1 and the
/// opponent's view at position 0, with equal bytes for each viewer.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn a_look_at_the_top_after_a_shuffle_rules_out_only_the_top() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists, token) = shuffled_library_token_state(owner, false);
        let position = |s: &crate::state::GameState| {
            s.players[owner.index()]
                .library
                .iter()
                .position(|id| *id == token)
                .unwrap()
        };
        if position(&state) == 0 {
            state.players[owner.index()].library.swap(0, 1);
        }
        let mut other = state.clone();
        let p = position(&other);
        other.players[owner.index()]
            .library
            .swap(p, if p == 1 { 2 } else { 1 });
        for world in [&mut state, &mut other] {
            world.reveal_library_top(owner, owner, 1);
        }
        assert_ne!(position(&state), position(&other));
        let worlds = [&state, &other];
        let phase = "after a look at the top";
        check_library_token_worlds(worlds, &lists, owner, owner, [1, 1], true, phase);
        let opponent = owner.opponent();
        check_library_token_worlds(worlds, &lists, owner, opponent, [0, 0], true, phase);
    }
}

/// Issue 744, owed by the review of issue 713 (finding 4 b): after a shuffle
/// of a library that holds a token, its owner scries 1 to the bottom. In one
/// world the token was on top and goes to the bottom; in the other it was
/// second and another card goes. The owner sees the token at the last
/// position in the first world and on top in the second; the opponent cannot
/// tell the worlds apart and gets position 0 in both, with equal bytes. With
/// a token that ceased to exist in that library before, the length the
/// projection reads must not count it (issue 744), or the bottom position is
/// one too deep.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn a_scry_to_the_bottom_after_a_shuffle_shows_the_token_only_to_its_owner() {
    for ceased in [false, true] {
        for owner in [PlayerId::P0, PlayerId::P1] {
            let (mut state, lists, token) = shuffled_library_token_state(owner, ceased);
            let position = |s: &crate::state::GameState| {
                s.players[owner.index()]
                    .library
                    .iter()
                    .position(|id| *id == token)
                    .unwrap()
            };
            let p = position(&state);
            state.players[owner.index()].library.swap(p, 0);
            let mut other = state.clone();
            other.players[owner.index()].library.swap(0, 1);
            for world in [&mut state, &mut other] {
                scry_top_to_bottom(world, owner);
            }
            assert_eq!(position(&state), 2);
            assert_eq!(position(&other), 0);
            let worlds = [&state, &other];
            let phase = format!("after a scry to the bottom, ceased token {ceased}");
            check_library_token_worlds(worlds, &lists, owner, owner, [2, 0], false, &phase);
            let opponent = owner.opponent();
            check_library_token_worlds(worlds, &lists, owner, opponent, [0, 0], true, &phase);
        }
    }
}

/// Issue 713, reveal v4: the reveal minima name hidden hand cards, so they
/// are bounded by the hidden hand. A token in the hand is public and takes
/// no hidden slot, so it does not count toward the bound.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn reveal_v4_minima_are_bounded_by_the_hidden_hand_beside_a_token() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;

    for owner in [PlayerId::P0, PlayerId::P1] {
        let viewer = owner.opponent();
        let world = |draws: usize, token: bool| {
            let (mut state, lists) = token_game(owner, owner);
            for _ in 0..draws {
                propose_and_commit(&mut state, ProposedEvent::draw(owner));
            }
            for k in 0..draws {
                let shown = state.players[owner.index()].hand[k];
                state.reveal_hand_card(viewer, owner, shown).unwrap();
            }
            if token {
                let token = create_token(&mut state, owner);
                propose_and_commit(&mut state, ProposedEvent::zone_change(token, Zone::Hand));
                assert!(state.players[owner.index()].hand.contains(&token));
            }
            (state, lists)
        };
        // Two revealed hidden cards beside the token: the minima fill the
        // hidden hand exactly and the export names both.
        let (state, lists) = world(2, true);
        let at = format!("owner {owner:?}");
        let exported = export_reveal_v4(&token_input(&state, viewer, &lists))
            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
        assert_eq!(exported.state.players[owner.index()].hand.len(), 3, "{at}");
        assert_eq!(
            exported.state.known_hand_cards(viewer, owner).len(),
            2,
            "{at}"
        );
        // Minima of three names (another transcript) against two hidden
        // cards and the token: the bound refuses as soon as it reads them.
        let (named, _) = world(3, false);
        let result = export_reveal_v4_from_journal(
            &token_input(&state, viewer, &lists),
            &named.reveal_meaning_v3,
        );
        assert_eq!(
            result.err(),
            Some(ExportErrorV1::Refused {
                code: RefusalCodeV1::R8,
                detail: "reveal minima exceed the public hand size".to_string(),
            }),
            "{at}"
        );
    }
}

/// Plays a seeded uniform-random game and calls `at` at every decision with
/// at least two candidates.
pub(crate) fn play(
    decks: [&str; 2],
    seed: u64,
    max_decisions: usize,
    mut at: impl FnMut(&FastActorSessionV1, PlayerId),
) {
    let mut s = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
        seed,
        seed,
        2_000,
        20_000,
        [decks[0].to_string(), decks[1].to_string()],
    )
    .expect("reset");
    let mut rng = SplitMix64::seed(seed ^ 0x9e37);
    for _ in 0..max_decisions {
        let FastActorResponseV1::Decision(d) = s.current_response() else {
            return;
        };
        if d.legal_action_count >= 2 {
            at(&s, seat(d.acting_player));
        }
        let a = (rng.next_u64() % u64::from(d.legal_action_count)) as u32;
        s.step(d.episode_id, d.step, a).expect("legal step");
    }
}

#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn export_is_deterministic_and_imports_byte_for_byte() {
    let mut tally = RefusalTallyV1::default();
    for (decks, seed) in [
        (["CawGates", "Faeries"], 3u64),
        (["Wildfire", "Wildfire"], 5),
    ] {
        play(decks, seed, 400, |s, v| {
            let a = export_at(s, v, ExportOptionsV1::default());
            let b = export_at(s, v, ExportOptionsV1::default());
            match (&a, &b) {
                (Ok(a), Ok(b)) => {
                    assert_eq!(a.bytes, b.bytes, "export is a function of its input");
                    let imported = FastActorSessionV1::import_infoset_v1(s, a.state.clone(), 0);
                    let again: crate::state::GameState =
                        serde_json::from_slice(&serde_json::to_vec(imported.game_state()).unwrap())
                            .unwrap();
                    let (x, y) = (
                        serde_json::to_value(&again).unwrap(),
                        serde_json::to_value(&a.state).unwrap(),
                    );
                    assert!(
                        x == y,
                        "the imported state serializes to the exported bytes; first difference at {}",
                        first_diff(&x, &y, String::new())
                    );
                }
                (Err(x), Err(y)) => assert_eq!(x, y),
                _ => panic!("presence differs between two exports of one state"),
            }
            if let Err(e) = &a {
                let seen = tally.by_code.get(e.code_name()).copied().unwrap_or(0);
                if seen < 3 {
                    eprintln!("refusal {}: {e:?}", e.code_name());
                }
            }
            tally.record(&a.as_ref().map(|_| ()).map_err(Clone::clone));
        });
    }
    eprintln!(
        "infoset smoke tally: {}",
        serde_json::to_string(&tally).unwrap()
    );
    assert!(tally.exported > 0, "some decisions export");
}

/// Astra r1 P1: an unidentified put-back never names the card, even when V
/// had it revealed: two worlds that return a revealed card and an unknown
/// one in either order must give the same tombstones and the same export.
#[test]
fn unidentified_put_back_of_a_revealed_card_is_never_named() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;
    let live = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
        41,
        41,
        2_000,
        20_000,
        ["CawGates".to_string(), "Faeries".to_string()],
    )
    .expect("reset");
    let viewer = PlayerId::P0;
    let opp = viewer.opponent();
    let base = live.game_state().clone();
    let hand = base.players[opp.index()].hand.clone();
    assert!(hand.len() >= 2);
    let worlds: Vec<crate::state::GameState> = [(hand[0], hand[1]), (hand[1], hand[0])]
        .into_iter()
        .map(|(first, second)| {
            let mut st = base.clone();
            // V sees hand[0] revealed in both worlds; the opponent then
            // returns two cards unidentified, in either order.
            st.reveal_hand_card(viewer, opp, hand[0]).expect("reveal");
            propose_and_commit(&mut st, ProposedEvent::zone_change(first, Zone::Library));
            propose_and_commit(&mut st, ProposedEvent::zone_change(second, Zone::Library));
            st
        })
        .collect();
    let projections: Vec<_> = worlds
        .iter()
        .map(|st| super::projection::project_v1(st, st.observation_journal.notes(), viewer))
        .collect();
    let n = worlds[0].engine.event_history.len();
    for e in [n - 2, n - 1] {
        for p in &projections {
            assert!(
                p.event_observed[e].is_empty(),
                "an unidentified put-back is observed at event {e}"
            );
        }
    }
}

/// W-pin-1 shape on recorded S1 roots (Wildfire, Lembas shuffled into its
/// owner's library while its Food ability waits): the pin is placed as a
/// `U:` occupant with Lembas's definition on the canonical epoch path, and
/// the waiting contract maps to epoch 1 (design 6.5 case B or C).
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn lembas_waiting_source_is_pinned_on_the_canonical_epoch_path() {
    use crate::runtime_decks::RUNTIME_DECKS;
    for fixture in [
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f2_s0.json"),
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f3_s0.json"),
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f5_s1.json"),
    ] {
        let (record, state) =
            crate::regret_census_v1::stage4a::world::lembas_tests::load_pinned_lembas_root_v1(
                fixture,
            );
        let viewer = PlayerId(record["actor"].as_u64().unwrap() as u8);
        // The recorded games' decks, matched by their full card multisets.
        let lists: Vec<Vec<u16>> = [PlayerId::P0, PlayerId::P1]
            .iter()
            .map(|owner| {
                let mut cards: Vec<u16> = state
                    .objects
                    .iter()
                    .filter(|(_, o)| {
                        o.owner == *owner && !o.v4.is_token && o.spell_copy_origin.is_none()
                    })
                    .map(|(_, o)| o.card_def)
                    .collect();
                cards.sort_unstable();
                RUNTIME_DECKS
                    .iter()
                    .map(|d| {
                        let mut ids = d.card_ids.to_vec();
                        ids.sort_unstable();
                        ids
                    })
                    .find(|ids| *ids == cards)
                    .expect("a registered deck")
            })
            .collect();
        let export = export_v1(
            &ExportInputV1 {
                state: &state,
                journal: &[],
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: Some(&every_event_marks(&state, &[])),
            },
            ExportOptionsV1::default(),
        );
        let x = match export {
            Ok(x) => x,
            Err(e) => panic!("{}: {e:?}", record["case"]),
        };
        let lembas = crate::card_def::card_id_by_name("Lembas").unwrap();
        let pinned: Vec<(usize, &crate::state::GameObject)> = x
            .state
            .objects
            .iter()
            .filter(|(id, _)| matches!(x.handles[id.0 as usize], HandleV1::U { pinned: true, .. }))
            .map(|(id, o)| (id.0 as usize, o))
            .collect();
        assert_eq!(pinned.len(), 1, "{}", record["case"]);
        let (pin_id, pin) = pinned[0];
        assert_eq!(pin.card_def, lembas);
        let item = x
            .state
            .stack
            .iter()
            .find(|i| i.source.0 as usize == pin_id)
            .expect("the waiting ability names the pinned occupant");
        let contract = item.v4.ability_source_contract.expect("contract");
        assert_eq!(contract.zone_change_count, 1, "the contract epoch is p0");
        assert!(
            [3, 4].contains(&pin.zone_change_count),
            "{}: pinned generation {} is phi(e_last) + h",
            record["case"],
            pin.zone_change_count
        );
    }
}

/// Decision marks for a recorded state without its session (lead ruling 7
/// (a)): a V decision after every committed event, so each event is its own
/// batch. For fixture states that test predicates other than the batches;
/// without marks the export treats the whole stream as one batch.
pub(crate) fn every_event_marks(
    state: &crate::state::GameState,
    journal: &[crate::state::ObservationNoteV1],
) -> Vec<(usize, usize)> {
    (0..=state.engine.event_history.len())
        .map(|k| (k, journal.iter().filter(|n| n.history_len <= k).count()))
        .collect()
}

/// The recorded decks of a fixture state, matched by full card multisets.
fn fixture_lists(state: &crate::state::GameState) -> Vec<Vec<u16>> {
    use crate::runtime_decks::RUNTIME_DECKS;
    [PlayerId::P0, PlayerId::P1]
        .iter()
        .map(|owner| {
            let mut cards: Vec<u16> = state
                .objects
                .iter()
                .filter(|(_, o)| {
                    o.owner == *owner && !o.v4.is_token && o.spell_copy_origin.is_none()
                })
                .map(|(_, o)| o.card_def)
                .collect();
            cards.sort_unstable();
            RUNTIME_DECKS
                .iter()
                .map(|d| {
                    let mut ids = d.card_ids.to_vec();
                    ids.sort_unstable();
                    ids
                })
                .find(|ids| *ids == cards)
                .expect("a registered deck")
        })
        .collect()
}

/// Ruling 41's Wildfire join (mutant L13): Lembas A waits as a pinned Food
/// source in its owner's library; an unidentified draw and a public discard
/// of a Lembas follow. Whether the discarded Lembas is A or another copy B,
/// R1b refuses in both worlds (name-level, public events only); v6's
/// identity test (L13) refuses only when it is A.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn wildfire_join_refuses_in_both_worlds_and_l13_differs() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;
    let record: serde_json::Value = serde_json::from_str(include_str!(
        "../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f2_s0.json"
    ))
    .unwrap();
    let base: crate::state::GameState = serde_json::from_value(record["state"].clone()).unwrap();
    let viewer = PlayerId(record["actor"].as_u64().unwrap() as u8);
    let lists = fixture_lists(&base);
    let lembas = crate::card_def::card_id_by_name("Lembas").unwrap();
    let pinned = super::export::contract_pins(&base);
    let a = *pinned
        .iter()
        .find(|id| base.objects.get(**id).card_def == lembas)
        .expect("a pinned Lembas");
    let owner = base.objects.get(a).owner;
    let Some(b) = base.players[owner.index()]
        .library
        .iter()
        .copied()
        .find(|id| *id != a && base.objects.get(*id).card_def == lembas)
    else {
        eprintln!("fixture has no second hidden Lembas; join fixture vacuous here");
        return;
    };
    let run = |which: crate::ids::ObjectId, mutant: Option<MutantV1>| {
        let mut st = base.clone();
        propose_and_commit(&mut st, ProposedEvent::zone_change(which, Zone::Hand));
        propose_and_commit(&mut st, ProposedEvent::zone_change(which, Zone::Graveyard));
        export_v1(
            &ExportInputV1 {
                state: &st,
                journal: st.observation_journal.notes(),
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: Some(&every_event_marks(&st, st.observation_journal.notes())),
            },
            ExportOptionsV1 { mutant },
        )
        .map(|x| x.bytes)
        .map_err(|e| e.code_name().to_string())
    };
    assert_eq!(run(a, None), Err("R1b".to_string()));
    assert_eq!(run(b, None), Err("R1b".to_string()));
    let (la, lb) = (run(a, Some(MutantV1::L13)), run(b, Some(MutantV1::L13)));
    assert_ne!(
        la.is_ok(),
        lb.is_ok(),
        "L13 differs in presence: {la:?} vs {lb:?}"
    );
}

/// The public outcome a continuation reaches: life, zone sizes and public
/// zone contents by definition.
fn public_summary(s: &FastActorSessionV1) -> serde_json::Value {
    let st = s.game_state();
    let defs = |ids: &[crate::ids::ObjectId]| {
        let mut d: Vec<u16> = ids.iter().map(|id| st.objects.get(*id).card_def).collect();
        d.sort_unstable();
        d
    };
    serde_json::json!([0, 1].map(|p| {
        let pl = &st.players[p];
        serde_json::json!({"life": pl.life, "hand": pl.hand.len(), "library": pl.library.len(),
            "battlefield": defs(&pl.battlefield), "graveyard": defs(&pl.graveyard)})
    }))
}

/// Events committed since `from`, up to the next turn, with every object
/// named by its definition. Standard and Eternal builds also mark each new
/// main phase, combat and end step. How far the turn has gone can depend on
/// a hidden hand, so those marks are left out and every build compares the
/// same events.
pub(crate) fn public_events(s: &FastActorSessionV1, from: usize) -> serde_json::Value {
    use crate::event::CommittedEvent;
    let st = s.game_state();
    let events: Vec<_> = st.engine.event_history[from.min(st.engine.event_history.len())..]
        .iter()
        .take_while(|e| !matches!(e, CommittedEvent::UpkeepBegan { .. }))
        .filter(|e| {
            !matches!(
                e,
                CommittedEvent::BeginningPrecombatMainV1 { .. }
                    | CommittedEvent::BeginningOfCombat { .. }
                    | CommittedEvent::BeginningEndStep { .. }
            )
        })
        .cloned()
        .collect();
    let mut v = super::rewrite::tagged_value(&events);
    fn name(v: &mut serde_json::Value, st: &crate::state::GameState) {
        match v {
            serde_json::Value::String(_) => {
                if let Some(id) = super::rewrite::parse_tag(v) {
                    let o = st.objects.get(id);
                    *v = if super::projection::is_public(o.zone) {
                        serde_json::json!({ "def": o.card_def })
                    } else {
                        serde_json::json!("hidden")
                    };
                }
            }
            serde_json::Value::Array(xs) => xs.iter_mut().for_each(|x| name(x, st)),
            serde_json::Value::Object(m) => {
                m.retain(|k, _| k != "zone_change_count" && !k.ends_with("_zone_change_count"));
                m.values_mut().for_each(|x| name(x, st));
            }
            _ => {}
        }
    }
    name(&mut v, st);
    v
}

/// Passes priority until the stack is shorter than `below` (the waiting
/// item resolved) or `limit` decisions pass; other decisions take index 0.
pub(crate) fn resolve_waiting(s: &mut FastActorSessionV1, below: usize, limit: usize) {
    for _ in 0..limit {
        if s.game_state().stack.len() < below {
            return;
        }
        let FastActorResponseV1::Decision(d) = s.current_response() else {
            return;
        };
        let menu = s.diagnostic_current_action_semantics().unwrap_or_default();
        let pass = menu
            .iter()
            .position(|m| matches!(m, crate::rl::ActionSemanticV1::Pass { .. }))
            .unwrap_or(0);
        s.step(d.episode_id, d.step, pass as u32).expect("step");
    }
}

/// AC3-L (design 6.5): from the recorded Lembas roots, the waiting Food
/// ability resolves to the same public outcome in the export and in the
/// true state.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn ac3_l_lembas_continuations_match_the_true_state() {
    for fixture in [
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f2_s0.json"),
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f3_s0.json"),
        include_str!("../regret_census_v1/stage4a/world/fixtures/lembas_root_o2_v0_f5_s1.json"),
    ] {
        let (record, state) =
            crate::regret_census_v1::stage4a::world::lembas_tests::load_pinned_lembas_root_v1(
                fixture,
            );
        let viewer = PlayerId(record["actor"].as_u64().unwrap() as u8);
        let lists = fixture_lists(&state);
        let x = export_v1(
            &ExportInputV1 {
                state: &state,
                journal: &[],
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: Some(&every_event_marks(&state, &[])),
            },
            ExportOptionsV1::default(),
        )
        .unwrap_or_else(|e| panic!("{}: {e:?}", record["case"]));
        // The pinned Lembas, natively and as its canonical occupant.
        let pin_native = super::export::contract_pins(&state)
            .into_iter()
            .find(|id| matches!(state.objects.get(*id).zone, crate::state::Zone::Library))
            .expect("a pinned Lembas in the library");
        let pin_canon = x
            .handles
            .iter()
            .position(|h| matches!(h, HandleV1::U { pinned: true, .. }))
            .map(|i| crate::ids::ObjectId(i as u32))
            .expect("the pinned occupant");
        // The true state edited to the canonical placement (design 6.5):
        // the pin moves to its canonical library slot.
        let owner = state.objects.get(pin_native).owner;
        let slot = x.state.players[owner.index()]
            .library
            .iter()
            .position(|id| *id == pin_canon)
            .expect("the pin is in the canonical library");
        let mut edited = state.clone();
        let lib = &mut edited.players[owner.index()].library;
        let at = lib.iter().position(|id| *id == pin_native).unwrap();
        lib.swap(at, slot);
        let live = FastActorSessionV1::from_v3_fixture_state(edited);
        let mut truth = live.clone();
        let mut canon = FastActorSessionV1::import_infoset_v1(&live, x.state.clone(), 0);
        let waiting = |s: &FastActorSessionV1, src: crate::ids::ObjectId| {
            s.game_state().stack.iter().any(|i| i.source == src)
        };
        assert!(waiting(&truth, pin_native) && waiting(&canon, pin_canon));
        let root = |s: &FastActorSessionV1| match s.current_response() {
            FastActorResponseV1::Decision(d) => Some((
                d.acting_player,
                d.legal_action_count,
                serde_json::to_string(&s.diagnostic_current_action_semantics()).unwrap(),
            )),
            FastActorResponseV1::Terminal(_) => None,
        };
        let (rt, rc) = (root(&truth), root(&canon));
        assert_eq!(
            rt.as_ref().map(|r| (r.0, r.1)),
            rc.as_ref().map(|r| (r.0, r.1)),
            "{}: the imported root decision differs: {rt:?} vs {rc:?}",
            record["case"]
        );
        // Both pass until the Lembas item resolves. Each world's committed
        // events since the root, with objects named by definition, must
        // agree up to the next turn: later flow can depend on the hidden
        // hands the export refilled, the Lembas outcome cannot.
        let mut resolved = false;
        for _ in 0..60 {
            if !waiting(&truth, pin_native) {
                assert!(
                    !waiting(&canon, pin_canon),
                    "{}: the Lembas item resolved in only one world",
                    record["case"]
                );
                resolved = true;
                break;
            }
            resolve_waiting(&mut truth, 0, 1);
            resolve_waiting(&mut canon, 0, 1);
        }
        let from = state.engine.event_history.len();
        let (et, ec) = (public_events(&truth, from), public_events(&canon, from));
        assert!(
            et == ec,
            "{}: the Lembas continuation differs at {}",
            record["case"],
            first_diff(&et, &ec, String::new())
        );
        assert!(
            resolved,
            "{}: the Lembas item did not resolve",
            record["case"]
        );
    }
}

/// Sol r2 P1: a reveal opens its span after the events before it. The
/// opponent holds A, draws a same-name B unidentified, then reveals A or
/// B: V's histories are identical, so the exports must be byte-equal (the
/// draw stays a tombstone in both).
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn a_reveal_never_links_the_unidentified_draw_before_it() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;
    let live = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
        43,
        43,
        2_000,
        20_000,
        ["Faeries".to_string(), "Faeries".to_string()],
    )
    .expect("reset");
    let viewer = PlayerId::P0;
    let opp = viewer.opponent();
    let base = live.game_state().clone();
    let lists = decklists(&live);
    let hand = base.players[opp.index()].hand.clone();
    let library = base.players[opp.index()].library.clone();
    let Some((a, b)) = hand.iter().find_map(|&a| {
        let def = base.objects.get(a).card_def;
        library
            .iter()
            .copied()
            .find(|&b| base.objects.get(b).card_def == def)
            .map(|b| (a, b))
    }) else {
        eprintln!("no same-name pair across hand and library at this seed");
        return;
    };
    let run = |revealed: crate::ids::ObjectId| {
        let mut st = base.clone();
        propose_and_commit(&mut st, ProposedEvent::zone_change(b, Zone::Hand));
        st.reveal_hand_card(viewer, opp, revealed).expect("reveal");
        propose_and_commit(&mut st, ProposedEvent::life_loss(opp, 1));
        export_v1(
            &ExportInputV1 {
                state: &st,
                journal: st.observation_journal.notes(),
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: None,
            },
            ExportOptionsV1::default(),
        )
        .map(|x| x.bytes)
        .map_err(|e| e.code_name().to_string())
    };
    assert_eq!(
        run(a),
        run(b),
        "revealing A or B must export the same bytes"
    );
}

/// R5 regression (bridge, Wildfire seed 6): the opponent's hand holds a
/// revealed copy A and an unrevealed copy B of one card; B leaves publicly.
/// Formerly V's fact about A stayed and A kept its `C:` handle. Amendment
/// 43.7 (lead ruling 12): A is not tracked in the hand, and B's departure
/// ends V's fact of the name, as the adapter does; the engine's row for A is
/// allowed, so the export is not refused R5. The name is kept for
/// traceability.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn a_public_departure_of_another_copy_keeps_the_revealed_copy_tracked() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;
    let viewer = PlayerId::P0;
    let opp = viewer.opponent();
    for seed in 50..200u64 {
        let live = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
            seed,
            seed,
            2_000,
            20_000,
            ["Wildfire".to_string(), "Wildfire".to_string()],
        )
        .expect("reset");
        let base = live.game_state().clone();
        let hand = base.players[opp.index()].hand.clone();
        let Some((a, b)) = hand.iter().enumerate().find_map(|(i, &a)| {
            hand[i + 1..]
                .iter()
                .find(|&&b| base.objects.get(b).card_def == base.objects.get(a).card_def)
                .map(|&b| (a, b))
        }) else {
            continue;
        };
        let lists = decklists(&live);
        let mut st = base.clone();
        st.reveal_hand_card(viewer, opp, a).expect("reveal");
        propose_and_commit(&mut st, ProposedEvent::zone_change(b, Zone::Graveyard));
        assert!(
            st.known_hand_cards(viewer, opp)
                .iter()
                .any(|k| k.object == a),
            "the engine still knows the revealed copy"
        );
        let x = export_v1(
            &ExportInputV1 {
                state: &st,
                journal: st.observation_journal.notes(),
                viewer,
                decklists: [&lists[0], &lists[1]],
                marks: None,
            },
            ExportOptionsV1::default(),
        )
        .unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
        // Amendment 43.7: the revealed copy is not tracked in the hand, and
        // B's identified departure ends V's only fact of the name (the
        // adapter's rule: V cannot tell which copy left), so no known-name
        // occupant of it remains; the engine's row for A is allowed (R5).
        assert!(
            !x.tracked_natives.contains(&a),
            "no opponent-hand copy is tracked"
        );
        let known = x.state.hand_knowledge[viewer.index()][opp.index()]
            .iter()
            .filter(|k| x.state.objects.get(k.object).card_def == st.objects.get(a).card_def)
            .count();
        assert_eq!(
            known, 0,
            "the fact ended with the departure of a copy of its name"
        );
        return;
    }
    panic!("no seed deals the opponent two copies of one card");
}

/// Issue #531: the same shape under the engine's opt-in name-level rule.
/// B's public departure ends V's row of A too, so the engine's rows name
/// what the transcript reducer knows (43.8's L), by name.
#[test]
fn name_level_rows_agree_with_the_transcript_reducer_after_a_same_name_departure() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::Zone;
    let viewer = PlayerId::P0;
    let opp = viewer.opponent();
    for seed in 50..200u64 {
        let live = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
            seed,
            seed,
            2_000,
            20_000,
            ["Wildfire".to_string(), "Wildfire".to_string()],
        )
        .expect("reset");
        let base = live.game_state().clone();
        let hand = base.players[opp.index()].hand.clone();
        let Some((a, b)) = hand.iter().enumerate().find_map(|(i, &a)| {
            hand[i + 1..]
                .iter()
                .find(|&&b| base.objects.get(b).card_def == base.objects.get(a).card_def)
                .map(|&b| (a, b))
        }) else {
            continue;
        };
        let mut st = base.clone();
        st.enable_hand_departures_by_name_v1();
        st.reveal_hand_card(viewer, opp, a).expect("reveal");
        propose_and_commit(&mut st, ProposedEvent::zone_change(b, Zone::Graveyard));
        let mut native: Vec<u16> = st
            .known_hand_cards(viewer, opp)
            .iter()
            .map(|k| st.objects.get(k.object).card_def)
            .collect();
        native.sort_unstable();
        let mut reducer: Vec<u16> =
            super::projection::project_v1(&st, st.observation_journal.notes(), viewer)
                .hand_facts
                .iter()
                .filter(|f| f.known)
                .map(|f| f.card_def)
                .collect();
        reducer.sort_unstable();
        assert!(native.is_empty(), "seed {seed}: the row of A ended");
        assert_eq!(native, reducer, "seed {seed}");
        return;
    }
    panic!("no seed deals the opponent two copies of one card");
}

/// Amendment 43.1: at every combat inclusion point (attackers, and blockers
/// inside the per-attacker reshape) the payload carries the live scan, and
/// the import presents the same point: the canonical row keys pair one to
/// one with the live menu's, and walking both sessions through the rest of
/// the viewer's points by paired rows keeps them paired.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn combat_scan_payloads_import_at_the_live_scan_point() {
    use crate::rl::ActionSemanticV1;
    let (mut attack, mut block, mut mid_scan, mut walked, mut refused) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    // Design 13 AC3 witnesses: declarations that open with at least two
    // candidates (several possible attackers, or several possible blockers
    // for one attacker).
    let (mut multi_attack, mut multi_block) = (0u32, 0u32);
    let mut state_refusals = 0u32;
    for (decks, seed) in [
        (["Burn", "Burn"], 41u64),
        (["Wildfire", "Elves"], 42),
        (["CawGates", "Faeries"], 43),
        (["Affinity", "Rally"], 44),
    ] {
        play(decks, seed, 800, |s, v| {
            let sem = s.diagnostic_current_action_semantics().unwrap_or_default();
            let kind = if sem
                .iter()
                .any(|a| matches!(a, ActionSemanticV1::ChooseAttackerInclusion { .. }))
            {
                crate::policy_surface_v5::CombatScanKindV1::Attackers
            } else if sem
                .iter()
                .any(|a| matches!(a, ActionSemanticV1::ChooseBlockerInclusion { .. }))
            {
                crate::policy_surface_v5::CombatScanKindV1::Blockers
            } else {
                return;
            };
            let Ok(x) = export_at(s, v, ExportOptionsV1::default()) else {
                return;
            };
            let ids = super::order::canonical_ids_v1(&x);
            let Some(payload) = PayloadV1::new(&x, s, v, 0) else {
                refused += 1;
                return;
            };
            let combat = payload
                .surface
                .combat
                .clone()
                .expect("a combat point's payload carries the scan");
            assert_eq!(combat.kind, kind, "{decks:?}: scan kind");
            let multi = combat.cursor == 0 && combat.candidates.len() >= 2;
            match kind {
                crate::policy_surface_v5::CombatScanKindV1::Attackers => {
                    attack += 1;
                    multi_attack += u32::from(multi);
                }
                crate::policy_surface_v5::CombatScanKindV1::Blockers => {
                    block += 1;
                    multi_block += u32::from(multi);
                }
            }
            // AC3 at the combat root: the imported menu and view, and a
            // random rollout to the end with zero engine faults.
            super::harness::ac3_check(s, &x, 7)
                .unwrap_or_else(|e| panic!("{decks:?}: AC3 at a combat root: {e}"));
            if combat.cursor > 0 {
                mid_scan += 1;
            }
            let back = PayloadV1::from_bytes(&payload.to_bytes()).expect("round trip");
            assert_eq!(back, payload, "the payload round-trips");
            let mut imported = payload.import().expect("a combat payload imports");
            let imported_ids = super::order::imported_ids_v1(&payload.handles);
            let mut live = s.clone();
            let root_turn_step = (s.game_state().turn, s.game_state().step);
            let inclusion = |x: &FastActorSessionV1| {
                x.diagnostic_current_action_semantics()
                    .unwrap_or_default()
                    .iter()
                    .any(|a| {
                        matches!(
                            a,
                            ActionSemanticV1::ChooseAttackerInclusion { .. }
                                | ActionSemanticV1::ChooseBlockerInclusion { .. }
                        )
                    })
            };
            // The import's state check refuses a record the surface would
            // not present there: a foreign or untracked candidate, the
            // other player.
            let state: crate::state::GameState =
                serde_json::from_value(payload.state.clone()).expect("payload state");
            combat
                .validate_in_state(&state, &payload.handles)
                .expect("the live record passes the state check");
            let last = combat.candidates.len() - 1;
            let swapped = |o: crate::ids::ObjectId| {
                let mut bad = combat.clone();
                bad.candidates[last] = o;
                bad
            };
            let index = |pred: &dyn Fn(&str) -> bool| {
                (0..payload.handles.len())
                    .map(|n| crate::ids::ObjectId(n as u32))
                    .find(|o| {
                        pred(&payload.handles[o.0 as usize]) && !combat.candidates.contains(o)
                    })
            };
            if last >= combat.cursor {
                if let Some(o) = index(&|h| h.starts_with("C:")) {
                    assert!(swapped(o)
                        .validate_in_state(&state, &payload.handles)
                        .is_err());
                    state_refusals += 1;
                }
                if let Some(o) = index(&|h| !h.starts_with("C:")) {
                    assert!(swapped(o)
                        .validate_in_state(&state, &payload.handles)
                        .is_err());
                    state_refusals += 1;
                }
            }
            let mut other = combat.clone();
            other.player = other.player.opponent();
            assert!(other.validate_in_state(&state, &payload.handles).is_err());
            // The rest of the declaration: every remaining inclusion point
            // (later candidates, and for blocks later attackers' scans).
            let mut left = false;
            for depth in 0..256usize {
                // A terminal session has left the declaration (the game can
                // end right after one, before the next decision).
                let decision = |x: &FastActorSessionV1| match x.current_response() {
                    FastActorResponseV1::Decision(d) => Some(d),
                    FastActorResponseV1::Terminal(t) => {
                        assert_ne!(
                            t.terminal_classification,
                            crate::rl::TerminalClassificationV1::Halted,
                            "{decks:?}: a combat walk halted: {}",
                            t.terminal_reason
                        );
                        None
                    }
                };
                let (d, e) = (decision(&live), decision(&imported));
                // The same declaration: the viewer's inclusion points in the
                // root's turn and combat step (afterwards the worlds' hidden
                // cards may lead them apart).
                let same = |x: &FastActorSessionV1, d: Option<FastActorDecisionV1>| {
                    let st = x.game_state();
                    d.is_some_and(|d| seat(d.acting_player) == v)
                        && inclusion(x)
                        && (st.turn, st.step) == root_turn_step
                };
                let (in_live, in_imported) = (same(&live, d), same(&imported, e));
                if in_live != in_imported {
                    let forms = |x: &FastActorSessionV1| {
                        x.diagnostic_current_action_semantics()
                            .unwrap_or_default()
                            .iter()
                            .map(|a| serde_json::to_string(a).unwrap())
                            .collect::<Vec<_>>()
                    };
                    panic!(
                        "{decks:?}: depth {depth}: scans end apart (live {in_live}, imported {in_imported}); root combat {combat:?}; live actor {:?} menu {:?}; imported actor {:?} menu {:?}",
                        d.map(|d| d.acting_player),
                        forms(&live),
                        e.map(|e| e.acting_player),
                        forms(&imported)
                    );
                }
                if !in_live {
                    left = true;
                    break;
                }
                let (Some(d), Some(e)) = (d, e) else {
                    unreachable!("both sessions are at the viewer's inclusion point")
                };
                let a = super::order::row_keys_v1(&live, Some(&ids)).expect("live keys");
                let b = super::order::row_keys_v1(&imported, Some(&imported_ids))
                    .expect("imported keys");
                if depth == 0 {
                    assert_eq!(a, b, "{decks:?}: the import presents the live scan point");
                }
                let pairs = super::order::live_rows_v1(&a, &b).unwrap_or_else(|| {
                    panic!("{decks:?}: depth {depth}: keys do not pair: {a:?} vs {b:?}")
                });
                let i = depth % b.len();
                imported
                    .step(e.episode_id, e.step, i as u32)
                    .expect("imported step");
                live.step(d.episode_id, d.step, pairs[i])
                    .expect("live step");
                walked += 1;
            }
            assert!(
                left,
                "{decks:?}: the declaration did not end within its bound"
            );
        });
    }
    eprintln!(
        "combat payloads: {attack} attacker points ({multi_attack} multi-attacker roots), {block} blocker points ({multi_block} multi-blocker roots), {mid_scan} mid-scan, {walked} paired steps, {refused} refused, {state_refusals} tampered records refused"
    );
    assert!(state_refusals > 0, "tampered records reach the state check");
    assert!(
        multi_attack >= 5 && multi_block >= 5,
        "design 13: 5 multi-attacker and 5 multi-blocker witnesses"
    );
    assert!(attack > 0 && block > 0, "both scan kinds exported");
    assert!(mid_scan > 0, "a scan past its first candidate exported");
    assert_eq!(refused, 0, "no combat point refuses");
}

#[test]
fn combat_context_validation_fails_closed() {
    use crate::ids::ObjectId;
    use crate::policy_surface_v5::{CombatContextV1, CombatScanKindV1};
    let ok = CombatContextV1 {
        kind: CombatScanKindV1::Attackers,
        player: PlayerId::P0,
        attacker: None,
        candidates: vec![ObjectId(3), ObjectId(5)],
        cursor: 1,
        selected: vec![ObjectId(3)],
        blockers: None,
    };
    assert!(ok.validate(10).is_ok());
    let bad = |f: &dyn Fn(&mut CombatContextV1)| {
        let mut c = ok.clone();
        f(&mut c);
        c.validate(10).is_err()
    };
    assert!(
        bad(&|c| c.candidates[1] = ObjectId(10)),
        "outside the arena"
    );
    assert!(bad(&|c| c.cursor = 2), "exhausted scan");
    assert!(
        bad(&|c| c.selected = vec![ObjectId(5)]),
        "selection past the cursor"
    );
    assert!(
        bad(&|c| c.candidates[1] = ObjectId(3)),
        "repeated candidate"
    );
    assert!(
        bad(&|c| c.kind = CombatScanKindV1::Blockers),
        "blocker scan without a reshape"
    );
    assert!(bad(&|c| c.player = PlayerId(2)), "player");
    let three = CombatContextV1 {
        candidates: vec![ObjectId(3), ObjectId(5), ObjectId(7)],
        cursor: 2,
        selected: vec![ObjectId(3), ObjectId(5)],
        ..ok.clone()
    };
    assert!(three.validate(10).is_ok());
    for selected in [vec![3, 3], vec![5, 3]] {
        let mut c = three.clone();
        c.selected = selected.iter().map(|x| ObjectId(*x)).collect();
        assert!(c.validate(10).is_err(), "selection {selected:?}");
    }
    let renamed = ok
        .rename(|o| Some(ObjectId(o.0 + 1)))
        .expect("every object renames");
    assert_eq!(renamed.candidates, vec![ObjectId(4), ObjectId(6)]);
    assert!(
        ok.rename(|o| (o.0 != 5).then_some(o)).is_none(),
        "an unmapped object refuses"
    );
}

/// Amendment 43.1 part 2: at every viewer discard point the payload carries
/// the discard record and imports at the same pick (the row keys pair one to
/// one), AC3 holds there, tampered records are refused against the real
/// state, and walking both sessions through the rest of the discard by
/// paired rows keeps them paired.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn discard_payloads_import_at_the_live_discard_point() {
    use crate::ids::ObjectId;
    use crate::policy_surface_v5::DiscardContextV1;
    use crate::rl::ActionSemanticV1;
    let (mut roots, mut mid, mut walked, mut refused, mut tampered) =
        (0u32, 0u32, 0u32, 0u32, 0u32);
    let discarding = |x: &FastActorSessionV1| {
        x.diagnostic_current_action_semantics()
            .unwrap_or_default()
            .iter()
            .any(|a| matches!(a, ActionSemanticV1::Discard { .. }))
    };
    for (decks, seed) in [
        (["Wildfire", "Faeries"], 51u64),
        (["CawGates", "Burn"], 52),
        (["Faeries", "Elves"], 53),
        (["Affinity", "Wildfire"], 54),
        (["Burn", "CawGates"], 55),
        (["Rally", "Faeries"], 56),
        (["Elves", "Affinity"], 57),
        (["Wildfire", "Wildfire"], 58),
    ] {
        play(decks, seed, 1_000, |s, v| {
            if !discarding(s) {
                return;
            }
            let Ok(x) = export_at(s, v, ExportOptionsV1::default()) else {
                return;
            };
            let ids = super::order::canonical_ids_v1(&x);
            let Some(payload) = PayloadV1::new(&x, s, v, 0) else {
                refused += 1;
                return;
            };
            let discard = payload
                .surface
                .discard
                .clone()
                .expect("a discard point's payload carries the record");
            assert!(payload.surface.combat.is_none(), "{decks:?}: one record");
            roots += 1;
            if !discard.chosen.is_empty() {
                mid += 1;
            }
            let back = PayloadV1::from_bytes(&payload.to_bytes()).expect("round trip");
            assert_eq!(back, payload, "the payload round-trips");
            let mut imported = payload.import().expect("a discard payload imports");
            let imported_ids = super::order::imported_ids_v1(&payload.handles);
            super::harness::ac3_check(s, &x, 7)
                .unwrap_or_else(|e| panic!("{decks:?}: AC3 at a discard root: {e}"));
            // The import's state check refuses a record the surface would
            // not present there.
            let state: crate::state::GameState =
                serde_json::from_value(payload.state.clone()).expect("payload state");
            discard
                .validate_in_state(&state, &payload.handles, v)
                .expect("the live record passes the state check");
            let bad = |f: &dyn Fn(&mut DiscardContextV1)| {
                let mut d = discard.clone();
                f(&mut d);
                d.validate_in_state(&state, &payload.handles, v).is_err()
            };
            assert!(bad(&|d| d.remaining_needed += 1), "{decks:?}: count");
            assert!(
                bad(&|d| d.player = d.player.opponent()),
                "{decks:?}: player"
            );
            let foreign = (0..payload.handles.len())
                .map(|n| ObjectId(n as u32))
                .find(|o| !state.players[v.index()].hand.contains(o));
            if let Some(o) = foreign {
                assert!(
                    bad(&|d| {
                        d.chosen.push(o);
                        d.remaining_needed = d.remaining_needed.saturating_sub(1).max(1);
                    }),
                    "{decks:?}: a pick outside the hand"
                );
                tampered += 1;
            }
            tampered += 2;
            // The rest of the discard: every remaining pick of this
            // obligation (the viewer's discard points in the root's turn and
            // step).
            let mut live = s.clone();
            let root = (s.game_state().turn, s.game_state().step);
            let mut left = false;
            for depth in 0..64usize {
                let decision = |x: &FastActorSessionV1| match x.current_response() {
                    FastActorResponseV1::Decision(d) => Some(d),
                    FastActorResponseV1::Terminal(t) => {
                        assert_ne!(
                            t.terminal_classification,
                            crate::rl::TerminalClassificationV1::Halted,
                            "{decks:?}: a discard walk halted: {}",
                            t.terminal_reason
                        );
                        None
                    }
                };
                let (d, e) = (decision(&live), decision(&imported));
                let same = |x: &FastActorSessionV1, d: Option<FastActorDecisionV1>| {
                    let st = x.game_state();
                    d.is_some_and(|d| seat(d.acting_player) == v)
                        && discarding(x)
                        && (st.turn, st.step) == root
                };
                let (in_live, in_imported) = (same(&live, d), same(&imported, e));
                assert_eq!(
                    in_live, in_imported,
                    "{decks:?}: depth {depth}: discards end apart"
                );
                if !in_live {
                    left = true;
                    break;
                }
                let (Some(d), Some(e)) = (d, e) else {
                    unreachable!("both sessions are at the viewer's discard point")
                };
                let a = super::order::row_keys_v1(&live, Some(&ids)).expect("live keys");
                let b = super::order::row_keys_v1(&imported, Some(&imported_ids))
                    .expect("imported keys");
                let pairs = super::order::live_rows_v1(&a, &b).unwrap_or_else(|| {
                    panic!("{decks:?}: depth {depth}: keys do not pair: {a:?} vs {b:?}")
                });
                let i = depth % b.len();
                imported
                    .step(e.episode_id, e.step, i as u32)
                    .expect("imported step");
                live.step(d.episode_id, d.step, pairs[i])
                    .expect("live step");
                walked += 1;
            }
            assert!(left, "{decks:?}: the discard did not end within its bound");
        });
    }
    eprintln!(
        "discard payloads: {roots} discard points ({mid} past the first pick), {walked} paired steps, {refused} refused, {tampered} tampered records refused"
    );
    assert_eq!(refused, 0, "no discard point refuses");
    assert!(roots >= 5, "discard witnesses");
    assert!(mid > 0, "a discard past its first pick exported");
}

/// G1 (fairness gate) and amendment 43.2: R3 is the opponent's pending
/// library-search plan only; V's own pending search refuses R3b
/// (`own_library_search`), decided by the pending effect's owner.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn r3_refuses_only_the_opponents_library_search() {
    use crate::effect::library_choice_search_v2::plan_future_v3;
    let (mut own, mut own_exported, mut opponent) = (0u32, 0u32, 0u32);
    let mut undercity = 0u32;
    let mut own_refusals: std::collections::BTreeMap<String, u32> = Default::default();
    for (decks, seed) in [
        (["CawGates", "Faeries"], 61u64),
        (["CawGates", "CawGates"], 62),
        (["Faeries", "CawGates"], 63),
        (["CawGates", "Burn"], 64),
        (["CawGates", "Wildfire"], 65),
        (["Elves", "CawGates"], 66),
    ] {
        play(decks, seed, 1_000, |s, v| {
            let st = s.game_state();
            let own_plan = matches!(plan_future_v3(st, v), Ok(Some(_)));
            let opponent_plan = matches!(plan_future_v3(st, v.opponent()), Ok(Some(_)));
            let x = export_at(s, v, ExportOptionsV1::default());
            // Eternal builds bind an Undercity room to the ability that is
            // resolving, and the export refuses that before it looks at the
            // room's own library search (Secret Entrance).
            let bound_room = cfg!(feature = "eternal-fixtures")
                && crate::eternal_cards_v1::e3::dungeons::occurrences::undercity_requires_successor(
                    st,
                );
            if bound_room && (own_plan || opponent_plan) {
                own += u32::from(own_plan);
                undercity += 1;
                assert!(
                    matches!(&x, Err(ExportErrorV1::Refused { code: RefusalCodeV1::R3, detail })
                        if detail == "Bound Undercity rooms are unavailable in this infoset export"),
                    "{decks:?}: a bound Undercity room refuses R3"
                );
                return;
            }
            if own_plan {
                own += 1;
                match &x {
                    Ok(_) => own_exported += 1,
                    Err(e) => {
                        assert_eq!(
                            e.code_name(),
                            "R3b",
                            "{decks:?}: V's own search refuses R3b"
                        );
                        *own_refusals.entry(e.code_name().to_string()).or_default() += 1;
                    }
                }
            }
            if opponent_plan {
                opponent += 1;
                assert!(
                    matches!(&x, Err(ExportErrorV1::Refused { code: RefusalCodeV1::R3, detail })
                        if detail == super::export::R3_OPPONENT_DETAIL),
                    "{decks:?}: the opponent's plan refuses R3"
                );
            }
        });
    }
    eprintln!(
        "library searches: {own} of V's own ({own_exported} exported, refusals {own_refusals:?}), {opponent} of the opponent's"
    );
    assert!(own > 0, "V's own library searches witnessed");
    assert_eq!(
        undercity > 0,
        cfg!(feature = "eternal-fixtures"),
        "only Eternal builds bind the room: {undercity}"
    );
}

/// Amendment 43.9, cut 2 (R2): a live optional-cost reshape and the madness
/// reprompt exemption travel in the payload instead of refusing. At V's
/// decisions of Burn mirrors (Highway Robbery, Fiery Temper) where either
/// is live, the payload is built, its import passes the fail-closed checks
/// and presents the live decision (same actor and menu size), and AC3's
/// menu bijection and rollout hold from the export.
#[cfg(any(
    not(feature = "limited-fdn-fixtures"),
    feature = "standard-magezero-fixtures"
))]
#[test]
fn optional_cost_and_madness_records_travel_and_import() {
    let mut seen = [0usize; 2];
    for seed in 0..400_u64 {
        play(["Burn", "Burn"], 4_300 + seed, 700, |s, v| {
            let k = match s.payload_refusal_detail_v1(v) {
                "optional_cost_reshape" => 0,
                "madness_reprompt" => 1,
                _ => return,
            };
            let Ok(x) = export_at(s, v, ExportOptionsV1::default()) else {
                return;
            };
            // The madness exemption travels only during its announcement;
            // after it (trigger ordering) the producer still refuses.
            let announcing = s.game_state().engine.pending_cast.is_some();
            let Some(p) = super::payload::PayloadV1::new(&x, s, v, 0) else {
                assert!(
                    k == 1 && !announcing,
                    "seed {seed}: the {k} record does not travel"
                );
                return;
            };
            assert!(
                p.surface.optional_cost.is_some() || p.surface.madness_reprompt.is_some(),
                "seed {seed}: no record"
            );
            let imported = p
                .import()
                .unwrap_or_else(|e| panic!("seed {seed}: import: {e}"));
            let (FastActorResponseV1::Decision(d), FastActorResponseV1::Decision(e)) =
                (s.current_response(), imported.current_response())
            else {
                panic!("seed {seed}: the imported root is not a decision");
            };
            assert_eq!(
                (d.acting_player, d.legal_action_count),
                (e.acting_player, e.legal_action_count),
                "seed {seed}"
            );
            super::harness::ac3_check(s, &x, seed).expect("AC3");
            seen[k] += 1;
        });
        if seen.iter().all(|&n| n >= 4) {
            break;
        }
    }
    assert!(
        seen.iter().all(|&n| n > 0),
        "witnesses (optional cost, madness): {seen:?}"
    );
}

/// Amendment 43.9, cut 1 (`same_name_batch`): the move of the spell being
/// announced is walked after the committed stream, with the committed
/// lengths V's cast decision was presented at; it is the open item, a batch
/// of its own, while every other item keeps the batch it had (bounds over
/// the closed items, so event-less moves after it stay in the closed batch).
/// At every V decision with a pending cast in these mirrors: the open item
/// is the announced spell's move and has its own batch; every closed item
/// keeps the batch the former placement gave it (recomputed here with the
/// open item stamped like the others), the open item excepted; witnesses
/// are decisions where the former placement put a same-name copy of the
/// owner, leaving the same zone, in the open item's batch (the refusal
/// the cut removes).
#[test]
fn the_announced_spell_moves_in_the_open_batch() {
    use super::projection::ProjectionV1;
    use crate::card_def::CARD_DEFS;
    let former = |p: &ProjectionV1, marks: &[(usize, usize)]| -> Vec<usize> {
        let mut out: Vec<usize> = marks
            .iter()
            .map(|&(h, j)| {
                p.stamps
                    .iter()
                    .take_while(|&&(e, n)| e <= h && n <= j)
                    .count()
            })
            .filter(|&b| b < p.stamps.len())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    };
    let mut pending = 0;
    let mut witnesses = 0;
    let mut closed_checked = 0;
    for (decks, seeds) in [
        (["Burn", "Burn"], 0..30_u64),
        (["Faeries", "Faeries"], 0..30),
        (["Rally", "Rally"], 0..30),
    ] {
        for seed in seeds {
            play(decks, 9_100 + seed, 500, |s, v| {
                let st = s.game_state();
                let Some(cast) = st.engine.pending_cast.as_ref() else {
                    return;
                };
                let p = super::projection::project_v1(st, st.observation_journal.notes(), v);
                let Some(open) = p.open_item else {
                    return;
                };
                pending += 1;
                let marks = s.infoset_marks_v1(v);
                let bounds = p.batch_bounds(Some(&marks));
                let old = former(&p, &marks);
                let old_batch = |item: usize| old.partition_point(|&b| b <= item);
                let end = p.objects[cast.spell.0 as usize]
                    .spans
                    .iter()
                    .filter_map(|x| x.end)
                    .find(|e| e.item == open)
                    .unwrap_or_else(|| {
                        panic!("seed {seed}: the open item is not the spell's move")
                    });
                assert_eq!(p.batch_of(&bounds, open), usize::MAX, "seed {seed}");
                // Batches are runs of consecutive items: every two
                // consecutive closed items keep their former relation.
                // `p.items` is the reconciliation index (`final_item`) when
                // event-less moves follow the announcement.
                let closed: Vec<usize> = (0..=p.items).filter(|&a| a != open).collect();
                for w in closed.windows(2) {
                    assert_eq!(
                        p.batch_of(&bounds, w[0]) == p.batch_of(&bounds, w[1]),
                        old_batch(w[0]) == old_batch(w[1]),
                        "seed {seed}: items {} and {}",
                        w[0],
                        w[1]
                    );
                    closed_checked += 1;
                }
                let name = CARD_DEFS[st.objects.get(cast.spell).card_def as usize].name;
                let owner = st.objects.get(cast.spell).owner;
                if p.objects.iter().enumerate().any(|(i, o)| {
                    let other = st.objects.get(crate::ids::ObjectId(i as u32));
                    i != cast.spell.0 as usize
                        && other.owner == owner
                        && CARD_DEFS[other.card_def as usize].name == name
                        && o.spans.iter().filter_map(|x| x.end).any(|e| {
                            e.from == end.from
                                && e.item != open
                                && old_batch(e.item) == old_batch(open)
                        })
                }) {
                    witnesses += 1;
                }
            });
        }
    }
    assert!(
        pending > 50 && witnesses > 0 && closed_checked > 0,
        "pending casts {pending}, witnesses {witnesses}, closed pairs {closed_checked}"
    );
}

/// Amendment 43.9, cut 1, the placement rule on its own (Sol design review
/// round 2): committed items stamped (1, 0) and (2, 0), the announcement
/// (the open item) and an event-less move after it, both walked at (2, 0),
/// and the reconciliation index after them; marks at (1, 0) and (2, 0). The
/// open item is a batch of its own; the event-less move and the
/// reconciliation index stay in the batch of the committed item before the
/// announcement, as the former placement had them.
#[test]
fn the_open_item_leaves_every_other_batch_alone() {
    let s = FastActorSessionV1::reset_with_decks_and_limits_flat_action_v3(
        5,
        5,
        2_000,
        20_000,
        ["Burn".to_string(), "Burn".to_string()],
    )
    .expect("reset");
    let st = s.game_state();
    let mut p = super::projection::project_v1(st, st.observation_journal.notes(), PlayerId(0));
    p.stamps = vec![(1, 0), (2, 0), (2, 0), (2, 0)];
    p.items = 4;
    let marks = [(1, 0), (2, 0)];
    p.open_item = None;
    let former = p.batch_bounds(Some(&marks));
    let former: Vec<usize> = (0..=4).map(|i| p.batch_of(&former, i)).collect();
    assert_eq!(former, vec![0, 1, 1, 1, 1]);
    p.open_item = Some(2);
    let bounds = p.batch_bounds(Some(&marks));
    let now: Vec<usize> = (0..=4).map(|i| p.batch_of(&bounds, i)).collect();
    assert_eq!(now, vec![0, 1, usize::MAX, 1, 1]);
    // A mark between the event-less move and a later committed item still
    // separates them.
    p.stamps = vec![(1, 0), (2, 0), (2, 0), (2, 0), (3, 0)];
    p.items = 5;
    let bounds = p.batch_bounds(Some(&[(1, 0), (2, 0), (3, 0)]));
    let now: Vec<usize> = (0..=5).map(|i| p.batch_of(&bounds, i)).collect();
    assert_eq!(now, vec![0, 1, usize::MAX, 1, 2, 2]);
}

/// #1558: the witness recorded before an Undiscovered Paradise returns. Only
/// games with a first-life-gain ledger had this event in their history before.
#[cfg(feature = "eternal-fixtures")]
mod paradise_return_witness {
    use super::{
        copy_game_starting, hand_card, import_and_resume, token_input, PayloadV1, EXPORT_MODES,
    };
    use crate::card_def::card_id_by_name;
    use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::eternal_cards_v1::permanent_left_battlefield_this_turn;
    use crate::eternal_premodern_p2c_v1::statics::{begin_due_returns, return_at_untap};
    use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
    use crate::ids::{ObjectId, PlayerId};
    use crate::life_gain_turn_v1::{initialize_full_pool, positive_gain_consumed};
    use crate::mana::ManaColor;
    use crate::state::{GameState, Step, Target, Zone};

    const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

    /// `player`'s first main phase, with an Undiscovered Paradise they tapped
    /// for mana. Every other card is an Island.
    fn tapped(player: PlayerId, ledger: bool) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let id = |name: &str| card_id_by_name(name).unwrap();
        let mut lists = [vec![id("Island"); 8], vec![id("Island"); 8]];
        lists[player.index()][0] = id("Undiscovered Paradise");
        let mut state = copy_game_starting(&lists, &[player], player);
        if ledger {
            initialize_full_pool(&mut state);
        }
        let paradise = hand_card(&state, player, id("Undiscovered Paradise"));
        issue_and_step_for_test(&mut state, Action::PlayLand(paradise)).unwrap();
        advance_until_decision(&mut state);
        issue_and_step_for_test(
            &mut state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
        )
        .unwrap();
        assert!(state.objects.get(paradise).tapped);
        (state, lists, paradise)
    }

    /// Passes until `player`'s next upkeep.
    fn to_next_upkeep(state: &mut GameState, player: PlayerId) {
        play_to(state, player, Step::Upkeep);
    }

    /// Passes until `step` of `player`'s turn.
    fn play_to(state: &mut GameState, player: PlayerId, step: Step) {
        for _ in 0..200 {
            let decision = advance_until_decision(state);
            if state.active_player == player && state.step == step {
                return;
            }
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                other => panic!("unexpected decision: {other:?}"),
            };
            issue_and_step_for_test(state, action).unwrap();
        }
        panic!("no such step");
    }

    fn restored(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    fn witness(state: &GameState) -> CommittedEvent {
        CommittedEvent::LifeGainTurnBeganV1 {
            turn: state.turn_key_v1(),
            active_player: state.active_player,
        }
    }

    /// Both players' exports carry the witness, know that the land left this
    /// turn, import and play on.
    #[test]
    fn both_views_export_after_a_paradise_returned() {
        let template = super::import_template();
        for player in SEATS {
            for ledger in [false, true] {
                let (mut state, lists, paradise) = tapped(player, ledger);
                to_next_upkeep(&mut state, player);
                assert_eq!(state.objects.get(paradise).zone, Zone::Hand);
                let expected = witness(&state);
                let count = |game: &GameState| {
                    let history = game.engine.event_history.iter();
                    history.filter(|event| **event == expected).count()
                };
                assert_eq!(count(&state), 1 + usize::from(ledger));
                for (mode, export) in EXPORT_MODES {
                    for viewer in SEATS {
                        let at = format!("{player:?}, ledger {ledger}, {mode}, viewer {viewer:?}");
                        let exported = export(&token_input(&state, viewer, &lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                        let game = restored(&exported.state);
                        assert_eq!(count(&game), count(&state), "{at}");
                        let left =
                            SEATS.map(|seat| permanent_left_battlefield_this_turn(&game, seat));
                        assert_eq!(left, SEATS.map(|seat| seat == player), "{at}");
                        import_and_resume(&template, &state, &exported, viewer, &at);
                    }
                }
            }
        }
    }

    /// `player` taps their Undiscovered Paradise for Life, which animates it. It
    /// couldn't be tapped after that: it came under their control this turn.
    /// With `stolen` the opponent takes it with Dominate, X being 0. With
    /// `phased` it phases out. It is the opponent's end step, so `player`'s
    /// untap step comes next. Their other cards are Gut Shots, which they can
    /// cast at any time without mana.
    fn pending(player: PlayerId, stolen: bool, phased: bool) -> (GameState, [Vec<u16>; 2]) {
        let id = |name: &str| card_id_by_name(name).unwrap();
        let other = player.opponent();
        let mut lists = [vec![id("Island"); 9], vec![id("Island"); 9]];
        lists[player.index()] = vec![id("Gut Shot"); 9];
        lists[player.index()][0] = id("Undiscovered Paradise");
        lists[player.index()][1] = id("Life // Death");
        lists[other.index()][0] = id("Dominate");
        let mut state = copy_game_starting(&lists, &[player, player, player, other], player);
        let act = |state: &mut GameState, action: Action| {
            advance_until_decision(state);
            issue_and_step_for_test(state, action.clone())
                .unwrap_or_else(|error| panic!("{action:?}: {error}"));
        };
        let paradise = hand_card(&state, player, id("Undiscovered Paradise"));
        act(&mut state, Action::PlayLand(paradise));
        act(
            &mut state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::G),
        );
        let life = hand_card(&state, player, id("Life // Death"));
        act(&mut state, Action::CastSpell(life));
        for _ in 0..8 {
            match advance_until_decision(&mut state) {
                Decision::ChooseSpellMode { .. } => act(&mut state, Action::ChooseSpellMode(0)),
                Decision::ChooseCastMode { options, .. } => {
                    act(&mut state, Action::ChooseCastMode(options[0]));
                }
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
                other => panic!("unexpected decision: {other:?}"),
            }
        }
        assert_eq!(state.objects.get(life).zone, Zone::Graveyard);
        assert!(state.objects.get(paradise).tapped);
        if stolen {
            let dominate = hand_card(&state, other, id("Dominate"));
            act(&mut state, Action::Pass);
            state.players[other.index()].mana_pool[ManaColor::U.pool_index()] = 2;
            state.players[other.index()].mana_pool[ManaColor::C.pool_index()] = 1;
            act(&mut state, Action::CastSpell(dominate));
            act(&mut state, Action::ChooseTarget(Target::Object(paradise)));
            super::pass_until_stack_empty(&mut state);
            assert_eq!(state.objects.get(dominate).zone, Zone::Graveyard);
        }
        let controller = if stolen { other } else { player };
        assert_eq!(state.objects.get(paradise).controller, controller);
        play_to(&mut state, other, Step::End);
        if phased {
            crate::eternal_e5a_v1::phasing::phase_out(&mut state, paradise);
            assert!(crate::state::object_is_phased_out(&state, paradise));
        }
        advance_until_decision(&mut state);
        (state, lists)
    }

    /// What everyone can count or read on one player's side.
    #[derive(Debug, PartialEq)]
    struct PlayerRow {
        life: i32,
        hand: usize,
        library: usize,
        battlefield: Vec<&'static str>,
        graveyard: Vec<&'static str>,
    }

    /// What must be the same in the live game and in one that was exported.
    #[derive(Debug, PartialEq)]
    struct Table {
        turn: (u32, PlayerId, Step),
        priority: PlayerId,
        players: Vec<PlayerRow>,
        /// Where every Undiscovered Paradise is, and who controls it.
        paradises: Vec<(String, PlayerId)>,
        /// Who still gets one back.
        due: Vec<PlayerId>,
    }

    fn table(game: &GameState) -> Table {
        let paradise = card_id_by_name("Undiscovered Paradise").unwrap();
        let names = |objects: &[ObjectId]| {
            let defs = objects.iter().map(|&id| game.objects.get(id).card_def);
            let mut names = defs
                .map(|def| crate::card_def::CARD_DEFS[usize::from(def)].name)
                .collect::<Vec<_>>();
            names.sort_unstable();
            names
        };
        let mut paradises = Vec::new();
        for (id, object) in game.objects.iter() {
            if object.card_def != paradise {
                continue;
            }
            if crate::state::object_is_phased_out(game, id) {
                paradises.push(("phased out".to_string(), object.controller));
            } else if object.zone != Zone::Command {
                paradises.push((format!("{:?}", object.zone), object.controller));
            }
            // Anything else in the command zone is an export's stand-in for an
            // earlier stay of the land.
        }
        let eternal = game.eternal_v1.as_ref().unwrap();
        let due = &eternal.p2c.paradise_return_players;
        Table {
            turn: (game.turn, game.active_player, game.step),
            priority: game.priority_player,
            players: game
                .players
                .iter()
                .map(|seat| PlayerRow {
                    life: seat.life,
                    hand: seat.hand.len(),
                    library: seat.library.len(),
                    battlefield: names(&seat.battlefield),
                    graveyard: names(&seat.graveyard),
                })
                .collect(),
            paradises,
            due: due.iter().map(|entry| entry.1).collect(),
        }
    }

    /// How many upkeeps of `player` have begun.
    fn upkeeps(game: &GameState, player: PlayerId) -> usize {
        let history = game.engine.event_history.iter();
        history
            .filter(|event| **event == CommittedEvent::UpkeepBegan { player })
            .count()
    }

    /// Passes in the priority window that `session` waits in, which offers more
    /// than the pass. Returns the game before and after it.
    fn pass_in_window(session: &mut super::FastActorSessionV1, at: &str) -> [Table; 2] {
        let menu = session
            .diagnostic_current_action_semantics()
            .unwrap_or_else(|| panic!("{at}: no decision"));
        let pass = menu
            .iter()
            .position(|action| matches!(action, crate::rl::ActionSemanticV1::Pass { .. }))
            .unwrap_or_else(|| panic!("{at}: no priority window: {menu:?}"));
        assert!(menu.len() > 1, "{at}: only a pass");
        let before = table(session.game_state());
        super::resume_with(session, pass as u32).unwrap_or_else(|error| panic!("{at}: {error}"));
        [before, table(session.game_state())]
    }

    /// #1616: both players' exports carry a return that is still due and who is
    /// due it, also while the opponent controls the land or it is phased out.
    /// Each exported game plays on like the original in three ways: the rules
    /// alone up to the first upkeep, a session that stops at every window with
    /// an action, and the payload's own import, which stops in main phases.
    #[test]
    fn both_views_export_while_a_paradise_is_due() {
        let by_rules = |mut game: GameState, player: PlayerId| {
            let began = upkeeps(&game, player);
            to_next_upkeep(&mut game, player);
            assert_eq!(upkeeps(&game, player), began + 1, "the first upkeep");
            let left = SEATS.map(|seat| permanent_left_battlefield_this_turn(&game, seat));
            (table(&game), left)
        };
        let template = super::import_template();
        let mut every_window = super::import_template();
        every_window.pauper_play_continuation_v1().unwrap();
        for player in SEATS {
            for (stolen, phased) in [(false, false), (false, true), (true, false), (true, true)] {
                let what = format!("{player:?}, stolen {stolen}, phased {phased}");
                let other = player.opponent();
                let (state, lists) = pending(player, stolen, phased);
                let controller = if stolen { other } else { player };
                let place = if phased { "phased out" } else { "Battlefield" };
                let there = [(place.to_string(), controller)];
                // The opponent's land that is phased out isn't there to return.
                let stays = stolen && phased;
                let then = if stays {
                    there.clone()
                } else {
                    [("Hand".to_string(), player)]
                };

                let live = by_rules(state.clone(), player);
                assert_eq!(live.0.paradises, then, "{what}");
                assert!(live.0.due.is_empty(), "{what}");
                let left = SEATS.map(|seat| !stays && seat == controller);
                assert_eq!(live.1, left, "{what}");
                assert_eq!(by_rules(restored(&state), player), live, "{what}");

                // One pass leads from the end step to the first upkeep.
                let windows = |game: GameState, at: &str| {
                    let began = upkeeps(&game, player);
                    let mut session = super::FastActorSessionV1::import_infoset_with_surface_v1(
                        &every_window,
                        game,
                        0,
                        None,
                    );
                    assert_eq!(upkeeps(session.game_state(), player), began, "{at}");
                    let tables = pass_in_window(&mut session, at);
                    assert_eq!(upkeeps(session.game_state(), player), began + 1, "{at}");
                    tables
                };
                let live_windows = windows(state.clone(), &what);
                let [before, after] = &live_windows;
                assert_eq!((before.turn.1, before.turn.2), (other, Step::End), "{what}");
                assert_eq!((before.priority, &before.due[..]), (player, &[player][..]));
                assert_eq!(before.paradises, there, "{what}");
                assert_eq!(*after, live.0, "{what}");
                assert_eq!(after.priority, player, "{what}");

                // The first window of the default session is in the main phase
                // of the same turn.
                let mut session = super::FastActorSessionV1::import_infoset_with_surface_v1(
                    &template,
                    state.clone(),
                    0,
                    None,
                );
                let live_main = pass_in_window(&mut session, &what);
                let first = (live.0.turn.0, player, Step::Main1);
                assert_eq!(live_main[0].turn, first, "{what}");
                assert_eq!(live_main[0].paradises, then, "{what}");

                for (mode, export) in EXPORT_MODES {
                    for viewer in SEATS {
                        let at = format!("{what}, {mode}, viewer {viewer:?}");
                        let exported = export(&token_input(&state, viewer, &lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                        assert_eq!(table(&exported.state), table(&state), "{at}");
                        let payload =
                            PayloadV1::new(&exported, &template, viewer, 0).expect("a payload");
                        let payload = PayloadV1::from_bytes(&payload.to_bytes())
                            .unwrap_or_else(|error| panic!("{at}: {error}"));
                        let game: GameState =
                            serde_json::from_value(payload.state.clone()).unwrap();
                        let began = upkeeps(&game, player);
                        assert_eq!(by_rules(game.clone(), player), live, "{at}");
                        assert_eq!(windows(game, &at), live_windows, "{at}");
                        let mut imported = payload
                            .import()
                            .unwrap_or_else(|error| panic!("{at}: {error}"));
                        assert_eq!(upkeeps(imported.game_state(), player), began + 1, "{at}");
                        assert_eq!(pass_in_window(&mut imported, &at), live_main, "{at}");
                    }
                }
            }
        }
    }

    /// The witness is no step and no trigger sees it: apart from it, the land
    /// returns like any other permanent.
    #[test]
    fn the_witness_is_history_only() {
        for player in SEATS {
            let (state, _, paradise) = tapped(player, false);
            let mut returned = state.clone();
            let own = begin_due_returns(&mut returned);
            assert!(own.is_empty(), "it returns with their own permanents");
            assert!(return_at_untap(&mut returned, paradise));
            let mut bounced = state.clone();
            propose_and_commit(
                &mut bounced,
                ProposedEvent::zone_change(paradise, Zone::Hand),
            );
            assert_eq!(
                crate::step_bound_v1::steps_since_decision_v1(&returned),
                crate::step_bound_v1::steps_since_decision_v1(&bounced)
            );
            assert_eq!(returned.engine.event_log, bounced.engine.event_log);
            let mut history = returned.engine.event_history.to_vec();
            let recorded = history.remove(state.engine.event_history.len());
            assert_eq!(recorded, witness(&state));
            assert_eq!(history, bounced.engine.event_history.to_vec());
        }
    }

    /// The first-life-gain ledger reads its own later record, so a turn that
    /// began with a returning land counts its first life gain as usual. The
    /// witness comes before that record: after it, the ledger would refuse. With
    /// `taken` the opponent controls the land by then.
    #[test]
    fn the_first_life_gain_is_still_counted_after_a_paradise_returned() {
        for player in SEATS {
            for taken in [false, true] {
                let what = format!("{player:?}, taken: {taken}");
                let (mut state, _, paradise) = tapped(player, true);
                let controller = if taken { player.opponent() } else { player };
                if taken {
                    let own = &mut state.players[player.index()].battlefield;
                    own.retain(|&object| object != paradise);
                    state.players[controller.index()].battlefield.push(paradise);
                    state.objects.get_mut(paradise).controller = controller;
                }
                let gain = |game: &mut GameState| {
                    propose_and_commit(game, ProposedEvent::life_gain(player, 1));
                };
                gain(&mut state);
                // Saved before the untap step or not at all.
                for mut state in [state.clone(), restored(&state)] {
                    to_next_upkeep(&mut state, player);
                    assert_eq!(state.objects.get(paradise).zone, Zone::Hand, "{what}");
                    let expected = witness(&state);
                    let history = state.engine.event_history.iter().enumerate();
                    let began =
                        history.filter_map(|(at, event)| (*event == expected).then_some(at));
                    let ledger = state.life_gain_turn_v1.as_ref().unwrap().history_index;
                    let began = began.collect::<Vec<_>>();
                    assert_eq!(began.len(), 2, "{what}");
                    assert_eq!(
                        began[1], ledger,
                        "{what}: the ledger's own is the later one"
                    );
                    // Saved after it or not at all.
                    for mut game in [state.clone(), restored(&state)] {
                        assert_eq!(positive_gain_consumed(&game), Ok([false; 2]), "{what}");
                        gain(&mut game);
                        let consumed = Ok(SEATS.map(|seat| seat == player));
                        assert_eq!(positive_gain_consumed(&game), consumed, "{what}");
                        assert_eq!(positive_gain_consumed(&restored(&game)), consumed, "{what}");
                        for seat in SEATS {
                            let left = permanent_left_battlefield_this_turn(&game, seat);
                            assert_eq!(left, seat == controller, "{what}");
                        }
                    }
                }
            }
        }
    }
}
