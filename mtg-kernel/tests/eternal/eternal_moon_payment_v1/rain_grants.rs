//! Rain grants an ability to each land the caster controls as it resolves.
//! A later removal can hide the grant until either effect ends.
use super::*;

const ARBOR: &str = "Dryad Arbor";

fn assert_hidden(state: &mut GameState, land: ObjectId, index: u8) {
    rain_slots(state, land, &[]);
    reject_tap(state, Action::ActivateAbility(land, index));
    assert_eq!(state.objects.get(land).zone, Zone::Battlefield);
}

fn check_sacrifice(state: &GameState, land: ObjectId, index: u8) {
    let mut loaded = reload_mana_game(state);
    let actor = loaded.objects.get(land).controller;
    rain_slots(&mut loaded, land, &[index]);
    let before = mana(&loaded, actor, ManaColor::B);
    act(&mut loaded, Action::ActivateAbility(land, index));
    assert_eq!(loaded.objects.get(land).zone, Zone::Graveyard);
    assert_eq!(mana(&loaded, actor, ManaColor::B), before + 1);
    assert!(loaded.stack.is_empty());
}

#[test]
fn rain_in_response_to_alpine_moon_loses_the_sacrifice_until_the_moon_leaves() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = game(opponent);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let moon = put(&mut state, opponent, "Alpine Moon", Zone::Hand);
        let rain = put(&mut state, actor, "Rain of Filth", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::R], 0);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast(&mut state, moon, &[]);
        act(&mut state, Action::Pass);
        cast(&mut state, rain, &[]);
        next(&mut state);
        assert_eq!(state.stack.len(), 2);
        finish_alpine_moon(&mut state, opponent, moon, ARBOR);
        assert_eq!(state.objects.get(rain).zone, Zone::Graveyard);
        assert_eq!(mana(&state, actor, ManaColor::B), 0);
        act(&mut state, Action::Pass);
        assert_hidden(&mut state, arbor, 0);
        let mut loaded = reload_mana_game(&state);
        assert_hidden(&mut loaded, arbor, 0);
        event::propose_and_commit(
            &mut loaded,
            ProposedEvent::zone_change(moon, Zone::Graveyard),
        );
        settled(&mut loaded);
        check_sacrifice(&loaded, arbor, 0);
    }
}

#[test]
fn rain_after_alpine_moon_renews_the_grant_and_includes_only_current_lands() {
    for actor in [P0, P1] {
        for first_rain in [false, true] {
            let mut state = game(actor);
            let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
            if first_rain {
                cast_rain(&mut state, actor);
                check_sacrifice(&state, arbor, 0);
            }
            alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            assert_hidden(&mut state, arbor, 0);
            assert_hidden(&mut state, island, 0);
            let mut loaded = reload_mana_game(&state);
            cast_rain(&mut loaded, actor);
            check_sacrifice(&loaded, arbor, 0);
            check_sacrifice(&loaded, island, 0);
            assert_eq!(loaded.eternal_v1.as_ref().unwrap().e8a.rain_lands.len(), 2);
            let plains = put(&mut loaded, actor, "Plains", Zone::Battlefield);
            assert_hidden(&mut loaded, plains, 0);
        }
    }
}

#[test]
fn a_later_land_type_setter_leaves_rain_at_the_stage_overlap_slot() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, ARBOR);
        cast_rain(&mut state, actor);
        for seas in [false, true] {
            let mut game = reload_mana_game(&state);
            if seas {
                cast_from_pool(
                    &mut game,
                    actor,
                    "Spreading Seas",
                    &[ManaColor::U],
                    1,
                    &[Target::Object(stage)],
                );
            } else {
                cast_from_pool(&mut game, actor, "Blood Moon", &[ManaColor::R], 2, &[]);
            }
            reject_tap(&game, Action::ActivateAbility(stage, 0));
            check_sacrifice(&game, stage, RAIN_WITH_GRANT);
            alpine_moon_naming(&mut game, actor.opponent(), ARBOR);
            assert_hidden(&mut game, stage, RAIN_WITH_GRANT);
            cast_rain(&mut game, actor);
            check_sacrifice(&game, stage, RAIN_WITH_GRANT);
        }
    }
}

#[test]
fn rain_under_dress_down_refreshes_only_the_casters_lands() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let island = put(&mut state, actor, "Island", Zone::Battlefield);
        let other = put(&mut state, opponent, ARBOR, Zone::Battlefield);
        cast_rain(&mut state, actor);
        let dress = cast_from_pool(&mut state, actor, "Dress Down", &[ManaColor::U], 1, &[]);
        assert_hidden(&mut state, arbor, 0);
        check_sacrifice(&state, island, 0);

        // The other player gets a later grant. The first Arbor's grant
        // must keep its original timestamp even though the turn is the same.
        let rain = put(&mut state, opponent, "Rain of Filth", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::B], 0);
        act(&mut state, Action::Pass);
        cast(&mut state, rain, &[]);
        settled(&mut state);
        let mut loaded = reload_mana_game(&state);
        assert_hidden(&mut loaded, arbor, 0);
        let mut opponent_priority = loaded.clone();
        act(&mut opponent_priority, Action::Pass);
        check_sacrifice(&opponent_priority, other, 0);

        event::propose_and_commit(
            &mut loaded,
            ProposedEvent::zone_change(dress, Zone::Graveyard),
        );
        settled(&mut loaded);
        check_sacrifice(&loaded, arbor, 0);
    }
}

#[test]
fn undated_rain_grants_are_older_than_removal_until_rain_resolves_again() {
    use std::hash::{Hash, Hasher};

    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        cast_rain(&mut state, actor);
        check_sacrifice(&state, arbor, 0);
        let timed = state.state_hash();

        // A rules-65 save has rain_lands and no timestamp table.
        let e8a = &mut state.eternal_v1.as_mut().unwrap().e8a;
        let mut legacy = serde_json::to_value(&*e8a).unwrap();
        let stamps = legacy
            .as_object_mut()
            .unwrap()
            .remove("rain_grant_timestamps")
            .unwrap();
        assert_eq!(stamps.as_array().unwrap().len(), 1);
        *e8a = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&*e8a).unwrap(), legacy);
        let mut hash = std::hash::DefaultHasher::new();
        let empty = hash.finish();
        e8a.rain_grant_timestamps.hash(&mut hash);
        assert_eq!(hash.finish(), empty);
        assert_ne!(state.state_hash(), timed);
        check_sacrifice(&state, arbor, 0);

        alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
        let mut loaded = reload_mana_game(&state);
        assert_hidden(&mut loaded, arbor, 0);
        cast_rain(&mut loaded, actor);
        check_sacrifice(&loaded, arbor, 0);
        let e8a = &loaded.eternal_v1.as_ref().unwrap().e8a;
        assert_eq!(e8a.rain_lands.len(), 1);
        assert_eq!(e8a.rain_grant_timestamps.0.len(), 1);
    }
}

#[test]
fn saved_timestamps_cannot_replace_a_missing_grant_or_override_a_later_moon() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        cast_rain(&mut state, actor);

        let mut orphan = state.clone();
        orphan.eternal_v1.as_mut().unwrap().e8a.rain_lands.clear();
        assert_hidden(&mut reload_mana_game(&orphan), arbor, 0);

        // A matching pair of records cannot make a missing host live.
        let mut stale = state.clone();
        let e8a = &mut stale.eternal_v1.as_mut().unwrap().e8a;
        let missing = ObjectId(1_000_000);
        e8a.rain_lands[0].0.object = missing;
        e8a.rain_grant_timestamps.0[0].0.object = missing;
        let mut loaded = reload_mana_game(&stale);
        assert_hidden(&mut loaded, arbor, 0);
        event::propose_and_commit(&mut loaded, ProposedEvent::zone_change(arbor, Zone::Hand));
        settled(&mut loaded);
        let e8a = &loaded.eternal_v1.as_ref().unwrap().e8a;
        assert!(e8a.rain_lands.is_empty());
        assert!(e8a.rain_grant_timestamps.0.is_empty());

        let mut duplicate = state.clone();
        let stamps = &mut duplicate
            .eternal_v1
            .as_mut()
            .unwrap()
            .e8a
            .rain_grant_timestamps
            .0;
        stamps.push(stamps[0]);
        assert_hidden(&mut reload_mana_game(&duplicate), arbor, 0);

        alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
        let future = state.engine.next_effect_timestamp;
        state
            .eternal_v1
            .as_mut()
            .unwrap()
            .e8a
            .rain_grant_timestamps
            .0[0]
            .2 = future;
        assert_hidden(&mut reload_mana_game(&state), arbor, 0);
    }
}
