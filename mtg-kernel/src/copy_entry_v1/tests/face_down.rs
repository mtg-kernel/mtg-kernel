//! A face-up copy of a face-down creature has the same public definition as the original. Whoever
//! reads that definition has to look at the actual face (#1676, #1677).

use super::*;
use crate::actor_graph_v1::GraphErrorV1;
use crate::mana::ManaColor;
use crate::optional_trigger_public_v1::IdentityV1;
use crate::policy_observation_v6::tests::{put, ready_state_for};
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

/// The same for the Greatwurm and Harvester receipts is in the tests of their consumers, which
/// only the Foundations build has.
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

/// The graph refuses a face-down creature of the opponent, whose card the actor may not look at,
/// and accepts a face-up copy of one. The actor can play a land, so the session stops in the main
/// phase. The view has no row for the hidden card, because such a row is a refusal of its own.
#[test]
fn issue1676_actor_graph_accepts_a_face_up_copy_only() {
    use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (name, refusal) in [
            (FACE_DOWN_FORM, None),
            ("Llanowar Elves", Some(GraphErrorV1::UnsupportedObservation)),
        ] {
            let holder = actor.opponent();
            let mut state = ready_state_for(actor);
            put(&mut state, actor, "Island", Zone::Hand);
            let object = put(&mut state, holder, name, Zone::Battlefield);
            state.objects.get_mut(object).v4.is_token = false;
            if refusal.is_some() {
                hide(&mut state, holder, object);
            }
            assert_eq!(is_face_up_form(&state, object), refusal.is_none());

            let session = FastActorSessionV1::from_v3_fixture_state(state);
            assert_eq!(session.game_state().step, Step::Main1);
            let FastActorResponseV1::Decision(decision) = session.current_response() else {
                panic!("priority expected");
            };
            assert_eq!(decision.acting_player, actor.into());
            let (view, _) = session.actor_visible_decision_v4(decision).unwrap();
            assert!(view.known_face_down_cards.is_empty());
            let shown = &view.projection.surface.battlefield[holder.index()];
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].stable.card_db_id, id(FACE_DOWN_FORM));
            assert_eq!(session.actor_graph_v1(decision).err(), refusal, "{name}");
        }
    }
}

type Copied = fn(PlayerId, &str) -> GameState;
type ObserveV6 = fn(
    &GameState,
    &crate::policy_surface_v5::PolicySurfaceV5,
    PlayerId,
    u64,
    u64,
    u32,
    u32,
) -> Result<crate::policy_observation_v6::ObservationV6, rl::RlContractError>;

/// Turns `object` face down for `player`, who may look at it (CR 708.5).
fn hide(state: &mut GameState, player: PlayerId, object: ObjectId) {
    state.objects.get_mut(object).v4.face_down_v1 = Some(FaceDownV1 {
        lookers: 1 << player.index(),
        ..FACE_DOWN
    });
}

/// Passes until the stack is empty.
fn empty_the_stack(state: &mut GameState) {
    for _ in 0..24 {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => {
                crate::engine::issue_and_step_for_test(state, Action::Pass).unwrap();
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }
    panic!("the stack never emptied");
}

/// Phyrexian Metamorph, put onto the battlefield by Reanimate, copied the face-down `hidden`.
fn reanimated_copy(player: PlayerId, hidden: &str) -> GameState {
    let (mut state, entrant, donor) = offered_copy_state_of(player, hidden, |state, donor| {
        hide(state, player, donor);
    });
    let copy = Action::ChooseEffectTarget(Target::Object(donor));
    crate::engine::issue_and_step_for_test(&mut state, copy).unwrap();
    empty_the_stack(&mut state);
    assert!(is_face_up_form(&state, entrant));
    state
}

/// Phantasmal Image was cast and copied the face-down `hidden`.
fn image_copy(player: PlayerId, hidden: &str) -> GameState {
    let mut state = ready_state_for(player);
    let donor = put(&mut state, player, hidden, Zone::Battlefield);
    hide(&mut state, player, donor);
    let image = put(&mut state, player, "Phantasmal Image", Zone::Hand);
    state.players[player.index()].mana_pool[ManaColor::U.pool_index()] = 2;
    advance_until_decision(&mut state);
    crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(image)).unwrap();
    for _ in 0..2 {
        advance_until_decision(&mut state);
        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    let asked = advance_until_decision(&mut state);
    assert!(
        matches!(asked, Decision::ChooseEffectOption { source, .. } if source == image),
        "{asked:?}"
    );
    // Option 0 copies nothing. The face-down creature is the only other one.
    crate::engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(1)).unwrap();
    empty_the_stack(&mut state);
    assert!(is_face_up_form(&state, image));
    state
}

/// The older views, with and without text, don't tell which card is face down. Only its
/// controller has a row that names it, and nothing else differs for that player either. The one
/// with text still refuses every game with a Metamorph that wasn't cast.
#[test]
fn issue1677_flat_and_newer_views_accept_the_copy_and_hide_the_card() {
    let surface = crate::policy_surface_v5::PolicySurfaceV5::new();
    let uncast = "Meddling Mage named entry requires its consumer successor";
    let copies: [(Copied, _); 2] = [(reanimated_copy, Some(uncast)), (image_copy, None)];
    for (copied, text_refusal) in copies {
        let views: [(ObserveV6, _); 3] = [
            (rl::observe_policy_v6, text_refusal),
            (rl::observe_policy_v6_unhashed_for_flat_policy, None),
            (rl::observe_policy_v6_unhashed_for_cube_flat_policy, None),
        ];
        for player in [PlayerId::P0, PlayerId::P1] {
            let games = ["Llanowar Elves", "Baleful Strix"].map(|hidden| copied(player, hidden));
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

                for (observe, refusal) in views {
                    let [left, right] = games.each_ref().map(|state| {
                        let mut seen = observe(state, &surface, viewer, 0, 0, 0, 1)?;
                        let named = std::mem::take(&mut seen.known_face_down_cards).len();
                        assert_eq!(named, usize::from(may_look));
                        if may_look {
                            // It covers the row that was just taken out.
                            seen.visible_projection_hash = 0;
                        }
                        Ok::<_, rl::RlContractError>(seen)
                    });
                    assert_eq!(left.as_ref().err().map(|error| error.0.as_str()), refusal);
                    assert_eq!(left, right);
                }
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
