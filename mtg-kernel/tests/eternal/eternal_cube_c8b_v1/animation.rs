//! An animation applies after copy effects, even when it resolved first.
use super::*;

const ARMOR: &str = "Iron Man Armor";

fn animate(state: &mut GameState, actor: PlayerId, object: ObjectId, cost: u8) {
    pool(state, actor, &[], cost);
    activate(state, object, 0, &[]);
    settled(state);
    assert!(state.objects.get(object).v4.animation_timestamp.is_some());
}

fn check_armor(state: &GameState, host: ObjectId, pt: (i32, i32), flying: bool) {
    for ty in [CardType::Creature, CardType::Artifact] {
        assert!(has_type(state, host, ty));
    }
    for subtype in [Subtype::Construct, Subtype::Hero] {
        assert!(engine::has_effective_subtype(state, host, subtype));
    }
    assert_eq!(keyword(state, host, Keywords::FLYING), flying);
    assert_eq!(power_toughness(state, host), pt);
}

fn armor_as_ring(actor: PlayerId) -> (GameState, ObjectId) {
    let (mut state, saheeli) = with_saheeli(actor);
    let host = put(&mut state, actor, ARMOR, Zone::Battlefield);
    let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    animate(&mut state, actor, host, 2);
    saheeli_copies(&mut state, saheeli, host, ring);
    (state, host)
}

#[test]
fn issue1663_animated_armor_copies_ring_until_cleanup() {
    for actor in [P0, P1] {
        let (state, host) = armor_as_ring(actor);
        live_and_reloaded(state, |state| {
            assert_eq!(engine::effective_name(state, host), "Sol Ring");
            check_armor(state, host, (2, 2), true);
            assert!(!engine::has_effective_subtype(
                state,
                host,
                Subtype::Equipment
            ));
            pass_until(state, |s| s.active_player != actor);
            assert_eq!(engine::effective_name(state, host), ARMOR);
            assert!(!has_type(state, host, CardType::Creature));
            assert!(state.objects.get(host).v4.animation_timestamp.is_none());
            assert!(!keyword(state, host, Keywords::FLYING));
        });
    }
}

/// A timestamp alone cannot tell which card animated itself. Old saves keep
/// their displayed definition until cleanup, when the original card returns.
#[test]
fn issue1663_an_older_save_without_the_animation_source_still_loads() {
    for actor in [P0, P1] {
        let (state, host) = armor_as_ring(actor);
        let json = serde_json::to_string(&state).unwrap();
        let origin = format!(r#","animation_source_v1":{}"#, id(ARMOR));
        let old = json.replace(&origin, "");
        let mut loaded: GameState = serde_json::from_str(&old).unwrap();
        assert!(!has_type(&loaded, host, CardType::Creature));
        pass_until(&mut loaded, |s| s.active_player != actor);
        assert_eq!(engine::effective_name(&loaded, host), ARMOR);
        assert!(loaded.objects.get(host).v4.animation_timestamp.is_none());
    }
}

#[test]
fn issue1663_armor_animation_replaces_the_copied_creature_types() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let host = put(&mut state, actor, ARMOR, Zone::Battlefield);
        let model = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        animate(&mut state, actor, host, 2);
        saheeli_copies(&mut state, saheeli, host, model);
        live_and_reloaded(state, |state| {
            check_armor(state, host, (1, 1), true);
            assert!(!engine::has_effective_subtype(state, host, Subtype::Elf));
            assert!(engine::has_effective_subtype(state, model, Subtype::Elf));
        });
    }
}

#[test]
fn issue1663_dress_down_removes_flying_and_bonus_from_armor_showing_ring() {
    for actor in [P0, P1] {
        let (mut state, host) = armor_as_ring(actor);
        // Keep the 0/0 alive so both grants can be checked separately.
        state.objects.get_mut(host).counters.plus1_plus1 = 1;
        let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, dress, &[]);
        live_and_reloaded(state, |state| {
            settled(state);
            check_armor(state, host, (1, 1), false);
            check_armor(&reload(state), host, (1, 1), false);
            event::propose_and_commit(state, ProposedEvent::zone_change(dress, Zone::Graveyard));
            settled(state);
            // Casting Dress Down also triggered Saheeli. Both Rings and
            // that Servo count once the bonus returns.
            let servos = named(state, actor, "Servo Token");
            assert_eq!(servos.len(), 1);
            check_armor(state, host, (4, 4), true);
            event::propose_and_commit(
                state,
                ProposedEvent::zone_change(servos[0], Zone::Graveyard),
            );
            settled(state);
            check_armor(state, host, (3, 3), true);
        });
    }
}

#[test]
fn issue1663_factory_copying_armor_keeps_only_its_factory_animation() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let factory = put(&mut state, actor, "Mishra's Factory", Zone::Battlefield);
        let model = put(&mut state, actor, ARMOR, Zone::Battlefield);
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        animate(&mut state, actor, factory, 1);
        saheeli_copies(&mut state, saheeli, factory, model);
        live_and_reloaded(state, |state| {
            assert_eq!(engine::effective_name(state, factory), ARMOR);
            assert!(has_type(state, factory, CardType::Artifact));
            assert!(has_type(state, factory, CardType::Creature));
            assert!(!has_type(state, factory, CardType::Land));
            assert!(engine::has_effective_subtype(
                state,
                factory,
                Subtype::AssemblyWorker
            ));
            for subtype in [Subtype::Construct, Subtype::Hero] {
                assert!(!engine::has_effective_subtype(state, factory, subtype));
            }
            assert_eq!(power_toughness(state, factory), (2, 2));
            assert!(!keyword(state, factory, Keywords::FLYING));
            pass_until(state, |s| s.active_player != actor);
            assert!(has_type(state, factory, CardType::Land));
            assert!(!has_type(state, factory, CardType::Creature));
        });
    }
}

#[test]
fn issue1663_animation_of_a_temporary_armor_copy_expires_with_it() {
    for actor in [P0, P1] {
        let (mut state, saheeli) = with_saheeli(actor);
        let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        let model = put(&mut state, actor, ARMOR, Zone::Battlefield);
        saheeli_copies(&mut state, saheeli, ring, model);
        animate(&mut state, actor, ring, 2);
        live_and_reloaded(state, |state| {
            check_armor(state, ring, (2, 2), true);
            pass_until(state, |s| s.active_player != actor);
            assert_eq!(engine::effective_name(state, ring), "Sol Ring");
            assert!(state.objects.get(ring).v4.animation_timestamp.is_none());
            assert!(!has_type(state, ring, CardType::Creature));
        });
    }
}

#[test]
fn issue1663_metamorph_as_armor_animates_after_dress_down() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let model = put(&mut state, actor, ARMOR, Zone::Battlefield);
        let copy = metamorph_returns_as(&mut state, actor, model);
        let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, dress, &[]);
        settled(&mut state);
        animate(&mut state, actor, copy, 2);
        live_and_reloaded(state, |state| check_armor(state, copy, (2, 2), true));
    }
}

/// Dress Down is older than the animation, so the Armor keeps what the
/// animation gives it (613.7). No copy effect is in this game. Sacred Cat shows
/// that Dress Down works. It is no artifact, so the bonus doesn't count it.
#[test]
fn issue1663_armor_animated_after_dress_down_keeps_flying_and_bonus() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let armor = put(&mut state, actor, ARMOR, Zone::Battlefield);
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        let cat = put(&mut state, actor, "Sacred Cat", Zone::Battlefield);
        assert!(keyword(&state, cat, Keywords::LIFELINK));
        let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, dress, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, dress), Zone::Battlefield);
        animate(&mut state, actor, armor, 2);
        live_and_reloaded(state, |state| {
            assert_eq!(zone(state, dress), Zone::Battlefield);
            assert!(!keyword(state, cat, Keywords::LIFELINK));
            check_armor(state, armor, (2, 2), true);
        });
    }
}

/// The animation is older than Dress Down, so the Armor loses what the
/// animation gave it (613.7). No copy effect is in this game.
#[test]
fn issue1663_armor_animated_before_dress_down_loses_flying_and_bonus() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let armor = put(&mut state, actor, ARMOR, Zone::Battlefield);
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        animate(&mut state, actor, armor, 2);
        // Keep the 0/0 alive so both grants can be checked separately.
        state.objects.get_mut(armor).counters.plus1_plus1 = 1;
        check_armor(&state, armor, (3, 3), true);
        let dress = put(&mut state, actor, "Dress Down", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 1);
        cast(&mut state, dress, &[]);
        live_and_reloaded(state, |state| {
            settled(state);
            assert_eq!(zone(state, dress), Zone::Battlefield);
            check_armor(state, armor, (1, 1), false);
            check_armor(&reload(state), armor, (1, 1), false);
        });
    }
}

/// Tidebinder counters the top activation. The older activation then
/// resolves while the permanent has no printed abilities (#1574).
#[test]
fn issue1663_metamorph_gets_the_bonus_when_its_animation_resolves_after_tidebinder() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let model = put(&mut state, actor, ARMOR, Zone::Battlefield);
        let copy = metamorph_returns_as(&mut state, actor, model);
        let binder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
        pool(&mut state, actor, &[], 4);
        activate(&mut state, copy, 0, &[]);
        activate(&mut state, copy, 0, &[]);
        next(&mut state);
        assert_eq!(state.stack.len(), 2);
        let target = Target::StackItem(state.stack.last().unwrap().v4.stack_item_id);
        pool(&mut state, actor, &[ManaColor::U], 2);
        cast(&mut state, binder, &[]);
        let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(&mut state) else {
            panic!("missing Tidebinder target");
        };
        assert!(legal_targets.contains(&target));
        act(&mut state, Action::ChooseTarget(target));
        live_and_reloaded(state, |state| {
            settled(state);
            assert_eq!(zone(state, copy), Zone::Battlefield);
            check_armor(state, copy, (2, 2), true);
            pool(state, actor, &[], 2);
            assert!(!activatable(state, copy, 0));
        });
    }
}

fn glyph_on(state: &mut GameState, actor: PlayerId, host: ObjectId) {
    let glyph = put(state, actor, "Zoetic Glyph", Zone::Hand);
    pool(state, actor, &[ManaColor::U], 2);
    cast(state, glyph, &[Target::Object(host)]);
    settled(state);
}

#[test]
fn issue1663_glyph_adds_golem_and_preserves_armors_flying_until_cleanup() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let host = put(&mut state, actor, ARMOR, Zone::Battlefield);
        animate(&mut state, actor, host, 2);
        glyph_on(&mut state, actor, host);
        live_and_reloaded(state, |state| {
            check_armor(state, host, (6, 5), true);
            assert!(engine::has_effective_subtype(state, host, Subtype::Golem));
            pass_until(state, |s| s.active_player != actor);
            assert!(engine::has_effective_subtype(state, host, Subtype::Golem));
            assert!(!engine::has_effective_subtype(state, host, Subtype::Hero));
            assert!(!keyword(state, host, Keywords::FLYING));
            assert_eq!(power_toughness(state, host), (5, 4));
        });
    }
}

#[test]
fn issue1663_armor_already_animated_by_glyph_cannot_grant_itself_flying() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let host = put(&mut state, actor, ARMOR, Zone::Battlefield);
        glyph_on(&mut state, actor, host);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, host, 0, &[]);
        live_and_reloaded(state, |state| {
            settled(state);
            assert!(state.objects.get(host).v4.animation_timestamp.is_none());
            assert!(engine::has_effective_subtype(state, host, Subtype::Golem));
            assert!(!keyword(state, host, Keywords::FLYING));
            assert_eq!(power_toughness(state, host), (5, 4));
        });
    }
}
