//! Shared resolution and privacy checks for Merchant Scroll and Eye of Ugin.

use super::*;
use mtg_kernel::rl::{
    observe_v2, PendingEffectChoiceSemanticV4, PlayerSeatV1, TargetRefV1, TargetSelectionPurposeV4,
};
use mtg_kernel::surface_v2::HarnessSurfaceV2;

const LATTICE: &str = "Mycosynth Lattice";
const PAINTER: &str = "Painter's Servant";
// Each possible two-card match is in reverse name order in the library.
const CARDS: [&str; 6] = [
    "Wild Mongrel",
    "Lightning Bolt",
    "Island",
    "Ponder",
    "Reality Smasher",
    "Counterspell",
];

pub(crate) struct Matches {
    pub printed: &'static [&'static str],
    pub colorless: &'static [&'static str],
    pub blue: &'static [&'static str],
}

pub(crate) fn check(start: fn(&mut GameState, PlayerId) -> ObjectId, matches: Matches) {
    let Matches {
        printed,
        colorless,
        blue,
    } = matches;
    let lattice_first = &[LATTICE, PAINTER][..];
    let painter_first = &[PAINTER, LATTICE][..];
    for player in [P0, P1] {
        for (entries, remove, names) in [
            (&[][..], None, printed),
            (&[LATTICE][..], None, colorless),
            (&[PAINTER][..], None, blue),
            (painter_first, None, colorless),
            (lattice_first, None, blue),
            (&[LATTICE][..], Some(LATTICE), printed),
            (&[PAINTER][..], Some(PAINTER), printed),
            (painter_first, Some(LATTICE), blue),
            (painter_first, Some(PAINTER), colorless),
            (lattice_first, Some(LATTICE), blue),
            (lattice_first, Some(PAINTER), colorless),
        ] {
            let mut state = game(&CARDS);
            if player == P1 {
                opponents_main_phase(&mut state);
            }
            let libraries = state.players.each_ref().map(|seat| seat.library.clone());
            let expected: Vec<_> = names
                .iter()
                .map(|name| {
                    libraries[player.index()][CARDS.iter().position(|card| card == name).unwrap()]
                })
                .collect();
            // Neither player's unrelated hand card should be revealed.
            for seat in [P0, P1] {
                put(&mut state, seat, "Island", Zone::Hand);
            }
            let opponent = player.opponent();
            let response = enter_sources(&mut state, player, entries, remove).map(|target| {
                let fire = put(&mut state, opponent, "Cast into the Fire", Zone::Hand);
                pool(&mut state, opponent, &[ManaColor::R], 1);
                (fire, target)
            });
            let source = start(&mut state, player);
            assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].source, source);
            assert_eq!(state.stack[0].controller, player);
            if let Some((fire, target)) = response {
                exile_in_response(&mut state, fire, target);
            }
            let prompt = settle(&mut state).expect("private search even with no matches");
            if let Some((_, target)) = response {
                assert_eq!(zone(&state, target), Zone::Exile);
            }
            assert_eq!(
                state.players.each_ref().map(|seat| seat.library.clone()),
                libraries
            );
            assert_eq!(
                prompt,
                Decision::ChooseEffectTargets {
                    player,
                    source,
                    selected_count: 0,
                    min_targets: 0,
                    max_targets: 1,
                    legal_targets: expected.iter().copied().map(Target::Object).collect(),
                    can_finish: true,
                },
                "{player:?}, entry order {entries:?}, removed {remove:?}"
            );
            check_answers(&state, player, &expected, &prompt);
        }
    }
}

fn enter_sources(
    state: &mut GameState,
    player: PlayerId,
    entries: &[&str],
    remove: Option<&str>,
) -> Option<ObjectId> {
    let mut previous = None;
    let mut target = None;
    for &name in entries {
        let owner = if name == PAINTER {
            player.opponent()
        } else {
            player
        };
        let permanent = put(state, owner, name, Zone::Hand);
        event::propose_and_commit(
            state,
            ProposedEvent::zone_change(permanent, Zone::Battlefield),
        );
        if name == PAINTER {
            act(state, Action::ChooseEffectOption(1)); // Blue in WUBRG order.
            assert_eq!(
                state.objects.get(permanent).v4.chosen_color,
                Some(ManaColor::U)
            );
        }
        settled(state);
        assert_eq!(zone(state, permanent), Zone::Battlefield);
        let timestamp = state.objects.get(permanent).v4.layer_timestamp;
        assert!(
            timestamp > previous,
            "expected a fresh timestamp for {name}"
        );
        previous = timestamp;
        if remove == Some(name) {
            target = Some(permanent);
        }
    }
    assert_eq!(target.is_some(), remove.is_some());
    target
}

fn exile_in_response(state: &mut GameState, fire: ObjectId, target: ObjectId) {
    act(state, Action::Pass);
    cast(state, fire, &[]);
    if matches!(next(state), Decision::ChooseSpellMode { .. }) {
        act(state, Action::ChooseSpellMode(1)); // Exile target artifact.
    }
    choose_target(state, Target::Object(target));
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[1].source, fire);
}

fn check_private_prompt(state: &GameState, player: PlayerId, expected: &[ObjectId]) {
    for viewer in [player, player.opponent()] {
        let view = observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
        assert!(view.known_library_cards.iter().all(Vec::is_empty));
        assert!(view.known_hand_cards.iter().all(Vec::is_empty));
        let Some(PendingEffectChoiceSemanticV4::Targets {
            player: chooser,
            selected_targets,
            legal_targets,
            min_targets: 0,
            max_targets,
            can_finish: true,
            ordered: false,
            purpose: TargetSelectionPurposeV4::SearchResult,
            ..
        }) = view
            .projection
            .engine_context
            .pending_effect
            .and_then(|effect| effect.choice)
        else {
            panic!("missing private search for {viewer:?}");
        };
        assert_eq!(chooser, PlayerSeatV1::from(player));
        assert!(selected_targets.is_empty());
        assert_eq!(max_targets, u16::from(viewer == player));
        let visible: Vec<_> = legal_targets
            .iter()
            .map(|target| match target {
                TargetRefV1::Object { object } => {
                    assert_eq!(object.owner, chooser);
                    assert_eq!(object.zone, Zone::Library);
                    ObjectId(object.arena_id)
                }
                other => panic!("expected a card, got {other:?}"),
            })
            .collect();
        assert_eq!(visible, if viewer == player { expected } else { &[] });
    }
}

pub(crate) fn check_answers(
    state: &GameState,
    player: PlayerId,
    expected: &[ObjectId],
    prompt: &Decision,
) {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(&next(&mut restored), prompt);
    check_private_prompt(state, player, expected);
    check_private_prompt(&restored, player, expected);

    let opponent = player.opponent();
    for pick in expected.iter().copied().map(Some).chain([None]) {
        let answer = pick.map_or(Action::FinishEffectSelection, |card| {
            Action::ChooseEffectTarget(Target::Object(card))
        });
        let mut hand = state.players[player.index()].hand.clone();
        hand.extend(pick);
        let mut library = state.players[player.index()].library.clone();
        library.retain(|&card| Some(card) != pick);
        // Check one shuffle of the remaining physical cards, even on a miss.
        let mut rng = *state.legacy_rng().unwrap();
        for i in (1..library.len()).rev() {
            let j = (rng.next_u64() % (i as u64 + 1)) as usize;
            library.swap(i, j);
        }
        let mut direct = state.clone();
        let mut replay = restored.clone();
        for branch in [&mut direct, &mut replay] {
            act(branch, answer.clone());
            settled(branch);
            assert_eq!(branch.players[player.index()].hand, hand);
            assert_eq!(branch.players[player.index()].library, library);
            assert_eq!(branch.legacy_rng(), Some(&rng));
            assert_eq!(
                branch.players[opponent.index()].library,
                state.players[opponent.index()].library
            );
            assert_eq!(
                branch.players[opponent.index()].hand,
                state.players[opponent.index()].hand
            );
            if let Some(card) = pick {
                assert_eq!(zone(branch, card), Zone::Hand);
                assert_eq!(branch.objects.get(card).owner, player);
            }
            let revealed: Vec<_> = branch
                .known_hand_cards(opponent, player)
                .iter()
                .map(|entry| entry.object)
                .collect();
            assert_eq!(revealed, pick.as_slice());
            assert!(branch.known_hand_cards(player, opponent).is_empty());
            for viewer in [player, opponent] {
                assert!(branch.known_library_cards(viewer, player).is_empty());
                assert!(branch.known_library_cards(viewer, opponent).is_empty());
            }
        }
        assert_eq!(direct, replay);
    }
}
