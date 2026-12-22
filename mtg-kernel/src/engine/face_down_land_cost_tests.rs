//! What counts as a land where the engine checks "Sacrifice a land" (#1738),
//! and older saves that offer a spell only such a land could pay for. No card
//! reaches two of the five places today, so one test calls all of them
//! directly.
use super::issue_and_step_for_test as act;
use super::*;
use crate::eternal_cards_v1::energy;
use crate::policy_observation_v6::tests::put;
use crate::state::ObjectLinkV4;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

/// `me`'s main phase with nothing in play.
fn main_phase(me: PlayerId) -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = me;
    state.priority_player = me;
    state
}

/// Puts `name` onto `me`'s battlefield face down, the way manifest dread does.
fn face_down(state: &mut GameState, me: PlayerId, name: &str) -> ObjectId {
    let card = put(state, me, name, Zone::Library);
    let ProposedEvent::ZoneChange(mut entry) =
        ProposedEvent::zone_change_to_battlefield_under_controller(card, me)
    else {
        unreachable!("a card enters by a zone change");
    };
    entry.battlefield_manifested_v1 = true;
    event::propose_and_commit(state, ProposedEvent::ZoneChange(entry));
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    card
}

/// Oko, Thief of Crowns makes an Elk of `me`'s `permanent`.
fn make_elk(state: &mut GameState, me: PlayerId, permanent: ObjectId) {
    let oko = put(state, me, "Oko, Thief of Crowns", Zone::Battlefield);
    let mut ctx = ExecCtx::no_targets(oko, me);
    let target = Target::Object(permanent);
    ctx.targets.push(target);
    ctx.target_contracts
        .push(StackTargetContractV4::capture(state, target));
    crate::eternal_e5a_v1::execute(&crate::eternal_e5a_v1::E5aOpV1::OkoElkV1, &ctx, state);
    assert!(!object_has_type(state, permanent, CardType::Land));
}

/// A Mountain, Dryad Arbor and the land side of Shatterskull Smashing are
/// lands. Dryad Arbor as Oko's Elk or under Swift Reconfiguration and a
/// face-down card are not.
#[test]
fn issue1738_all_five_checks_agree_on_what_a_land_is() {
    let boards = SEATS.map(|me| ["Forest", "Lightning Bolt"].map(|hidden| (me, hidden)));
    for (me, hidden) in boards.into_iter().flatten() {
        let mut state = main_phase(me);
        let raze = put(&mut state, me, "Raze", Zone::Hand);
        let mountain = put(&mut state, me, "Mountain", Zone::Battlefield);
        let pass = put(&mut state, me, "Shatterskull Smashing", Zone::Battlefield);
        state.objects.get_mut(pass).v4.face_index = 1;
        let dryad = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
        let elk = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
        make_elk(&mut state, me, elk);
        let arbor = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
        let swift = put(&mut state, me, "Swift Reconfiguration", Zone::Battlefield);
        let host = ObjectLinkV4 {
            object: arbor,
            zone_change_count: state.objects.get(arbor).zone_change_count,
        };
        state.objects.get_mut(swift).v4.attached_to = Some(host);
        state.objects.get_mut(arbor).attachments.push(swift);
        let hidden_card = face_down(&mut state, me, hidden);
        let lands = [mountain, pass, dryad];

        let label = format!("{me:?}, {hidden}");
        assert_eq!(sacrificeable_lands(me, &state, &[]), lands, "{label}");
        assert_eq!(count_controlled_lands(me, &state), 3, "{label}");
        assert_eq!(
            sacrificeable_controlled_permanents(me, PermanentFilter::Land, &state, &[]),
            lands,
            "{label}"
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
        begin_cast(&mut casting, me, raze);
        let mut pending = casting.engine.pending_cast.clone().unwrap();
        pending.cast_mode = Some(CastMode::Alternative);
        for (permanent, name) in [
            (mountain, "Mountain"),
            (pass, "Shatterskull Smashing"),
            (dryad, "Dryad Arbor"),
            (elk, "an Elk"),
            (arbor, "a Vehicle"),
            (hidden_card, "face down"),
        ] {
            let land = lands.contains(&permanent);
            let label = format!("{label}, {name}");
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
                    validate_cost_component_choices_v1(&state, me, raze, &[cost], &[permanent]);
                assert_eq!(checked.is_some(), land, "{label}");
            }
            pending.sacrifice_chosen = vec![permanent];
            let checked = validate_single_cast_object_prefix(&casting, &pending, &def);
            assert_eq!(checked.is_ok(), land, "{label}: {checked:?}");
        }
    }
}

/// The cards here that let `me` cast an exiled Crop Rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caster {
    /// Amped Raptor asks whether to pay energy for the cast.
    Raptor,
    /// Boarding Party's cascade asks whether to cast.
    Party,
    /// Crabomination asks which of the exiled cards to cast.
    Crab,
}

struct Offer {
    /// `me`'s two Mountains. Their only other permanents are `hidden`, a
    /// face-down Forest, and the caster.
    lands: [ObjectId; 2],
    hidden: ObjectId,
    crop: ObjectId,
}

/// Answers `state`'s decisions with `answer` until it returns `None`.
fn drive_until(
    state: &mut GameState,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..50 {
        let decision = advance_until_decision(state);
        let Some(action) = answer(state, &decision) else {
            return;
        };
        act(state, action).unwrap();
    }
    panic!("the wanted decision never came");
}

/// The game at `caster`'s first question about Crop Rotation.
fn crop_rotation_offer(me: PlayerId, caster: Caster) -> (GameState, Offer) {
    let mut state = main_phase(me);
    let hidden = face_down(&mut state, me, "Forest");
    let lands = [(); 2].map(|()| put(&mut state, me, "Mountain", Zone::Battlefield));
    let them = me.opponent();
    let owner = if caster == Caster::Crab { them } else { me };
    let crop = put(&mut state, owner, "Crop Rotation", Zone::Library);
    for player in [me, me, them, them] {
        put(&mut state, player, "Island", Zone::Library);
    }
    let bolt = put(&mut state, them, "Lightning Bolt", Zone::Graveyard);
    let (name, generic) = match caster {
        Caster::Raptor => ("Amped Raptor", 1),
        Caster::Party => ("Boarding Party", 5),
        Caster::Crab => ("Crabomination", 0),
    };
    let card = put(&mut state, me, name, Zone::Hand);
    if caster == Caster::Crab {
        let entry = ProposedEvent::zone_change(card, Zone::Battlefield);
        event::propose_and_commit(&mut state, entry);
    } else {
        let pool = &mut state.players[me.index()].mana_pool;
        pool[ManaColor::R.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = generic;
        advance_until_decision(&mut state);
        act(&mut state, Action::CastSpell(card)).unwrap();
    }
    drive_until(&mut state, |_, decision| match decision {
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(them))),
        Decision::ChooseEffectOption { player, .. } if caster != Caster::Crab => {
            assert_eq!(*player, me);
            None
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } if caster == Caster::Crab => {
            assert_eq!(*player, me);
            assert_eq!(*legal_targets, [crop, bolt].map(Target::Object));
            None
        }
        other => panic!("{me:?}, {caster:?}: unexpected choice: {other:?}"),
    });
    let offer = Offer {
        lands,
        hidden,
        crop,
    };
    (state, offer)
}

/// `state` after its first `gone` Mountains left the battlefield, saved and
/// loaded again. Without a Mountain it is a save of an older game, which let
/// the face-down Forest pay.
fn without_lands(state: &GameState, offer: &Offer, gone: usize) -> GameState {
    let mut state = state.clone();
    for land in &offer.lands[..gone] {
        let leave = ProposedEvent::zone_change(*land, Zone::Graveyard);
        event::propose_and_commit(&mut state, leave);
    }
    serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap()
}

/// An older game offered Crop Rotation when a face-down Forest was the only
/// "land". Its save stops at every question on the way to the cast: no answer
/// is taken, no energy is paid and nothing is sacrificed. With a Mountain the
/// same save goes on and the Mountain is sacrificed.
#[test]
fn issue1738_an_older_offer_to_cast_stops_before_anything_is_paid() {
    let casters = [Caster::Raptor, Caster::Party, Caster::Crab];
    for (me, caster) in SEATS.into_iter().flat_map(|me| casters.map(|c| (me, c))) {
        let (offered, offer) = crop_rotation_offer(me, caster);
        let pick = Action::ChooseEffectTarget(Target::Object(offer.crop));
        let mut stages = vec![("offered", offered.clone(), true)];
        if caster != Caster::Crab {
            // Between the answer and the payment no question is open.
            let mut answered = offered;
            act(&mut answered, Action::ChooseEffectOption(0)).unwrap();
            stages.push(("answered", answered.clone(), false));
            let decision = advance_until_decision(&mut answered);
            assert!(
                matches!(decision, Decision::ChooseEffectTargets { .. }),
                "{me:?}, {caster:?}: {decision:?}"
            );
            stages.push(("which card", answered, true));
        }
        for (stage, state, asks) in stages {
            let label = format!("{me:?}, {caster:?}, {stage}");

            let mut older = without_lands(&state, &offer, 2);
            let paid = energy(&older, me);
            assert_eq!(
                paid,
                match (caster, stage) {
                    (Caster::Raptor, "which card") => 1,
                    (Caster::Raptor, _) => 2,
                    _ => 0,
                },
                "{label}"
            );
            if asks {
                let before = serde_json::to_vec(&older).unwrap();
                for answer in [
                    Action::ChooseEffectOption(0),
                    Action::ChooseEffectOption(1),
                    pick.clone(),
                    Action::FinishEffectSelection,
                ] {
                    let refused = act(&mut older, answer.clone()).is_err();
                    assert!(refused, "{label}: {answer:?}");
                    let after = serde_json::to_vec(&older).unwrap();
                    assert!(before == after, "{label}: the refusal changed it");
                }
            }
            let decision = advance_until_decision(&mut older);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            assert_eq!(energy(&older, me), paid, "{label}");
            assert_eq!(older.objects.get(offer.crop).zone, Zone::Exile, "{label}");
            let zone = older.objects.get(offer.hidden).zone;
            assert_eq!(zone, Zone::Battlefield, "{label}");

            let mut control = without_lands(&state, &offer, 1);
            let mountain = offer.lands[1];
            drive_until(&mut control, |state, decision| match decision {
                _ if state.objects.get(mountain).zone == Zone::Graveyard => None,
                Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
                Decision::ChooseEffectTargets { .. } => Some(pick.clone()),
                other => panic!("{label}: unexpected choice: {other:?}"),
            });
            let zone = control.objects.get(offer.crop).zone;
            assert_ne!(zone, Zone::Exile, "{label}: it was cast");
            let zone = control.objects.get(offer.hidden).zone;
            assert_eq!(zone, Zone::Battlefield, "{label}");
        }
    }
}
