//! A returned first London prompt can witness both installed physical decks.
//! No coverage of attempts lost before this point, and no durable record.

use super::super::tests::deck_format_tests;
use super::*;
use crate::engine::Decision;
use crate::ids::ObjectId;
use crate::policy_surface_v5::PolicyDecisionV5;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl::CorePolicyActionCandidateV1;
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::state::{GameState, Step, Zone};
use crate::surface::SurfaceDecision;
use std::collections::BTreeMap;

type Decks = [[u16; 40]; 2];

// The object check has no episode, configured lists, hashes or RNG input.
// Combine the two zones in one histogram per physical chair. Neither arena
// indices (which encode the shuffle) nor hand membership leave this function.
fn installed(state: &GameState) -> Option<Decks> {
    if state.objects.len() != 80
        || !state.stack.is_empty()
        || !state.exile.is_empty()
        || !state.command.is_empty()
    {
        return None;
    }
    let mut seen = [false; 80];
    let mut decks = [[0; 40]; 2];
    for owner in [PlayerId::P0, PlayerId::P1] {
        let p = &state.players[owner.index()];
        if (p.library.len(), p.hand.len()) != (33, 7)
            || !p.battlefield.is_empty()
            || !p.graveyard.is_empty()
        {
            return None;
        }
        let mut counts = BTreeMap::<u16, usize>::new();
        for (zone, ids, changes) in [(Zone::Library, &p.library, 0), (Zone::Hand, &p.hand, 1)] {
            for &id in ids {
                let obj = state.objects.try_get(id)?;
                let def = crate::card_def::CARD_DEFS.get(usize::from(obj.card_def))?;
                if std::mem::replace(&mut seen[id.0 as usize], true)
                    || obj.owner != owner
                    || obj.controller != owner
                    || obj.zone != zone
                    || obj.zone_change_count != changes
                    || obj.v4.is_token
                    || obj.spell_copy_origin.is_some()
                    || def.is_token
                {
                    return None;
                }
                *counts.entry(obj.card_def).or_default() += 1;
            }
        }
        let mut start = 0;
        for (id, count) in counts {
            decks[owner.index()][start..start + count].fill(id);
            start += count;
        }
    }
    seen.iter().all(|&present| present).then_some(decks)
}

fn first_prompt(game: &FastActorSessionV1) -> Option<Decks> {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        return None;
    };
    let state = game.game_state();
    let opening = state.london_mulligans_v1.as_ref()?;
    if !game.is_cube_v1()
        || !state.hand_knowledge_by_name_v2
        || state.hand_departures_by_name_v1
        || state.flat_v9_history_v1.is_none()
        || !state.public_shroud_v1
        || state.starting_player != PlayerId::P0
        || state.active_player != PlayerId::P0
        || state.turn != 1
        || state.step != Step::Untap
        || !game.pauper_london_pending_v1()
        || game.pauper_london_modes_v1() != Some([PauperMulliganModeV1::Learned; 2])
        || game.pauper_opening_record_v1().is_some()
        || opening.phase() != "announce"
        || opening.counts() != [0; 2]
        || opening.kept() != [false; 2]
    {
        return None;
    }
    if d.step != 0
        || d.environment_revision != 0
        || d.decision_kind != crate::rl_session::FastActorDecisionKindV1::Surface
        || game.physical_decision_count() != 0
        || d.physical_decision_id != 0
        || (d.substep_index, d.substep_count) != (0, 1)
        || d.acting_player != PlayerSeatV1::P0
        || d.legal_action_count != 2
    {
        return None;
    }
    let (origin, rows) = game.current_origin_and_candidates_v9()?;
    let prompt = Decision::ChooseLondonMulligan {
        player: PlayerId::P0,
        mulligan_count: 0,
    };
    let expected = [false, true].map(|mulligan| CorePolicyActionCandidateV1 {
        semantic: Row::ChooseLondonMulligan {
            actor: PlayerSeatV1::P0,
            mulligan_count: 0,
            mulligan,
        },
        policy_action: PolicyActionV5::Surface(SurfaceAction::Action(
            Action::ChooseLondonMulligan { mulligan },
        )),
    });
    if origin != &PolicyDecisionV5::Surface(SurfaceDecision::Decision(prompt))
        || rows != expected.as_slice()
    {
        return None;
    }
    installed(state)
}

// The engine-windows reset shuffles with a separate RNG. For these basic-land
// fixtures the game RNG is still at its initial state. Never draw from it.
fn for_seed(game: Option<&FastActorSessionV1>, expected: u64) -> Option<Decks> {
    let game = game?;
    let decks = first_prompt(game)?;
    let initial = SplitMix64::seed(expected);
    (game.game_state().legacy_rng() == Some(&initial)).then_some(decks)
}

fn fixture(focal: u8) -> (ExpandedEpisodeV1, Decks) {
    let basic = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let mut decks = [[basic("Forest"); 40], [basic("Island"); 40]];
    decks[0][..11].fill(basic("Plains"));
    decks[1][..17].fill(basic("Mountain"));
    let mut lists: [ExpandedDeckListV1; 2] = std::array::from_fn(|i| ExpandedDeckListV1 {
        label: ["left", "right"][i].into(),
        mainboard: decks[i].to_vec(),
        sideboard: vec![],
    });
    lists.swap(0, usize::from(focal));
    decks.swap(0, usize::from(focal));
    for deck in &mut decks {
        deck.sort_unstable();
    }
    let mut e = deck_format_tests::episode(lists, true, Some(Limited40V1));
    e.id = "synthetic-reset".into();
    e.starting_player = 0;
    e.learner_seat = focal;
    e.priority_windows = Some([EngineWindowsV1; 2]);
    e.cube_flat_action_contract = true;
    e.hand_knowledge_by_name_v2 = true;
    e.flat_v9 = true;
    e.max_physical_decisions = 16_384;
    e.max_policy_steps = 32_768;
    e.max_stack_objects = Some(128);
    (e, decks)
}

#[test]
fn issue1342_cube_m3_mixed_installed_decks_follow_physical_chairs() {
    for focal in [0, 1] {
        let (e, expected) = fixture(focal);
        let game = episode_session_for_test_v1(&e).unwrap();
        let before = decision(&game);
        assert_eq!(for_seed(Some(&game), e.seed), Some(expected));
        assert_eq!(decision(&game), before);
        assert_eq!(
            (game.policy_step_count(), game.physical_decision_count()),
            (0, 0)
        );

        // Deliberately disagree with the declarations. The private builder
        // installs its configurations even though the labels stay put.
        let mut configs = e.configurations().unwrap();
        configs.swap(0, 1);
        let swapped = episode_session_v1(&e, &configs).unwrap();
        let actual = for_seed(Some(&swapped), e.seed).unwrap();
        assert_eq!(actual, [expected[1], expected[0]]);
        assert_ne!(actual, expected);
    }
}

#[test]
fn issue1342_cube_m3_mixed_installed_objects_reject_corrupt_zones() {
    let (e, expected) = fixture(0);
    let game = episode_session_for_test_v1(&e).unwrap();
    let original = game.game_state();
    assert_eq!(installed(original), Some(expected));

    let mut extra = original.clone();
    let orphan = extra.objects.get(extra.players[0].library[0]).clone();
    extra.objects.push(orphan);
    assert!(installed(&extra).is_none());

    // Corrupt only disposable synthetic copies. Aliasing an equal printing
    // preserves every card count and zone length but loses a physical card.
    for owner in [PlayerId::P0, PlayerId::P1] {
        let i = owner.index();
        let library = &original.players[i].library;
        let id = library[0];
        let printing = original.objects.get(id).card_def;
        // Each printing occurs at least eleven times, so even seven in hand
        // cannot leave a singleton in the library.
        let same = library[1..]
            .iter()
            .copied()
            .find(|&other| original.objects.get(other).card_def == printing)
            .unwrap();
        let mut bad = original.clone();
        bad.players[i].library[0] = same;
        assert!(installed(&bad).is_none());
        bad.players[i].library[0] = ObjectId(80);
        assert!(installed(&bad).is_none());
        bad.players[i].library[0] = id;
        bad.objects.get_mut(id).owner = owner.opponent();
        assert!(installed(&bad).is_none());
        bad.objects.get_mut(id).owner = owner;
        bad.objects.get_mut(id).zone = Zone::Hand;
        assert!(installed(&bad).is_none());
        bad.objects.get_mut(id).zone = Zone::Library;
        bad.objects.get_mut(id).controller = owner.opponent();
        assert!(installed(&bad).is_none());
        bad.objects.get_mut(id).controller = owner;
        // A card that left and returned has the right owner, zone and
        // printing but can no longer witness the untouched first deal.
        bad.objects.get_mut(id).zone_change_count = 2;
        assert!(installed(&bad).is_none());
        bad.objects.get_mut(id).zone_change_count = 0;
        let drawn = bad.players[i].hand[0];
        bad.objects.get_mut(drawn).zone_change_count = 0;
        assert!(installed(&bad).is_none());
        bad.objects.get_mut(drawn).zone_change_count = 1;
        assert_eq!(installed(&bad), Some(expected));
        bad.players[i].hand.pop().unwrap();
        assert!(installed(&bad).is_none());
    }
}

#[test]
fn issue1342_cube_m3_mixed_card_defs_preserve_counts_without_order() {
    let (e, expected) = fixture(0);
    let game = episode_session_for_test_v1(&e).unwrap();
    let mut state = game.game_state().clone();
    for p in &mut state.players {
        p.library.reverse();
        p.hand.reverse();
    }
    let a = state.players[0].hand[0];
    let x = state.objects.get(a).card_def;
    let b = state.players[0]
        .library
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).card_def != x)
        .unwrap();
    let y = state.objects.get(b).card_def;
    state.objects.get_mut(a).card_def = y;
    state.objects.get_mut(b).card_def = x;
    assert_eq!(installed(&state), Some(expected));

    // Change one copy without changing the zone links or the name. Then
    // exchange across chairs so the combined multiset is correct again.
    let c = state.players[1].library[0];
    let z = state.objects.get(c).card_def;
    state.objects.get_mut(a).card_def = z;
    let changed = installed(&state).unwrap();
    assert_eq!(changed[0].iter().filter(|&&id| id == z).count(), 1);
    assert_eq!(changed[1], expected[1]);
    state.objects.get_mut(c).card_def = y;
    let exchanged = installed(&state).unwrap();
    assert_ne!(exchanged[0], expected[0]);
    assert_ne!(exchanged[1], expected[1]);
    let combined = |pair: Decks| {
        let mut cards: Vec<u16> = pair.iter().flatten().copied().collect();
        cards.sort_unstable();
        cards
    };
    assert_eq!(combined(exchanged), combined(expected));
}

#[test]
fn issue1342_cube_m3_mixed_reset_requires_the_fresh_profile_and_exact_size() {
    let (e, _) = fixture(0);
    let reject = |other: &ExpandedEpisodeV1| {
        let game = episode_session_for_test_v1(other).unwrap();
        assert!(first_prompt(&game).is_none());
        assert!(for_seed(Some(&game), other.seed).is_none());
    };
    let mut wrong = e.clone();
    wrong.hand_knowledge_by_name_v2 = false;
    reject(&wrong);
    wrong = e.clone();
    wrong.flat_v9 = false;
    reject(&wrong);
    wrong = e.clone();
    wrong.mulligan_modes = Some([
        PauperMulliganModeV1::Learned,
        PauperMulliganModeV1::KeepSeven,
    ]);
    reject(&wrong);
    wrong = e.clone();
    wrong.starting_player = 1;
    reject(&wrong);
    wrong = e.clone();
    wrong.priority_windows = None;
    reject(&wrong);

    // Limited40 itself accepts 41. A short board fails before a session exists.
    let mut sized = e.clone();
    sized.selected[1].mainboard.push(e.selected[1].mainboard[0]);
    sized.registered = sized.selected.clone();
    reject(&sized);
    sized.selected[1].mainboard.truncate(39);
    sized.registered = sized.selected.clone();
    let failed = episode_session_for_test_v1(&sized);
    assert!(failed.is_err());
    assert!(for_seed(failed.as_ref().ok(), sized.seed).is_none());
}

#[test]
fn issue1342_cube_m3_mixed_reset_precedes_a_first_prompt_refusal() {
    for focal in [0, 1] {
        let (e, expected) = fixture(focal);
        let mut game = episode_session_for_test_v1(&e).unwrap();
        let observed = for_seed(Some(&game), e.seed).unwrap();
        let first = decision(&game);
        let intact = game.actor_visible_semantics_v9().unwrap();
        check_uniform(&game, first, &intact).unwrap();

        game.alter_current_v9(|_, rows| rows.swap(0, 1));
        assert!(first_prompt(&game).is_none());
        let menu = game.actor_visible_semantics_v9().unwrap();
        let error = check_uniform(&game, first, &menu).unwrap_err();
        assert_eq!(
            error.encoder_refusal_kind(),
            Some("Action(InvalidDecisionRelation)")
        );
        let refusal = encoder_refusal_record_v1(&game, &first, e.learner_seat, error, 0, None);
        assert_eq!((refusal.step, refusal.acting_seat), (0, 0));
        assert_eq!(refusal.submitted_actions, 0);
        assert_eq!(refusal.kind, "Action(InvalidDecisionRelation)");
        assert!(!refusal.eligible && refusal.menu_cards.is_empty());
        assert_eq!(refusal.acting_is_learner, focal == 0);
        assert_eq!(refusal.last_acting_seat, None);
        assert_eq!(refusal.last_action_source, None);
        assert_eq!(decision(&game), first);
        assert_eq!(
            (game.policy_step_count(), game.physical_decision_count()),
            (0, 0)
        );
        assert_eq!(observed, expected);
    }
}

#[test]
fn issue1342_cube_m3_mixed_retry_needs_its_own_observation() {
    // Two independent synthetic resets. No collector or watchdog is driven.
    let (e, expected) = fixture(0);
    let mut retry = e.clone();
    retry.seed = derived_retry_seed_v1(&e.id, e.seed, 1);
    assert_ne!(retry.seed, e.seed);
    let original = episode_session_for_test_v1(&e).unwrap();
    assert_eq!(for_seed(Some(&original), e.seed), Some(expected));
    assert!(for_seed(Some(&original), retry.seed).is_none());
    assert!(for_seed(None, retry.seed).is_none());

    let next = episode_session_for_test_v1(&retry).unwrap();
    assert_eq!(for_seed(Some(&next), retry.seed), Some(expected));
    assert!(for_seed(Some(&next), e.seed).is_none());
}
