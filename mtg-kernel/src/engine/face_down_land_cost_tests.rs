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

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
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
    reload(&state)
}

/// Checks that the open question takes no answer, `pick` or another, and that
/// nothing changes.
fn refuses(state: &mut GameState, pick: &Action, label: &str) {
    let before = serde_json::to_vec(state).unwrap();
    for answer in [
        Action::ChooseEffectOption(0),
        Action::ChooseEffectOption(1),
        pick.clone(),
        Action::FinishEffectSelection,
    ] {
        let refused = act(state, answer.clone()).is_err();
        assert!(refused, "{label}: {answer:?}");
        let after = serde_json::to_vec(state).unwrap();
        assert!(before == after, "{label}: the refusal changed it");
    }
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
                refuses(&mut older, &pick, &label);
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

const CROP: &str = "Crop Rotation";
const BOLT: &str = "Lightning Bolt";
const CRYPT: &str = "Tormod's Crypt";

type Names = &'static [&'static str];

/// The cards around Crabomination's question to its controller.
#[derive(Clone, Copy, Debug)]
struct Board {
    /// Its controller's permanents besides a face-down Forest.
    mine: Names,
    /// The opponent's cards, the library from the top.
    library: Names,
    graveyard: Names,
    hand: Names,
}

/// The game at Crabomination's question to `me`, and the cards on offer. With
/// Tormod's Crypt `me` first exiles the opponent's graveyard in response.
fn crabomination_asks(me: PlayerId, board: Board) -> (GameState, Vec<ObjectId>) {
    let them = me.opponent();
    let mut state = main_phase(me);
    face_down(&mut state, me, "Forest");
    let mut crypt = None;
    for &name in board.mine {
        let card = put(&mut state, me, name, Zone::Battlefield);
        if name == CRYPT {
            crypt = Some(card);
        }
    }
    for (names, zone) in [
        (board.library, Zone::Library),
        (board.graveyard, Zone::Graveyard),
        (board.hand, Zone::Hand),
    ] {
        for name in names {
            put(&mut state, them, name, zone);
        }
    }
    let crab = put(&mut state, me, "Crabomination", Zone::Hand);
    let entry = ProposedEvent::zone_change(crab, Zone::Battlefield);
    event::propose_and_commit(&mut state, entry);
    let mut offered = Vec::new();
    drive_until(&mut state, |state, decision| match decision {
        Decision::CastSpellOrPass { player, .. } => {
            assert!(!state.stack.is_empty(), "{me:?}, {board:?}: no question");
            match crypt {
                Some(card) if *player == me && state.stack.len() == 1 => {
                    crypt = None;
                    Some(Action::ActivateAbility(card, 0))
                }
                _ => Some(Action::Pass),
            }
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(them))),
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(*player, me);
            offered = legal_targets
                .iter()
                .map(|target| match target {
                    Target::Object(card) => *card,
                    other => panic!("not a card: {other:?}"),
                })
                .collect();
            None
        }
        other => panic!("{me:?}, {board:?}: unexpected choice: {other:?}"),
    });
    assert!(crypt.is_none(), "{CRYPT} was not used");
    (state, offered)
}

fn card_names(state: &GameState, cards: &[ObjectId]) -> Vec<&'static str> {
    let name = |card| card_def::CARD_DEFS[usize::from(state.objects.get(card).card_def)].name;
    cards.iter().copied().map(name).collect()
}

/// `card` is still offered, and picking it casts it.
fn casts(state: &mut GameState, card: ObjectId, label: &str) {
    act(state, Action::ChooseEffectTarget(Target::Object(card))).unwrap();
    let decision = advance_until_decision(state);
    let halted = matches!(decision, Decision::Halted { .. });
    assert!(!halted, "{label}: {decision:?}");
    assert_eq!(state.objects.get(card).zone, Zone::Stack, "{label}");
}

/// An older game didn't count Shatterskull's land side as a land, so with
/// nothing else to sacrifice Crabomination offered only Lightning Bolt and
/// not Crop Rotation. Its save stops where the history shows that Crop
/// Rotation was exiled with it. Where the opponent's library and graveyard are
/// both empty now, Tormod's Crypt may have exiled it before, so the save goes
/// on. Without the land side the list is right and every save goes on.
#[test]
fn issue1738_an_older_list_without_a_castable_card_stops_where_that_shows() {
    let board = |library: Names, graveyard: Names, hand: Names| Board {
        mine: &[],
        library,
        graveyard,
        hand,
    };
    let together = board(&[], &[CROP], &[BOLT]);
    let apart = Board {
        mine: &[CRYPT],
        ..together
    };
    let boards = [
        (board(&[CROP, "Island"], &[BOLT], &[]), true),
        (board(&["Island", "Island"], &[CROP], &[BOLT]), true),
        // One Crop Rotation is still in the graveyard, so one was exiled.
        (board(&[], &[CROP, CROP], &[BOLT]), true),
        (together, false),
        (apart, false),
    ];
    for (me, (board, stops)) in SEATS.into_iter().flat_map(|me| boards.map(|b| (me, b))) {
        let label = format!("{me:?}, {board:?}");
        let (offered, cards) = crabomination_asks(me, board);
        assert_eq!(card_names(&offered, &cards), [BOLT], "{label}");
        casts(&mut reload(&offered), cards[0], &label);

        let mut older = offered;
        let pass = put(&mut older, me, "Shatterskull Smashing", Zone::Battlefield);
        older.objects.get_mut(pass).v4.face_index = 1;
        let mut older = reload(&older);
        if !stops {
            casts(&mut older, cards[0], &label);
            continue;
        }
        let pick = Action::ChooseEffectTarget(Target::Object(cards[0]));
        refuses(&mut older, &pick, &label);
        let decision = advance_until_decision(&mut older);
        let halted = matches!(decision, Decision::Halted { .. });
        assert!(halted, "{label}: {decision:?}");
        assert_eq!(older.objects.get(cards[0]).zone, Zone::Exile, "{label}");
        assert_eq!(older.objects.get(pass).zone, Zone::Battlefield, "{label}");
    }
}

/// Stifle is exiled as well. The game doesn't offer it, although it could
/// target Crabomination's own ability, which is on the stack until it has
/// resolved (608.2n). That is an older fault, and it must not stop the game.
#[test]
fn issue1738_an_exiled_stifle_does_not_stop_the_game() {
    let board = Board {
        mine: &["Mountain"],
        library: &[CROP, "Island"],
        graveyard: &["Stifle"],
        hand: &[BOLT],
    };
    for me in SEATS {
        let (offered, cards) = crabomination_asks(me, board);
        let names = card_names(&offered, &cards);
        assert!(names.starts_with(&[CROP]) && names.ends_with(&[BOLT]));
        for card in cards {
            casts(&mut offered.clone(), card, &format!("{me:?}, live"));
            casts(&mut reload(&offered), card, &format!("{me:?}, saved"));
        }
    }
}

/// Zuran Orb takes the only land without a question. Witch-Blessed Meadow is
/// one, and it is Witch Enchanter in the graveyard. Volrath's Shapeshifter
/// can't have that text yet, so the game stops for good. After a Mountain the
/// text is still that of Birds of Paradise, and the game goes on.
#[test]
fn issue1738_a_sacrificed_land_side_can_stop_volraths_shapeshifter() {
    use crate::full_text_v1::{active_definition, top_creature_text};
    let lands = ["Witch Enchanter", "Mountain"];
    for (me, land) in SEATS.into_iter().flat_map(|me| lands.map(|l| (me, l))) {
        let mut state = main_phase(me);
        let birds = put(&mut state, me, "Birds of Paradise", Zone::Graveyard);
        let volrath = put(&mut state, me, "Volrath's Shapeshifter", Zone::Battlefield);
        let orb = put(&mut state, me, "Zuran Orb", Zone::Battlefield);
        let hidden = face_down(&mut state, me, "Forest");
        let paid = put(&mut state, me, land, Zone::Battlefield);
        let stops = land == "Witch Enchanter";
        state.objects.get_mut(paid).v4.face_index = u8::from(stops);
        let life = state.players[me.index()].life;
        act(&mut state, Action::ActivateAbility(orb, 0)).unwrap();
        for (mut state, at) in [(reload(&state), "saved"), (state, "live")] {
            let label = format!("{me:?}, {land}, {at}");
            let decision = advance_until_decision(&mut state);
            let graveyard = &state.players[me.index()].graveyard;
            assert_eq!(*graveyard, [birds, paid], "{label}");
            let zone = state.objects.get(hidden).zone;
            assert_eq!(zone, Zone::Battlefield, "{label}");
            if !stops {
                let text = active_definition(&state, volrath).unwrap().name;
                assert_eq!(text, "Birds of Paradise", "{label}");
                drive_until(&mut state, |state, decision| match decision {
                    Decision::CastSpellOrPass { .. } => {
                        (!state.stack.is_empty()).then_some(Action::Pass)
                    }
                    other => panic!("{label}: unexpected choice: {other:?}"),
                });
                assert_eq!(state.players[me.index()].life, life + 2, "{label}");
                continue;
            }
            let stop = Decision::Halted {
                mechanic: UnsupportedMechanic::FullTextDonorOutsideSetV1,
                source: volrath,
            };
            assert_eq!(decision, stop, "{label}");
            let host = AbilitySourceContractV4::capture(&state, volrath);
            let text = top_creature_text(&state, host).unwrap();
            assert_eq!(text.donor().object, paid, "{label}");
            assert_eq!(text.definition().name, "Witch Enchanter", "{label}");
            assert_eq!(state.players[me.index()].life, life, "{label}");
            for mut state in [reload(&state), state] {
                let before = state.state_hash();
                assert!(act(&mut state, Action::Pass).is_err(), "{label}");
                assert_eq!(advance_until_decision(&mut state), stop, "{label}");
                assert_eq!(state.state_hash(), before, "{label}");
            }
        }
    }
}
