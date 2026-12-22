//! What counts as a land where the engine checks "Sacrifice a land" (#1738).
//! No card reaches two of the five places today, so this calls all of them
//! directly.
use super::*;
use crate::policy_observation_v6::tests::put;
use crate::state::ObjectLinkV4;

const P0: PlayerId = PlayerId::P0;

/// Puts `name` onto the battlefield face down, the way manifest dread does.
fn face_down(state: &mut GameState, name: &str) -> ObjectId {
    let card = put(state, P0, name, Zone::Library);
    let ProposedEvent::ZoneChange(mut entry) =
        ProposedEvent::zone_change_to_battlefield_under_controller(card, P0)
    else {
        unreachable!("a card enters by a zone change");
    };
    entry.battlefield_manifested_v1 = true;
    event::propose_and_commit(state, ProposedEvent::ZoneChange(entry));
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    card
}

/// A Mountain and the land side of Shatterskull Smashing are lands. Dryad
/// Arbor under Swift Reconfiguration and a face-down card are not.
#[test]
fn issue1738_all_five_checks_agree_on_what_a_land_is() {
    for hidden in ["Forest", "Lightning Bolt"] {
        let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
        state.step = Step::Main1;
        state.active_player = P0;
        state.priority_player = P0;
        let raze = put(&mut state, P0, "Raze", Zone::Hand);
        let mountain = put(&mut state, P0, "Mountain", Zone::Battlefield);
        let pass = put(&mut state, P0, "Shatterskull Smashing", Zone::Battlefield);
        state.objects.get_mut(pass).v4.face_index = 1;
        let arbor = put(&mut state, P0, "Dryad Arbor", Zone::Battlefield);
        let swift = put(&mut state, P0, "Swift Reconfiguration", Zone::Battlefield);
        let host = ObjectLinkV4 {
            object: arbor,
            zone_change_count: state.objects.get(arbor).zone_change_count,
        };
        state.objects.get_mut(swift).v4.attached_to = Some(host);
        state.objects.get_mut(arbor).attachments.push(swift);
        let hidden_card = face_down(&mut state, hidden);
        let lands = [mountain, pass];

        assert_eq!(sacrificeable_lands(P0, &state, &[]), lands, "{hidden}");
        assert_eq!(count_controlled_lands(P0, &state), 2, "{hidden}");
        assert_eq!(
            sacrificeable_controlled_permanents(P0, PermanentFilter::Land, &state, &[]),
            lands,
            "{hidden}"
        );

        // No printed spell has this cost. Compose one for the cast's check.
        let def = card_def::CardDef {
            additional_cost: None,
            alt_cost: Some(card_def::AltCostDef {
                components: &[CostComponent::SacrificeLands(1)],
                condition: card_def::AltCostCondition::Always,
            }),
            flashback: None,
            escape: None,
            mode2: None,
            mode3: None,
            omen: None,
            bestow: None,
            adventure: None,
            transform_face: None,
            saga: None,
            ..card_def::CARD_DEFS[state.objects.get(raze).card_def as usize]
        };
        let mut casting = state.clone();
        begin_cast(&mut casting, P0, raze);
        let mut pending = casting.engine.pending_cast.clone().unwrap();
        pending.cast_mode = Some(CastMode::Alternative);
        for permanent in [mountain, pass, arbor, hidden_card] {
            let land = lands.contains(&permanent);
            let label = format!("{hidden}, {}", state.objects.get(permanent).name);
            assert_eq!(
                permanent_matches_filter(&state, permanent, PermanentFilter::Land),
                land,
                "{label}"
            );
            for cost in [
                CostComponent::SacrificeLands(1),
                CostComponent::SacrificeControlled {
                    count: 1,
                    filter: PermanentFilter::Land,
                },
            ] {
                let checked =
                    validate_cost_component_choices_v1(&state, P0, raze, &[cost], &[permanent]);
                assert_eq!(checked.is_some(), land, "{label}");
            }
            pending.sacrifice_chosen = vec![permanent];
            let checked = validate_single_cast_object_prefix(&casting, &pending, &def);
            assert_eq!(checked.is_ok(), land, "{label}: {checked:?}");
        }
    }
}
