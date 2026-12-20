//! Library permissions at announcement and a private search at resolution.

use super::*;
use mtg_kernel::card_def::mana_color_mask;
use mtg_kernel::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5, PolicySurfaceV5};
use mtg_kernel::rl::{
    legal_action_candidates_v1, legal_action_candidates_v5, observe_v2, ObservationV2,
    PendingEffectChoiceSemanticV4, PlayerSeatV1, TargetRefV1, TargetSelectionPurposeV4,
};
use mtg_kernel::state::{CastMethodV4, SpellCastRouteV4};
use mtg_kernel::surface::{HarnessSurfaceV1, SurfaceAction, SurfaceDecision};
use mtg_kernel::surface_v2::HarnessSurfaceV2;
use ManaColor::{B, R, U, W};

const LATTICE: &str = "Mycosynth Lattice";
const PAINTER: &str = "Painter's Servant";
const FORGE: &str = "Mystic Forge";
const BOLT: &str = "Lightning Bolt";
const MONOLITH: &str = "Grim Monolith";

fn with_sources(player: PlayerId, order: &[&str]) -> GameState {
    let mut state = first_main(player);
    for &name in order {
        let source = put(&mut state, player, name, Zone::Hand);
        pool(&mut state, player, &[], if name == PAINTER { 2 } else { 6 });
        cast(&mut state, source, &[]);
        if name == PAINTER {
            assert_eq!(
                settle(&mut state),
                Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 5,
                })
            );
            act(&mut state, Action::ChooseEffectOption(1)); // Blue in WUBRG order.
            assert_eq!(state.objects.get(source).v4.chosen_color, Some(U));
        }
        settled(&mut state);
        assert_eq!(zone(&state, source), Zone::Battlefield);
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    }
    state
}

fn play_both(mut state: GameState, play: impl Fn(&mut GameState, bool)) {
    let mut copy = state.clone();
    play(&mut state, false);
    play(&mut copy, true);
    assert_eq!(state, copy);
}

fn checkpoint(state: &mut GameState, restore: bool) -> Decision {
    let decision = next(state);
    if restore {
        *state = reload(state);
        assert_eq!(next(state), decision);
    }
    decision
}

fn priority_checkpoint(state: &mut GameState, restore: bool) {
    let decision = checkpoint(state, restore);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
}

fn permanent(state: &GameState, name: &str) -> ObjectId {
    state.players[state.active_player.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&id| name_of(state, id) == name)
        .unwrap()
}

fn remove_in_response(state: &mut GameState, name: &str, restore: bool) {
    let pending = state.stack.last().unwrap().v4.stack_item_id;
    let target = permanent(state, name);
    let player = state.active_player.opponent();
    let spell = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[W], 1);
    act(state, Action::Pass);
    cast(state, spell, &[Target::Object(target)]);
    priority_checkpoint(state, restore);
    assert_eq!(state.stack.last().unwrap().source, spell);
    act(state, Action::Pass);
    act(state, Action::Pass);
    priority_checkpoint(state, restore);
    assert_eq!(zone(state, target), Zone::Graveyard);
    assert_eq!(state.stack.last().unwrap().v4.stack_item_id, pending);
}

fn paid_from_library(state: &GameState, spell: ObjectId, generation: u32, method: CastMethodV4) {
    let player = state.active_player;
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    assert_eq!(state.players[player.index()].life, 20);
    assert!(state.engine.pending_cast.is_none());
    let [item] = state.stack.as_slice() else {
        panic!("expected one paid spell")
    };
    assert_eq!(item.kind, StackItemKind::Spell);
    assert_eq!((item.source, item.controller), (spell, player));
    assert_eq!(item.v4.cast_method, Some(method));
    let origin = item.v4.source_contract.unwrap().spell_cast_origin.unwrap();
    assert_eq!(origin.origin_zone, Zone::Library);
    assert_eq!(origin.origin_zone_change_count, generation);
    assert_eq!(origin.finalized_method, Some(method));
    assert_eq!(
        origin.route,
        SpellCastRouteV4::LibraryPermissionV1 {
            holder: player,
            permission_zone_change_count: generation,
        }
    );
    let casts = &state.eternal_v1.as_ref().unwrap().e5a.library_casts;
    assert_eq!(casts.len(), 1);
    assert_eq!(casts[0].card.object, spell);
    assert_eq!(casts[0].card.zone_change_count, generation);
    assert_eq!(casts[0].holder, player);
    assert!(!casts[0].pay_life);
}

#[test]
fn forge_checks_bolt_before_payment_and_keeps_the_paid_cast() {
    for player in [P0, P1] {
        for (order, remove, offered) in [
            (&[][..], None, false),
            (&[LATTICE], None, true),
            (&[PAINTER], None, false),
            (&[PAINTER, LATTICE], None, true),
            (&[LATTICE, PAINTER], None, false),
            (&[LATTICE], Some(LATTICE), true),
            (&[LATTICE], Some(FORGE), true),
        ] {
            let mut state = with_sources(player, order);
            put(&mut state, player, FORGE, Zone::Battlefield);
            let bolt = put(&mut state, player, BOLT, Zone::Library);
            let generation = state.objects.get(bolt).zone_change_count;
            assert!(!castable(&mut state, bolt), "no mana");
            pool(&mut state, player, &[R], 0);
            play_both(state, |s, restore| {
                priority_checkpoint(s, restore);
                let opponent = player.opponent();
                assert_eq!(s.known_library_cards(player, player)[0].object, bolt);
                assert!(s.known_library_cards(opponent, player).is_empty());
                assert_eq!(
                    priority(s).0,
                    offered.then_some(bolt).as_slice(),
                    "{order:?}"
                );
                if !offered {
                    assert_eq!(s.players[player.index()].library[0], bolt);
                    assert_eq!(mana(s, player, R), 1);
                    return;
                }
                act(s, Action::CastSpell(bolt));
                let mut legal_targets = vec![Target::Player(P0), Target::Player(P1)];
                if order.contains(&PAINTER) {
                    legal_targets.push(Target::Object(permanent(s, PAINTER)));
                }
                assert_eq!(
                    checkpoint(s, restore),
                    Decision::ChooseTargets {
                        player,
                        spell: bolt,
                        remaining: 1,
                        legal_targets,
                        can_finish: false,
                    }
                );
                let target = Target::Player(opponent);
                act(s, Action::ChooseTarget(target));
                priority_checkpoint(s, restore);
                paid_from_library(s, bolt, generation, CastMethodV4::Normal);
                assert_eq!(s.stack[0].targets, [target]);
                assert_eq!(engine::object_color_mask(s, bolt), 0);
                if let Some(name) = remove {
                    remove_in_response(s, name, restore);
                    if name == LATTICE {
                        assert_eq!(engine::object_color_mask(s, bolt), mana_color_mask(R));
                    }
                    paid_from_library(s, bolt, generation, CastMethodV4::Normal);
                }
                settled(s);
                assert_eq!(zone(s, bolt), Zone::Graveyard);
                assert_eq!(s.players[opponent.index()].life, 17);
            });
        }
    }
}

#[test]
fn forge_still_casts_a_colored_artifact_but_never_the_land_beneath_it() {
    for player in [P0, P1] {
        for (order, color) in [
            (&[][..], 0),
            (&[LATTICE], 0),
            (&[PAINTER], mana_color_mask(U)),
            (&[PAINTER, LATTICE], 0),
            (&[LATTICE, PAINTER], mana_color_mask(U)),
        ] {
            let mut state = with_sources(player, order);
            put(&mut state, player, FORGE, Zone::Battlefield);
            let island = state.players[player.index()].library[0];
            let monolith = put(&mut state, player, MONOLITH, Zone::Library);
            pool(&mut state, player, &[], 2);
            play_both(state, |s, restore| {
                priority_checkpoint(s, restore);
                assert_eq!(engine::object_color_mask(s, monolith), color);
                assert_eq!(priority(s).0, [monolith]);
                cast(s, monolith, &[]);
                priority_checkpoint(s, restore);
                assert_eq!(s.players[player.index()].mana_pool, [0; 6]);
                settled(s);
                assert_eq!(zone(s, monolith), Zone::Battlefield);
                priority_checkpoint(s, restore);
                assert_eq!(s.players[player.index()].library[0], island);
                assert!(!castable(s, island) && !playable_land(s, island));
            });
        }
    }
}

#[test]
fn forge_checks_the_announced_bitter_triumph_and_requires_the_discard() {
    for player in [P0, P1] {
        let mut state = with_sources(player, &[LATTICE]);
        put(&mut state, player, FORGE, Zone::Battlefield);
        let target = put(
            &mut state,
            player.opponent(),
            "Gurmag Angler",
            Zone::Battlefield,
        );
        let discard = put(&mut state, player, BOLT, Zone::Hand);
        let spell = put(&mut state, player, "Bitter Triumph", Zone::Library);
        pool(&mut state, player, &[B], 1);
        play_both(state, |s, restore| {
            priority_checkpoint(s, restore);
            cast(s, spell, &[Target::Object(target)]);
            assert_eq!(s.engine.pending_cast.as_ref().unwrap().spell, spell);
            assert_eq!(name_of(s, s.players[player.index()].library[0]), "Island");
            if restore {
                *s = reload(s);
            }
            settled(s);
            assert_eq!(s.players[player.index()].life, 20);
            assert_eq!(s.players[player.index()].mana_pool, [0; 6]);
            for card in [spell, discard, target] {
                assert_eq!(zone(s, card), Zone::Graveyard);
            }
        });
    }
}

#[test]
fn forge_keeps_the_recorded_convoke_grant_after_lattice_leaves() {
    for player in [P0, P1] {
        let mut state = with_sources(player, &[LATTICE]);
        put(&mut state, player, FORGE, Zone::Battlefield);
        let inspector = put(&mut state, player, "Thraben Inspector", Zone::Battlefield);
        let soul = put(&mut state, player, "Martyr's Soul", Zone::Library);
        let generation = state.objects.get(soul).zone_change_count;
        pool(&mut state, player, &[W], 1);
        play_both(state, |s, restore| {
            priority_checkpoint(s, restore);
            cast(s, soul, &[]);
            if let Decision::ChooseCastMode { options, .. } = checkpoint(s, restore) {
                assert!(options.contains(&engine::CastMode::Alternative));
                act(s, Action::ChooseCastMode(engine::CastMode::Alternative));
            }
            let tap = Target::Object(inspector);
            assert_eq!(
                checkpoint(s, restore),
                Decision::ChooseEffectTargets {
                    player,
                    source: soul,
                    selected_count: 0,
                    min_targets: 1,
                    max_targets: 3,
                    legal_targets: vec![tap],
                    can_finish: false,
                }
            );
            act(s, Action::ChooseEffectTarget(tap));
            assert!(matches!(
                checkpoint(s, restore),
                Decision::ChooseEffectTargets {
                    can_finish: true,
                    ..
                }
            ));
            act(s, Action::FinishEffectSelection);
            priority_checkpoint(s, restore);
            assert!(s.objects.get(inspector).tapped);
            paid_from_library(s, soul, generation, CastMethodV4::Alternative);
            remove_in_response(s, LATTICE, restore);
            assert_eq!(engine::object_color_mask(s, soul), mana_color_mask(W));
            paid_from_library(s, soul, generation, CastMethodV4::Alternative);

            let mut stale = s.clone();
            stale.eternal_v1.as_mut().unwrap().e5a.library_casts[0]
                .card
                .zone_change_count += 1;
            assert!(matches!(
                engine::advance_until_decision(&mut reload(&stale)),
                Decision::Halted { .. }
            ));
            settled(s);
            assert_eq!(zone(s, soul), Zone::Battlefield);
        });
    }
}

fn ready_ugin(player: PlayerId, order: &[&str]) -> (GameState, ObjectId) {
    let mut state = with_sources(player, order);
    let ugin = put(&mut state, player, "Ugin, Eye of the Storms", Zone::Hand);
    pool(&mut state, player, &[], 7);
    cast(&mut state, ugin, &[]);
    settle_first(&mut state);
    for counters in [9, 11] {
        activate(&mut state, ugin, 0, &[]);
        settled(&mut state);
        assert_eq!(loyalty(&state, ugin), Some(counters));
        to_main(&mut state, player);
    }
    (state, ugin)
}

fn private_offer(
    state: &GameState,
    player: PlayerId,
    selected: &[ObjectId],
    legal: &[ObjectId],
) -> ObservationV2 {
    let surface = HarnessSurfaceV2::new();
    let own = observe_v2(state, &surface, player, 0).unwrap();
    let other = observe_v2(state, &surface, player.opponent(), 0).unwrap();
    for (view, picked, available) in [(&own, selected, legal), (&other, &[], &[])] {
        assert!(view.known_library_cards.iter().all(Vec::is_empty));
        let Some(PendingEffectChoiceSemanticV4::Targets {
            player: chooser,
            selected_targets,
            legal_targets,
            min_targets: 0,
            max_targets,
            can_finish: true,
            purpose: TargetSelectionPurposeV4::CardSelection,
            ordered: false,
            ..
        }) = view
            .projection
            .engine_context
            .pending_effect
            .as_ref()
            .and_then(|p| p.choice.as_ref())
        else {
            panic!("missing Ugin search for {:?}", view.acting_player);
        };
        assert_eq!(*chooser, PlayerSeatV1::from(player));
        assert_eq!(usize::from(*max_targets), picked.len() + available.len());
        for (targets, expected) in [(selected_targets, picked), (legal_targets, available)] {
            let visible: Vec<_> = targets
                .iter()
                .map(|target| match target {
                    TargetRefV1::Object { object } => {
                        assert_eq!(object.owner, *chooser);
                        assert_eq!(object.zone, Zone::Library);
                        ObjectId(object.arena_id)
                    }
                    other => panic!("expected a library card, got {other:?}"),
                })
                .collect();
            assert_eq!(visible, expected);
        }
    }
    other
}

fn assert_finish_only(state: &GameState, prompt: &Decision, extra: ObjectId) {
    let mut probe = state.clone();
    let pick = Action::ChooseEffectTarget(Target::Object(extra));
    assert!(engine::step(&mut probe, pick).is_err());
    assert_eq!(probe, *state);

    let finish = SurfaceAction::Action(Action::FinishEffectSelection);
    let legacy = HarnessSurfaceV1::new().next_decision(&mut probe);
    assert_eq!(legacy, SurfaceDecision::Decision(prompt.clone()));
    let rows = legal_action_candidates_v1(&legacy, &probe).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].surface_action, finish);

    let typed = PolicySurfaceV5::new().next_decision(&mut probe).unwrap();
    assert_eq!(typed, PolicyDecisionV5::Surface(legacy));
    let rows = legal_action_candidates_v5(&typed, &probe).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].policy_action, PolicyActionV5::Surface(finish));
}

fn search(
    state: &mut GameState,
    ugin: ObjectId,
    expected: &[ObjectId],
    take: usize,
    restore: bool,
) -> Vec<ObservationV2> {
    let player = state.active_player;
    let opponent = player.opponent();
    let mut library = state.players[player.index()].library.clone();
    let other = state.players[opponent.index()].library.clone();
    let mut rng = *state.legacy_rng().unwrap();
    let chosen = &expected[..take];
    let mut opponent_views = Vec::new();
    for i in 0..=take {
        let prompt = Decision::ChooseEffectTargets {
            player,
            source: ugin,
            selected_count: i as u16,
            min_targets: 0,
            max_targets: expected.len() as u16,
            legal_targets: expected[i..].iter().copied().map(Target::Object).collect(),
            can_finish: true,
        };
        assert_eq!(settle(state), Some(prompt.clone()));
        assert_eq!(checkpoint(state, restore), prompt);
        opponent_views.push(private_offer(state, player, &expected[..i], &expected[i..]));
        if i == expected.len() {
            let extra = chosen.first().copied().unwrap_or(library[0]);
            assert_finish_only(state, &prompt, extra);
        }
        if let Some(&card) = chosen.get(i) {
            act(state, Action::ChooseEffectTarget(Target::Object(card)));
        }
    }
    assert_eq!(state.players[player.index()].library, library);
    assert_eq!(state.legacy_rng(), Some(&rng));
    assert!(state.engine.exile_play_permissions.is_empty());
    let history_start = state.engine.event_history.len();
    act(state, Action::FinishEffectSelection);
    if restore {
        *state = reload(state);
    }
    settled(state);
    priority_checkpoint(state, restore);
    let exiled: Vec<_> = state
        .engine
        .event_history
        .range_v2(history_start..)
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Library,
                to: Zone::Exile,
                ..
            } => Some(*object),
            _ => None,
        })
        .collect();
    assert_eq!(exiled, chosen);
    library.retain(|id| !chosen.contains(id));
    for i in (1..library.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        library.swap(i, j);
    }
    assert_eq!(state.legacy_rng(), Some(&rng));
    assert_eq!(state.players[player.index()].library, library);
    assert_eq!(state.players[opponent.index()].library, other);
    assert_eq!(state.engine.exile_play_permissions.len(), chosen.len());
    for (&object, permission) in chosen.iter().zip(&state.engine.exile_play_permissions) {
        assert_eq!(zone(state, object), Zone::Exile);
        assert_eq!(
            *permission,
            engine::PlayPermission {
                object,
                holder: player,
                zone_change_generation: state.objects.get(object).zone_change_count,
                play_or_cast: engine::PlayOrCast::Cast,
                expiry: engine::PlayPermissionExpiry::EndOfTurn,
                without_mana_cost: engine::FreeCastV1(true),
                any_mana_type: Default::default(),
            }
        );
    }
    for &card in chosen {
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
        if name_of(state, card) == BOLT {
            cast(state, card, &[Target::Player(opponent)]);
            settled(state);
            assert_eq!(zone(state, card), Zone::Graveyard);
            assert_eq!(state.players[opponent.index()].life, 17);
        } else {
            cast(state, card, &[]);
            settled(state);
            assert_eq!(zone(state, card), Zone::Battlefield);
        }
    }
    opponent_views
}

#[test]
fn ugin_searches_by_color_at_resolution_and_grants_only_the_selected_cards() {
    enum Offer {
        Neither,
        MonolithOnly,
        Both,
    }
    use Offer::*;
    for player in [P0, P1] {
        for (order, remove, offer, take) in [
            (&[][..], None, MonolithOnly, 1),
            (&[LATTICE], None, Both, 2),
            (&[LATTICE], None, Both, 0),
            (&[PAINTER], None, Neither, 0),
            (&[PAINTER, LATTICE], None, Both, 1),
            (&[LATTICE, PAINTER], None, Neither, 0),
            (&[LATTICE], Some(LATTICE), MonolithOnly, 1),
            (&[PAINTER, LATTICE], Some(LATTICE), Neither, 0),
            (&[LATTICE, PAINTER], Some(PAINTER), Both, 2),
        ] {
            let (mut state, ugin) = ready_ugin(player, order);
            // Library order is the reverse of both name and allocation order.
            let monolith = put(&mut state, player, MONOLITH, Zone::Library);
            let bolt = put(&mut state, player, BOLT, Zone::Library);
            let expected = match offer {
                Neither => vec![],
                MonolithOnly => vec![monolith],
                Both => vec![bolt, monolith],
            };
            play_both(state, |s, restore| {
                priority_checkpoint(s, restore);
                activate(s, ugin, 2, &[]);
                priority_checkpoint(s, restore);
                assert_eq!(s.stack[0].kind, StackItemKind::ActivatedAbility);
                assert_eq!(s.stack[0].source, ugin);
                if let Some(name) = remove {
                    remove_in_response(s, name, restore);
                }
                search(s, ugin, &expected, take, restore);
            });
        }
    }
}

fn compare_ugin_searches(remaining: usize) {
    for player in [P0, P1] {
        for (order, alternative) in [(&[][..], MONOLITH), (&[LATTICE], BOLT)] {
            let (ready, ugin) = ready_ugin(player, order);
            for take in [0, 1] {
                // Take the same prefix, leaving either `remaining` hits or one more.
                let common = take + remaining;
                let play = |hidden: &str, restore: bool| {
                    let mut state = ready.clone();
                    let variant = put(&mut state, player, hidden, Zone::Library);
                    let second = put(
                        &mut state,
                        player,
                        if common == 2 { MONOLITH } else { "Island" },
                        Zone::Library,
                    );
                    let first = put(
                        &mut state,
                        player,
                        if common >= 1 { MONOLITH } else { "Island" },
                        Zone::Library,
                    );
                    let mut expected = vec![first, second];
                    expected.truncate(common);
                    if hidden == alternative {
                        expected.push(variant);
                    }
                    activate(&mut state, ugin, 2, &[]);
                    priority_checkpoint(&mut state, restore);
                    search(&mut state, ugin, &expected, take, restore)
                };
                let views = play("Island", false);
                assert_eq!(views.len(), 1 + take);
                assert_eq!(views, play(alternative, false));
                assert_eq!(views, play("Island", true));
                assert_eq!(views, play(alternative, true));
            }
        }
    }
}

#[test]
fn ugin_hides_the_match_count_before_and_after_a_private_pick() {
    compare_ugin_searches(1);
}

#[test]
fn ugin_waits_for_finish_with_zero_matches_or_after_the_last_pick() {
    compare_ugin_searches(0);
}
