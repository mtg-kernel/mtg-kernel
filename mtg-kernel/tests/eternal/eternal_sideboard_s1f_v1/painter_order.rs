//! Only additions after the latest live layer 5 setting contribute to color.

use super::*;
use mtg_kernel::card_def::{mana_colors_mask, TargetSpec};
use ManaColor::{B, G, R, U, W};

fn main_phase(player: PlayerId) -> GameState {
    let mut state = islands();
    if player == P1 {
        opponents_main_phase(&mut state);
    }
    state
}

fn replay(state: &mut GameState, play: impl Fn(&mut GameState)) {
    let decision = next(state);
    let mut copy = restored(state);
    assert_eq!(next(&mut copy), decision);
    play(state);
    play(&mut copy);
    assert_eq!(next(state), next(&mut copy));
    assert_eq!(state.state_hash(), copy.state_hash());
}

fn assert_colors(state: &GameState, host: ObjectId, expected: &[ManaColor]) {
    let copy = restored(state);
    for game in [state, &copy] {
        assert_eq!(zone(game, host), Zone::Battlefield);
        assert_eq!(color(game, host), mana_colors_mask(expected));
        for (spec, wanted) in [
            (TargetSpec::RedPermanent, R),
            (TargetSpec::BluePermanent, U),
        ] {
            assert_eq!(
                engine::legal_targets_for(spec, &[], game).contains(&Target::Object(host)),
                expected.contains(&wanted),
                "{spec:?} for {host:?} with {expected:?}"
            );
        }
    }
}

fn painter(state: &mut GameState, chosen: ManaColor) -> ObjectId {
    let player = state.active_player;
    let source = put(state, player, "Painter's Servant", Zone::Hand);
    pool(state, player, &[], 2);
    cast(state, source, &[]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseEffectOption {
            player: chooser,
            option_count: 5,
            ..
        }) if chooser == player
    ));
    replay(state, |game| {
        act(game, Action::ChooseEffectOption(chosen.pool_index() as u16));
        settled(game);
        assert_eq!(game.objects.get(source).v4.chosen_color, Some(chosen));
    });
    source
}

fn witness(state: &mut GameState, host: ObjectId) -> ObjectId {
    let player = state.active_player;
    let aura = put(state, player, "Witness Protection", Zone::Hand);
    pool(state, player, &[U], 0);
    cast(state, aura, &[]);
    replay(state, |game| {
        choose_target(game, Target::Object(host));
        settled(game);
        assert!(game.objects.get(host).attachments.contains(&aura));
    });
    aura
}

fn lattice(state: &mut GameState) -> ObjectId {
    let player = state.active_player;
    let source = put(state, player, LATTICE, Zone::Hand);
    pool(state, player, &[], 6);
    cast(state, source, &[]);
    settled(state);
    assert_eq!(zone(state, source), Zone::Battlefield);
    source
}

fn disenchant(state: &mut GameState, target: ObjectId) {
    let player = state.active_player;
    let remove = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[W], 1);
    cast(state, remove, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Graveyard);
}

fn animate(state: &mut GameState, land: ObjectId, colored: &[ManaColor]) {
    let player = state.active_player;
    pool(state, player, colored, 1);
    activate(state, land, 0, &[]);
    replay(state, |game| {
        settled(game);
        assert!(has_type(game, land, CardType::Creature));
    });
}

#[test]
fn tar_pit_overwrites_only_earlier_painters_until_cleanup() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let land = put(&mut state, player, "Creeping Tar Pit", Zone::Battlefield);
        painter(&mut state, R);
        assert_colors(&state, land, &[R]);
        animate(&mut state, land, &[U, B]);
        assert_colors(&state, land, &[U, B]);

        let later = painter(&mut state, G);
        assert_colors(&state, land, &[U, B, G]);
        let aura = witness(&mut state, land);
        assert_colors(&state, land, &[G, W]);
        disenchant(&mut state, aura);
        assert_colors(&state, land, &[U, B, G]);
        disenchant(&mut state, later);
        assert_colors(&state, land, &[U, B]);
        pass_until(&mut state, |s| s.active_player == player.opponent());
        assert!(!has_type(&state, land, CardType::Creature));
        assert_colors(&state, land, &[R]);
    }
}

#[test]
fn a_colorless_setting_and_an_animation_without_colors_are_distinct() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let factory = put(&mut state, player, "Mishra's Factory", Zone::Battlefield);
        let pit = put(&mut state, player, "Creeping Tar Pit", Zone::Battlefield);
        painter(&mut state, R);
        animate(&mut state, factory, &[]);
        assert_colors(&state, factory, &[R]);
        let first = lattice(&mut state);
        animate(&mut state, factory, &[]);
        assert_eq!(color(&state, factory), 0);
        animate(&mut state, pit, &[U, B]);
        assert_colors(&state, pit, &[U, B]);
        let second = lattice(&mut state);
        assert_colors(&state, pit, &[]);
        painter(&mut state, G);
        assert_colors(&state, pit, &[G]);
        disenchant(&mut state, second);
        assert_colors(&state, pit, &[U, B, G]);
        assert_colors(&state, factory, &[G]);
        disenchant(&mut state, first);
        assert_colors(&state, factory, &[R, G]);
        assert_colors(&state, pit, &[U, B, G]);
        pass_until(&mut state, |s| s.active_player == player.opponent());
        assert_colors(&state, pit, &[R, G]);
        assert_colors(&state, factory, &[R, G]);
    }
}

#[test]
fn witness_overwrites_only_earlier_painters_while_attached() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let opponent = player.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let earlier = painter(&mut state, U);
        assert_colors(&state, elves, &[G, U]);
        let aura = witness(&mut state, elves);
        assert_colors(&state, elves, &[G, W]);
        painter(&mut state, R);
        assert_colors(&state, elves, &[G, W, R]);
        pass_until(&mut state, |s| s.active_player == opponent);
        assert_colors(&state, elves, &[G, W, R]);
        pass_until(&mut state, |s| {
            s.active_player == player && s.step == Step::Main1
        });
        disenchant(&mut state, aura);
        assert_colors(&state, elves, &[G, U, R]);
        disenchant(&mut state, earlier);
        assert_colors(&state, elves, &[G, R]);
    }
}

#[test]
fn witness_over_elk_painter_and_lattice_reveals_each_prior_setting_on_departure() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let oko = put(&mut state, player, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut state, player, &[G, U], 1);
        cast(&mut state, oko, &[]);
        settled(&mut state);
        activate(&mut state, oko, 1, &[Target::Object(elves)]);
        settled(&mut state);
        assert!(engine::has_effective_subtype(&state, elves, Subtype::Elk));
        let blue = painter(&mut state, U);
        assert_colors(&state, elves, &[G, U]);
        let artifact = lattice(&mut state);
        assert_eq!(color(&state, elves), 0);
        let aura = witness(&mut state, elves);
        assert_colors(&state, elves, &[G, W]);
        disenchant(&mut state, aura);
        assert_colors(&state, elves, &[]);
        disenchant(&mut state, artifact);
        assert_colors(&state, elves, &[G, U]);
        disenchant(&mut state, blue);
        assert_colors(&state, elves, &[G]);
        assert!(engine::has_effective_subtype(&state, elves, Subtype::Elk));
    }
}

#[test]
fn witness_temporarily_overwrites_mongrel_then_cleanup_exposes_painter() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let dog = put(&mut state, player, "Wild Mongrel", Zone::Battlefield);
        painter(&mut state, R);
        let card = put(&mut state, player, "Island", Zone::Hand);
        activate(&mut state, dog, 0, &[]);
        settle_picking(&mut state, 1); // Blue in WUBRG order.
        assert_eq!(zone(&state, card), Zone::Graveyard);
        assert_colors(&state, dog, &[U]);
        let aura = witness(&mut state, dog);
        assert_colors(&state, dog, &[G, W]);
        disenchant(&mut state, aura);
        assert_colors(&state, dog, &[U]);
        pass_until(&mut state, |s| s.active_player == player.opponent());
        assert_colors(&state, dog, &[G, R]);
    }
}

#[test]
fn blasts_recheck_tar_pits_color_after_it_animates_in_response() {
    for player in [P0, P1] {
        for name in ["Blue Elemental Blast", "Hydroblast"] {
            let mut state = main_phase(player);
            let land = put(&mut state, player, "Creeping Tar Pit", Zone::Battlefield);
            painter(&mut state, R);
            let blast = put(&mut state, player, name, Zone::Hand);
            pool(&mut state, player, &[U, U, B], 1);
            // With the stack empty, only the permanent mode is available.
            cast(&mut state, blast, &[Target::Object(land)]);
            activate(&mut state, land, 0, &[]);
            replay(&mut state, |game| {
                settled(game);
                assert_eq!(zone(game, blast), Zone::Graveyard);
                assert_eq!(zone(game, land), Zone::Battlefield, "{name}");
            });
            let pyroblast = put(&mut state, player, "Pyroblast", Zone::Hand);
            pool(&mut state, player, &[R], 0);
            cast(&mut state, pyroblast, &[Target::Object(land)]);
            settled(&mut state);
            assert_eq!(zone(&state, land), Zone::Graveyard);
            assert_eq!(color(&state, land), mana_color_mask(R));
        }
    }
}
