//! Shapes that no menu of the played positions has, and refusals that none of
//! them gives.

use super::*;
use crate::card_def::card_id_by_name;
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::rl::{card_name, card_ref};
use crate::rl_session::FlatActionDecisionSliceErrorV1;
use crate::state::Zone;

fn reference(arena_id: u32) -> Value {
    json!({
        "arena_id": arena_id,
        "card_db_id": 1,
        "controller": "p0",
        "owner": "p0",
        "zone": "Hand",
        "zone_change_count": 0,
    })
}

/// A reference is known by its six keys alone. It is found at any depth, in
/// the order of the canonical text.
#[test]
fn issue1342_survey_play_finds_references_by_their_keys() {
    let mut seven_keys = reference(8);
    seven_keys["name"] = json!("Island");
    let mut five_keys = reference(9);
    five_keys.as_object_mut().unwrap().remove("owner");
    let mut another_key = five_keys.clone();
    another_key["holder"] = json!("p0");
    let action = json!({
        "action_kind": "made_up",
        "target": {"kind": "object", "object": reference(5)},
        "source": reference(4),
        "cost_targets": [reference(1), reference(2)],
        "deep": [[{"inside": reference(3)}]],
        "another_key": another_key,
        "five_keys": five_keys,
        "option_text": reference(10).to_string(),
        "seven_keys": seven_keys,
    });
    let mut found = Vec::new();
    find_references(&action, "", &mut found);
    let found = found.iter().map(|(role, card)| json!([role, card]));
    let due = [
        ("cost_targets.0", 1),
        ("cost_targets.1", 2),
        ("deep.0.0.inside", 3),
        ("source", 4),
        ("target.object", 5),
    ];
    let due = due.map(|(role, arena_id)| json!([role, reference(arena_id)]));
    assert_eq!(found.collect::<Vec<_>>(), due);
}

/// Section 7.4: a menu belongs to the opening only if all of its actions do.
#[test]
fn issue1342_survey_play_knows_the_opening_by_its_menu() {
    let [mulligan, bottom] = ["choose_london_mulligan", "choose_london_bottom"];
    for (kinds, inside) in [
        ([mulligan, mulligan], true),
        ([bottom, bottom], true),
        ([mulligan, "pass"], false),
        (["pass", bottom], false),
        (["pass", "pass"], false),
    ] {
        let menu = kinds.iter().map(|kind| json!({"action_kind": kind}));
        let open = Open {
            menu: menu.collect(),
            ..Open::default()
        };
        assert_eq!(open.in_opening(), inside, "{kinds:?}");
    }
}

/// The reference to a face-down card has the ID of a stand-in. Only the live
/// object tells which card it is, as long as it is there.
#[test]
fn issue1342_survey_play_names_the_live_card() {
    let player = PlayerId(0);
    let mut state = ready_state_for(player);
    let id = put(&mut state, player, "Lightning Bolt", Zone::Battlefield);
    let mut card = json!(card_ref(&state, id).unwrap());
    card["card_db_id"] = json!(card_id_by_name("Island").unwrap());
    let [island, bolt] = ["Island", "Lightning Bolt"].map(Some);
    assert_eq!(names(&card, &state), Ok([island, bolt]));
    // The object has moved since, so it is no longer the same card.
    state.objects.get_mut(id).zone_change_count = 2;
    assert_eq!(names(&card, &state), Ok([island, None]));
    // It cannot have moved less often than its reference says.
    for (count, live_name) in [(1, Some(None)), (2, Some(bolt)), (3, None)] {
        card["zone_change_count"] = json!(count);
        let names = names(&card, &state).ok();
        assert_eq!(names, live_name.map(|live_name| [island, live_name]));
    }
    // This is no number at all.
    card["arena_id"] = json!("made up");
    assert!(names(&card, &state).is_err());
}

/// The kernel has an older, shorter text for two kinds of refusal. The row keeps
/// the one that names the kind.
#[test]
fn issue1342_survey_play_keeps_the_full_text_of_a_refusal() {
    let decision = FastActorDecisionV1 {
        episode_id: 1,
        step: 2,
        environment_revision: 2,
        physical_decision_id: 2,
        substep_index: 0,
        substep_count: 1,
        acting_player: PlayerSeatV1::P0,
        decision_kind: FastActorDecisionKindV1::Surface,
        legal_action_count: 3,
    };
    let unsupported = FlatActionDecisionSliceErrorV1::UnsupportedLegalAction;
    for (error, kind, has_older) in [
        (
            FlatDecisionErrorV2::UnsupportedVisibleObservation,
            "UnsupportedVisibleObservation",
            true,
        ),
        (
            FlatDecisionErrorV2::Action(unsupported),
            "Action(UnsupportedLegalAction)",
            true,
        ),
        (
            FlatDecisionErrorV2::InvalidReference,
            "InvalidReference",
            false,
        ),
    ] {
        let refusal = || SelectionErrorV1::encoding_v1(error, "V9", decision);
        let text = format!("V9 actor-visible encoding: {kind}; decision={decision:?}");
        assert_eq!(String::from(refusal()) != text, has_older);
        let stop = Stop::from(refusal());
        assert_eq!([stop.class, stop.stage], ["refusal_encoding", "score"]);
        assert_eq!(stop.refusal_kind, Some(kind));
        assert_eq!(stop.error, text);
    }
}

#[test]
fn issue1342_survey_play_knows_the_name_of_every_card() {
    for card in 0..CARD_DEFS.len() as u16 {
        let due = card_name(card);
        assert!(!due.is_empty());
        assert_eq!(name(card), Some(due.as_str()));
    }
    assert_eq!(name(u16::MAX), None);
}
