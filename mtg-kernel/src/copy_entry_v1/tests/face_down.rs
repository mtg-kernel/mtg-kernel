//! A face-up copy of a face-down creature has the same public definition as the original. Whoever
//! reads that definition has to look at the actual face (#1676, #1677).

use super::*;
use crate::actor_graph_v1::GraphErrorV1;
use crate::optional_trigger_public_v1::{shown_identity, IdentityV1};
use crate::rl::{self, ObservationTextModeV2};
use crate::state::FaceDownV1;

const FACE_DOWN: FaceDownV1 = FaceDownV1 {
    disguised: true,
    lookers: 0,
    hidden_by: None,
    hidden_by_source: None,
};

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

/// P0's first main phase with permanents named `names`.
fn board<const N: usize>(names: [&str; N]) -> (GameState, [ObjectId; N]) {
    let mut cards = names.map(id).to_vec();
    cards.extend([id("Island"); 4]);
    let mut state = GameState::new_from_libraries(
        &cards,
        &cards,
        |card| CARD_DEFS[usize::from(card)].object_name.into(),
        1677,
    );
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::Main1;
    let objects = names.map(|name| {
        let object = state.players[0].library.remove(0);
        let live = state.objects.get_mut(object);
        assert_eq!(live.card_def, id(name));
        live.zone = Zone::Battlefield;
        live.v4.is_token = false;
        state.players[0].battlefield.push(object);
        object
    });
    (state, objects)
}

#[test]
fn issue1676_face_up_copy_has_no_name_in_any_text_mode() {
    use ObservationTextModeV2 as Mode;
    let (mut state, [copy]) = board([FACE_DOWN_FORM]);
    for mode in [
        Mode::FullArtifact,
        Mode::PremodernOrderedV1Artifact,
        Mode::PremodernOrderedRegisteredV1Artifact,
        Mode::PublicShroudV5Artifact,
        Mode::RavenousV51Artifact,
        Mode::PreparedV57Artifact,
        Mode::NextFiveV59Artifact,
        Mode::GraveyardReturnV61Artifact,
        Mode::CallV62Artifact,
        Mode::EndTurnV68Artifact,
        Mode::GenesisWaveV69Artifact,
        Mode::VivienV70Artifact,
        Mode::MuldrothaV71Artifact,
        Mode::TinybonesV72Artifact,
        Mode::LilianaV73Artifact,
        Mode::ChandraV74Artifact,
        Mode::KaitoV75Artifact,
    ] {
        for (face, name) in [(None, ""), (Some(FACE_DOWN), FACE_DOWN_FORM)] {
            state.objects.get_mut(copy).v4.face_down_v1 = face;
            let row = rl::public_card_v2_non_soul_fields(&state, copy, mode).unwrap();
            assert_eq!(row.card_name, name, "{mode:?}");
        }
    }
}

#[test]
fn issue1676_public_identities_read_the_actual_face() {
    use crate::edict_receipts_v1::VictimV1;
    let (mut state, [copy, hidden]) = board([FACE_DOWN_FORM, "Llanowar Elves"]);
    let form = id(FACE_DOWN_FORM);
    state.objects.get_mut(hidden).v4.face_down_v1 = Some(FACE_DOWN);
    crate::standard_cards_v1::note_copied_definitions(
        &mut state,
        copy,
        0,
        &[id("Phantasmal Image"), form],
    );
    let known = IdentityV1::Known { card_id: form };
    let face_down = IdentityV1::FaceDown { disguised: true };
    for (object, expected) in [(copy, &known), (hidden, &face_down)] {
        let victim = VictimV1 {
            binding: crate::effect::EffectObjectBinding {
                object,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: 0,
            },
            owner: PlayerId::P0,
            controller: PlayerId::P0,
            battlefield_ordinal: 0,
            public_printing: rl::projected_card_def(&state, object, 0),
        };
        assert_eq!(victim.public_printing, form);
        assert_eq!(&crate::edict_public_v1::identity(&state, &victim), expected);
        let own = state.objects.get(object).card_def;
        assert_eq!(&crate::next_five_public_v59::identity(form, own), expected);
    }
    // The Greatwurm and Harvester receipts say themselves whether it was face down.
    assert_eq!(shown_identity(form, None), known);
    assert_eq!(shown_identity(form, Some(true)), face_down);
}

#[test]
fn issue1676_name_menus_leave_out_a_face_up_copy() {
    let (state, [_, elves]) = board([FACE_DOWN_FORM, "Llanowar Elves"]);
    let elves = state.objects.get(elves).card_def;
    for player in [PlayerId::P0, PlayerId::P1] {
        assert_eq!(
            crate::eternal_lurrus_v1::needle_name_options(&state, player),
            [elves]
        );
        assert_eq!(
            crate::eternal_vintage_e7b_v1::statics::revoker_name_options(&state, player),
            [elves]
        );
    }
}

#[test]
fn issue1676_actor_graph_accepts_a_face_up_copy_only() {
    use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
    let (mut state, [copy]) = board([FACE_DOWN_FORM]);
    for (face, refusal) in [
        (None, None),
        (Some(FACE_DOWN), Some(GraphErrorV1::UnsupportedObservation)),
    ] {
        state.objects.get_mut(copy).v4.face_down_v1 = face;
        let session = FastActorSessionV1::from_v3_fixture_state(state.clone());
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("priority expected");
        };
        assert_eq!(session.actor_graph_v1(decision).err(), refusal);
    }
}

/// The views without text and the newer one with text accept the copy, and don't tell which card
/// is face down. Only its controller, who may look at it (CR 708.5), has a row that names it.
#[test]
fn issue1677_flat_and_newer_views_accept_the_copy_and_hide_the_card() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let games = ["Llanowar Elves", "Baleful Strix"].map(|hidden| {
            let (mut state, entrant, donor) =
                offered_copy_state_of(player, hidden, |state, donor| {
                    state.objects.get_mut(donor).v4.face_down_v1 = Some(FACE_DOWN);
                });
            let copy = Action::ChooseEffectTarget(Target::Object(donor));
            crate::engine::issue_and_step_for_test(&mut state, copy).unwrap();
            while !matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. } if state.stack.is_empty()
            ) {
                crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert!(is_face_up_form(&state, entrant));
            state
        });
        let surface = crate::policy_surface_v5::PolicySurfaceV5::new();
        for viewer in [PlayerId::P0, PlayerId::P1] {
            let may_look = viewer == player;
            let [left, right] = games.each_ref().map(|state| {
                let mut seen = rl::observe_policy_v5_unhashed_for_flat_policy(
                    state, &surface, viewer, 0, 0, 0, 1,
                )
                .unwrap();
                let named = std::mem::take(&mut seen.known_face_down_cards).len();
                assert_eq!(named, usize::from(may_look));
                seen
            });
            assert_eq!(left, right);
            for observe in [
                rl::observe_policy_v6,
                rl::observe_policy_v6_unhashed_for_flat_policy,
                rl::observe_policy_v6_unhashed_for_cube_flat_policy,
            ] {
                let [left, right] = games
                    .each_ref()
                    .map(|state| observe(state, &surface, viewer, 0, 0, 0, 1).unwrap());
                assert_eq!(left == right, !may_look);
            }
        }
    }
}

/// A permanent that left counts as face down only with a record of that.
#[test]
fn issue1677_departed_original_needs_a_record_that_it_was_face_down() {
    let (mut state, [elves]) = board(["Llanowar Elves"]);
    let link = ObjectLinkV4 {
        object: elves,
        zone_change_count: state.objects.get(elves).zone_change_count,
    };
    let form = id(FACE_DOWN_FORM);
    event::propose_and_commit(
        &mut state,
        event::ProposedEvent::zone_change(elves, Zone::Exile),
    );
    let accepted = |state: &GameState| {
        let at = state.engine.event_history.len();
        (
            copied_face_down(state, link, form, at),
            donor_form_matches(state, link, at, form, 0, 0, false),
        )
    };
    assert_eq!(accepted(&state), (false, false));
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .e7a
        .manifested
        .push(link);
    assert_eq!(accepted(&state), (true, true));
}
