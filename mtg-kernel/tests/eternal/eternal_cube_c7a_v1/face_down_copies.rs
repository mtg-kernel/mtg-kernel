//! Phantasmal Image (#1676), and Phyrexian Metamorph put onto the battlefield by Reanimate or
//! Show and Tell (#1677), copy a face-down permanent. The copy is a face-up 2/2 creature without
//! a name, mana cost, color, subtype or ability, plus what the copying card adds (CR 707.2,
//! 708.2a). It never depends on the hidden card.

use super::*;
use mtg_kernel::card_def::Subtype;
use mtg_kernel::state::AbilitySourceContractV4;

const IMAGE: &str = "Phantasmal Image";
/// The public form of a face-down creature. Every catalog with face-down cards has it.
const FORM: &str = "Face-down creature";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Copier {
    Image,
    Reanimate,
    ShowAndTell,
}
use Copier::{Image, Reanimate, ShowAndTell};

const COPIERS: [Copier; 3] = [Image, Reanimate, ShowAndTell];

impl Copier {
    fn card(self) -> &'static str {
        if self == Image {
            IMAGE
        } else {
            METAMORPH
        }
    }

    /// `actor` casts the spell, and the game stops at the question what its card copies.
    fn begin(self, state: &mut GameState, actor: PlayerId, original: ObjectId) -> ObjectId {
        let card = match self {
            Image => {
                let image = put(state, actor, IMAGE, Zone::Hand);
                pool(state, actor, &[ManaColor::U], 1);
                cast(state, image, &[]);
                image
            }
            Reanimate => {
                let metamorph = put(state, actor, METAMORPH, Zone::Graveyard);
                let spell = put(state, actor, "Reanimate", Zone::Hand);
                pool(state, actor, &[ManaColor::B], 0);
                cast(state, spell, &[Target::Object(metamorph)]);
                metamorph
            }
            ShowAndTell => {
                let metamorph = put(state, actor, METAMORPH, Zone::Hand);
                let spell = put(state, actor, "Show and Tell", Zone::Hand);
                pool(state, actor, &[ManaColor::U], 2);
                cast(state, spell, &[]);
                metamorph
            }
        };
        while let Some(decision) = resolve(state) {
            let puts_the_card = match &decision {
                Decision::ChooseEffectOption { source, .. } if *source == card => return card,
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    if legal_targets.contains(&Target::Object(original)) {
                        return card;
                    }
                    legal_targets.contains(&Target::Object(card))
                }
                _ => false,
            };
            let action = if puts_the_card {
                Action::ChooseEffectTarget(Target::Object(card))
            } else {
                first_answer(decision)
            };
            answer(state, action);
        }
        panic!("{self:?} never asked what to copy");
    }

    /// Answers with `original` and resolves the rest of the stack.
    fn copy(self, state: &mut GameState, card: ObjectId, original: ObjectId) {
        let action = if self == Image {
            let option = [P0, P1]
                .into_iter()
                .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
                .filter(|&object| {
                    object != card && engine::object_has_type(state, object, CardType::Creature)
                })
                .position(|object| object == original)
                .unwrap();
            Action::ChooseEffectOption(u16::try_from(option + 1).unwrap())
        } else {
            Action::ChooseEffectTarget(Target::Object(original))
        };
        answer(state, action);
        assert_eq!(resolve(state), None, "{self:?}");
    }

    fn assert_copy(self, state: &GameState, card: ObjectId) {
        assert_nameless_copy(state, card);
        let subtypes = if self == Image {
            vec![Subtype::Illusion.stable_id()]
        } else {
            Vec::new()
        };
        let live = state.objects.get(card);
        assert_eq!(live.v4.effective_subtype_ids, subtypes, "{self:?}");
        assert_eq!(
            engine::object_has_type(state, card, CardType::Artifact),
            self != Image
        );
    }
}

/// What every copy has, whatever its own card adds.
fn assert_nameless_copy(state: &GameState, object: ObjectId) {
    let live = state.objects.get(object);
    assert_eq!(live.zone, Zone::Battlefield, "the copy is gone");
    assert_eq!(live.card_def, id(FORM));
    assert!(live.v4.face_down_v1.is_none());
    assert!(!live.v4.is_token);
    assert!(engine::effective_name(state, object).is_empty());
    assert!(engine::effective_names(state, object).is_empty());
    assert!(engine::effective_supertypes(state, object).is_empty());
    assert_eq!(engine::object_mana_value(state, object), 0);
    assert_eq!(engine::object_color_mask(state, object), 0);
    assert_eq!(live.v4.ward_generic, 0);
    assert_eq!(power_toughness(state, object), (2, 2));
    assert!(engine::object_has_type(state, object, CardType::Creature));
    for viewer in [P0, P1] {
        let seen = observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap();
        let row = seen.projection.surface.battlefield[live.controller.index()]
            .iter()
            .find(|row| row.stable.arena_id == object.0)
            .unwrap();
        assert_eq!(row.stable.card_db_id, live.card_def);
        assert!(row.card_name.is_empty(), "{}", row.card_name);
        assert!(seen
            .known_face_down_cards
            .iter()
            .all(|known| known.object.arena_id != object.0));
    }
}

fn offered(copier: Copier, actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> AtChoice {
    let (mut state, original) = manifested(actor, holder, cards);
    let card = copier.begin(&mut state, actor, original);
    stopped(state, card, original)
}

/// Two games that differ only in the manifested card stay equal for everybody who may not look
/// at it. Every answer is also given to a saved and loaded copy of the game.
fn copies_without_a_trace(copier: Copier) {
    let [first, second] = MANIFESTED;
    for (actor, holder) in SEATS {
        let mut games =
            [[first, second], [second, first]].map(|cards| offered(copier, actor, holder, cards));
        let known = differences(&games);
        assert_same_views(&games);

        for game in &mut games {
            copier.copy(&mut game.state, game.metamorph, game.original);
            copier.assert_copy(&game.state, game.metamorph);
            assert_eq!(game.state.objects.get(game.metamorph).controller, actor);
            let original = game.state.objects.get(game.original);
            assert!(original.v4.face_down_v1.is_some());
        }
        assert_same_saves(&games, &known);
        assert_same_views(&games);

        for game in &mut games {
            play_a_round(&mut game.state, actor);
            copier.assert_copy(&game.state, game.metamorph);
        }
        assert_same_saves(&games, &known);
        assert_same_views(&games);
    }
}

#[test]
fn issue1676_phantasmal_image_copies_a_manifested_creature() {
    copies_without_a_trace(Image);
}

#[test]
fn issue1677_reanimated_metamorph_copies_a_manifested_creature() {
    copies_without_a_trace(Reanimate);
}

#[test]
fn issue1677_metamorph_from_show_and_tell_copies_a_manifested_creature() {
    copies_without_a_trace(ShowAndTell);
}

/// Turning the original face up or exiling it changes nothing about the copy.
#[test]
fn issue1676_copy_stays_when_the_original_turns_up_or_leaves() {
    for copier in COPIERS {
        for (actor, holder) in SEATS {
            for turns_up in [false, true] {
                let game = offered(copier, actor, holder, ["Baleful Strix", "Suplex"]);
                let (mut state, card, original) = (game.state, game.metamorph, game.original);
                copier.copy(&mut state, card, original);
                if turns_up {
                    pool(&mut state, holder, &[ManaColor::U, ManaColor::B], 0);
                    if actor != holder {
                        answer(&mut state, Action::Pass);
                    }
                    answer(&mut state, Action::ActivateAbility(original, 255));
                    assert_eq!(engine::effective_name(&state, original), "Baleful Strix");
                    copier.assert_copy(&state, card);
                }
                next(&mut state);
                let player = state.priority_player;
                let swords = put(&mut state, player, "Swords to Plowshares", Zone::Hand);
                pool(&mut state, player, &[ManaColor::W], 0);
                cast(&mut state, swords, &[Target::Object(original)]);
                assert_eq!(resolve(&mut state), None);
                assert_eq!(zone(&state, original), Zone::Exile);
                copier.assert_copy(&state, card);
                play_a_round(&mut state, actor);
                copier.assert_copy(&state, card);
            }
        }
    }
}

/// Image keeps its own ability to be sacrificed as a target, and each card leaves as itself.
#[test]
fn issue1676_copy_leaves_as_its_own_card() {
    for copier in COPIERS {
        for (actor, holder) in SEATS {
            let game = offered(copier, actor, holder, MANIFESTED);
            let (mut state, card, original) = (game.state, game.metamorph, game.original);
            copier.copy(&mut state, card, original);
            // Swords would exile the Image if that weren't sacrificed first.
            let (spell, colorless) = if copier == Image {
                ("Swords to Plowshares", 0)
            } else {
                ("Disenchant", 1)
            };
            let removal = put(&mut state, actor, spell, Zone::Hand);
            pool(&mut state, actor, &[ManaColor::W], colorless);
            cast(&mut state, removal, &[Target::Object(card)]);
            assert_eq!(resolve(&mut state), None);
            let live = state.objects.get(card);
            assert_eq!(live.zone, Zone::Graveyard);
            assert_eq!(live.card_def, id(copier.card()));
            assert_eq!(engine::effective_name(&state, card), copier.card());
            assert!(!live.v4.is_token);
        }
    }
}

/// Later copies copy the copy. Every saved step has to load, so the saved receipts of the whole
/// chain have to fit.
#[test]
fn issue1676_copies_of_the_copy_have_no_name_either() {
    for (actor, holder) in SEATS {
        for first in COPIERS {
            let game = offered(first, actor, holder, MANIFESTED);
            let (mut state, card, original) = (game.state, game.metamorph, game.original);
            first.copy(&mut state, card, original);

            let image = Image.begin(&mut state, actor, card);
            Image.copy(&mut state, image, card);
            let metamorph = Reanimate.begin(&mut state, actor, image);
            Reanimate.copy(&mut state, metamorph, image);
            for copy in [image, metamorph] {
                assert_nameless_copy(&state, copy);
                assert!(engine::has_effective_subtype(
                    &state,
                    copy,
                    Subtype::Illusion
                ));
            }
            assert_eq!(
                engine::object_has_type(&state, image, CardType::Artifact),
                first != Image
            );

            let paid = put(&mut state, actor, METAMORPH, Zone::Hand);
            pool(&mut state, actor, &[ManaColor::U], 3);
            cast(&mut state, paid, &[]);
            assert!(resolve(&mut state).is_some());
            answer(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(image)),
            );
            assert_eq!(resolve(&mut state), None);
            assert_nameless_copy(&state, paid);

            // Permanents without a name don't share one.
            let copies = [card, image, metamorph, paid];
            for (at, &left) in copies.iter().enumerate() {
                for &right in &copies[at + 1..] {
                    assert!(!engine::objects_share_name(&state, left, right));
                }
            }
            play_a_round(&mut state, actor);
            first.assert_copy(&state, card);
            for copy in [image, metamorph, paid] {
                assert_nameless_copy(&state, copy);
            }
        }
    }
}

/// The form is a token in the catalog, but the copies are cards. Bargain compares the two.
#[test]
fn issue1676_copies_are_cards_when_bargain_looks_for_tokens() {
    for (actor, holder) in SEATS {
        let game = offered(Image, actor, holder, MANIFESTED);
        let (mut state, image, original) = (game.state, game.metamorph, game.original);
        Image.copy(&mut state, image, original);
        let metamorph = Reanimate.begin(&mut state, actor, original);
        Reanimate.copy(&mut state, metamorph, original);

        let beseech = put(&mut state, actor, "Beseech the Mirror", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B; 3], 1);
        cast(&mut state, beseech, &[]);
        let bargain = next(&mut state);
        assert!(
            matches!(bargain, Decision::ChooseEffectOption { source, .. } if source == beseech),
            "{bargain:?}"
        );
        answer(&mut state, Action::ChooseEffectOption(1));
        let Decision::ChooseCostTargets { candidates, .. } = next(&mut state) else {
            panic!("Bargain asks what to sacrifice");
        };
        assert!(candidates.contains(&metamorph));
        assert!(!candidates.contains(&image));
    }
}

/// A changed save can name neither the hidden card as the one that was copied, nor a face-up
/// permanent as the face-down one.
#[test]
fn issue1677_restore_refuses_a_changed_original() {
    for (actor, holder) in SEATS {
        let game = offered(Reanimate, actor, holder, MANIFESTED);
        let (mut state, card, original) = (game.state, game.metamorph, game.original);
        Reanimate.copy(&mut state, card, original);
        let oculus = state.players[holder.index()]
            .battlefield
            .iter()
            .copied()
            .find(|&object| state.objects.get(object).card_def == id("Abhorrent Oculus"))
            .unwrap();
        let hidden = AbilitySourceContractV4::capture(&state, original);
        assert_eq!(hidden.card_def, id(MANIFESTED[0]));
        let [mut right, mut face_up] =
            [original, oculus].map(|object| AbilitySourceContractV4::capture(&state, object));
        right.card_def = id(FORM);
        face_up.card_def = id(FORM);

        for (copied, loads) in [(right, true), (hidden, false), (face_up, false)] {
            let mut save = serde_json::to_value(&state).unwrap();
            let mut receipts = 0;
            for event in save["engine"]["event_history"].as_array_mut().unwrap() {
                let Some(journal) = event.pointer_mut("/MeddlingMageEntryV1/journal") else {
                    continue;
                };
                for kind in ["NoncastCopyPrepared", "MetamorphCopied"] {
                    if let Some(receipt) = journal.get_mut(kind) {
                        receipt["copy"]["copied"] = serde_json::to_value(copied).unwrap();
                        receipts += 1;
                    }
                }
            }
            assert_eq!(receipts, 2);
            let mut loaded: GameState = serde_json::from_value(save).unwrap();
            if loads {
                next(&mut loaded);
            }
            let passed = engine::step(&mut loaded, Action::Pass);
            assert_eq!(passed.is_ok(), loads, "{copied:?}: {passed:?}");
        }
    }
}
