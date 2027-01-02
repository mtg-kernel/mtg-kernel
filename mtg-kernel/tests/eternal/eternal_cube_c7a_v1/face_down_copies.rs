//! Phantasmal Image (#1676), and Phyrexian Metamorph, cast or put onto the battlefield by
//! Reanimate or Show and Tell (#1677), copy a face-down permanent. The copy is a face-up 2/2
//! creature without a name, mana cost, color, subtype or ability, plus what the copying card adds
//! (CR 707.2, 708.2a). It never depends on the hidden card.

use super::*;
use mtg_kernel::card_def::Subtype;
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::state::AbilitySourceContractV4;

const IMAGE: &str = "Phantasmal Image";
const SAHEELI: &str = "Saheeli, Sublime Artificer";
/// The public form of a face-down creature. Every catalog with face-down cards has it.
const FORM: &str = "Face-down creature";
/// The form that a Metamorph that is cast becomes in the one catalog that has it.
const OTHER_FORM: &str = "Nameless Metamorph Copy";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Copier {
    Image,
    Cast,
    Reanimate,
    ShowAndTell,
}
use Copier::{Cast, Image, Reanimate, ShowAndTell};

const COPIERS: [Copier; 4] = [Image, Cast, Reanimate, ShowAndTell];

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
            Cast => {
                let metamorph = put(state, actor, METAMORPH, Zone::Hand);
                pool(state, actor, &[ManaColor::U], 3);
                cast(state, metamorph, &[]);
                metamorph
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

/// What every copy that is a card has, whatever its own card adds.
fn assert_nameless_copy(state: &GameState, object: ObjectId) {
    assert!(!state.objects.get(object).v4.is_token);
    assert_nameless_permanent(state, object);
}

fn assert_nameless_permanent(state: &GameState, object: ObjectId) {
    let live = state.objects.get(object);
    assert_eq!(live.zone, Zone::Battlefield, "the copy is gone");
    let form = CARD_DEFS[usize::from(live.card_def)].name;
    assert!([FORM, OTHER_FORM].contains(&form), "{form}");
    assert!(live.v4.face_down_v1.is_none());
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

/// The seats where `actor` also controls the face-down creature.
const OWN: [PlayerId; 2] = [P0, P1];

const BUILDS: [(Build, [&str; 2]); 2] = [(manifested, MANIFESTED), (morphed, MORPHS)];

fn offered(copier: Copier, actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> AtChoice {
    offered_by(manifested, copier, actor, holder, cards)
}

fn offered_by(
    build: Build,
    copier: Copier,
    actor: PlayerId,
    holder: PlayerId,
    cards: [&str; 2],
) -> AtChoice {
    let (mut state, original) = build(actor, holder, cards);
    let card = copier.begin(&mut state, actor, original);
    stopped(state, card, original)
}

/// Two games that differ only in the manifested card stay equal for everybody who may not look
/// at it. Every answer is also given to a saved and loaded copy of the game.
fn copies_without_a_trace(copier: Copier) {
    for (build, [first, second]) in BUILDS {
        for (actor, holder) in SEATS {
            let mut games = [[first, second], [second, first]]
                .map(|cards| offered_by(build, copier, actor, holder, cards));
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
}

#[test]
fn issue1676_phantasmal_image_copies_a_face_down_creature() {
    copies_without_a_trace(Image);
}

#[test]
fn issue1677_cast_metamorph_copies_a_face_down_creature() {
    copies_without_a_trace(Cast);
}

#[test]
fn issue1677_reanimated_metamorph_copies_a_face_down_creature() {
    copies_without_a_trace(Reanimate);
}

#[test]
fn issue1677_metamorph_from_show_and_tell_copies_a_face_down_creature() {
    copies_without_a_trace(ShowAndTell);
}

const UNCAST_COPY: &str = "Phyrexian Metamorph as a copy of a face-down creature is unavailable";
const FACE_DOWN: &str = "active face-down object is not representable in infoset v2";
const HIDDEN: &str = "a CopyEntryProvenanceV1 event names a hidden object";

/// Who gets an export, and why not otherwise. So `assert_same_views` doesn't compare two refusals
/// that nobody expected. No export covers the copy of a face-down creature that a Metamorph which
/// wasn't cast became. While the original is face down, only its controller gets one. A manifested
/// card was never shown before it was copied, so after that the other player gets none. A Metamorph
/// that was cast leaves no record that names the original. Not checked here: its open choice, its
/// game after a manifested original left, and what the original's controller gets at the open
/// choice of a Metamorph that wasn't cast (#1728, #1729).
#[test]
fn issue1676_exports_work_before_and_after_the_copy() {
    let mut wrong = Vec::new();
    for (manifests, (build, cards)) in [true, false].into_iter().zip(BUILDS) {
        for copier in COPIERS {
            for (actor, holder) in SEATS {
                let mut game = offered_by(build, copier, actor, holder, cards);
                let mut check = |game: &AtChoice, chosen: bool, gone: bool| {
                    for viewer in [P0, P1] {
                        let unchecked = match copier {
                            Image => false,
                            Cast => !chosen || gone && manifests && viewer != holder,
                            Reanimate | ShowAndTell => !chosen && viewer == holder,
                        };
                        if unchecked {
                            continue;
                        }
                        let expected = match (copier, viewer == holder, gone) {
                            (Reanimate | ShowAndTell, ..) if chosen => Some(UNCAST_COPY),
                            (_, true, _) => None,
                            (_, false, false) => Some(FACE_DOWN),
                            (Image, false, true) => manifests.then_some(HIDDEN),
                            (_, false, true) => None,
                        };
                        for export in game.exports(viewer) {
                            let refusal = export.err();
                            let as_expected = match (&refusal, expected) {
                                (Some(refusal), Some(reason)) => refusal.contains(reason),
                                (refusal, reason) => refusal.is_none() && reason.is_none(),
                            };
                            if !as_expected {
                                wrong.push(format!(
                                    "{} {copier:?}, chosen {chosen}, gone {gone}, actor \
                                     {actor:?}, holder {holder:?}, viewer {viewer:?}: {refusal:?}",
                                    cards[0]
                                ));
                            }
                        }
                    }
                };
                check(&game, false, false);
                copier.copy(&mut game.state, game.metamorph, game.original);
                check(&game, true, false);
                assert_eq!(exile(&mut game.state, game.original), actor);
                game.decks[actor.index()].push(id("Swords to Plowshares"));
                check(&game, true, true);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The player with priority exiles `object` with Swords to Plowshares.
fn exile(state: &mut GameState, object: ObjectId) -> PlayerId {
    next(state);
    let player = state.priority_player;
    let swords = put(state, player, "Swords to Plowshares", Zone::Hand);
    pool(state, player, &[ManaColor::W], 0);
    cast(state, swords, &[Target::Object(object)]);
    assert_eq!(resolve(state), None);
    assert_eq!(zone(state, object), Zone::Exile);
    player
}

/// Ward that is printed on the hidden card doesn't count while it is face down (CR 708.2a). So
/// whether the copy works tells nobody that the card has ward.
#[test]
fn issue1676_a_printed_ward_stays_hidden() {
    for copier in [Image, Cast, Reanimate] {
        for (actor, holder) in SEATS {
            let mut games = [
                ["Kappa Cannoneer", "Patchwork Automaton"],
                ["Patchwork Automaton", "Kappa Cannoneer"],
            ]
            .map(|cards| offered(copier, actor, holder, cards));
            assert_same_views(&games);
            for game in &mut games {
                assert_eq!(game.state.objects.get(game.original).v4.ward_generic, 0);
                copier.copy(&mut game.state, game.metamorph, game.original);
                copier.assert_copy(&game.state, game.metamorph);
            }
            assert_same_views(&games);
        }
    }
}

/// Turning the original face up or exiling it changes nothing about the copy.
#[test]
fn issue1676_copy_stays_when_the_original_turns_up_or_leaves() {
    let manifested_strix = (
        manifested as Build,
        ["Baleful Strix", "Suplex"],
        vec![ManaColor::U, ManaColor::B],
        0,
    );
    let morphed_angel = (
        morphed as Build,
        MORPHS,
        vec![ManaColor::W, ManaColor::W],
        2,
    );
    for (build, cards, colored, colorless) in [manifested_strix, morphed_angel] {
        for copier in COPIERS {
            for (actor, holder) in SEATS {
                for turns_up in [false, true] {
                    let game = offered_by(build, copier, actor, holder, cards);
                    let (mut state, card, original) = (game.state, game.metamorph, game.original);
                    copier.copy(&mut state, card, original);
                    if turns_up {
                        pool(&mut state, holder, &colored, colorless);
                        if actor != holder {
                            answer(&mut state, Action::Pass);
                        }
                        answer(&mut state, Action::ActivateAbility(original, 255));
                        assert_eq!(engine::effective_name(&state, original), cards[0]);
                        copier.assert_copy(&state, card);
                    }
                    exile(&mut state, original);
                    copier.assert_copy(&state, card);
                    play_a_round(&mut state, actor);
                    copier.assert_copy(&state, card);
                }
            }
        }
    }
}

/// Saheeli makes the original a copy of its own copy until the end of the turn. The saved record
/// of the first copy still fits, because the original has turned face up since.
#[test]
fn issue1677_original_may_become_a_copy_of_its_copy() {
    for player in [P0, P1] {
        let game = offered(Reanimate, player, player, ["Baleful Strix", "Suplex"]);
        let (mut state, metamorph, original) = (game.state, game.metamorph, game.original);
        Reanimate.copy(&mut state, metamorph, original);
        pool(&mut state, player, &[ManaColor::U, ManaColor::B], 0);
        answer(&mut state, Action::ActivateAbility(original, 255));
        let saheeli = put(&mut state, player, SAHEELI, Zone::Hand);
        pool(&mut state, player, &[ManaColor::U, ManaColor::R], 1);
        cast(&mut state, saheeli, &[]);
        assert_eq!(resolve(&mut state), None);
        answer(&mut state, Action::ActivateAbility(saheeli, 0));
        for target in [original, metamorph] {
            answer(&mut state, Action::ChooseTarget(Target::Object(target)));
        }
        assert_eq!(resolve(&mut state), None);
        for copy in [original, metamorph] {
            assert_nameless_copy(&state, copy);
            assert!(engine::object_has_type(&state, copy, CardType::Artifact));
        }
        play_a_round(&mut state, player);
        assert_eq!(engine::effective_name(&state, original), "Baleful Strix");
        Reanimate.assert_copy(&state, metamorph);
    }
}

/// Echoing Truth returns the permanents with the same name. Without a name there are none.
#[test]
fn issue1676_echoing_truth_returns_one_nameless_copy() {
    for (actor, holder) in SEATS {
        let game = offered(Image, actor, holder, MANIFESTED);
        let (mut state, image, original) = (game.state, game.metamorph, game.original);
        Image.copy(&mut state, image, original);
        let metamorph = Reanimate.begin(&mut state, actor, original);
        Reanimate.copy(&mut state, metamorph, original);
        let truth = put(&mut state, actor, "Echoing Truth", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, truth, &[Target::Object(metamorph)]);
        assert_eq!(resolve(&mut state), None);
        assert_eq!(zone(&state, metamorph), Zone::Hand);
        assert_eq!(zone(&state, original), Zone::Battlefield);
        Image.assert_copy(&state, image);
    }
}

/// The only token on `player`'s side that is a copy of a face-down creature.
fn nameless_token(state: &GameState, player: PlayerId) -> ObjectId {
    let mut tokens = state.players[player.index()].battlefield.clone();
    tokens.retain(|&object| {
        let live = state.objects.get(object);
        live.v4.is_token && live.card_def == id(FORM)
    });
    assert_eq!(tokens.len(), 1, "{tokens:?}");
    let token = tokens[0];
    assert_nameless_permanent(state, token);
    let subtypes = &state.objects.get(token).v4.effective_subtype_ids;
    assert!(subtypes.is_empty());
    assert!(!engine::object_has_type(state, token, CardType::Artifact));
    token
}

/// Fractured Identity exiles the face-down creature, which everybody then sees. The opponent of
/// its controller gets a token of what it was before, and that token can be copied.
#[test]
fn issue1676_fractured_identity_makes_a_nameless_token() {
    for (build, [first, second]) in BUILDS {
        for (actor, holder) in SEATS {
            let tokens = [[first, second], [second, first]].map(|cards| {
                let (mut state, original) = build(actor, holder, cards);
                let spell = put(&mut state, actor, "Fractured Identity", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::W, ManaColor::U], 3);
                cast(&mut state, spell, &[Target::Object(original)]);
                assert_eq!(resolve(&mut state), None);
                assert_eq!(zone(&state, original), Zone::Exile);
                assert_eq!(engine::effective_name(&state, original), cards[0]);
                let token = nameless_token(&state, holder.opponent());
                let saved = serde_json::to_value(state.objects.get(token)).unwrap();

                let image = Image.begin(&mut state, actor, token);
                Image.copy(&mut state, image, token);
                let metamorph = Reanimate.begin(&mut state, actor, token);
                Reanimate.copy(&mut state, metamorph, token);
                play_a_round(&mut state, actor);
                assert_eq!(nameless_token(&state, holder.opponent()), token);
                Image.assert_copy(&state, image);
                Reanimate.assert_copy(&state, metamorph);
                (token, saved)
            });
            assert_eq!(tokens[0], tokens[1]);
        }
    }
}

/// Saheeli makes an artifact a copy of the face-down creature until the end of the turn. A
/// Metamorph that copies the artifact meanwhile stays what it is, also after the original left:
/// every save has to prove what was copied.
#[test]
fn issue1676_saheeli_makes_an_artifact_a_nameless_creature() {
    for (build, [first, second]) in BUILDS {
        for actor in OWN {
            let mut games = [[first, second], [second, first]].map(|cards| {
                let (mut state, original) = build(actor, actor, cards);
                let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
                // With a second artifact Saheeli asks which one.
                put(&mut state, actor, "Sol Ring", Zone::Battlefield);
                let saheeli = put(&mut state, actor, SAHEELI, Zone::Hand);
                pool(&mut state, actor, &[ManaColor::U, ManaColor::R], 1);
                cast(&mut state, saheeli, &[]);
                assert_eq!(resolve(&mut state), None);
                answer(&mut state, Action::ActivateAbility(saheeli, 0));
                for target in [stone, original] {
                    answer(&mut state, Action::ChooseTarget(Target::Object(target)));
                }
                stopped(state, stone, original)
            });
            let known = differences(&games);
            assert_same_views(&games);
            for game in &mut games {
                assert_eq!(resolve(&mut game.state), None);
                assert_nameless_copy(&game.state, game.metamorph);
                assert!(engine::object_has_type(
                    &game.state,
                    game.metamorph,
                    CardType::Artifact
                ));
                let original = game.state.objects.get(game.original);
                assert!(original.v4.face_down_v1.is_some());
            }
            assert_same_saves(&games, &known);
            assert_same_views(&games);

            for game in games {
                let (mut state, stone, original) = (game.state, game.metamorph, game.original);
                let metamorph = Reanimate.begin(&mut state, actor, stone);
                Reanimate.copy(&mut state, metamorph, stone);
                Reanimate.assert_copy(&state, metamorph);
                exile(&mut state, original);
                assert_nameless_copy(&state, stone);
                play_a_round(&mut state, actor);
                assert_eq!(engine::effective_name(&state, stone), "Mind Stone");
                Reanimate.assert_copy(&state, metamorph);
            }
        }
    }
}

/// Springheart Nantuko enchants the face-down creature, and its controller pays for a copy as a
/// land enters. They get a nameless token and no Insect. The token and its later copy stay after
/// the original left.
#[test]
fn issue1676_springheart_nantuko_makes_a_nameless_token() {
    for (build, [first, second]) in BUILDS {
        for actor in OWN {
            let mut games = [[first, second], [second, first]].map(|cards| {
                let (mut state, original) = build(actor, actor, cards);
                let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::G], 1);
                cast_mode(&mut state, nantuko, 1, &[Target::Object(original)]);
                assert_eq!(resolve(&mut state), None);
                let land = put(&mut state, actor, "Forest", Zone::Hand);
                pool(&mut state, actor, &[ManaColor::G], 1);
                answer(&mut state, Action::PlayLand(land));
                let pays = resolve(&mut state);
                assert!(
                    matches!(&pays, Some(Decision::ChooseEffectOption { player, .. })
                        if *player == actor),
                    "{pays:?}"
                );
                stopped(state, nantuko, original)
            });
            let known = differences(&games);
            assert_same_views(&games);
            let tokens = games.each_mut().map(|game| {
                answer(&mut game.state, Action::ChooseEffectOption(0));
                assert_eq!(resolve(&mut game.state), None);
                assert!(named(&game.state, actor, "Green Insect Token").is_empty());
                let original = game.state.objects.get(game.original);
                assert!(original.v4.face_down_v1.is_some());
                nameless_token(&game.state, actor)
            });
            assert_eq!(tokens[0], tokens[1]);
            assert_same_saves(&games, &known);
            assert_same_views(&games);

            for game in games {
                let (mut state, original, token) = (game.state, game.original, tokens[0]);
                let metamorph = Reanimate.begin(&mut state, actor, token);
                Reanimate.copy(&mut state, metamorph, token);
                exile(&mut state, original);
                play_a_round(&mut state, actor);
                assert_eq!(nameless_token(&state, actor), token);
                Reanimate.assert_copy(&state, metamorph);
            }
        }
    }
}

/// Reflection of Kiki-Jiki, the back of Fable of the Mirror-Breaker, makes a nameless token with
/// haste, which is gone after the end step. A Metamorph that copied it stays.
#[test]
fn issue1676_reflection_of_kiki_jiki_makes_a_nameless_token() {
    for (build, [first, second]) in BUILDS {
        for actor in OWN {
            let mut games = [[first, second], [second, first]].map(|cards| {
                let (mut state, original) = build(actor, actor, cards);
                let fable = "Fable of the Mirror-Breaker";
                let fable = put(&mut state, actor, fable, Zone::Battlefield);
                event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
                assert_eq!(resolve(&mut state), None);
                pool(&mut state, actor, &[], 1);
                answer(&mut state, Action::ActivateAbility(fable, 0));
                let target = Target::Object(original);
                answer(&mut state, Action::ChooseTarget(target));
                stopped(state, fable, original)
            });
            let known = differences(&games);
            assert_same_views(&games);
            let tokens = games.each_mut().map(|game| {
                assert_eq!(resolve(&mut game.state), None);
                let token = nameless_token(&game.state, actor);
                assert!(keyword(&game.state, token, Keywords::HASTE));
                token
            });
            assert_eq!(tokens[0], tokens[1]);
            assert_same_saves(&games, &known);
            assert_same_views(&games);

            for game in games {
                let (mut state, original, token) = (game.state, game.original, tokens[0]);
                let metamorph = Reanimate.begin(&mut state, actor, token);
                Reanimate.copy(&mut state, metamorph, token);
                exile(&mut state, original);
                play_a_round(&mut state, actor);
                let side = &state.players[actor.index()].battlefield;
                assert!(!side.contains(&token));
                Reanimate.assert_copy(&state, metamorph);
            }
        }
    }
}

/// A disguised permanent has ward {2}, which a copy has to have too. That is not part of this:
/// Metamorph still stops the game before it enters, and Image still copies nothing and dies.
#[test]
fn issue1677_disguised_original_is_left_as_it_was() {
    for (actor, holder) in SEATS {
        for copier in COPIERS {
            if copier == Cast && cfg!(feature = "eternal-anonymous-copy-fixtures") {
                continue;
            }
            let cards = ["Flourishing Bloom-Kin"; 2];
            let game = offered_by(morphed, copier, actor, holder, cards);
            let (mut state, card, original) = (game.state, game.metamorph, game.original);
            assert_eq!(state.objects.get(original).v4.ward_generic, 2);
            if copier == Image {
                copier.copy(&mut state, card, original);
                assert_eq!(zone(&state, card), Zone::Graveyard);
                continue;
            }
            act(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(original)),
            );
            let stopped = engine::advance_until_decision(&mut state);
            assert!(
                matches!(
                    stopped,
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation
                            | UnsupportedMechanic::AnonymousMetamorphOutsideCatalogV1,
                        ..
                    }
                ),
                "{stopped:?}"
            );
            assert_ne!(zone(&state, card), Zone::Battlefield);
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
        for second in [Cast, Reanimate, ShowAndTell] {
            let game = offered(Image, actor, holder, MANIFESTED);
            let (mut state, image, original) = (game.state, game.metamorph, game.original);
            Image.copy(&mut state, image, original);
            let metamorph = second.begin(&mut state, actor, original);
            second.copy(&mut state, metamorph, original);

            // With a second candidate Bargain asks.
            let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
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
            assert_eq!(candidates, [metamorph, stone]);
        }
    }
}

/// A changed save can name neither the hidden card as the one that was copied, nor a face-up
/// permanent as the face-down one. That is the same after both left.
#[test]
fn issue1677_restore_refuses_a_changed_original() {
    for (build, cards) in BUILDS {
        for (actor, holder) in SEATS {
            for leave in [false, true] {
                let game = offered_by(build, Reanimate, actor, holder, cards);
                let (mut state, card, original) = (game.state, game.metamorph, game.original);
                Reanimate.copy(&mut state, card, original);
                let other = put(&mut state, holder, "Baleful Strix", Zone::Battlefield);
                let contracts = [original, other]
                    .map(|object| AbilitySourceContractV4::capture(&state, object));
                let [hidden, mut face_up] = contracts;
                assert_eq!(hidden.card_def, id(cards[0]));
                let mut right = hidden;
                right.card_def = id(FORM);
                face_up.card_def = id(FORM);
                if leave {
                    exile(&mut state, original);
                    exile(&mut state, other);
                }
                for (copied, loads) in [(right, true), (hidden, false), (face_up, false)] {
                    let passed = pass_with_original(&state, copied);
                    assert_eq!(passed.is_ok(), loads, "{leave} {copied:?}: {passed:?}");
                }
            }
        }
    }
}

/// Passes priority in a saved and loaded game whose receipts name `copied` as the original.
fn pass_with_original(state: &GameState, copied: AbilitySourceContractV4) -> Result<(), String> {
    let mut save = serde_json::to_value(state).unwrap();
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
    engine::advance_until_decision(&mut loaded);
    engine::step(&mut loaded, Action::Pass)
}
