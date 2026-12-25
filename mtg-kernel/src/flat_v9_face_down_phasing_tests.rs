//! The setup plays Crew and the Cauldron ping. The phasing probes below
//! read the settled game directly, outside the coverage recorder.

use super::{
    cauldron_ping_v1, hidden_card_state_v1, renumbering_v1, swift_crew_manifest_v1, SEATS,
};
use crate::engine::RuntimeRulesV1;
use crate::eternal_cube_c9b_v1::{granted_crew_ability, SWIFT_RECONFIGURATION_CREW_INDEX};
use crate::eternal_e5a_v1::phasing::{phase_in, phase_out};
use crate::heartfire_history_v1 as history;
use crate::ids::ObjectId;
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{self, CardPublicV2, CardStableRefV1, PlayerSeatV1, PublicObservationProjectionV5};
use crate::rl_session::{
    check_flat_scoring_v1, FlatActionDecisionSliceErrorV1::UnsupportedPhasing,
};
use crate::state::{AbilityKindV4::Activated, GameState, Zone};
use crate::surface_v2::HarnessSurfaceV2;

fn manifest<'a>(
    view: &'a PublicObservationProjectionV5,
    host: &CardStableRefV1,
    swift: &CardStableRefV1,
    parked: bool,
) -> &'a CardPublicV2 {
    let mut board = view.surface.battlefield.iter().flatten();
    let card = if parked {
        assert!(board.all(|c| ![host.arena_id, swift.arena_id].contains(&c.stable.arena_id)));
        let [parent, child] = view.phased_out.as_deref().unwrap() else {
            panic!("expected just the manifest and Swift");
        };
        assert_eq!(parent.phased_out_with, None);
        assert_eq!(child.phased_out_with.as_ref(), Some(host));
        assert_eq!(parent.phases_in_attached_to, None);
        assert_eq!(child.phases_in_attached_to, None);
        assert_eq!(&child.card.stable, swift);
        &parent.card
    } else {
        assert!(view.phased_out.is_none());
        assert!(board.clone().any(|c| &c.stable == swift));
        board.find(|c| &c.stable == host).unwrap()
    };
    assert_eq!(&card.stable, host);
    assert_eq!(card.attachments, [swift.arena_id]);
    card
}

fn check_views(
    state: &GameState,
    host: &CardStableRefV1,
    swift: &CardStableRefV1,
    parked: bool,
    lookers: u8,
    raw: &[u16],
    public: &[u16],
) -> [Vec<u8>; 2] {
    let before = state.clone();
    let id = ObjectId(host.arena_id);
    let source = state.objects.get(id);
    let zone = if parked {
        Zone::Command
    } else {
        Zone::Battlefield
    };
    assert_eq!(source.zone, zone);
    assert_eq!(source.v4.face_down_v1.unwrap().lookers, lookers);
    assert_eq!(granted_crew_ability(state, id).is_some(), !parked);
    let uses = &source.v4.ability_uses_this_turn;
    assert_eq!(uses.len(), raw.len());
    for (u, &index) in uses.iter().zip(raw) {
        assert_eq!(
            (u.ability_kind, u.ability_index, u.uses),
            (Activated, index, 1)
        );
    }

    let (surface, harness) = (PolicySurfaceV5::new(), HarnessSurfaceV2::new());
    // The registered Premodern view asks for its own graveyard rule. Only this
    // copy has it, and the copy is only read.
    let mut ordered = state.clone();
    ordered.engine.runtime_rules = RuntimeRulesV1::OWNER_ORDERED_GRAVEYARD_V1;
    let views = SEATS.map(|viewer| {
        let schema = rl::observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
        let cube = rl::observe_policy_v6_unhashed_for_cube_flat_policy(
            state, &surface, viewer, 0, 0, 0, 1,
        )
        .unwrap();
        let captured = history::observe(state, &surface, viewer, 0, 0, 0, 1).unwrap();
        history::validate(&captured).unwrap();
        let premodern =
            rl::observe_premodern_ordered_registered_v1(&ordered, &harness, viewer, 0).unwrap();
        let premodern = premodern.stable.unwrap();
        assert!(schema.projection.public_shroud.is_some());
        let scoring = check_flat_scoring_v1(&cube);
        if parked {
            assert_eq!(scoring, Err(UnsupportedPhasing));
        } else {
            scoring.unwrap();
        }

        let looks = lookers & (1 << viewer.index()) != 0;
        let expected = if looks { raw } else { public };
        for (view, known, elided) in [
            (&schema.projection, &schema.known_face_down_cards, false),
            (&cube.projection, &cube.known_face_down_cards, true),
            (&captured.projection, &captured.known_face_down_cards, false),
            (
                &premodern.projection,
                &premodern.known_face_down_cards,
                false,
            ),
        ] {
            let card = manifest(view, host, swift, parked);
            let sentinel = if elided { "" } else { "Face-down creature" };
            assert_eq!(card.card_name, sentinel);
            assert_eq!(known.len(), usize::from(looks));
            if looks {
                assert_eq!(&known[0].object, host);
                assert_eq!(known[0].card_db_id, source.card_def);
                if elided {
                    assert!(known[0].card_name.is_empty());
                } else {
                    assert_eq!(known[0].card_name, rl::card_name(source.card_def));
                }
            }
            let entries = &card.ability_uses_this_turn;
            assert_eq!(entries.len(), expected.len(), "{viewer:?} parked={parked}");
            for (u, &index) in entries.iter().zip(expected) {
                assert_eq!(u.ability_kind, Activated);
                assert_eq!(
                    (u.ability_index, u.uses),
                    (index, 1),
                    "{viewer:?} parked={parked}"
                );
            }
        }
        serde_json::to_vec(&(&schema, &cube, &captured, &premodern)).unwrap()
    });
    assert!(state == &before, "observing the manifest changed the game");
    views
}

#[test]
fn flat_v9_cr_r_face_down_grants_across_phasing_and_reload() {
    for actor in SEATS {
        let controller = actor.opponent();
        let name = "Mother of Runes";
        let crewed = swift_crew_manifest_v1(actor, name, false);
        let state = crewed.state();
        let id = state.players[controller.index()]
            .battlefield
            .iter()
            .copied()
            .find(|&id| state.objects.get(id).v4.face_down_v1.is_some())
            .unwrap();
        let (mut run, ping) = cauldron_ping_v1(actor, name, state.clone(), id);
        run.settle(|_, _| None);
        let mut paid = run.state().clone();
        // Opt only the test clone into the public shroud contract.
        rl::enable_public_shroud_v1(&mut paid);
        assert_eq!(rl::card_name(paid.objects.get(id).card_def), name);
        let host = rl::card_ref(&paid, id).unwrap();
        let swift = rl::card_ref(&paid, paid.objects.get(id).attachments[0]).unwrap();
        assert_eq!(host.zone, Zone::Battlefield);
        assert_eq!(host.controller, PlayerSeatV1::from(controller));
        assert_eq!(rl::card_name(host.card_db_id), "Face-down creature");
        assert_eq!(rl::card_name(swift.card_db_id), "Swift Reconfiguration");
        let crew = u16::from(SWIFT_RECONFIGURATION_CREW_INDEX);
        let ping = u16::from(ping);
        assert_eq!(ping, 3); // One printed slot, one Equipment gap, Ballista local 1.
        let lookers = 1 << controller.index();

        // Synthetic unpaid contrast. Remove only the Crew use, keeping
        // the actual animation, Aura and later Ballista use identical.
        let mut unused = paid.clone();
        let uses = &mut unused.objects.get_mut(id).v4.ability_uses_this_turn;
        assert_eq!(uses.pop().unwrap().ability_index, crew);
        for (live, raw, on_board, held) in [
            (&mut paid, &[ping, crew][..], &[0, 2][..], &[0, 2][..]),
            (&mut unused, &[ping][..], &[2][..], &[1][..]),
        ] {
            let check = |state: &GameState, parked| {
                assert_eq!(state.turn, run.state().turn);
                let public = if parked { held } else { on_board };
                check_views(state, &host, &swift, parked, lookers, raw, public)
            };
            // Synthetic phase calls isolate one turn. Real untap clears the log.
            check(live, false);
            phase_out(live, id);
            let mut restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(live).unwrap()).unwrap();
            let parked = check(live, true);
            assert!(
                parked == check(&restored, true),
                "parked views changed on reload for {actor:?} with {raw:?}"
            );

            // Phasing preserves the host's incarnation. Give this synthetic
            // hidden world one more printed slot without changing its grants.
            let (identity, _) = renumbering_v1(&restored, 0);
            let key = crate::card_def::card_id_by_name("Manifold Key").unwrap();
            let changed = hidden_card_state_v1(&restored, id, key, &identity);
            assert_eq!(changed.objects.get(id).card_def, key);
            let rebased = [4, crew];
            let swapped = check_views(
                &changed,
                &host,
                &swift,
                true,
                lookers,
                &rebased[..raw.len()],
                held,
            );
            assert!(parked[actor.index()] == swapped[actor.index()]);
            assert!(parked[controller.index()] != swapped[controller.index()]);

            // Synthetic retained look for the noncontroller, with the same
            // priority, control, links and paid uses as the reloaded game.
            let mut extra = restored.clone();
            let face = extra.objects.get_mut(id).v4.face_down_v1.as_mut().unwrap();
            face.lookers = 3;
            check_views(&extra, &host, &swift, true, 3, raw, held);

            // Invert just the inventory order. The links are still reciprocal.
            extra.eternal_v1.as_mut().unwrap().e5a.phased_out.swap(0, 1);
            extra.validate_attachment_relations().unwrap();
            let before = extra.clone();
            let surface = PolicySurfaceV5::new();
            let cube = rl::observe_policy_v6_unhashed_for_cube_flat_policy(
                &extra, &surface, actor, 0, 0, 0, 1,
            );
            let captured = history::observe(&extra, &surface, actor, 0, 0, 0, 1);
            for error in [cube.unwrap_err(), captured.unwrap_err()] {
                assert_eq!(error.0, "invalid phased-out permanent inventory");
            }
            assert!(extra == before, "refusing the inventory changed the game");

            phase_in(live, controller);
            phase_in(&mut restored, controller);
            assert!(
                check(live, false) == check(&restored, false),
                "returned views changed on reload for {actor:?} with {raw:?}"
            );
        }
    }
}
