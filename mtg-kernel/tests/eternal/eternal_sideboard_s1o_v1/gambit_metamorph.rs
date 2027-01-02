//! Stronghold Gambit asks what a Phyrexian Metamorph copies (#1636). The choice comes before the
//! other replacement effects (CR 616.1c), which then see what it would enter as (CR 614.12).

use super::{
    act, cast, cast_gambit, choose_mage_name, deck, gambit_pick, game, next, objects,
    play_observed, pool, priority, put, set, settle, settled, zone, Policy, GAMBIT, P0, P1,
};
use mtg_kernel::card_def::{CardType, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision, UnsupportedMechanic};
use mtg_kernel::eternal_e9b_v1::has_void_counter;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{GameState, Target, Zone};

const METAMORPH: &str = "Phyrexian Metamorph";
/// Another creature with the mana value of Metamorph, so both enter.
const BALOTH: &str = "Ravenous Baloth";
const VOIDWALKER: &str = "Dauthi Voidwalker";

/// Who casts the Gambit, and who has the Metamorph.
const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

fn name(state: &GameState, object: ObjectId) -> &'static str {
    CARD_DEFS[usize::from(state.objects.get(object).card_def)].name
}

/// Where the card is, what it is, and who controls it.
fn outcome(state: &GameState, object: ObjectId) -> (Zone, &'static str, PlayerId) {
    (
        zone(state, object),
        name(state, object),
        state.objects.get(object).controller,
    )
}

fn loaded(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Plays on in the game and in a saved and loaded copy of it. Both must stay equal.
fn both(state: &mut GameState, play: impl Fn(&mut GameState)) {
    let mut other = loaded(state);
    play(&mut other);
    play(state);
    assert_eq!(
        engine::advance_until_decision(&mut other),
        engine::advance_until_decision(state)
    );
    assert_eq!(other.state_hash(), state.state_hash());
}

/// Both players choose their card, `caster` first. `owner` chooses `own`.
fn choose(
    state: &mut GameState,
    caster: PlayerId,
    owner: PlayerId,
    own: ObjectId,
    other: ObjectId,
) {
    for player in [caster, caster.opponent()] {
        let card = if player == owner { own } else { other };
        both(state, |state| {
            gambit_pick(state, player, card);
        });
    }
}

/// `caster` casts Stronghold Gambit. `owner` chooses a Metamorph, the other player a card named
/// `other`.
fn reveal(
    state: &mut GameState,
    caster: PlayerId,
    owner: PlayerId,
    other: &str,
) -> (ObjectId, ObjectId) {
    let metamorph = put(state, owner, METAMORPH, Zone::Hand);
    let other = put(state, owner.opponent(), other, Zone::Hand);
    cast_gambit(state, caster);
    assert!(settle(state).is_some());
    choose(state, caster, owner, metamorph, other);
    (metamorph, other)
}

/// The question what `metamorph` copies: one of `donors`, or nothing.
fn asked(state: &mut GameState, owner: PlayerId, metamorph: ObjectId, donors: &[ObjectId]) {
    let Decision::ChooseEffectTargets {
        player,
        source,
        selected_count,
        legal_targets,
        can_finish,
        ..
    } = next(state)
    else {
        panic!("expected the copy question");
    };
    assert_eq!(
        (player, source, selected_count, can_finish),
        (owner, metamorph, 0, true)
    );
    assert_eq!(set(&legal_targets), objects(donors));
    assert_eq!(zone(state, metamorph), Zone::Hand);
}

fn copy(donor: Option<ObjectId>) -> Action {
    donor.map_or(Action::FinishEffectSelection, |donor| {
        Action::ChooseEffectTarget(Target::Object(donor))
    })
}

fn answer(state: &mut GameState, action: Action) {
    both(state, |state| act(state, action.clone()));
}

/// No question is left. The first step after a load checks the recorded copies.
fn finish(state: &mut GameState) {
    both(state, settled);
    act(&mut loaded(state), Action::Pass);
}

/// The name of the card that stops the game after this answer.
fn stopped_by(state: &mut GameState, answer: Action) -> &'static str {
    act(state, answer);
    loop {
        match engine::advance_until_decision(state) {
            Decision::ChooseEffectTargets {
                selected_count: 1, ..
            } => act(state, Action::FinishEffectSelection),
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                source,
            } => return name(state, source),
            other => panic!("expected a stop, got {other:?}"),
        }
    }
}

fn cast_mage(state: &mut GameState, player: PlayerId) -> ObjectId {
    let mage = put(state, player, "Meddling Mage", Zone::Hand);
    pool(state, player, &[ManaColor::W, ManaColor::U], 0);
    cast(state, mage);
    assert!(settle(state).is_some());
    choose_mage_name(state, player, "Lava Dart");
    settled(state);
    mage
}

/// The owner is asked after both cards are revealed. The Metamorph enters as the chosen
/// permanent, or as itself and dies.
#[test]
fn stronghold_gambit_asks_what_a_metamorph_copies() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let opponent = caster.opponent();
        let thug = put(&mut state, caster, "Golgari Thug", Zone::Battlefield);
        let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
        for player in [P0, P1] {
            put(&mut state, player, "Lightning Bolt", Zone::Hand);
        }
        // This one costs more, so it stays in hand.
        let (metamorph, griselbrand) = reveal(&mut state, caster, owner, "Griselbrand");
        asked(&mut state, owner, metamorph, &[thug, stone]);
        for (player, card) in [(owner, metamorph), (owner.opponent(), griselbrand)] {
            let known: Vec<_> = state
                .known_hand_cards(player.opponent(), player)
                .iter()
                .map(|entry| entry.object)
                .collect();
            assert_eq!(known, [card], "only the chosen card is revealed");
        }

        for (donor, copied) in [
            (Some(thug), "Golgari Thug"),
            (Some(stone), "Mind Stone"),
            (None, METAMORPH),
        ] {
            let mut state = state.clone();
            answer(&mut state, copy(donor));
            finish(&mut state);
            let to = donor.map_or(Zone::Graveyard, |_| Zone::Battlefield);
            assert_eq!(outcome(&state, metamorph), (to, copied, owner));
            assert!(engine::object_has_type(
                &state,
                metamorph,
                CardType::Artifact
            ));
            assert_eq!(zone(&state, griselbrand), Zone::Hand);
        }
    }
}

/// The choice is made before the Metamorph enters (CR 614.12a), so a creature that enters at
/// the same time can't be copied. That creature enters whatever the answer is.
#[test]
fn stronghold_gambit_metamorph_enters_with_another_creature() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let thug = put(&mut state, caster, "Golgari Thug", Zone::Battlefield);
        let (metamorph, baloth) = reveal(&mut state, caster, owner, BALOTH);
        asked(&mut state, owner, metamorph, &[thug]);
        assert_eq!(zone(&state, baloth), Zone::Hand);

        for (donor, copied) in [(Some(thug), "Golgari Thug"), (None, METAMORPH)] {
            let mut state = state.clone();
            answer(&mut state, copy(donor));
            finish(&mut state);
            let to = donor.map_or(Zone::Graveyard, |_| Zone::Battlefield);
            assert_eq!(outcome(&state, metamorph), (to, copied, owner));
            assert_eq!(
                outcome(&state, baloth),
                (Zone::Battlefield, BALOTH, owner.opponent())
            );
        }
    }
}

/// Both players have a Metamorph. The active player chooses first (CR 101.4), and neither
/// Metamorph can copy the other one.
#[test]
fn stronghold_gambit_asks_for_both_metamorphs() {
    for caster in [P0, P1] {
        let opponent = caster.opponent();
        let mut state = game(caster);
        let thug = put(&mut state, caster, "Golgari Thug", Zone::Battlefield);
        let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
        let (first, second) = reveal(&mut state, caster, caster, METAMORPH);

        for first_donor in [Some(thug), Some(stone), None] {
            for second_donor in [Some(thug), Some(stone), None] {
                let mut state = state.clone();
                asked(&mut state, caster, first, &[thug, stone]);
                answer(&mut state, copy(first_donor));
                asked(&mut state, opponent, second, &[thug, stone]);
                assert_eq!(zone(&state, first), Zone::Hand);
                answer(&mut state, copy(second_donor));
                finish(&mut state);
                for (metamorph, player, donor) in [
                    (first, caster, first_donor),
                    (second, opponent, second_donor),
                ] {
                    let expected = match donor {
                        Some(donor) => (Zone::Battlefield, name(&state, donor), player),
                        None => (Zone::Graveyard, METAMORPH, player),
                    };
                    assert_eq!(outcome(&state, metamorph), expected);
                }
            }
        }
    }
}

/// As Mox Diamond, the Metamorph enters only if its owner discards a land. Otherwise it goes to
/// the graveyard. The other card enters in both cases.
#[test]
fn stronghold_gambit_metamorph_as_mox_diamond_needs_a_land() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let mox = put(&mut state, caster, "Mox Diamond", Zone::Battlefield);
        let land = put(&mut state, owner, "Taiga", Zone::Hand);
        let (metamorph, baloth) = reveal(&mut state, caster, owner, BALOTH);
        asked(&mut state, owner, metamorph, &[mox]);
        answer(&mut state, copy(Some(mox)));
        assert_eq!(
            next(&mut state),
            Decision::ChooseEffectOption {
                player: owner,
                source: metamorph,
                option_count: 2,
            }
        );
        assert_eq!(zone(&state, land), Zone::Hand);

        for (option, entered, land_zone) in [
            (0, (Zone::Graveyard, METAMORPH, owner), Zone::Hand),
            (
                1,
                (Zone::Battlefield, "Mox Diamond", owner),
                Zone::Graveyard,
            ),
        ] {
            let mut state = state.clone();
            answer(&mut state, Action::ChooseEffectOption(option));
            finish(&mut state);
            assert_eq!(outcome(&state, metamorph), entered);
            assert_eq!(zone(&state, land), land_zone);
            assert_eq!(zone(&state, baloth), Zone::Battlefield);
        }
    }
}

/// Both Metamorphs become Mox Diamond. Nobody discards before both players have chosen.
#[test]
fn stronghold_gambit_both_metamorphs_as_mox_diamond() {
    for caster in [P0, P1] {
        let opponent = caster.opponent();
        let mut state = game(caster);
        let mox = put(&mut state, caster, "Mox Diamond", Zone::Battlefield);
        let taiga = put(&mut state, caster, "Taiga", Zone::Hand);
        let island = put(&mut state, opponent, "Island", Zone::Hand);
        let (first, second) = reveal(&mut state, caster, caster, METAMORPH);
        let cards = [(caster, first, taiga), (opponent, second, island)];

        for discards in [[true, true], [true, false], [false, true], [false, false]] {
            let mut state = state.clone();
            for ((player, metamorph, _), discard) in cards.into_iter().zip(discards) {
                asked(&mut state, player, metamorph, &[mox]);
                assert_eq!(zone(&state, taiga), Zone::Hand);
                answer(&mut state, copy(Some(mox)));
                answer(&mut state, Action::ChooseEffectOption(u16::from(discard)));
            }
            finish(&mut state);
            for ((player, metamorph, land), discard) in cards.into_iter().zip(discards) {
                let (entered, land_zone) = if discard {
                    ((Zone::Battlefield, "Mox Diamond", player), Zone::Graveyard)
                } else {
                    ((Zone::Graveyard, METAMORPH, player), Zone::Hand)
                };
                assert_eq!(outcome(&state, metamorph), entered);
                assert_eq!(zone(&state, land), land_zone);
            }
        }
    }
}

/// Without a discard, the copy of Mox Diamond goes to the graveyard. The opponent's Dauthi
/// Voidwalker exiles it with a void counter if it was there before, also beside Rest in Peace, as
/// it does for every other card. A Metamorph that enters as a Voidwalker at the same time doesn't
/// (CR 614.4).
#[test]
fn stronghold_gambit_voidwalker_exiles_a_mox_diamond_copy_only_if_it_was_there_before() {
    for (caster, owner) in SEATS {
        let other = owner.opponent();
        for (there_before, rest_in_peace) in [(true, false), (true, true), (false, false)] {
            let mut state = game(caster);
            // It exiles only the cards of its controller's opponents.
            let controller = if there_before { other } else { owner };
            let voidwalker = put(&mut state, controller, VOIDWALKER, Zone::Battlefield);
            let mox = put(&mut state, caster, "Mox Diamond", Zone::Battlefield);
            if rest_in_peace {
                put(&mut state, caster, "Rest in Peace", Zone::Battlefield);
            }
            let land = put(&mut state, owner, "Taiga", Zone::Hand);
            let (declined, entering) = reveal(&mut state, caster, owner, METAMORPH);
            for player in [caster, caster.opponent()] {
                let (metamorph, donor) = if player == owner {
                    (declined, mox)
                } else {
                    (entering, voidwalker)
                };
                asked(&mut state, player, metamorph, &[voidwalker, mox]);
                answer(&mut state, copy(Some(donor)));
                if player == owner {
                    answer(&mut state, Action::ChooseEffectOption(0));
                }
            }
            finish(&mut state);
            let to = if there_before {
                Zone::Exile
            } else {
                Zone::Graveyard
            };
            assert_eq!(outcome(&state, declined), (to, METAMORPH, owner));
            assert_eq!(has_void_counter(&state, declined), there_before);
            assert_eq!(
                outcome(&state, entering),
                (Zone::Battlefield, VOIDWALKER, other)
            );
            assert_eq!(zone(&state, land), Zone::Hand);
        }
    }
}

/// Painter's Servant makes every card black. So Dauthi Voidwalker and Sanctifier en-Vec both
/// exile the copy of Mox Diamond without a discard, and its owner chooses how (CR 616.1). The land
/// for the other Metamorph is already discarded then. A game saved at that question goes on. The
/// caster controls both creatures. With the other player's Voidwalker, the Gambit itself would get
/// the same question after the cards entered, and the game stops there (#1785).
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn popular_stronghold_gambit_asks_how_a_mox_diamond_copy_is_exiled_after_the_other_one_paid() {
    for caster in [P0, P1] {
        for void in [false, true] {
            let owner = caster.opponent();
            let mut state = game(caster);
            let voidwalker = put(&mut state, caster, VOIDWALKER, Zone::Battlefield);
            let sanctifier = put(&mut state, caster, "Sanctifier en-Vec", Zone::Battlefield);
            let mox = put(&mut state, caster, "Mox Diamond", Zone::Battlefield);
            let painter = put(&mut state, caster, "Painter's Servant", Zone::Hand);
            pool(&mut state, caster, &[], 2);
            cast(&mut state, painter);
            assert!(settle(&mut state).is_some());
            // The order is W U B R G.
            act(&mut state, Action::ChooseEffectOption(2));
            settled(&mut state);
            for player in [P0, P1] {
                put(&mut state, player, "Taiga", Zone::Hand);
            }
            let (declined, paid) = reveal(&mut state, caster, owner, METAMORPH);
            for (player, metamorph, discard) in [(caster, paid, 1), (owner, declined, 0)] {
                let donors = [voidwalker, sanctifier, mox, painter];
                asked(&mut state, player, metamorph, &donors);
                answer(&mut state, copy(Some(mox)));
                answer(&mut state, Action::ChooseEffectOption(discard));
            }
            let order = next(&mut state);
            assert!(
                matches!(order, Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 2,
                    ..
                } if (player, source) == (owner, voidwalker)),
                "{order:?}"
            );
            assert_eq!(
                [declined, paid].map(|card| zone(&state, card)),
                [Zone::Hand; 2]
            );
            answer(&mut state, Action::ChooseEffectOption(u16::from(void)));
            finish(&mut state);
            assert_eq!(outcome(&state, declined), (Zone::Exile, METAMORPH, owner));
            assert_eq!(has_void_counter(&state, declined), void);
            assert_eq!(
                outcome(&state, paid),
                (Zone::Battlefield, "Mox Diamond", caster)
            );
        }
    }
}

/// One Metamorph becomes Mox Diamond, the other one Meddling Mage. The land is discarded before
/// the name is chosen, and a game saved in between goes on.
#[test]
fn stronghold_gambit_metamorphs_as_mox_diamond_and_meddling_mage() {
    for (caster, owner) in SEATS {
        let other = owner.opponent();
        let mut state = game(caster);
        let mage = cast_mage(&mut state, caster);
        let mox = put(&mut state, caster, "Mox Diamond", Zone::Battlefield);
        let land = put(&mut state, owner, "Taiga", Zone::Hand);
        let (paid, named) = reveal(&mut state, caster, owner, METAMORPH);
        for player in [caster, caster.opponent()] {
            let (metamorph, donor) = if player == owner {
                (paid, mox)
            } else {
                (named, mage)
            };
            asked(&mut state, player, metamorph, &[mage, mox]);
            answer(&mut state, copy(Some(donor)));
            if player == owner {
                answer(&mut state, Action::ChooseEffectOption(1));
            }
        }
        assert!(matches!(
            next(&mut state),
            Decision::ChooseMeddlingMageNameV1 { player, .. } if player == other
        ));
        assert_eq!(
            [paid, named, land].map(|card| zone(&state, card)),
            [Zone::Hand, Zone::Hand, Zone::Graveyard]
        );
        both(&mut state, |state| {
            choose_mage_name(state, other, "Lightning Bolt")
        });
        finish(&mut state);
        assert_eq!(
            outcome(&state, paid),
            (Zone::Battlefield, "Mox Diamond", owner)
        );
        assert_eq!(
            outcome(&state, named),
            (Zone::Battlefield, "Meddling Mage", other)
        );
    }
}

/// As Meddling Mage, the Metamorph gets its own name before either card enters.
#[test]
fn stronghold_gambit_metamorph_as_meddling_mage_chooses_a_name() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let mage = cast_mage(&mut state, caster);
        let (metamorph, baloth) = reveal(&mut state, caster, owner, BALOTH);
        asked(&mut state, owner, metamorph, &[mage]);
        answer(&mut state, copy(Some(mage)));
        assert_eq!(zone(&state, metamorph), Zone::Hand);
        assert_eq!(zone(&state, baloth), Zone::Hand);
        both(&mut state, |state| {
            choose_mage_name(state, owner, "Lightning Bolt")
        });
        finish(&mut state);
        assert_eq!(
            outcome(&state, metamorph),
            (Zone::Battlefield, "Meddling Mage", owner)
        );
        assert_eq!(zone(&state, baloth), Zone::Battlefield);

        let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::R], 0);
        assert!(!priority(&mut state).1.contains(&bolt), "the named spell");
    }
}

/// Containment Priest exiles a creature that wasn't cast. The copy choice comes first, so a
/// Metamorph that becomes a noncreature artifact enters. In every other case it is exiled, and
/// a Meddling Mage that never enters gets no name.
#[test]
fn stronghold_gambit_asks_what_a_metamorph_copies_before_containment_priest_applies() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let mage = cast_mage(&mut state, caster);
        let priest = put(&mut state, caster, "Containment Priest", Zone::Battlefield);
        let stone = put(&mut state, caster, "Mind Stone", Zone::Battlefield);
        let (metamorph, baloth) = reveal(&mut state, caster, owner, BALOTH);
        asked(&mut state, owner, metamorph, &[mage, priest, stone]);

        for (donor, expected) in [
            (Some(stone), (Zone::Battlefield, "Mind Stone", owner)),
            (Some(priest), (Zone::Exile, METAMORPH, owner)),
            (Some(mage), (Zone::Exile, METAMORPH, owner)),
            (None, (Zone::Exile, METAMORPH, owner)),
        ] {
            let mut state = state.clone();
            answer(&mut state, copy(donor));
            finish(&mut state);
            assert_eq!(outcome(&state, metamorph), expected);
            assert_eq!(zone(&state, baloth), Zone::Exile);
        }
    }
}

/// Lutri copies the Gambit. The copy can't ask yet, so a Metamorph chosen for it stops the game.
/// The original asks.
#[test]
fn stronghold_gambit_asks_but_a_copy_of_it_stops() {
    for (caster, owner) in SEATS {
        let mut state = game(caster);
        let metamorph = put(&mut state, owner, METAMORPH, Zone::Hand);
        let own = put(&mut state, owner, BALOTH, Zone::Hand);
        let others =
            [BALOTH; 2].map(|baloth| put(&mut state, owner.opponent(), baloth, Zone::Hand));
        let gambit = cast_gambit(&mut state, caster);
        let lutri = put(&mut state, caster, "Lutri, the Spellchaser", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::U; 2], 1);
        cast(&mut state, lutri);
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseTargets { player, .. }) if player == caster
        ));
        act(&mut state, Action::ChooseTarget(Target::Object(gambit)));
        assert!(settle(&mut state).is_some());
        assert!(state.stack.last().is_some_and(|item| item.is_copy));

        let mut stopped = state.clone();
        let [first, last] = if caster == owner {
            [metamorph, others[0]]
        } else {
            [others[0], metamorph]
        };
        gambit_pick(&mut stopped, caster, first);
        let last = Action::ChooseEffectTarget(Target::Object(last));
        assert_eq!(stopped_by(&mut stopped, last), GAMBIT);
        assert_eq!(zone(&stopped, metamorph), Zone::Hand);

        choose(&mut state, caster, owner, own, others[0]);
        assert!(settle(&mut state).is_some());
        choose(&mut state, caster, owner, metamorph, others[1]);
        asked(&mut state, owner, metamorph, &[lutri, own, others[0]]);
        answer(&mut state, copy(Some(own)));
        finish(&mut state);
        assert_eq!(
            outcome(&state, metamorph),
            (Zone::Battlefield, BALOTH, owner)
        );
        assert_eq!(zone(&state, others[1]), Zone::Battlefield);
    }
}

/// A copy of a face-down creature is a face-up 2/2 creature without a name (CR 707.2, 708.2a),
/// whatever the hidden card is.
#[test]
fn stronghold_gambit_metamorph_copies_a_face_down_creature() {
    for (caster, owner) in SEATS {
        for hidden in ["Exalted Angel", "Bane of the Living"] {
            let mut state = game(caster);
            let stone = put(&mut state, caster, "Mind Stone", Zone::Battlefield);
            let face_down = put(&mut state, caster, hidden, Zone::Hand);
            pool(&mut state, caster, &[], 3);
            cast(&mut state, face_down);
            if let Some(Decision::ChooseCastMode { .. }) = settle(&mut state) {
                act(&mut state, Action::ChooseCastMode(CastMode::Alternative));
            }
            settled(&mut state);
            assert!(state.objects.get(face_down).v4.face_down_v1.is_some());

            let (metamorph, baloth) = reveal(&mut state, caster, owner, BALOTH);
            asked(&mut state, owner, metamorph, &[stone, face_down]);
            let mut other = state.clone();
            answer(&mut other, copy(Some(stone)));
            finish(&mut other);
            assert_eq!(
                outcome(&other, metamorph),
                (Zone::Battlefield, "Mind Stone", owner)
            );

            answer(&mut state, copy(Some(face_down)));
            finish(&mut state);
            assert_eq!(
                outcome(&state, metamorph),
                (Zone::Battlefield, "Face-down creature", owner)
            );
            assert!(state.objects.get(metamorph).v4.face_down_v1.is_none());
            assert_eq!(engine::effective_name(&state, metamorph), "");
            assert_eq!(engine::effective_power(&state, metamorph), 2);
            assert_eq!(engine::effective_toughness(&state, metamorph), 2);
            for card_type in [CardType::Artifact, CardType::Creature] {
                assert!(engine::object_has_type(&state, metamorph, card_type));
            }
            assert!(state.objects.get(face_down).v4.face_down_v1.is_some());
            assert_eq!(zone(&state, baloth), Zone::Battlefield);
        }
    }
}

/// Whole games through public sessions, each played twice. The question comes right after the
/// choices for the Gambit.
#[test]
fn stronghold_gambit_and_metamorph_decks_finish_and_replay_through_public_sessions() {
    let red = deck(&[
        ("Mountain", 14),
        ("Sol Ring", 4),
        (GAMBIT, 10),
        (METAMORPH, 12),
    ]);
    let green = deck(&[
        ("Forest", 16),
        ("Mind Stone", 4),
        (METAMORPH, 8),
        (BALOTH, 12),
    ]);
    let mut copies = 0;
    for (pair, first_seed) in [
        ([red.clone(), green.clone()], 0x1636_0000_u64),
        ([green, red], 0x1636_0010),
    ] {
        for seed in first_seed..first_seed + 2 {
            for policy in [
                Policy::Ranked,
                Policy::Random(seed + 0x100),
                Policy::Random(seed + 0x200),
            ] {
                let mut after_gambit = false;
                let game = play_observed(pair.clone(), None, seed, policy, &mut |_, action| {
                    let semantic = &action["semantic"];
                    let source = semantic["source"]["card_db_id"]
                        .as_u64()
                        .map(|id| CARD_DEFS[id as usize].name);
                    if after_gambit && source == Some(METAMORPH) {
                        copies += usize::from(semantic["action_kind"] == "choose_effect_target");
                    }
                    after_gambit = source == Some(GAMBIT);
                });
                let replay = play_observed(pair.clone(), None, seed, policy, &mut |_, _| {});
                assert_eq!(game.transcript_sha256, replay.transcript_sha256);
            }
        }
    }
    assert!(copies > 0, "no Metamorph copied anything");
}
