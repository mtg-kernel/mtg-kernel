use super::staged_escape::{reload, start, submit};
use super::*;
use crate::eternal_e5a_v1::phasing::{any, phased_out};
use crate::heartfire_history_v1 as history;
use crate::human_bo3_v1::{cube_state_for_test, HumanDecisionErrorV1 as Error};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{self, PlayerSeatV1};

const GATES: &str = "Talon Gates of Madara";
const ELF: &str = "Llanowar Elves";
const BAT: &str = "Deep-Cavern Bat";

fn setup(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = cube_client_state_for(actor);
    for seat in SEATS {
        for _ in 0..3 {
            put(&mut state, seat, "Forest", Zone::Library);
        }
    }
    let gates = put(&mut state, actor, GATES, Zone::Hand);
    state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = 4;
    (state, gates)
}

fn view(state: &GameState, seat: PlayerId) -> Value {
    let surface = PolicySurfaceV5::new();
    let _scope = crate::flat_policy_v6::v9_scope_v1();
    let obs =
        rl::observe_policy_v6_unhashed_for_cube_flat_policy(state, &surface, seat, 0, 0, 0, 1)
            .unwrap();
    let h = history::observe(state, &surface, seat, 0, 0, 0, 1).unwrap();
    history::validate(&h).unwrap();
    let mut rows = h.projection.phased_out.clone();
    for row in rows.iter_mut().flatten() {
        row.card.card_name.clear();
    }
    assert_eq!(obs.projection.phased_out, rows);
    let human = serde_json::to_value(cube_state_for_test(&obs)).unwrap();
    assert_eq!(human["public"].get("phased_out").is_some(), any(state));
    for row in human["public"]["phased_out"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let text = row.to_string();
        for private in ["arena_id", "card_db_id", "zone_change_count", "Command"] {
            assert!(!text.contains(private), "{text}");
        }
    }
    serde_json::json!({"raw": obs, "history": h, "human": human})
}

#[derive(Debug, PartialEq)]
struct Point {
    decision: FastActorDecisionV1,
    actions: Vec<Action>,
    prompt: HumanDecisionV1,
    indexes: Vec<u32>,
    viewers: [Value; 2],
    hashes: [u64; 2],
}

fn point(game: &FastActorSessionV1) -> Point {
    let d = decision(game);
    let mut projector = HumanDecisionProjectorV1::new_v4(d.acting_player);
    let prompt = projector.project_current(game, d).unwrap();
    assert_eq!(prompt, projector.project_current(game, d).unwrap());
    assert!(prompt.actions.windows(2).all(|p| p[0].label < p[1].label));
    let other = if d.acting_player == PlayerSeatV1::P0 {
        PlayerSeatV1::P1
    } else {
        PlayerSeatV1::P0
    };
    assert_eq!(
        HumanDecisionProjectorV1::new_v4(other).project_current(game, d),
        Err(Error::NotHumanTurn)
    );
    let actions = game.diagnostic_current_action_semantics().unwrap();
    assert_eq!(actions.len(), prompt.actions.len());
    let viewers = SEATS.map(|s| view(game.game_state(), s));
    let actor = crate::kernel_native_search_opponent_v1::player_id_v1(d.acting_player);
    assert_eq!(
        serde_json::to_value(&prompt.state.public.phased_out).unwrap(),
        viewers[actor.index()]["human"]["public"]["phased_out"]
    );
    Point {
        decision: d,
        actions,
        prompt,
        indexes: projector.engine_indexes_for_test().to_vec(),
        viewers,
        hashes: [
            game.diagnostic_state_hash(),
            game.privileged_core_environment_hash(),
        ],
    }
}

// Compare a displayed click with both its exact engine row and its restored replay.
fn play(game: &mut FastActorSessionV1, pick: impl Fn(&Action) -> bool) -> String {
    let before = point(game);
    let index = before
        .actions
        .iter()
        .position(pick)
        .unwrap_or_else(|| panic!("missing choice {:?}", before.actions));
    let displayed = before
        .indexes
        .iter()
        .position(|&i| i as usize == index)
        .unwrap();
    let label = before.prompt.actions[displayed].label.clone();
    let d = before.decision;
    let mut stale = HumanDecisionProjectorV1::new_v4(d.acting_player);
    let old = stale.project_current(game, d).unwrap();
    let saved = reload(game.game_state());
    let snapshot = game.snapshot_v1();
    let mut engine = game.clone();
    engine.step(d.episode_id, d.step, index as u32).unwrap();
    submit(game, index);
    let after = point(game);
    assert_eq!(decision(&engine), after.decision);
    assert_eq!(engine.diagnostic_state_hash(), after.hashes[0]);
    assert_eq!(
        stale.submit(
            game,
            HumanActionRequestV1 {
                prompt_seq: old.prompt_seq,
                action_index: displayed as u32,
            }
        ),
        Err(Error::StaleDecision)
    );
    game.restore_v1(&snapshot);
    assert_eq!(point(game), before);
    *game.kernel_search_state_mut_for_test_v1() = saved;
    assert_eq!(point(game), before);
    submit(game, index);
    assert_eq!(point(game), after);
    label
}

fn pass(game: &mut FastActorSessionV1) {
    assert_eq!(play(game, |a| matches!(a, Action::Pass { .. })), PASS);
}

fn resolve(game: &mut FastActorSessionV1) {
    pass(game);
    pass(game);
}

fn target(game: &mut FastActorSessionV1, id: ObjectId) -> String {
    play(game, |a| {
        matches!(a, Action::ChooseTarget { target: TargetRefV1::Object { object }, .. }
        | Action::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. } if object.arena_id == id.0)
    })
}

fn cast(game: &mut FastActorSessionV1, id: ObjectId) {
    play(
        game,
        |a| matches!(a, Action::CastSpell { source, .. } if source.arena_id == id.0),
    );
}

fn activate(game: &mut FastActorSessionV1, id: ObjectId, index: u8) -> String {
    play(game, |a| {
        matches!(a, Action::ActivateAbility { source, ability_index, .. }
        if source.arena_id == id.0 && *ability_index == index)
    })
}

fn gates_menu(game: &mut FastActorSessionV1, gates: ObjectId, from_hand: bool) {
    let label = if from_hand {
        let label = activate(game, gates, 0);
        resolve(game);
        label
    } else {
        play(
            game,
            |a| matches!(a, Action::PlayLand { source, .. } if source.arena_id == gates.0),
        )
    };
    assert!(label.contains(GATES), "{label}");
}

fn phase(game: &mut FastActorSessionV1, gates: ObjectId, creature: ObjectId, hand: bool) {
    gates_menu(game, gates, hand);
    let label = target(game, creature);
    assert!(
        label.contains(GATES) && !label.contains("the card"),
        "{label}"
    );
    resolve(game);
    assert!(phased_out(game.game_state(), creature));
}

fn until(game: &mut FastActorSessionV1, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..80 {
        if stop(game.game_state()) {
            return;
        }
        play(game, |a| match a {
            Action::Pass { .. } | Action::ChooseAttackerInclusion { include: false, .. } => true,
            Action::DeclareAttackers { attackers, .. } => attackers.is_empty(),
            _ => false,
        });
    }
    panic!("did not reach the requested window")
}

#[test]
fn gates_play_and_hand_activation_replay_until_the_next_land() {
    for actor in SEATS {
        for hand in [false, true] {
            let (mut state, gates) = setup(actor);
            let host = put(&mut state, actor, ELF, Zone::Battlefield);
            let land = put(&mut state, actor, "Island", Zone::Hand);
            state.objects.get_mut(host).counters.plus1_plus1 = 2;
            let mut game = start(actor, state);
            gates_menu(&mut game, gates, hand);
            let label = target(&mut game, host);
            assert!(label.contains(ELF) && label.contains(GATES));
            pass(&mut game);
            crate::kernel_native_search_opponent_v1::assert_phasing_at_cutoff_v1(&game);
            pass(&mut game);
            let p = point(&game);
            let row = &p.prompt.state.public.phased_out.as_ref().unwrap()[0];
            assert_eq!(row.card.stable.name, ELF);
            assert_eq!(row.card.counters.plus1_plus1, 2);
            crate::flat_policy_v6::tests::assert_phasing_refusal(&game);
            until(&mut game, |s| !any(s) && s.step == Step::Main1);
            assert_eq!(game.game_state().active_player, actor);
            assert_eq!(game.game_state().objects.get(host).zone_change_count, 0);
            play(
                &mut game,
                |a| matches!(a, Action::PlayLand { source, .. } if source.arena_id == land.0),
            );
        }
    }
}

#[test]
fn gates_can_decline_or_lose_its_only_target() {
    for actor in SEATS {
        for decline in [false, true] {
            let (mut state, gates) = setup(actor);
            let elf = put(&mut state, actor.opponent(), ELF, Zone::Battlefield);
            let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            let mut game = start(actor, state);
            gates_menu(&mut game, gates, false);
            if decline {
                let label = play(&mut game, |a| {
                    matches!(a, Action::FinishTargetSelection { .. })
                });
                assert!(label.contains(GATES));
            } else {
                target(&mut game, elf);
                cast(&mut game, bolt);
                target(&mut game, elf);
                resolve(&mut game);
            }
            resolve(&mut game);
            assert!(!any(game.game_state()));
            assert_eq!(
                game.game_state().objects.get(elf).zone,
                if decline {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                }
            );
        }
    }
}

// Keep a token and an opponent's Equipment through the intervening untap.
#[test]
fn token_and_equipment_share_one_phased_incarnation() {
    for actor in SEATS {
        let (mut state, gates) = setup(actor);
        let token = put(&mut state, actor, "Phyrexian Germ Token", Zone::Battlefield);
        let live = state.objects.get_mut(token);
        live.v4.is_token = true;
        live.counters.plus1_plus1 = 3;
        live.damage = 1;
        live.tapped = true;
        let link = ObjectLinkV4 {
            object: token,
            zone_change_count: live.zone_change_count,
        };
        for (seat, name) in [(actor.opponent(), "Umezawa's Jitte"), (actor, "Nettlecyst")] {
            let child = put(&mut state, seat, name, Zone::Battlefield);
            state.objects.get_mut(token).attachments.push(child);
            state.objects.get_mut(child).v4.attached_to = Some(link);
        }
        let mut game = start(actor, state);
        phase(&mut game, gates, token, false);
        let rows = point(&game).prompt.state.public.phased_out.unwrap();
        let host = &rows[0].card;
        assert!(host.tapped && host.is_token);
        assert_eq!(host.damage, 1);
        assert_eq!(rows.len(), 3);
        for child in &rows[1..] {
            assert!(host.attachments.contains(&child.card.stable));
            assert_eq!(child.phased_out_with.as_ref(), Some(&host.stable));
        }
        until(&mut game, |s| s.active_player == actor.opponent());
        assert_eq!(
            point(&game).prompt.state.public.phased_out.unwrap().len(),
            3
        );
        until(&mut game, |s| !any(s));
        let returned = game.game_state().objects.get(token);
        assert_eq!(returned.attachments.len(), 2);
        assert_eq!(returned.zone_change_count, link.zone_change_count);
        assert!(returned.v4.is_token);
    }
}

#[test]
fn face_down_printing_stays_private_before_during_and_after_phasing() {
    for actor in SEATS {
        let run = |name| {
            let (mut state, gates) = setup(actor);
            let creature = put(&mut state, actor, name, Zone::Battlefield);
            state.objects.get_mut(creature).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
                disguised: true,
                lookers: 1 << actor.index(),
                hidden_by: None,
                hidden_by_source: None,
            });
            let mut game = start(actor, state);
            let mut public = Vec::new();
            for stage in 0..3 {
                match stage {
                    1 => phase(&mut game, gates, creature, false),
                    2 => until(&mut game, |s| !any(s)),
                    _ => {}
                }
                let at = point(&game);
                let known = &at.viewers[actor.index()]["human"]["known_face_down_cards"][0];
                assert_eq!(known["name"], name);
                assert_eq!(known["object"]["name"], "Face-down creature");
                if stage == 1 {
                    assert_eq!(
                        known["object"],
                        at.viewers[actor.index()]["human"]["public"]["phased_out"][0]["card"]
                            ["stable"]
                    );
                }
                let other = &at.viewers[actor.opponent().index()];
                let bytes = serde_json::to_string(other).unwrap();
                assert!(!bytes.contains(name));
                assert!(bytes.contains("Face-down creature"));
                public.push(bytes);
            }
            public
        };
        assert_eq!(run(ELF), run("Lightning Bolt"));
    }
}

#[test]
fn ballista_source_and_bolt_or_wave_target_keep_their_stack_handles() {
    for actor in SEATS {
        for card in ["Walking Ballista", "Lightning Bolt", "Parallax Wave"] {
            let (mut state, gates) = setup(actor);
            let elf = put(&mut state, actor.opponent(), ELF, Zone::Battlefield);
            let source = if card == "Walking Ballista" {
                let id = put(&mut state, actor, card, Zone::Battlefield);
                state.objects.get_mut(id).counters.plus1_plus1 = 3;
                id
            } else {
                put(&mut state, actor, card, Zone::Hand)
            };
            state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            state.players[actor.index()].mana_pool[ManaColor::W.pool_index()] = 4;
            let mut game = start(actor, state);
            let phase_source = card == "Walking Ballista";
            if phase_source {
                activate(&mut game, source, 1);
            } else {
                cast(&mut game, source);
                if card == "Parallax Wave" {
                    resolve(&mut game);
                    activate(&mut game, source, 0);
                }
            }
            target(&mut game, elf);
            let id = if phase_source { source } else { elf };
            phase(&mut game, gates, id, true);
            let board = point(&game).prompt.state.public;
            let held = &board.phased_out.as_ref().unwrap()[0].card.stable;
            let stack = board.stack.last().unwrap();
            if phase_source {
                assert_eq!(stack.source, *held);
            } else {
                assert!(
                    matches!(&stack.targets[0], crate::human_bo3_v1::HumanTargetV1::Object { object } if object == held)
                );
            }
            resolve(&mut game);
            assert_eq!(
                game.game_state().objects.get(elf).zone,
                if phase_source {
                    Zone::Graveyard
                } else {
                    Zone::Command
                }
            );
        }
    }
}

#[test]
fn bat_exile_follows_the_phased_source_on_either_side_of_resolution() {
    for actor in SEATS {
        for before in [false, true] {
            let (mut state, gates) = setup(actor);
            let bat = put(&mut state, actor, BAT, Zone::Hand);
            let held = put(&mut state, actor.opponent(), "Ponder", Zone::Hand);
            let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
            let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
            state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
            let mut game = start(actor, state);
            cast(&mut game, bat);
            resolve(&mut game);
            if game
                .diagnostic_current_action_semantics()
                .unwrap()
                .iter()
                .any(|a| matches!(a, Action::ChooseTarget { .. }))
            {
                play(
                    &mut game,
                    |a| matches!(a, Action::ChooseTarget {target: TargetRefV1::Player {player}, ..} if *player == actor.opponent().into()),
                );
            }
            if before {
                phase(&mut game, gates, bat, true);
            }
            resolve(&mut game);
            let label = target(&mut game, held);
            assert!(label.contains(BAT), "{label}");
            if !before {
                phase(&mut game, gates, bat, true);
            }
            let board = point(&game).prompt.state.public;
            let source = &board.phased_out.as_ref().unwrap()[0].card.stable;
            assert!(board.object_relations.iter().any(|r| matches!(r,
                crate::human_bo3_v1::HumanObjectRelationV1::ExiledBy {object,exiled_by}
                if exiled_by == source && object.name == "Ponder")));
            until(&mut game, |s| !any(s) && s.step == Step::Main1);
            assert_eq!(game.game_state().objects.get(held).zone, Zone::Exile);
            if game.diagnostic_current_action_semantics().unwrap().iter().any(|a|
                matches!(a, Action::ActivateManaAbility {source, ..} if source.arena_id == mountain.0)) {
                play(&mut game, |a| matches!(a, Action::ActivateManaAbility {source, ..} if source.arena_id == mountain.0));
            }
            cast(&mut game, bolt);
            target(&mut game, bat);
            resolve(&mut game);
            assert_eq!(game.game_state().objects.get(held).zone, Zone::Hand);
        }
    }
}

#[test]
fn phasing_removes_an_attacker_or_its_last_blocker_without_unblocking_it() {
    for actor in SEATS {
        for remove_attacker in [false, true] {
            let (mut state, gates) = setup(actor);
            state.step = Step::DeclareBlockers;
            let attack = put(&mut state, actor, ELF, Zone::Battlefield);
            let block = put(
                &mut state,
                actor.opponent(),
                "Elvish Mystic",
                Zone::Battlefield,
            );
            let life = state.players[actor.opponent().index()].life;
            let combat = &mut state.engine.combat;
            combat.attackers_declared = true;
            combat.blockers_declared = true;
            combat.attackers.push(attack);
            combat.blocked_by.push((attack, vec![block]));
            let mut game = start(actor, state);
            let id = if remove_attacker { attack } else { block };
            phase(&mut game, gates, id, true);
            let combat = &game.game_state().engine.combat;
            if remove_attacker {
                assert!(!combat.attackers.contains(&attack));
            } else {
                assert_eq!(combat.blocked_by, [(attack, Vec::new())]);
            }
            until(&mut game, |s| s.step == Step::Main2);
            assert_eq!(
                game.game_state().players[actor.opponent().index()].life,
                life
            );
        }
    }
}

#[test]
fn animate_dead_follows_the_reanimated_creature_back() {
    for actor in SEATS {
        let (mut state, gates) = setup(actor);
        let host = put(&mut state, actor, ELF, Zone::Graveyard);
        let aura = put(&mut state, actor, "Animate Dead", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        let mut game = start(actor, state);
        cast(&mut game, aura);
        target(&mut game, host);
        until(&mut game, |s| {
            s.stack.is_empty() && s.objects.get(host).zone == Zone::Battlefield
        });
        phase(&mut game, gates, host, false);
        let rows = point(&game).prompt.state.public.phased_out.unwrap();
        assert_eq!(rows[1].card.stable.name, "Animate Dead");
        assert_eq!(rows[1].phased_out_with.as_ref(), Some(&rows[0].card.stable));
        until(&mut game, |s| !any(s));
        assert_eq!(game.game_state().objects.get(host).attachments, [aura]);
    }
}

#[test]
fn copied_woodland_expires_while_nissas_animated_forest_returns_as_a_creature() {
    for actor in SEATS {
        for copy in [true, false] {
            let (mut state, gates) = setup(actor);
            let name = if copy { "Shifting Woodland" } else { "Forest" };
            let land = put(&mut state, actor, name, Zone::Battlefield);
            state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 6;
            let target_id = if copy {
                for card in ["Forest", "Lightning Bolt", "Sol Ring", "Demonic Tutor"] {
                    put(&mut state, actor, card, Zone::Graveyard);
                }
                put(&mut state, actor, ELF, Zone::Graveyard)
            } else {
                land
            };
            let source = if copy {
                land
            } else {
                enter(&mut state, actor, "Nissa, Who Shakes the World")
            };
            let mut game = start(actor, state);
            activate(&mut game, source, 0);
            target(&mut game, target_id);
            resolve(&mut game);
            phase(&mut game, gates, land, false);
            let row = point(&game)
                .prompt
                .state
                .public
                .phased_out
                .unwrap()
                .remove(0);
            assert_eq!(row.card.stable.name, if copy { ELF } else { name });
            until(&mut game, |s| s.active_player == actor.opponent());
            let row = point(&game)
                .prompt
                .state
                .public
                .phased_out
                .unwrap()
                .remove(0);
            assert_eq!(row.card.stable.name, name);
            until(&mut game, |s| !any(s));
            let board = point(&game).prompt.state.public;
            let returned = board.battlefield[actor.index()]
                .iter()
                .find(|c| c.stable.name == name)
                .unwrap();
            assert_eq!(returned.characteristics.type_flags.creature, !copy);
        }
    }
}

#[test]
fn two_delayed_triggers_name_their_phased_sources_and_expire_once() {
    for actor in SEATS {
        let (mut state, gates) = setup(actor);
        let other = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
        let elf = put(&mut state, actor, ELF, Zone::Battlefield);
        let link = |object| ObjectLinkV4 {
            object,
            zone_change_count: 0,
        };
        crate::eternal_e5a_v1::phasing::phase_out(&mut state, other);
        let e = state.eternal_v1.as_mut().unwrap();
        e.c5c.dance_exiles.push((link(other), actor));
        e.c9c.breach_sacrifices.push((link(elf), actor));
        let mut game = start(actor, state);
        phase(&mut game, gates, elf, false);
        until(&mut game, |s| !s.engine.pending_triggers.is_empty());
        let prompt = point(&game).prompt;
        for name in [ELF, "Elvish Mystic"] {
            assert!(
                prompt.actions.iter().any(|a| a.label.contains(name)),
                "{prompt:?}"
            );
        }
        while !game.game_state().engine.pending_triggers.is_empty() {
            let label = play(&mut game, |a| {
                matches!(
                    a,
                    Action::OrderTriggers { .. } | Action::ChooseTriggerOrderNext { .. }
                )
            });
            assert!(label.contains(ELF) || label.contains("Elvish Mystic"));
        }
        assert_eq!(game.game_state().stack.len(), 2);
        until(&mut game, |s| !any(s));
        let e = game.game_state().eternal_v1.as_ref().unwrap();
        assert!(e.c5c.dance_exiles.is_empty() && e.c9c.breach_sacrifices.is_empty());
        for id in [elf, other] {
            assert_eq!(game.game_state().objects.get(id).zone, Zone::Battlefield);
        }
    }
}

#[test]
fn phasing_precedes_staged_escape_but_human_payment_can_continue() {
    for actor in SEATS {
        let (mut state, gates) = setup(actor);
        let elf = put(&mut state, actor, ELF, Zone::Battlefield);
        let spell = put(&mut state, actor, "Nethergoyf", Zone::Graveyard);
        let fuel = ["Island", "Mishra's Bauble", "Ponder", "Lightning Bolt"]
            .map(|name| put(&mut state, actor, name, Zone::Graveyard));
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 3;
        let mut game = start(actor, state);
        phase(&mut game, gates, elf, false);
        cast(&mut game, spell);
        assert!(crate::rl::has_staged_escape_v1(game.game_state()));
        crate::flat_policy_v6::tests::assert_phasing_refusal(&game);
        // The engine selects the last required card when it is the only candidate.
        for &card in &fuel[..3] {
            play(&mut game, |a| {
                matches!(a,
                Action::ChooseCostTarget {candidate, ..}
                | Action::ChooseTarget {target: TargetRefV1::Object {object: candidate}, ..}
                | Action::ChooseEffectTarget {target: TargetRefV1::Object {object: candidate}, ..}
                if candidate.arena_id == card.0)
            });
        }
        assert!(!crate::rl::has_staged_escape_v1(game.game_state()));
        assert!(fuel.iter().all(|id| game.game_state().exile.contains(id)));
        resolve(&mut game);
        assert_eq!(game.game_state().objects.get(spell).zone, Zone::Battlefield);
    }
}

#[test]
fn tidebinder_names_and_counters_the_phased_ballistas_stack_ability() {
    for actor in SEATS {
        let (mut state, gates) = setup(actor);
        let source = put(&mut state, actor, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(source).counters.plus1_plus1 = 2;
        let victim = put(&mut state, actor.opponent(), ELF, Zone::Battlefield);
        let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 7;
        let mut game = start(actor, state);
        activate(&mut game, source, 1);
        target(&mut game, victim);
        phase(&mut game, gates, source, true);
        cast(&mut game, tidebinder);
        resolve(&mut game);
        let label = play(&mut game, |a| {
            matches!(a,
            Action::ChooseTarget { target: TargetRefV1::StackItem {source: card, ..}, .. }
                if card.arena_id == source.0)
        });
        assert!(
            label.contains("Walking Ballista") && label.contains("Tishana's Tidebinder"),
            "{label}"
        );
        resolve(&mut game);
        assert!(game.game_state().stack.is_empty());
        assert_eq!(
            game.game_state().objects.get(victim).zone,
            Zone::Battlefield
        );
    }
}
