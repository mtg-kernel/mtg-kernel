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
/// face-down card are not. Without the Aura, Dryad Arbor is a land again.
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

        let mut state = reload(&state);
        assert_eq!(
            sacrificeable_lands(me, &state, &[]),
            lands,
            "{label}, saved"
        );
        let leave = ProposedEvent::zone_change(swift, Zone::Graveyard);
        event::propose_and_commit(&mut state, leave);
        let lands = [mountain, pass, dryad, arbor];
        assert_eq!(
            sacrificeable_lands(me, &state, &[]),
            lands,
            "{label}, freed"
        );
    }
}

/// The cards here that let `me` cast Crop Rotation while they resolve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caster {
    /// Amped Raptor asks whether to pay energy for the cast.
    Raptor,
    /// Boarding Party's cascade asks whether to cast.
    Party,
    /// Crabomination asks which of the exiled cards to cast.
    Crab,
    /// Beseech the Mirror finds the card and asks whether to cast it.
    Beseech,
    /// Suspend exiled the card. As its last time counter is removed, the game
    /// asks whether to cast it.
    Suspend,
}

const CASTERS: [Caster; 5] = [
    Caster::Raptor,
    Caster::Party,
    Caster::Crab,
    Caster::Beseech,
    Caster::Suspend,
];

/// A save on the way to casting Crop Rotation.
struct Save {
    at: &'static str,
    state: GameState,
    /// Whether a question is open.
    asks: bool,
}

struct Offer {
    /// `me`'s two face-down Forests.
    hidden: [ObjectId; 2],
    /// The two permanents that the game takes for lands.
    lands: [ObjectId; 2],
    crop: ObjectId,
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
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

/// Plays `caster` up to the sacrifice for Crop Rotation and saves at every
/// step. An `older` game took the face-down Forests for lands, and `me` has no
/// other land. To play as it did, they lie face up until the save. In today's
/// game `me` also has two Mountains.
fn crop_rotation_saves(me: PlayerId, caster: Caster, older: bool) -> (Vec<Save>, Offer) {
    let them = me.opponent();
    // Suspend's counter goes at the start of `me`'s next turn.
    let mut state = main_phase(if caster == Caster::Suspend { them } else { me });
    let hidden = [(); 2].map(|()| face_down(&mut state, me, "Forest"));
    let faces = hidden.map(|card| state.objects.get(card).v4.face_down_v1);
    let lands = if older {
        for card in hidden {
            state.objects.get_mut(card).v4.face_down_v1 = None;
        }
        hidden
    } else {
        [(); 2].map(|()| put(&mut state, me, "Mountain", Zone::Battlefield))
    };
    let key = put(&mut state, me, "Voltaic Key", Zone::Battlefield);
    let owner = if caster == Caster::Crab { them } else { me };
    let crop = put(&mut state, owner, CROP, Zone::Library);
    for player in [me, me, them, them] {
        put(&mut state, player, "Island", Zone::Library);
    }
    let bolt = put(&mut state, them, BOLT, Zone::Graveyard);
    let (name, mana) = match caster {
        Caster::Raptor => ("Amped Raptor", [(ManaColor::R, 1), (ManaColor::C, 1)]),
        Caster::Party => ("Boarding Party", [(ManaColor::R, 1), (ManaColor::C, 5)]),
        Caster::Crab => ("Crabomination", [(ManaColor::B, 0), (ManaColor::C, 0)]),
        Caster::Beseech => ("Beseech the Mirror", [(ManaColor::B, 3), (ManaColor::C, 1)]),
        Caster::Suspend => ("Suspend", [(ManaColor::U, 0), (ManaColor::C, 0)]),
    };
    let card = put(&mut state, me, name, Zone::Hand);
    if caster == Caster::Crab {
        let entry = ProposedEvent::zone_change(card, Zone::Battlefield);
        event::propose_and_commit(&mut state, entry);
    } else if caster == Caster::Suspend {
        let exile = ProposedEvent::zone_change(crop, Zone::Exile);
        event::propose_and_commit(&mut state, exile);
        crate::eternal_legacy_e7a_v1::add_suspended(&mut state, crop, 1);
    } else {
        for (color, amount) in mana {
            state.players[me.index()].mana_pool[color.pool_index()] = amount;
        }
        advance_until_decision(&mut state);
        act(&mut state, Action::CastSpell(card)).unwrap();
    }

    let mut saves = Vec::new();
    let mut save = |at, state: &GameState, asks| {
        let mut state = state.clone();
        for (card, face) in hidden.into_iter().zip(faces) {
            state.objects.get_mut(card).v4.face_down_v1 = face;
        }
        let state = reload(&state);
        saves.push(Save { at, state, asks });
    };
    drive_until(&mut state, |state, decision| match decision {
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(them))),
        // The bargain.
        Decision::ChooseEffectOption { source, .. } if caster == Caster::Beseech => {
            assert_eq!(*source, card);
            Some(Action::ChooseEffectOption(1))
        }
        Decision::ChooseCostTargets { .. } if caster == Caster::Beseech => {
            Some(Action::ChooseCostTarget(key))
        }
        Decision::ChooseEffectTargets { .. } if state.objects.get(crop).zone == Zone::Library => {
            assert_eq!(caster, Caster::Beseech);
            Some(Action::ChooseEffectTarget(Target::Object(crop)))
        }
        Decision::ChooseEffectOption { player, .. } => {
            assert_eq!(*player, me);
            None
        }
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(*player, me);
            let cards = [crop, bolt].map(Target::Object);
            let count = if caster == Caster::Crab { 2 } else { 1 };
            assert_eq!(*legal_targets, cards[..count]);
            None
        }
        other => panic!("{me:?}, {caster:?}: unexpected choice: {other:?}"),
    });
    save("offered", &state, true);
    if matches!(caster, Caster::Raptor | Caster::Party | Caster::Suspend) {
        act(&mut state, Action::ChooseEffectOption(0)).unwrap();
        save("answered", &state, false);
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::ChooseEffectTargets { .. }),
            "{me:?}, {caster:?}: {decision:?}"
        );
        save("which card", &state, true);
    }
    let pick = Action::ChooseEffectTarget(Target::Object(crop));
    act(&mut state, pick).unwrap();
    save("picked", &state, false);
    match advance_until_decision(&mut state) {
        Decision::ChooseCostTargets { candidates, .. } => assert_eq!(candidates, lands),
        other => panic!("{me:?}, {caster:?}: unexpected choice: {other:?}"),
    }
    save("which land", &state, true);
    let offer = Offer {
        hidden,
        lands,
        crop,
    };
    (saves, offer)
}

/// Checks that the open question takes none of `picks` and no other answer,
/// and that nothing changes.
fn refuses(state: &mut GameState, picks: &[Action], label: &str) {
    let before = serde_json::to_vec(state).unwrap();
    let others = [
        Action::ChooseEffectOption(0),
        Action::ChooseEffectOption(1),
        Action::FinishEffectSelection,
    ];
    for answer in picks.iter().chain(&others) {
        let refused = act(state, answer.clone()).is_err();
        assert!(refused, "{label}: {answer:?}");
        let after = serde_json::to_vec(state).unwrap();
        assert!(before == after, "{label}: the refusal changed it");
    }
}

/// An older game let face-down Forests pay for Crop Rotation. Its save stops
/// at every step on the way to the cast: no answer is taken, no more energy is
/// paid, nothing is sacrificed or taken back, and the answers already given
/// stay in the game. With two Mountains each save goes on, and the chosen
/// Mountain is sacrificed.
#[test]
fn issue1738_an_older_offer_to_cast_stops_before_anything_is_paid() {
    for (me, caster) in SEATS.into_iter().flat_map(|me| CASTERS.map(|c| (me, c))) {
        let (saves, offer) = crop_rotation_saves(me, caster, true);
        for Save {
            at,
            mut state,
            asks,
        } in saves
        {
            let label = format!("{me:?}, {caster:?}, {at}");
            let paid = energy(&state, me);
            let expected = match (caster, at) {
                (Caster::Raptor, "offered" | "answered") => 2,
                (Caster::Raptor, _) => 1,
                _ => 0,
            };
            assert_eq!(paid, expected, "{label}");
            let zone = state.objects.get(offer.crop).zone;
            let expected = match (caster, at) {
                (_, "which land") => Zone::Stack,
                (Caster::Beseech, _) => Zone::Hand,
                _ => Zone::Exile,
            };
            assert_eq!(zone, expected, "{label}");
            if asks {
                let card = Action::ChooseEffectTarget(Target::Object(offer.crop));
                let [first, second] = offer.hidden.map(Action::ChooseCostTarget);
                refuses(&mut state, &[card, first, second], &label);
            }
            let waiting = state.engine.pending_effect.clone();
            let casting = state.engine.pending_cast.clone();
            assert!(waiting.is_some() || casting.is_some(), "{label}");
            let decision = advance_until_decision(&mut state);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            assert_eq!(state.engine.pending_effect, waiting, "{label}");
            assert_eq!(state.engine.pending_cast, casting, "{label}");
            assert_eq!(energy(&state, me), paid, "{label}");
            assert_eq!(state.objects.get(offer.crop).zone, zone, "{label}");
            for card in offer.hidden {
                let zone = state.objects.get(card).zone;
                assert_eq!(zone, Zone::Battlefield, "{label}");
            }
        }

        let (saves, offer) = crop_rotation_saves(me, caster, false);
        for Save { at, mut state, .. } in saves {
            let label = format!("{me:?}, {caster:?}, {at}, with Mountains");
            let [kept, paid] = offer.lands;
            drive_until(&mut state, |state, decision| match decision {
                _ if state.objects.get(paid).zone == Zone::Graveyard => None,
                Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
                Decision::ChooseEffectTargets { .. } => {
                    Some(Action::ChooseEffectTarget(Target::Object(offer.crop)))
                }
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert_eq!(*candidates, offer.lands, "{label}");
                    Some(Action::ChooseCostTarget(paid))
                }
                other => panic!("{label}: unexpected choice: {other:?}"),
            });
            for card in offer.hidden.into_iter().chain([kept]) {
                let zone = state.objects.get(card).zone;
                assert_eq!(zone, Zone::Battlefield, "{label}");
            }
        }
    }
}

/// `me` announces Crop Rotation from `from` and is asked for the land. Reckless
/// Impulse has put it into exile together with a Mountain. As above, an
/// `older` game took the two face-down Forests for lands, and in today's game
/// `me` has two Mountains. Returns the save, the lands on offer and Crop
/// Rotation.
fn announced_crop_rotation(
    me: PlayerId,
    from: Zone,
    older: bool,
) -> (GameState, [ObjectId; 2], ObjectId) {
    let mut state = main_phase(me);
    let hidden = [(); 2].map(|()| face_down(&mut state, me, "Forest"));
    let faces = hidden.map(|card| state.objects.get(card).v4.face_down_v1);
    let lands = if older {
        for card in hidden {
            state.objects.get_mut(card).v4.face_down_v1 = None;
        }
        hidden
    } else {
        [(); 2].map(|()| put(&mut state, me, "Mountain", Zone::Battlefield))
    };
    let crop = if from == Zone::Hand {
        put(&mut state, me, CROP, Zone::Hand)
    } else {
        let crop = put(&mut state, me, CROP, Zone::Library);
        put(&mut state, me, "Mountain", Zone::Library);
        let impulse = put(&mut state, me, "Reckless Impulse", Zone::Hand);
        let pool = &mut state.players[me.index()].mana_pool;
        pool[ManaColor::R.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = 1;
        advance_until_decision(&mut state);
        act(&mut state, Action::CastSpell(impulse)).unwrap();
        drive_until(&mut state, |state, decision| match decision {
            Decision::CastSpellOrPass { .. } => (!state.stack.is_empty()).then_some(Action::Pass),
            other => panic!("{me:?}: unexpected choice: {other:?}"),
        });
        crop
    };
    assert_eq!(state.objects.get(crop).zone, from);
    state.players[me.index()].mana_pool[ManaColor::G.pool_index()] = 1;
    advance_until_decision(&mut state);
    act(&mut state, Action::CastSpell(crop)).unwrap();
    match advance_until_decision(&mut state) {
        Decision::ChooseCostTargets { candidates, .. } => assert_eq!(candidates, lands),
        other => panic!("{me:?}, {from:?}: unexpected choice: {other:?}"),
    }
    for (card, face) in hidden.into_iter().zip(faces) {
        state.objects.get_mut(card).v4.face_down_v1 = face;
    }
    (reload(&state), lands, crop)
}

/// An older save can also ask for the land of an ordinary Crop Rotation, for
/// which nothing is paid yet. Without a land the announcement can't go on.
/// From the hand it is taken back, and the card can be cast later. Taken back
/// into exile, the card would be a new object without Reckless Impulse's
/// permission, so that save stops and the permission is still there.
#[test]
fn issue1738_an_older_announcement_keeps_the_permission_to_cast() {
    for (me, from) in SEATS
        .into_iter()
        .flat_map(|me| [Zone::Hand, Zone::Exile].map(|z| (me, z)))
    {
        let label = format!("{me:?}, {from:?}");
        let (mut state, hidden, crop) = announced_crop_rotation(me, from, true);
        let casting = state.engine.pending_cast.clone();
        let permissions = state.engine.exile_play_permissions.clone();
        assert_eq!(permissions.is_empty(), from == Zone::Hand, "{label}");
        let decision = advance_until_decision(&mut state);
        if from == Zone::Hand {
            assert!(
                matches!(&decision, Decision::CastSpellOrPass { player, castable_spells, .. }
                    if *player == me && !castable_spells.contains(&crop)),
                "{label}: {decision:?}"
            );
            assert_eq!(state.objects.get(crop).zone, Zone::Hand, "{label}");
        } else {
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            assert_eq!(state.engine.pending_cast, casting, "{label}");
            assert_eq!(state.engine.exile_play_permissions, permissions, "{label}");
            assert_eq!(state.objects.get(crop).zone, Zone::Stack, "{label}");
        }
        let green = state.players[me.index()].mana_pool[ManaColor::G.pool_index()];
        assert_eq!(green, 1, "{label}");
        for card in hidden {
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{label}");
        }

        let (mut state, [kept, paid], crop) = announced_crop_rotation(me, from, false);
        advance_until_decision(&mut state);
        act(&mut state, Action::ChooseCostTarget(paid)).unwrap();
        let decision = advance_until_decision(&mut state);
        let halted = matches!(decision, Decision::Halted { .. });
        assert!(!halted, "{label}: {decision:?}");
        let zones = [crop, kept, paid].map(|card| state.objects.get(card).zone);
        let expected = [Zone::Stack, Zone::Battlefield, Zone::Graveyard];
        assert_eq!(zones, expected, "{label}");
    }
}

const CROP: &str = "Crop Rotation";
const BOLT: &str = "Lightning Bolt";
const CRYPT: &str = "Tormod's Crypt";
/// The front is a sorcery and the back is a land. An older game didn't count
/// the back as one.
const LAND_SIDE: &str = "Shatterskull Smashing";

type Names = &'static [&'static str];

/// The cards around Crabomination's question to its controller.
#[derive(Clone, Copy, Debug)]
struct Board {
    /// Its controller's other permanents.
    mine: Names,
    /// The opponent's cards, the library from the top.
    library: Names,
    graveyard: Names,
    hand: Names,
}

/// Puts `name` onto `me`'s battlefield, `LAND_SIDE` with its land up.
fn permanent(state: &mut GameState, me: PlayerId, name: &str) -> ObjectId {
    let card = put(state, me, name, Zone::Battlefield);
    if name == LAND_SIDE {
        state.objects.get_mut(card).v4.face_index = 1;
    }
    card
}

fn card_names(state: &GameState, cards: &[ObjectId]) -> Vec<&'static str> {
    let name = |card| card_def::CARD_DEFS[usize::from(state.objects.get(card).card_def)].name;
    cards.iter().copied().map(name).collect()
}

/// The cards among `targets`.
fn cards_of(targets: &[Target]) -> Vec<ObjectId> {
    let card = |target: &Target| match target {
        Target::Object(card) => *card,
        other => panic!("not a card: {other:?}"),
    };
    targets.iter().map(card).collect()
}

/// The game at Crabomination's question to `me`, and the cards on offer. With
/// Tormod's Crypt `me` first exiles the opponent's graveyard in response.
fn crabomination_asks(me: PlayerId, board: Board) -> (GameState, Vec<ObjectId>) {
    let them = me.opponent();
    let mut state = main_phase(me);
    let mut crypt = None;
    for &name in board.mine {
        let card = permanent(&mut state, me, name);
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
            offered = cards_of(legal_targets);
            None
        }
        other => panic!("{me:?}, {board:?}: unexpected choice: {other:?}"),
    });
    assert!(crypt.is_none(), "{CRYPT} was not used");
    (state, offered)
}

/// The save of an older game at the same question: its list lacks `missing`.
fn older_list(today: &GameState, missing: ObjectId) -> GameState {
    let mut state = today.clone();
    let pending = state.engine.pending_effect.as_mut().unwrap();
    let Some(effect::PendingEffectChoice::SelectTargets {
        purpose: effect::EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.take()
    else {
        panic!("Crabomination asks");
    };
    let mut choice = *choice;
    let kept = |target: &Target| *target != Target::Object(missing);
    choice.candidates.retain(kept);
    choice.bindings.retain(|card| card.object != missing);
    crate::eternal_cards_v1::e3::offer(pending, choice);
    reload(&state)
}

/// Every offered card can be cast, and all of them can be declined.
fn goes_on(asked: &GameState, cards: &[ObjectId], label: &str) {
    for (state, at) in [(reload(asked), "saved"), (asked.clone(), "live")] {
        for picked in cards.iter().map(Some).chain([None]) {
            let label = format!("{label}, {at}, {picked:?}");
            let mut state = state.clone();
            let before = cards.iter().map(|card| state.objects.get(*card).zone);
            let before = before.collect::<Vec<_>>();
            let answer = picked.map_or(Action::FinishEffectSelection, |card| {
                Action::ChooseEffectTarget(Target::Object(*card))
            });
            act(&mut state, answer).unwrap();
            let decision = advance_until_decision(&mut state);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(!halted, "{label}: {decision:?}");
            for (card, before) in cards.iter().zip(before) {
                let zone = state.objects.get(*card).zone;
                let cast = picked == Some(card);
                assert_eq!(zone, if cast { Zone::Stack } else { before }, "{label}");
            }
        }
    }
}

/// The save takes no answer and stops. `cards` stay in exile.
fn stops(state: &mut GameState, cards: &[ObjectId], label: &str) {
    let pick = |card: &ObjectId| Action::ChooseEffectTarget(Target::Object(*card));
    let picks = cards.iter().map(pick).collect::<Vec<_>>();
    refuses(state, &picks, label);
    let decision = advance_until_decision(state);
    let halted = matches!(decision, Decision::Halted { .. });
    assert!(halted, "{label}: {decision:?}");
    for card in cards {
        assert_eq!(state.objects.get(*card).zone, Zone::Exile, "{label}");
    }
}

/// An older game didn't count Shatterskull's land side as a land, so with
/// nothing else to sacrifice Crabomination offered only Lightning Bolt. Its
/// save stops, because Crop Rotation was exiled with it and can be cast now.
/// Today's list with both cards goes on, and so does a list with only
/// Lightning Bolt when there is no land.
#[test]
fn issue1738_an_older_list_without_a_castable_card_stops() {
    let board = |library: Names, graveyard: Names, hand: Names| Board {
        mine: &[LAND_SIDE],
        library,
        graveyard,
        hand,
    };
    let boards = [
        board(&[CROP, "Island"], &[BOLT], &[]),
        board(&[CROP], &[BOLT], &[]),
        board(&["Island", "Island"], &[CROP], &[BOLT]),
        board(&[], &[CROP], &[BOLT]),
    ];
    for (me, board) in SEATS.into_iter().flat_map(|me| boards.map(|b| (me, b))) {
        let label = format!("{me:?}, {board:?}");
        let (today, cards) = crabomination_asks(me, board);
        assert_eq!(card_names(&today, &cards), [CROP, BOLT], "{label}");
        goes_on(&today, &cards, &label);
        stops(&mut older_list(&today, cards[0]), &cards, &label);

        let landless = Board { mine: &[], ..board };
        let label = format!("{me:?}, {landless:?}");
        let (today, cards) = crabomination_asks(me, landless);
        assert_eq!(card_names(&today, &cards), [BOLT], "{label}");
        goes_on(&today, &cards, &label);
    }
}

/// Two games in which the same two cards were exiled last. In one of them
/// Crabomination exiled both, and an older list with only Lightning Bolt
/// stops. In the other one Tormod's Crypt exiled Crop Rotation before, and the
/// same list is right. The log of the open resolution tells them apart, also
/// after a reload.
#[test]
fn issue1738_the_log_shows_which_cards_were_exiled_together() {
    let both = Board {
        mine: &[LAND_SIDE],
        library: &[],
        graveyard: &[CROP],
        hand: &[BOLT],
    };
    let crypt = Board {
        mine: &[LAND_SIDE, CRYPT],
        ..both
    };
    let exiled = |state: &GameState, events: &[CommittedEvent]| {
        let card = |event: &CommittedEvent| match event {
            CommittedEvent::ZoneChange {
                object,
                to: Zone::Exile,
                ..
            } => Some(*object),
            _ => None,
        };
        let cards = events.iter().filter_map(card).collect::<Vec<_>>();
        card_names(state, &cards)
    };
    for me in SEATS {
        let label = format!("{me:?}");
        let (today, cards) = crabomination_asks(me, both);
        let mut older = older_list(&today, cards[0]);
        let (other, one) = crabomination_asks(me, crypt);
        let other = reload(&other);
        assert_eq!(card_names(&other, &one), [BOLT], "{label}");
        for state in [&older, &other] {
            let history = state.engine.event_history.iter().cloned();
            let history = history.collect::<Vec<_>>();
            assert_eq!(exiled(state, &history), [CROP, BOLT], "{label}");
        }
        assert_eq!(exiled(&older, &older.engine.event_log), [CROP, BOLT]);
        assert_eq!(exiled(&other, &other.engine.event_log), [BOLT]);
        stops(&mut older, &cards, &label);
        goes_on(&other, &one, &label);
    }
}

/// `me` plays Witch-Blessed Meadow from the hand and sacrifices it to Zuran
/// Orb, before or after a reload. Witch Enchanter, the other side of the card,
/// is no land, so with it Zuran Orb can't be used.
#[test]
fn issue1738_a_played_land_side_pays_for_zuran_orb() {
    let offered = |state: &mut GameState, orb: ObjectId| match advance_until_decision(state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } => activatable_abilities.contains(&(orb, 0)),
        other => panic!("unexpected choice: {other:?}"),
    };
    for me in SEATS {
        let mut state = main_phase(me);
        let orb = put(&mut state, me, "Zuran Orb", Zone::Battlefield);
        let mut front = state.clone();
        put(&mut front, me, "Witch Enchanter", Zone::Battlefield);
        assert!(!offered(&mut front, orb), "{me:?}: Witch Enchanter");

        let meadow = put(&mut state, me, "Witch Enchanter", Zone::Hand);
        advance_until_decision(&mut state);
        act(&mut state, Action::PlayLand(meadow)).unwrap();
        advance_until_decision(&mut state);
        // Pay 3 life, so that it enters untapped.
        act(&mut state, Action::ChooseEffectOption(1)).unwrap();
        let life = state.players[me.index()].life;
        for (mut state, at) in [(reload(&state), "saved"), (state, "live")] {
            let label = format!("{me:?}, {at}");
            assert!(offered(&mut state, orb), "{label}");
            act(&mut state, Action::ActivateAbility(orb, 0)).unwrap();
            drive_until(&mut state, |state, decision| match decision {
                Decision::CastSpellOrPass { .. } => {
                    (!state.stack.is_empty()).then_some(Action::Pass)
                }
                other => panic!("{label}: unexpected choice: {other:?}"),
            });
            assert_eq!(state.objects.get(meadow).zone, Zone::Graveyard, "{label}");
            assert_eq!(state.players[me.index()].life, life + 2, "{label}");
        }
    }
}

/// Zuran Orb takes the only land without a question. Witch-Blessed Meadow is
/// one, and it is Witch Enchanter in the graveyard. Volrath's Shapeshifter
/// can't have that text yet, so the game stops for good. A Mountain on top of
/// the graveyard gives it no text, and the game goes on.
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
                assert!(active_definition(&state, volrath).is_none(), "{label}");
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

const LAIR: &str = "Mad Wizard's Lair";
const CONQUEROR: &str = "Etali, Primal Conqueror";

/// What `me` controls beside the land of [`free_cast`].
#[derive(Clone, Copy, Debug)]
enum Beside {
    Nothing,
    /// This card lies face down.
    FaceDown(&'static str),
    /// Dryad Arbor is Oko's Elk and no land.
    Elk,
    /// A Forest was put face down, but it lies face up until the question.
    OlderForest,
}

/// Lets the trigger of `name` resolve for `me`, who controls `land` and what is
/// `beside` it, with Crop Rotation and `other` among its cards. Returns the game
/// at the question which card to cast, or after the trigger if nobody is asked,
/// with the two cards, the land and the cards on offer. With `saved` the game is
/// loaded from a save at every decision.
fn free_cast(
    name: &str,
    me: PlayerId,
    land: &str,
    beside: Beside,
    other: &str,
    saved: bool,
) -> (GameState, [ObjectId; 3], Option<Vec<ObjectId>>) {
    let label = format!("{name}, {me:?}, {land}, {beside:?}, {other}, saved: {saved}");
    let mut state = main_phase(me);
    let land = permanent(&mut state, me, land);
    match beside {
        Beside::Nothing => {}
        Beside::FaceDown(card) => {
            face_down(&mut state, me, card);
        }
        Beside::Elk => {
            let arbor = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
            make_elk(&mut state, me, arbor);
        }
        Beside::OlderForest => {
            let card = face_down(&mut state, me, "Forest");
            state.objects.get_mut(card).v4.face_down_v1 = None;
        }
    }
    let crop = put(&mut state, me, CROP, Zone::Library);
    let (owner, source) = if name == LAIR {
        // The last room but one of the Dungeon of the Mad Mage.
        let marker = &mut state.players[me.index()].dungeon;
        marker.dungeon_id = Some(3);
        marker.room_id = Some(8);
        (me, "Acererak the Archlich")
    } else {
        (me.opponent(), name)
    };
    let other = put(&mut state, owner, other, Zone::Library);
    put(&mut state, me, "Island", Zone::Library);
    let source = put(&mut state, me, source, Zone::Hand);
    let entry = ProposedEvent::zone_change(source, Zone::Battlefield);
    event::propose_and_commit(&mut state, entry);
    let cards = [crop, other, land];
    for _ in 0..50 {
        let decision = advance_until_decision(&mut state);
        if saved {
            state = reload(&state);
            assert_eq!(advance_until_decision(&mut state), decision, "{label}");
        }
        match decision {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => {
                return (state, cards, None);
            }
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass).unwrap(),
            Decision::ChooseEffectTargets {
                player,
                legal_targets,
                ..
            } => {
                assert_eq!(player, me, "{label}");
                return (state, cards, Some(cards_of(&legal_targets)));
            }
            other => panic!("{label}: unexpected choice: {other:?}"),
        }
    }
    panic!("{label}: the trigger never finished");
}

/// If the land side of Shatterskull Smashing is the only land, `name` doesn't
/// offer Crop Rotation (a limit, see `needs_a_land_side_to_cast_v1`), and the
/// cards stay in `zone`. Etali offers Stifle alone, because it can target
/// Etali's own ability (#1801), and the game goes on after either answer.
/// Otherwise nobody is asked, and the trigger finishes.
fn crop_rotation_is_not_offered(name: &str, beside: Beside, zone: Zone) {
    for (me, saved) in SEATS
        .into_iter()
        .flat_map(|me| [false, true].map(|saved| (me, saved)))
    {
        for other in ["Stifle", "Island"] {
            let label = format!("{name}, {me:?}, {beside:?}, {other}, saved: {saved}");
            let (state, cards, asked) = free_cast(name, me, LAND_SIDE, beside, other, saved);
            let stifle = (name == CONQUEROR && other == "Stifle").then(|| vec![cards[1]]);
            assert_eq!(asked, stifle, "{label}");
            if let Some(stifle) = stifle {
                goes_on(&state, &stifle, &label);
            }
            let zones = cards.map(|card| state.objects.get(card).zone);
            assert_eq!(zones, [zone, zone, Zone::Battlefield], "{label}");
            let completed = &state.players[me.index()].dungeon.completed_dungeons;
            assert_eq!(completed.len(), usize::from(name == LAIR), "{label}");
        }
    }
}

/// With a Forest Crop Rotation is offered, and the game goes on after either
/// answer.
fn finishes_with_only_a_land_side(name: &str, zone: Zone) {
    crop_rotation_is_not_offered(name, Beside::Nothing, zone);
    for (me, saved) in SEATS
        .into_iter()
        .flat_map(|me| [false, true].map(|saved| (me, saved)))
    {
        let label = format!("{name}, {me:?}, Forest, saved: {saved}");
        let (state, [crop, ..], asked) =
            free_cast(name, me, "Forest", Beside::Nothing, "Island", saved);
        assert_eq!(asked, Some(vec![crop]), "{label}");
        goes_on(&state, &[crop], &label);
    }
}

#[test]
fn issue1738_etali_finishes_with_only_a_land_side() {
    finishes_with_only_a_land_side(CONQUEROR, Zone::Exile);
}

#[test]
fn issue1738_mad_wizards_lair_finishes_with_only_a_land_side() {
    finishes_with_only_a_land_side(LAIR, Zone::Hand);
}

/// A face-down card is no land, whatever it is. If a Forest counted there, the
/// question would show that it is one, and with Stifle the game would stop at
/// Mad Wizard's Lair.
#[test]
fn issue1738_a_face_down_card_beside_a_land_side_changes_no_question() {
    for (name, zone) in [(CONQUEROR, Zone::Exile), (LAIR, Zone::Hand)] {
        for hidden in ["Forest", BOLT] {
            crop_rotation_is_not_offered(name, Beside::FaceDown(hidden), zone);
        }
    }
}

/// The same for a printed land that is an Elk now.
#[test]
fn issue1738_a_land_that_became_an_elk_beside_a_land_side_changes_no_question() {
    for (name, zone) in [(CONQUEROR, Zone::Exile), (LAIR, Zone::Hand)] {
        crop_rotation_is_not_offered(name, Beside::Elk, zone);
    }
}

/// An older game took a face-down Forest for a land here and offered Crop
/// Rotation. Its save stops with `reason` before an answer counts, also beside a
/// land side, and the cards stay in `zone`. With a Mountain it goes on.
fn an_older_question_stops(name: &str, zone: Zone, reason: &str) {
    for me in SEATS {
        let face = {
            let mut state = main_phase(me);
            let card = face_down(&mut state, me, "Forest");
            state.objects.get(card).v4.face_down_v1
        };
        // Voltaic Key is no land.
        for other in ["Voltaic Key", LAND_SIDE, "Mountain"] {
            let label = format!("{name}, {me:?}, {other}");
            let (mut state, cards, asked) =
                free_cast(name, me, other, Beside::OlderForest, "Island", false);
            let crop = cards[0];
            assert_eq!(asked, Some(vec![crop]), "{label}");
            for card in state.players[me.index()].battlefield.clone() {
                if card_names(&state, &[card]) == ["Forest"] {
                    state.objects.get_mut(card).v4.face_down_v1 = face;
                }
            }
            let mut state = reload(&state);
            let checked = effect::validate_pending_effect_choice(&state);
            if other == "Mountain" {
                assert_eq!(checked, Ok(()), "{label}");
                goes_on(&state, &[crop], &label);
                continue;
            }
            assert_eq!(checked, Err(reason.to_string()), "{label}");
            let pick = Action::ChooseEffectTarget(Target::Object(crop));
            refuses(&mut state, &[pick], &label);
            let decision = advance_until_decision(&mut state);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            let zones = cards.map(|card| state.objects.get(card).zone);
            assert_eq!(zones, [zone, zone, Zone::Battlefield], "{label}");
        }
    }
}

#[test]
fn issue1738_an_older_question_of_etali_stops() {
    let reason = "exile batch cast choices is not an exact bound-object permutation";
    an_older_question_stops(CONQUEROR, Zone::Exile, reason);
}

#[test]
fn issue1738_an_older_question_of_mad_wizards_lair_stops() {
    let reason = "Mad Wizard cast menu differs from its actual draws";
    an_older_question_stops(LAIR, Zone::Hand, reason);
}
