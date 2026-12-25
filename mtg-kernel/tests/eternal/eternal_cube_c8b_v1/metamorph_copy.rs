//! Phyrexian Metamorph copies a permanent that is itself a copy, cast or
//! returned by Metamorphosis Fanatic (#1669). What the first copy effect added
//! is part of what Metamorph copies (CR 707.2, 707.9).

use super::*;

const METAMORPH: &str = "Phyrexian Metamorph";
const IMAGE: &str = "Phantasmal Image";
const SPIDER_MAN: &str = "Superior Spider-Man";
const FANATIC: &str = "Metamorphosis Fanatic";

/// Metamorph is cast, or Metamorphosis Fanatic returns it.
const ENTRIES: [&str; 2] = [METAMORPH, FANATIC];

fn seats_and_entries() -> impl Iterator<Item = (PlayerId, &'static str)> {
    [P0, P1]
        .into_iter()
        .flat_map(|actor| ENTRIES.map(|entry| (actor, entry)))
}

/// `actor`'s Metamorph enters as a copy of `model`.
fn enters_as(state: &mut GameState, actor: PlayerId, entry: &str, model: ObjectId) -> ObjectId {
    let by_fanatic = entry == FANATIC;
    let place = if by_fanatic {
        Zone::Graveyard
    } else {
        Zone::Hand
    };
    let metamorph = put(state, actor, METAMORPH, place);
    if by_fanatic {
        let fanatic = put(state, actor, FANATIC, Zone::Hand);
        pool(state, actor, &[ManaColor::B; 2], 4);
        cast(state, fanatic, &[]);
    } else {
        pool(state, actor, &[ManaColor::U], 3);
        cast(state, metamorph, &[]);
    }
    let card = Target::Object(metamorph);
    let copied = Target::Object(model);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&card) => {
            Action::ChooseTarget(card)
        }
        Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets.contains(&copied) => {
            Action::ChooseEffectTarget(copied)
        }
        Decision::ChooseMeddlingMageNameV1 { .. } => Action::ChooseEffectOption(0),
        other => first_answer(other),
    });
    shows_card(state, metamorph, state.objects.get(model).card_def);
    let lifelink = state.objects.get(metamorph).v4.lifelink_keyword_counters;
    assert_eq!(lifelink, i16::from(by_fanatic));
    metamorph
}

fn leaves(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Graveyard));
    settled(state);
    assert!(!on_battlefield(state, object));
}

/// Metamorph copies a Phantasmal Image and is an Illusion that is sacrificed
/// when it becomes a target. Or it copies a Superior Spider-Man and has his name,
/// size and types. It is an artifact as well. Another Metamorph copies the same
/// from it, and the save is accepted, also after the first ones have left.
#[test]
fn issue1669_metamorph_has_what_a_copy_added() {
    for (actor, entry) in seats_and_entries() {
        for kind in [IMAGE, SPIDER_MAN] {
            let mut state = main_phase_of(actor);
            let model = changed_copy(&mut state, actor, kind);
            let metamorph = enters_as(&mut state, actor, entry, model);
            live_and_reloaded(state, |state| {
                next(state);
                has_exception(state, metamorph, kind);
                assert!(has_type(state, metamorph, CardType::Artifact));
                if kind == IMAGE {
                    let mut targeted = state.clone();
                    coating_targets(&mut targeted, actor, metamorph);
                    assert_eq!(zone(&targeted, metamorph), Zone::Graveyard, "{entry}");
                    let own = targeted.objects.get(metamorph).card_def;
                    assert_eq!(own, id(METAMORPH));
                }
                leaves(state, model);
                next(&mut reload(state));
                has_exception(state, metamorph, kind);
                let again = metamorph_returns_as(state, actor, metamorph);
                leaves(state, metamorph);
                assert_eq!(state.objects.get(metamorph).card_def, id(METAMORPH));
                assert!(!saves_exceptions(state, metamorph));
                next(&mut reload(state));
                to_main_of(state, actor.opponent());
                has_exception(state, again, kind);
                assert!(has_type(state, again, CardType::Artifact));
                next(&mut reload(state));
            });
        }
    }
}

/// Phantasmal Image and Reflection of Kiki-Jiki copy the Metamorph that copied an
/// Image or a Spider-Man. The new copies have the same, and the save is accepted
/// after the Metamorph has left.
#[test]
fn issue1669_other_copies_of_such_a_metamorph_have_it_too() {
    for (actor, entry) in seats_and_entries() {
        for kind in [IMAGE, SPIDER_MAN] {
            let mut state = main_phase_of(actor);
            let model = changed_copy(&mut state, actor, kind);
            let metamorph = enters_as(&mut state, actor, entry, model);
            leaves(&mut state, model);
            let image = copy_with(&mut state, actor, metamorph, IMAGE, metamorph);
            let token = reflection_copies(&mut state, actor, metamorph, 1)[0];
            let returned = metamorph_returns_as(&mut state, actor, token);
            leaves(&mut state, metamorph);
            live_and_reloaded(state, |state| {
                next(state);
                for copy in [image, token, returned] {
                    has_exception(state, copy, kind);
                    assert!(has_type(state, copy, CardType::Artifact));
                }
                assert!(is_sacrificed_as_a_target(state, image));
                assert!(hasty(state, returned));
            });
        }
    }
}

/// Absorbing Man is a copy of a Mind Stone. The opponent's Metamorph of him is a
/// Mind Stone that is also Absorbing Man, a legendary 4/4 with vigilance, and
/// stays that way when his own copy has ended.
#[test]
fn issue1669_metamorph_has_absorbing_mans_exceptions() {
    for (actor, entry) in seats_and_entries() {
        let mut state = main_phase_of(actor);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        pass_until(&mut state, |s| s.active_player != actor);
        pass_until(&mut state, |s| {
            s.active_player == actor && s.step == Step::Main1
        });
        settle_choosing(&mut state, stone);
        shows_card(&state, man, id("Mind Stone"));
        let opponent = actor.opponent();
        to_main_of(&mut state, opponent);
        let metamorph = enters_as(&mut state, opponent, entry, man);
        live_and_reloaded(state, |state| {
            to_main_of(state, actor);
            to_main_of(state, opponent);
            assert_eq!(engine::effective_name(state, metamorph), "Absorbing Man");
            assert_eq!(state.objects.get(metamorph).card_def, id("Mind Stone"));
            for card_type in [CardType::Artifact, CardType::Creature] {
                assert!(has_type(state, metamorph, card_type), "{actor:?} {entry}");
            }
            assert_eq!(power_toughness(state, metamorph), (4, 4));
            let supertypes = engine::effective_supertypes(state, metamorph);
            assert!(supertypes.contains(&Supertype::Legendary));
            assert!(keyword(state, metamorph, Keywords::VIGILANCE));
            next(&mut reload(state));
        });
    }
}

/// "Except it has haste" is a copiable value of Reflection of Kiki-Jiki's token,
/// so a Metamorph of the token has haste, and it stays after the end step. A
/// Metamorph of the creature itself has no haste, and its save has no row for
/// exceptions.
#[test]
fn issue1669_metamorph_of_a_reflection_token_has_haste() {
    for (actor, entry) in seats_and_entries() {
        let mut state = main_phase_of(actor);
        let enforcer = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        let token = reflection_copies(&mut state, actor, enforcer, 1)[0];
        for (model, haste) in [(token, true), (enforcer, false)] {
            let mut state = state.clone();
            let metamorph = enters_as(&mut state, actor, entry, model);
            live_and_reloaded(state, |state| {
                assert_eq!(hasty(state, metamorph), haste, "{actor:?} {entry}");
                assert_eq!(saves_exceptions(state, metamorph), haste);
                to_main_of(state, actor.opponent());
                assert!(!on_battlefield(state, token), "{actor:?} {entry}");
                assert_eq!(zone(state, metamorph), Zone::Battlefield);
                assert_eq!(hasty(state, metamorph), haste, "{actor:?} {entry}");
                next(&mut reload(state));
            });
        }
    }
}

/// A Metamorph of a prototyped Boulderbranch Golem is a green 3/3 with mana value
/// 4, and its controller gains 3 life. Of a full Golem it is a 6/5, and they
/// gain 6.
#[test]
fn issue1669_metamorph_has_the_prototype_values() {
    for (actor, entry) in seats_and_entries() {
        for prototyped in [true, false] {
            let mut state = main_phase_of(actor);
            let golem = if prototyped {
                cast_prototyped_golem(&mut state, actor)
            } else {
                let golem = "Boulderbranch Golem";
                put(&mut state, actor, golem, Zone::Battlefield)
            };
            let before = life(&state, actor);
            let metamorph = enters_as(&mut state, actor, entry, golem);
            let gained = if prototyped { 3 } else { 6 };
            assert_eq!(life(&state, actor), before + gained, "{actor:?} {entry}");
            leaves(&mut state, golem);
            let again = metamorph_returns_as(&mut state, actor, metamorph);
            live_and_reloaded(state, |state| {
                next(state);
                for copy in [metamorph, again] {
                    if prototyped {
                        is_prototyped_golem(state, copy);
                    } else {
                        is_full_golem(state, copy);
                    }
                }
            });
        }
    }
}

/// A Metamorph of Reflection of Kiki-Jiki is that creature and not the Saga on its
/// front face, because only the face that is up is copied. It has no lore counter,
/// gets none, and can copy a creature on its controller's next turn. It leaves as
/// Phyrexian Metamorph.
#[test]
fn issue1669_metamorph_copies_the_face_that_is_up() {
    for (actor, entry) in seats_and_entries() {
        let mut state = main_phase_of(actor);
        let fable = "Fable of the Mirror-Breaker";
        let fable = put(&mut state, actor, fable, Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        settled(&mut state);
        let metamorph = enters_as(&mut state, actor, entry, fable);
        assert!(named(&state, actor, "Fable Goblin Shaman Token").is_empty());
        let is_reflection = |state: &GameState, object: ObjectId| {
            let live = state.objects.get(object);
            assert_eq!(live.v4.face_index, 1, "{actor:?} {entry}");
            assert_eq!(live.counters, Default::default(), "{actor:?} {entry}");
            assert!(!live.tapped);
            let name = engine::effective_name(state, object);
            assert_eq!(name, "Reflection of Kiki-Jiki");
            assert!(has_type(state, object, CardType::Creature));
            assert!(has_type(state, object, CardType::Artifact));
            assert!(has_subtype(state, object, Subtype::Goblin));
            assert_eq!(power_toughness(state, object), (2, 2));
        };
        is_reflection(&state, metamorph);
        let again = metamorph_returns_as(&mut state, actor, metamorph);
        live_and_reloaded(state, |state| {
            next(state);
            is_reflection(state, metamorph);
            is_reflection(state, again);
            to_main_of(state, actor.opponent());
            to_main_of(state, actor);
            is_reflection(state, metamorph);
            let elves = put(state, actor, "Llanowar Elves", Zone::Battlefield);
            pool(state, actor, &[], 1);
            activate(state, metamorph, 0, &[Target::Object(elves)]);
            settled(state);
            assert_eq!(named(state, actor, "Llanowar Elves").len(), 2);
            leaves(state, metamorph);
            let live = state.objects.get(metamorph);
            assert_eq!((live.card_def, live.v4.face_index), (id(METAMORPH), 0));
            next(&mut reload(state));
        });
    }
}

/// Spider-Man is a Myr Enforcer through an Assimilation Aegis. Metamorph copies
/// only what the newest copy shows, so it has nothing of Spider-Man's, and its save
/// has no row for exceptions. It stays an Enforcer after the Aegis has left.
#[test]
fn issue1669_metamorph_copies_only_what_the_newest_copy_shows() {
    for (actor, entry) in seats_and_entries() {
        let mut state = main_phase_of(actor);
        let spider_man = spider_man_as_strix(&mut state, actor);
        let opponent = actor.opponent();
        let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
        let aegis = aegis_exiling(&mut state, actor, enforcer);
        equip_aegis(&mut state, actor, aegis, spider_man, enforcer);
        let metamorph = enters_as(&mut state, actor, entry, spider_man);
        live_and_reloaded(state, |state| {
            next(state);
            disenchant_by(state, actor, aegis);
            is_spider_man(state, spider_man);
            shows_card(state, metamorph, id("Myr Enforcer"));
            assert_eq!(engine::effective_name(state, metamorph), "Myr Enforcer");
            assert!(!has_subtype(state, metamorph, Subtype::Hero));
            assert!(!saves_exceptions(state, metamorph), "{actor:?} {entry}");
            next(&mut reload(state));
        });
    }
}

/// Saheeli makes a Metamorph that is Spider-Man a copy of Llanowar Elves until end
/// of turn. Meanwhile it is an ordinary artifact Elf, and afterwards it is
/// Spider-Man again.
#[test]
fn issue1669_metamorph_has_the_exceptions_back_after_saheelis_copy() {
    for (actor, entry) in seats_and_entries() {
        let (mut state, saheeli) = with_saheeli(actor);
        let spider_man = spider_man_as_strix(&mut state, actor);
        let metamorph = enters_as(&mut state, actor, entry, spider_man);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, metamorph, elves);
        live_and_reloaded(state, |state| {
            assert_eq!(power_toughness(state, metamorph), (1, 1));
            assert!(!has_subtype(state, metamorph, Subtype::Hero));
            to_main_of(state, actor.opponent());
            is_spider_man(state, metamorph);
            assert!(has_type(state, metamorph, CardType::Artifact));
            next(&mut reload(state));
        });
    }
}

/// A cast Metamorph copies a Meddling Mage by its own route, because the name is
/// chosen before it enters. If the Mage is a Phantasmal Image, Metamorph is an
/// Illusion that is sacrificed when it becomes a target.
#[test]
fn issue1669_metamorph_of_an_image_as_meddling_mage_is_an_illusion() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let mage = put(&mut state, actor, "Meddling Mage", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 0);
        cast(&mut state, mage, &[]);
        settle_naming(&mut state, mage);
        let image = put(&mut state, actor, IMAGE, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, image, &[]);
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseMeddlingMageNameV1 { .. } => Action::ChooseEffectOption(0),
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            other => first_answer(other),
        });
        shows_card(&state, image, id("Meddling Mage"));
        for (model, illusion) in [(image, true), (mage, false)] {
            let mut state = state.clone();
            let metamorph = enters_as(&mut state, actor, METAMORPH, model);
            live_and_reloaded(state, |state| {
                next(state);
                assert!(has_type(state, metamorph, CardType::Artifact));
                assert_eq!(has_subtype(state, metamorph, Subtype::Illusion), illusion);
                assert_eq!(saves_exceptions(state, metamorph), illusion);
                coating_targets(state, actor, metamorph);
                assert_eq!(on_battlefield(state, metamorph), !illusion, "{actor:?}");
                next(&mut reload(state));
            });
        }
    }
}

/// A save from before Metamorph copied the exceptions. Its Metamorph is a plain
/// Baleful Strix or Llanowar Elves and stays that way, also in a copy of it. A new
/// Metamorph in that game has the exceptions.
#[test]
fn issue1669_older_save_plays_on() {
    for (actor, entry) in seats_and_entries() {
        for kind in [IMAGE, SPIDER_MAN] {
            let mut state = main_phase_of(actor);
            let model = changed_copy(&mut state, actor, kind);
            let metamorph = enters_as(&mut state, actor, entry, model);
            let rows = &mut state.eternal_v1.as_mut().unwrap().c8b.copy_mods;
            rows.retain(|(host, _)| host.object != metamorph);
            let live = state.objects.get_mut(metamorph);
            let plain = ObjectStateV4::from_card_def(live.card_def);
            live.name = CARD_DEFS[usize::from(live.card_def)].object_name.into();
            live.v4.effective_subtype_ids = plain.effective_subtype_ids;
            live_and_reloaded(state, |state| {
                next(state);
                let copy = metamorph_returns_as(state, actor, metamorph);
                for object in [metamorph, copy] {
                    assert!(has_type(state, object, CardType::Artifact));
                    assert!(!has_subtype(state, object, Subtype::Illusion), "{entry}");
                    assert!(!has_subtype(state, object, Subtype::Hero), "{entry}");
                }
                next(&mut reload(state));
                let new = enters_as(state, actor, entry, model);
                has_exception(state, new, kind);
                leaves(state, metamorph);
                next(&mut reload(state));
            });
        }
    }
}

/// Nothing records what such a Metamorph copied, so a load accepts what a card in
/// that game can add. Spider-Man's name on a copy of the Metamorph is refused in a
/// save without his card, and accepted if another one is in a library.
#[test]
fn issue1669_load_refuses_an_exception_without_its_card() {
    for (actor, entry) in seats_and_entries() {
        for another in [false, true] {
            let mut state = main_phase_of(actor);
            if another {
                put(&mut state, actor, SPIDER_MAN, Zone::Library);
            }
            let spider_man = changed_copy(&mut state, actor, SPIDER_MAN);
            let metamorph = enters_as(&mut state, actor, entry, spider_man);
            metamorph_returns_as(&mut state, actor, metamorph);
            leaves(&mut state, spider_man);
            next(&mut reload(&state));
            state.objects.get_mut(spider_man).card_def = id("Llanowar Elves");
            let decision = engine::advance_until_decision(&mut reload(&state));
            let loads = matches!(decision, Decision::CastSpellOrPass { .. });
            let refused = matches!(decision, Decision::Halted { .. });
            assert_eq!(
                (loads, refused),
                (another, !another),
                "{actor:?} {entry}: {decision:?}"
            );
        }
    }
}

/// Mockingbird copied Llanowar Elves, and a Phantasmal Image copied that.
/// Metamorph has what both of them added: it is a Bird with flying and an Illusion.
/// A copy of it has the same, and the save is accepted after it has left.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn popular_issue1669_metamorph_of_an_image_as_mockingbird_flies() {
    for (actor, entry) in seats_and_entries() {
        let mut state = main_phase_of(actor);
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let bird = put(&mut state, actor, "Mockingbird", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 0);
        cast(&mut state, bird, &[]);
        settle_option(&mut state, 1);
        let image = copy_with(&mut state, actor, bird, IMAGE, bird);
        let metamorph = enters_as(&mut state, actor, entry, image);
        let is_flying_illusion = |state: &GameState, object: ObjectId| {
            assert_eq!(state.objects.get(object).card_def, id("Llanowar Elves"));
            assert!(has_type(state, object, CardType::Artifact), "{entry}");
            assert!(has_subtype(state, object, Subtype::Bird), "{entry}");
            assert!(keyword(state, object, Keywords::FLYING), "{entry}");
            assert!(is_sacrificed_as_a_target(state, object), "{entry}");
        };
        live_and_reloaded(state, |state| {
            next(state);
            is_flying_illusion(state, metamorph);
            let copy = metamorph_returns_as(state, actor, metamorph);
            leaves(state, metamorph);
            is_flying_illusion(state, copy);
            next(&mut reload(state));
        });
    }
}
