//! Only additions after the latest live layer 5 setting contribute to color.

use super::*;
use mtg_kernel::card_def::{mana_colors_mask, Keywords, TargetSpec};
use ManaColor::{B, G, R, U, W};

pub(super) fn main_phase(player: PlayerId) -> GameState {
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

fn start_surge_blue(state: &mut GameState, surge: ObjectId) {
    let player = state.active_player;
    pool(state, player, &[U, U], 2);
    assert!(!activatable(state, surge, 1));
    activate(state, surge, 0, &[]);
    settled(state);
    activate(state, surge, 1, &[]);
}

fn assert_draw_available(state: &GameState, surge: ObjectId, available: bool) {
    // Give the restored player the full {4}{U}{U} so only the blue gate matters.
    let mut copy = restored(state);
    let player = copy.active_player;
    pool(&mut copy, player, &[U, U], 4);
    assert_eq!(activatable(&mut copy, surge, 2), available);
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
fn pending_tar_pit_and_surge_activations_set_colors_after_witness_attaches() {
    for player in [P0, P1] {
        for name in ["Creeping Tar Pit", "Surge Engine"] {
            let mut state = main_phase(player);
            let host = put(&mut state, player, name, Zone::Battlefield);
            let aura = put(&mut state, player, "Witness Protection", Zone::Graveyard);
            let spell = put(&mut state, player, "Replenish", Zone::Hand);
            // Teferi's +1 lets Replenish return an Aura in response to the activation.
            let teferi = put(&mut state, player, "Teferi, Time Raveler", Zone::Hand);
            pool(&mut state, player, &[W, U], 1);
            cast(&mut state, teferi, &[]);
            settled(&mut state);
            activate(&mut state, teferi, 0, &[]);
            settled(&mut state);

            let pit = name == "Creeping Tar Pit";
            if pit {
                animate(&mut state, host, &[U, B]);
            }
            painter(&mut state, R);
            if pit {
                assert_colors(&state, host, &[U, B, R]);
                pool(&mut state, player, &[U, B], 1);
                activate(&mut state, host, 0, &[]);
            } else {
                start_surge_blue(&mut state, host);
            }
            pool(&mut state, player, &[W], 3);
            cast(&mut state, spell, &[]);
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(host))
            ));
            replay(&mut state, |game| {
                act(game, Action::ChooseEffectTarget(Target::Object(host)));
                pass_until(game, |s| zone(s, spell) == Zone::Graveyard);
                assert_eq!(game.stack.len(), 1);
                assert_eq!(game.stack[0].source, host);
                assert!(game.objects.get(host).attachments.contains(&aura));
            });
            assert_colors(&state, host, &[G, W]);
            replay(&mut state, settled);
            assert!(state.objects.get(host).attachments.contains(&aura));
            assert_colors(&state, host, if pit { &[U, B] } else { &[U] });
        }
    }
}

/// An animation that resolves after Witness Protection applies over it (CR
/// 613.7). Later ability loss takes its keyword but not its creature type,
/// which applied in layer 4 (CR 613.1).
#[test]
fn issue1442_later_land_animations_apply_over_witness_protection() {
    for player in [P0, P1] {
        for (name, colored, subtype, keyword, size, artifact) in [
            (
                "Restless Reef",
                &[U, B] as &[ManaColor],
                Subtype::Shark,
                Some(Keywords::DEATHTOUCH),
                4,
                false,
            ),
            (
                "Mishra's Foundry",
                &[] as &[ManaColor],
                Subtype::AssemblyWorker,
                None,
                2,
                true,
            ),
        ] {
            let mut state = main_phase(player);
            let land = put(&mut state, player, name, Zone::Battlefield);
            put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
            let aura = put(&mut state, player, "Witness Protection", Zone::Graveyard);
            let spell = put(&mut state, player, "Replenish", Zone::Hand);
            // Teferi's +1 lets Replenish return the Aura in response.
            let teferi = put(&mut state, player, "Teferi, Time Raveler", Zone::Hand);
            pool(&mut state, player, &[W, U], 1);
            cast(&mut state, teferi, &[]);
            settled(&mut state);
            activate(&mut state, teferi, 0, &[]);
            settled(&mut state);

            let check = |state: &GameState, animated: bool, has_keyword: bool| {
                let copy = restored(state);
                for game in [state, &copy] {
                    assert_eq!(zone(game, land), Zone::Battlefield);
                    assert!(has_type(game, land, CardType::Creature), "{name}");
                    assert_eq!(
                        has_type(game, land, CardType::Artifact),
                        animated && artifact,
                        "{name}"
                    );
                    assert_eq!(
                        engine::has_effective_subtype(game, land, subtype),
                        animated,
                        "{name}"
                    );
                    if let Some(keyword) = keyword {
                        assert_eq!(
                            engine::has_effective_keyword(game, land, keyword),
                            has_keyword,
                            "{name}"
                        );
                        assert_eq!(
                            engine::effective_keywords(game, land, keyword).has(keyword),
                            has_keyword,
                            "{name}"
                        );
                    }
                    let size = if animated { size } else { 1 };
                    assert_eq!(engine::effective_power(game, land), size, "{name}");
                    assert_eq!(engine::effective_toughness(game, land), size, "{name}");
                }
            };
            let start = |game: &mut GameState| {
                pool(game, player, colored, 2);
                activate(game, land, 0, &[]);
            };
            start(&mut state);
            replay(&mut state, settled);
            check(&state, true, true);
            assert!(has_type(&state, land, CardType::Land));

            start(&mut state);
            pool(&mut state, player, &[W], 3);
            cast(&mut state, spell, &[]);
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectTargets { legal_targets, .. })
                    if legal_targets.contains(&Target::Object(land))
            ));
            replay(&mut state, |game| {
                act(game, Action::ChooseEffectTarget(Target::Object(land)));
                pass_until(game, |s| zone(s, spell) == Zone::Graveyard);
                assert_eq!(game.stack.len(), 1);
                assert_eq!(game.stack[0].source, land);
                assert_eq!(game.objects.get(land).attachments, [aura]);
            });
            // The Aura is later than the first activation.
            check(&state, false, false);
            assert_eq!(
                engine::effective_subtype_ids(&state, land),
                [Subtype::Citizen.stable_id()]
            );

            replay(&mut state, settled);
            assert_eq!(state.objects.get(land).attachments, [aura]);
            check(&state, true, true);
            assert!(!has_type(&state, land, CardType::Land));

            let mut dressed = restored(&state);
            let dress = put(&mut dressed, player, "Dress Down", Zone::Hand);
            pool(&mut dressed, player, &[U], 1);
            cast(&mut dressed, dress, &[]);
            settled(&mut dressed);
            assert_eq!(zone(&dressed, dress), Zone::Battlefield);
            check(&dressed, true, false);

            pass_until(&mut state, |s| s.active_player == player.opponent());
            assert_eq!(state.objects.get(land).attachments, [aura]);
            check(&state, false, false);
            assert_eq!(
                engine::effective_subtype_ids(&state, land),
                [Subtype::Citizen.stable_id()]
            );
        }
    }
}

#[test]
fn zoetic_glyph_sets_stats_and_type_without_replacing_tar_pits_colors() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let pit = put(&mut state, player, "Creeping Tar Pit", Zone::Battlefield);
        let coating = put(&mut state, player, "Liquimetal Coating", Zone::Battlefield);
        painter(&mut state, R);
        activate(&mut state, coating, 0, &[Target::Object(pit)]);
        settled(&mut state);
        assert!(has_type(&state, pit, CardType::Artifact));
        assert_colors(&state, pit, &[R]);
        animate(&mut state, pit, &[U, B]);
        assert_colors(&state, pit, &[U, B]);

        let glyph = put(&mut state, player, "Zoetic Glyph", Zone::Hand);
        let attach = |game: &mut GameState| {
            pool(game, player, &[U], 2);
            cast(game, glyph, &[]);
            replay(game, |s| {
                choose_target(s, Target::Object(pit));
                settled(s);
                assert!(s.objects.get(pit).attachments.contains(&glyph));
                assert!(engine::has_effective_subtype(s, pit, Subtype::Golem));
                assert_eq!(engine::effective_power(s, pit), 5);
                assert_eq!(engine::effective_toughness(s, pit), 4);
            });
        };
        attach(&mut state);
        assert_colors(&state, pit, &[U, B]);
        painter(&mut state, G);
        assert_colors(&state, pit, &[U, B, G]);

        let bounce = put(&mut state, player, "Echoing Truth", Zone::Hand);
        pool(&mut state, player, &[U], 1);
        cast(&mut state, bounce, &[Target::Object(glyph)]);
        replay(&mut state, settled);
        assert_eq!(zone(&state, glyph), Zone::Hand);
        assert_eq!(engine::effective_power(&state, pit), 3);
        assert_colors(&state, pit, &[U, B, G]);
        // Reattaching Glyph after the green Painter must leave green in place.
        attach(&mut state);
        assert_colors(&state, pit, &[U, B, G]);
        animate(&mut state, pit, &[U, B]);
        assert_colors(&state, pit, &[U, B]);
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
        animate(&mut state, pit, &[U, B]);
        assert_colors(&state, pit, &[U, B]);
        assert_colors(&state, factory, &[]);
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
        let before_witness = restored(&state);
        let aura = witness(&mut state, elves);
        assert_colors(&state, elves, &[G, W]);
        assert_colors(&before_witness, elves, &[]);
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
fn surge_blue_overwrites_painter_and_returns_after_witness_leaves() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let surge = put(&mut state, player, "Surge Engine", Zone::Battlefield);
        painter(&mut state, R);
        assert_colors(&state, surge, &[R]);
        assert_draw_available(&state, surge, false);
        start_surge_blue(&mut state, surge);
        replay(&mut state, settled);
        assert_colors(&state, surge, &[U]);
        assert_draw_available(&state, surge, true);
        let later = painter(&mut state, R);
        assert_colors(&state, surge, &[U, R]);
        let aura = witness(&mut state, surge);
        assert_colors(&state, surge, &[G, W]);
        disenchant(&mut state, aura);
        assert_colors(&state, surge, &[U, R]);
        disenchant(&mut state, later);
        assert_colors(&state, surge, &[U]);
        disenchant(&mut state, surge);
        assert_eq!(color(&state, surge), mana_color_mask(R));
    }
}

#[test]
fn surge_blue_and_lattice_change_draw_availability_in_timestamp_order() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let surge = put(&mut state, player, "Surge Engine", Zone::Battlefield);
        lattice(&mut state);
        assert_colors(&state, surge, &[]);
        start_surge_blue(&mut state, surge);
        replay(&mut state, settled);
        assert_colors(&state, surge, &[U]);
        assert_draw_available(&state, surge, true);
        painter(&mut state, R);
        assert_colors(&state, surge, &[U, R]);
        let later = lattice(&mut state);
        assert_colors(&state, surge, &[]);
        assert_draw_available(&state, surge, false);
        disenchant(&mut state, later);
        assert_colors(&state, surge, &[U, R]);
        assert_draw_available(&state, surge, true);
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

fn cast_mode_target(state: &mut GameState, spell: ObjectId, mode: u8, target: ObjectId) {
    cast(state, spell, &[]);
    if let Decision::ChooseSpellMode { legal_modes, .. } = next(state) {
        assert!(legal_modes.contains(&mode));
        replay(state, |game| act(game, Action::ChooseSpellMode(mode)));
    }
    replay(state, |game| choose_target(game, Target::Object(target)));
}

fn stack_blast_cases(blast_name: &str) {
    for player in [P0, P1] {
        for painter_last in [false, true] {
            let mut state = main_phase(player);
            if painter_last {
                lattice(&mut state);
            }
            let red = painter(&mut state, R);
            if !painter_last {
                lattice(&mut state);
            }
            let blast = put(&mut state, player.opponent(), blast_name, Zone::Hand);
            pool(&mut state, player.opponent(), &[U], 0);
            for (name, pip) in [("Mogg Fanatic", R), ("Llanowar Elves", G)] {
                let mut game = restored(&state);
                let spell = put(&mut game, player, name, Zone::Hand);
                pool(&mut game, player, &[pip], 0);
                cast(&mut game, spell, &[]);
                act(&mut game, Action::Pass);
                let legal = painter_last || blast_name == "Hydroblast";
                let mask = if painter_last { mana_color_mask(R) } else { 0 };
                replay(&mut game, |s| {
                    assert_eq!(s.priority_player, player.opponent());
                    assert_eq!(zone(s, spell), Zone::Stack);
                    assert!(s.text_color_changes_v1.is_none());
                    assert_eq!(color(s, spell), mask);
                    if blast_name == "Blue Elemental Blast" {
                        let targets =
                            engine::legal_targets_for(TargetSpec::RedSpellOnStack, &[], s);
                        assert_eq!(targets.contains(&Target::Object(spell)), painter_last);
                    }
                    assert_eq!(castable(s, blast), legal);
                });
                if legal {
                    cast_mode_target(&mut game, blast, 0, spell);
                }
                if painter_last && pip == R {
                    // Remove the later Painter with both spells still pending.
                    // Lattice now hides even the Fanatic's printed red.
                    let mut response = restored(&game);
                    act(&mut response, Action::Pass);
                    assert_eq!(response.priority_player, player);
                    assert_eq!(response.stack.len(), 2);
                    disenchant(&mut response, red);
                    assert_eq!(zone(&response, blast), Zone::Graveyard);
                    assert_colors(&response, spell, &[]);
                }
                replay(&mut game, |s| {
                    settled(s);
                    let spent = if legal { Zone::Graveyard } else { Zone::Hand };
                    assert_eq!(zone(s, blast), spent);
                    let expected = if painter_last {
                        Zone::Graveyard
                    } else {
                        Zone::Battlefield
                    };
                    assert_eq!(zone(s, spell), expected, "{blast_name} against {name}");
                });
            }
        }
    }
}

#[test]
fn blue_elemental_blast_can_target_only_spells_red_after_lattice() {
    stack_blast_cases("Blue Elemental Blast");
}

#[test]
fn hydroblast_can_target_any_spell_but_counters_only_spells_red_after_lattice() {
    stack_blast_cases("Hydroblast");
}

#[test]
fn removing_lattice_reveals_only_the_chosen_split_half_on_the_stack() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let artifact = lattice(&mut state);
        let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let ice = put(&mut state, player, "Fire // Ice", Zone::Hand);
        pool(&mut state, player, &[U], 1);
        cast_mode_target(&mut state, ice, 1, elves);
        assert_eq!(color(&state, ice), 0);
        let blue = engine::legal_targets_for(TargetSpec::BlueSpellOnStack, &[], &state);
        assert!(!blue.contains(&Target::Object(ice)));
        let remove = put(&mut state, player, "Disenchant", Zone::Hand);
        pool(&mut state, player, &[W], 1);
        cast(&mut state, remove, &[Target::Object(artifact)]);
        replay(&mut state, |game| {
            pass_until(game, |s| zone(s, artifact) == Zone::Graveyard);
            assert_eq!(zone(game, ice), Zone::Stack);
            assert_eq!(color(game, ice), mana_color_mask(U));
            for (spec, legal) in [
                (TargetSpec::RedSpellOnStack, false),
                (TargetSpec::BlueSpellOnStack, true),
            ] {
                assert_eq!(
                    engine::legal_targets_for(spec, &[], game).contains(&Target::Object(ice)),
                    legal
                );
            }
            settled(game);
            assert!(game.objects.get(elves).tapped);
        });
    }
}

#[test]
fn hydroblast_rechecks_the_chosen_adventure_or_creature_after_lattice_leaves() {
    for player in [P0, P1] {
        for (name, form, pip, generic, destination) in [
            ("Questing Druid", 0, G, 1, Zone::Battlefield),
            ("Questing Druid", 1, R, 1, Zone::Graveyard), // Seek the Beast
            ("Imodane's Recruiter", 1, W, 4, Zone::Exile), // Train Troops
        ] {
            let mut state = main_phase(player);
            let artifact = lattice(&mut state);
            let spell = put(&mut state, player, name, Zone::Hand);
            let blast = put(&mut state, player.opponent(), "Hydroblast", Zone::Hand);
            // Both forms are payable under Lattice in the caster's main phase.
            pool(&mut state, player, &[pip], generic);
            pool(&mut state, player.opponent(), &[U], 0);
            cast(&mut state, spell, &[]);
            replay(&mut state, |game| act(game, Action::ChooseSpellMode(form)));
            act(&mut state, Action::Pass);
            assert_eq!(state.priority_player, player.opponent());
            assert_eq!(color(&state, spell), 0);
            assert!(engine::legal_targets_for(TargetSpec::RedSpellOnStack, &[], &state).is_empty());
            cast_mode_target(&mut state, blast, 0, spell);

            if pip == R {
                let mut live = restored(&state);
                settled(&mut live);
                assert_eq!(zone(&live, spell), Zone::Exile);
                assert!(live.objects.get(spell).v4.on_adventure);
            }

            act(&mut state, Action::Pass);
            assert_eq!(state.priority_player, player);
            let remove = put(&mut state, player, "Disenchant", Zone::Hand);
            pool(&mut state, player, &[W], 1);
            cast(&mut state, remove, &[Target::Object(artifact)]);
            pass_until(&mut state, |s| zone(s, artifact) == Zone::Graveyard);
            replay(&mut state, |game| {
                assert_eq!(game.stack.len(), 2);
                assert_eq!(zone(game, spell), Zone::Stack);
                assert_eq!(zone(game, blast), Zone::Stack);
                assert!(game.text_color_changes_v1.is_none());
                assert_eq!(color(game, spell), mana_color_mask(pip));
                let red = engine::legal_targets_for(TargetSpec::RedSpellOnStack, &[], game);
                assert_eq!(red.contains(&Target::Object(spell)), pip == R);
                settled(game);
                assert_eq!(zone(game, blast), Zone::Graveyard);
                assert_eq!(zone(game, spell), destination, "{name} form {form}");
            });
        }
    }
}

fn hydroblast_chandra_copy(player: PlayerId, name: &str, pip: ManaColor, generic: u8) -> GameState {
    use mtg_kernel::state::CastMethodV4;

    let mut state = main_phase(player);
    let chandra = put(&mut state, player, "Chandra, Hope's Beacon", Zone::Hand);
    pool(&mut state, player, &[R, R], 4);
    cast(&mut state, chandra, &[]);
    settled(&mut state);

    // Only the Adventure is payable. Counter it while Chandra's trigger waits.
    let original = put(&mut state, player, name, Zone::Hand);
    let negate = put(&mut state, player.opponent(), "Negate", Zone::Hand);
    let blast = put(&mut state, player.opponent(), "Hydroblast", Zone::Hand);
    pool(&mut state, player, &[pip], generic);
    pool(&mut state, player.opponent(), &[U, U, U], 0);
    cast(&mut state, original, &[]);
    act(&mut state, Action::Pass);
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[0].source, original);
    assert_eq!(state.stack[0].v4.cast_method, Some(CastMethodV4::Omen));
    assert_eq!(state.stack[1].source, chandra);
    cast(&mut state, negate, &[Target::Object(original)]);
    pass_until(&mut state, |s| s.stack.iter().any(|item| item.is_copy));
    assert_eq!(state.stack.len(), 1);
    let copy = state.stack[0].source;
    replay(&mut state, |game| {
        assert_eq!(zone(game, original), Zone::Graveyard);
        assert_ne!(copy, original);
        assert_eq!(game.stack[0].source, copy);
        assert!(game.stack[0].is_copy);
        assert_eq!(game.stack[0].v4.cast_method, Some(CastMethodV4::Omen));
        let source = game.objects.get(copy);
        assert_eq!(source.spell_copy_origin.unwrap().parent, original);
        assert!(source.v4.spell_cast_origin.is_none());
        assert_eq!(color(game, copy), mana_color_mask(pip));
        let red = engine::legal_targets_for(TargetSpec::RedSpellOnStack, &[], game);
        assert_eq!(red.contains(&Target::Object(copy)), pip == R);
        act(game, Action::Pass);
    });
    assert_eq!(state.priority_player, player.opponent());
    cast_mode_target(&mut state, blast, 0, copy);
    replay(&mut state, |game| {
        pass_until(game, |s| zone(s, blast) == Zone::Graveyard);
    });
    state
}

#[test]
fn hydroblast_counters_chandras_red_seek_the_beast_after_negate() {
    for player in [P0, P1] {
        let state = hydroblast_chandra_copy(player, "Questing Druid", R, 1);
        assert!(state.stack.is_empty());
        assert!(state.exile.is_empty());
        assert!(state.engine.exile_play_permissions.is_empty());
    }
}

#[test]
fn hydroblast_leaves_chandras_white_train_troops_to_resolve_after_negate() {
    for player in [P0, P1] {
        let mut state = hydroblast_chandra_copy(player, "Imodane's Recruiter", W, 4);
        assert_eq!(state.stack.len(), 1);
        assert!(state.stack[0].is_copy);
        replay(&mut state, |game| {
            settled(game);
            assert_eq!(named(game, player, "Knight Vigilance Token").len(), 2);
        });
    }
}

fn echoing_truth(state: &mut GameState, target: ObjectId) {
    let player = state.active_player;
    let bounce = put(state, player, "Echoing Truth", Zone::Hand);
    cast(state, bounce, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Hand);
}

fn dress_down(state: &mut GameState) {
    let player = state.active_player;
    let top = state.players[player.index()].library[0];
    let dress = put(state, player, "Dress Down", Zone::Hand);
    pool(state, player, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    assert_eq!(zone(state, top), Zone::Hand);
}

#[test]
fn dress_down_keeps_painters_chosen_color_until_painter_leaves() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let bolt = put(&mut state, player.opponent(), "Lightning Bolt", Zone::Hand);
        let source = painter(&mut state, U);
        assert_eq!(color(&state, bolt), mana_colors_mask(&[R, U]));
        dress_down(&mut state);
        replay(&mut state, |game| {
            assert_eq!(color(game, bolt), mana_colors_mask(&[R, U]));
            pool(game, player, &[U], 1);
            echoing_truth(game, source);
            assert_eq!(color(game, bolt), mana_color_mask(R));
        });
        // The same card entering under Dress Down has no as-enters choice.
        replay(&mut state, |game| {
            assert_eq!(color(game, bolt), mana_color_mask(R));
            pool(game, player, &[], 2);
            cast(game, source, &[]);
            settled(game);
            assert_eq!(zone(game, source), Zone::Battlefield);
            assert_eq!(game.objects.get(source).v4.chosen_color, None);
            assert_eq!(color(game, bolt), mana_color_mask(R));
        });
    }
}

fn decline_search(state: &mut GameState, source: ObjectId, expected: &[ObjectId]) {
    let prompt = settle(state).expect("private library search");
    assert_eq!(next(&mut restored(state)), prompt);
    assert_eq!(
        prompt,
        Decision::ChooseEffectTargets {
            player: state.active_player,
            source,
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            legal_targets: expected.iter().copied().map(Target::Object).collect(),
            can_finish: true,
        }
    );
    act(state, Action::FinishEffectSelection);
    settled(state);
}

#[test]
fn scroll_and_eye_keep_painter_and_lattice_order_under_dress_down() {
    for player in [P0, P1] {
        for painter_last in [false, true] {
            let mut state = main_phase(player);
            let bolt = put(&mut state, player, "Lightning Bolt", Zone::Library);
            let grist = put(&mut state, player, "Grist, the Hunger Tide", Zone::Library);
            let smasher = put(&mut state, player, "Reality Smasher", Zone::Library);
            let eye = put(&mut state, player, "Eye of Ugin", Zone::Library);
            let scroll = put(&mut state, player, "Merchant Scroll", Zone::Hand);
            let last = if painter_last {
                lattice(&mut state);
                painter(&mut state, U)
            } else {
                painter(&mut state, U);
                lattice(&mut state)
            };
            dress_down(&mut state);
            replay(&mut state, |game| {
                let mask = if painter_last { mana_color_mask(U) } else { 0 };
                assert_eq!(color(game, bolt), mask);
                assert_eq!(color(game, grist), mask);
                pool(game, player, &[U], 1);
                cast(game, scroll, &[]);
                let instants = [bolt];
                decline_search(game, scroll, if painter_last { &instants } else { &[] });

                // Dress Down drew Eye. Use the land drop and pay for the search.
                act(game, Action::PlayLand(eye));
                pool(game, player, &[], 7);
                activate(game, eye, 0, &[]);
                let creatures = [grist, smasher];
                decline_search(game, eye, if painter_last { &[] } else { &creatures });
                assert!(game.objects.get(eye).tapped);
                assert_eq!(game.players[player.index()].mana_pool, [0; 6]);
                disenchant(game, last);
            });
            let remaining = if painter_last {
                0
            } else {
                mana_colors_mask(&[R, U])
            };
            assert_eq!(color(&state, bolt), remaining);
            assert_eq!(color(&restored(&state), bolt), remaining);
        }
    }
}

#[test]
fn oko_on_lattice_preserves_types_and_colors_but_removes_its_spending_permission() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let opponent = player.opponent();
        let island = entered(&mut state, opponent, "Island");
        let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
        let older = entered(&mut state, opponent, LATTICE);
        let elk = lattice(&mut state);
        let oko = put(&mut state, player, "Oko, Thief of Crowns", Zone::Hand);
        pool(&mut state, player, &[], 3);
        cast(&mut state, oko, &[]);
        settled(&mut state);
        activate(&mut state, oko, 1, &[Target::Object(elk)]);
        settled(&mut state);
        replay(&mut state, |game| {
            // The older Lattice still lets blue mana pay for Bolt.
            let mut paid = game.clone();
            pool(&mut paid, player, &[U], 0);
            cast(&mut paid, bolt, &[Target::Player(opponent)]);
            settled(&mut paid);
            assert_eq!(paid.players[opponent.index()].life, 17);
            disenchant(game, older);
        });
        replay(&mut state, |game| {
            assert!(engine::has_effective_subtype(game, elk, Subtype::Elk));
            assert!(has_type(game, elk, CardType::Creature));
            assert!(!has_type(game, elk, CardType::Artifact));
            assert_eq!(color(game, elk), mana_color_mask(G));
            assert!(has_type(game, island, CardType::Land));
            assert!(has_type(game, island, CardType::Artifact));
            assert!(has_type(game, oko, CardType::Artifact));
            assert_eq!(color(game, bolt), 0);
            pool(game, player, &[U], 0);
            assert!(!castable(game, bolt));
            pool(game, player, &[R], 0);
            assert!(castable(game, bolt));
            echoing_truth(game, elk);
        });
        for game in [&state, &restored(&state)] {
            assert!(!has_type(game, island, CardType::Artifact));
            assert!(!has_type(game, oko, CardType::Artifact));
            assert_eq!(color(game, bolt), mana_color_mask(R));
        }
    }
}

#[test]
fn witness_protection_on_painter_preserves_blue_on_bolt_and_the_enchanted_land() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let bolt = put(&mut state, player.opponent(), "Lightning Bolt", Zone::Hand);
        let land = put(&mut state, player.opponent(), "Forest", Zone::Battlefield);
        let source = painter(&mut state, U);
        let protection = witness(&mut state, source);
        assert_colors(&state, source, &[G, W]);
        assert_eq!(color(&state, bolt), mana_colors_mask(&[R, U]));
        let seas = put(&mut state, player, "Spreading Seas", Zone::Hand);
        pool(&mut state, player, &[U], 1);
        cast(&mut state, seas, &[Target::Object(land)]);
        settled(&mut state);
        replay(&mut state, |game| {
            assert!(engine::has_effective_subtype(game, land, Subtype::Island));
            assert!(!engine::has_effective_subtype(game, land, Subtype::Forest));
            assert_eq!(color(game, land), mana_color_mask(U));
            assert_eq!(color(game, bolt), mana_colors_mask(&[R, U]));
            disenchant(game, seas);
            assert!(engine::has_effective_subtype(game, land, Subtype::Forest));
            assert_eq!(color(game, land), mana_color_mask(U));
            disenchant(game, protection);
            assert_eq!(color(game, source), mana_color_mask(U));
            assert_eq!(color(game, bolt), mana_colors_mask(&[R, U]));
            disenchant(game, source);
            assert_eq!(color(game, land), 0);
            assert_eq!(color(game, bolt), mana_color_mask(R));
        });
    }
}

#[test]
fn manifested_painter_and_lattice_do_not_apply_their_printed_effects() {
    for player in [P0, P1] {
        for name in ["Painter's Servant", LATTICE] {
            let mut state = main_phase(player);
            let oculus = entered(&mut state, player, "Abhorrent Oculus");
            let hidden = put(&mut state, player, name, Zone::Library);
            let bolt = put(&mut state, player.opponent(), "Lightning Bolt", Zone::Hand);
            run_until(
                &mut state,
                |s| s.active_player == player.opponent() && s.step == Step::Main1,
                |_, decision| match decision {
                    Decision::ChooseEffectTargets { legal_targets, .. }
                        if legal_targets.contains(&Target::Object(hidden)) =>
                    {
                        Some(Action::ChooseEffectTarget(Target::Object(hidden)))
                    }
                    Decision::ChooseEffectOption { source, .. } if *source == hidden => {
                        panic!("face-down Painter offered a choice")
                    }
                    _ => None,
                },
            );
            replay(&mut state, |game| {
                let live = game.objects.get(hidden);
                assert_eq!(live.zone, Zone::Battlefield);
                assert!(live.v4.face_down_v1.is_some());
                assert_eq!(live.v4.chosen_color, None);
                assert!(!has_type(game, oculus, CardType::Artifact));
                assert_eq!(color(game, bolt), mana_color_mask(R));
                pool(game, player.opponent(), &[U], 0);
                assert!(!castable(game, bolt));
            });
        }
    }
}
