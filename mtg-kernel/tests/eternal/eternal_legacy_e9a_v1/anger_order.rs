//! Anger's haste and an effect that takes all abilities from a creature (#1749).

use super::*;
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::state::ObjectLinkV4;

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// `player`'s first main phase with a Mountain and Llanowar Elves that can attack.
struct Scene {
    state: GameState,
    player: PlayerId,
    ready: ObjectId,
}

impl Scene {
    fn new(player: PlayerId) -> Self {
        let library = [id("Island"); 20];
        let mut state = GameState::new_from_libraries_with_starting_player_v1(
            &library,
            &library,
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x4539_4121_1749,
            player,
        );
        state.step = Step::Main1;
        put(&mut state, player, "Mountain", Zone::Battlefield);
        let ready = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        Self {
            state,
            player,
            ready,
        }
    }

    /// `player` casts `name` from hand for exactly `colored` and `colorless`.
    fn cast(
        &mut self,
        name: &str,
        colored: &[ManaColor],
        colorless: u8,
        targets: &[Target],
    ) -> ObjectId {
        let spell = put(&mut self.state, self.player, name, Zone::Hand);
        pool(&mut self.state, self.player, colored, colorless);
        cast(&mut self.state, spell, targets);
        settled(&mut self.state);
        spell
    }

    /// Elves that came under `player`'s control this turn.
    fn new_elves(&mut self) -> ObjectId {
        let elves = self.cast("Llanowar Elves", &[ManaColor::G], 0, &[]);
        assert_eq!(zone(&self.state, elves), Zone::Battlefield);
        elves
    }

    /// `player` casts Careful Study and discards Anger.
    fn discard_anger(&mut self) -> ObjectId {
        let anger = put(&mut self.state, self.player, "Anger", Zone::Hand);
        let study = put(&mut self.state, self.player, "Careful Study", Zone::Hand);
        pool(&mut self.state, self.player, &[ManaColor::U], 0);
        cast(&mut self.state, study, &[]);
        settle_with(&mut self.state, |_, decision| match decision {
            Decision::Discard {
                count, mut choices, ..
            } => {
                choices.sort_by_key(|&card| card != anger);
                Action::Discard(choices.into_iter().take(count as usize).collect())
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(anger)) =>
            {
                Action::ChooseEffectTarget(Target::Object(anger))
            }
            other => first_answer(other),
        });
        assert_eq!(zone(&self.state, anger), Zone::Graveyard);
        anger
    }

    /// The opponent casts Dress Down in `player`'s main phase.
    fn dress_down(&mut self) -> ObjectId {
        let opponent = self.player.opponent();
        let dress = put(&mut self.state, opponent, "Dress Down", Zone::Hand);
        pool(&mut self.state, opponent, &[ManaColor::U], 1);
        pass_until(&mut self.state, |state| state.priority_player == opponent);
        cast(&mut self.state, dress, &[]);
        settled(&mut self.state);
        assert_eq!(zone(&self.state, dress), Zone::Battlefield);
        assert_eq!(self.state.step, Step::Main1);
        dress
    }

    /// `elves` have haste and may attack this turn, or neither. The creature that was
    /// there before always may. All of it holds in the game and after a load.
    fn check(&self, elves: ObjectId, haste: bool) {
        for mut state in [self.state.clone(), reload(&self.state)] {
            assert_eq!(keyword(&state, elves, Keywords::HASTE), haste);
            assert_eq!(
                engine::effective_keywords(&state, elves, Keywords::HASTE).has(Keywords::HASTE),
                haste
            );
            let eligible = eligible_attackers(&mut state);
            assert_eq!(state.active_player, self.player);
            assert!(eligible.contains(&self.ready));
            assert_eq!(eligible.contains(&elves), haste);

            let attack = Action::DeclareAttackers(vec![elves]);
            assert_eq!(engine::step(&mut reload(&state), attack).is_ok(), haste);
            let attack = Action::DeclareAttackers(vec![self.ready]);
            engine::step(&mut state, attack).unwrap();
        }
    }
}

/// Anger's haste is as old as Anger's arrival in the graveyard (CR 613.7a, 613.7d). A
/// Dress Down that enters after that takes it away. An earlier one doesn't.
#[test]
fn issue1749_dress_down_takes_the_haste_only_if_it_entered_after_anger_arrived() {
    for player in [P0, P1] {
        for anger_first in [true, false] {
            let mut scene = Scene::new(player);
            if anger_first {
                scene.discard_anger();
            }
            let elves = scene.new_elves();
            scene.check(elves, anger_first);
            let dress = scene.dress_down();
            scene.check(elves, false);
            if !anger_first {
                scene.discard_anger();
                scene.check(elves, true);
            }
            to_graveyard(&mut scene.state, dress);
            scene.check(elves, true);
        }
    }
}

/// Every Anger is asked by itself, and only its last arrival counts.
#[test]
fn issue1749_a_second_or_returned_anger_gives_the_haste_again() {
    for player in [P0, P1] {
        let mut scene = Scene::new(player);
        let first = scene.discard_anger();
        let elves = scene.new_elves();
        scene.dress_down();
        scene.check(elves, false);

        let second = scene.discard_anger();
        scene.check(elves, true);
        let exile = ProposedEvent::zone_change(second, Zone::Exile);
        event::propose_and_commit(&mut scene.state, exile);
        scene.check(elves, false);

        let back = ProposedEvent::zone_change(first, Zone::Hand);
        event::propose_and_commit(&mut scene.state, back);
        scene.check(elves, false);
        to_graveyard(&mut scene.state, first);
        scene.check(elves, true);
    }
}

/// Oko's +1 and the two Auras reach only a creature that is there already. So they are
/// later than Anger if the creature entered after Anger arrived. If Anger arrives
/// last, the haste is the later effect.
#[test]
fn issue1749_an_effect_on_a_creature_newer_than_anger_takes_the_haste() {
    for player in [P0, P1] {
        for name in [
            "Oko, Thief of Crowns",
            "Unable to Scream",
            "Witness Protection",
        ] {
            for anger_first in [true, false] {
                let mut scene = Scene::new(player);
                if anger_first {
                    scene.discard_anger();
                }
                let elves = scene.new_elves();
                scene.check(elves, anger_first);
                let target = [Target::Object(elves)];
                if name == "Oko, Thief of Crowns" {
                    let oko = scene.cast(name, &[ManaColor::G, ManaColor::U], 1, &[]);
                    activate(&mut scene.state, oko, 1, &target);
                    settled(&mut scene.state);
                } else {
                    let aura = scene.cast(name, &[ManaColor::U], 0, &target);
                    assert_eq!(zone(&scene.state, aura), Zone::Battlefield);
                }
                scene.check(elves, false);
                if !anger_first {
                    scene.discard_anger();
                    scene.check(elves, true);
                }
            }
        }
    }
}

/// If the history doesn't show how Anger came to the graveyard, the order is unknown
/// and the haste stays as it was.
#[test]
fn issue1749_without_angers_arrival_in_the_history_the_haste_stays() {
    for player in [P0, P1] {
        let mut scene = Scene::new(player);
        put(&mut scene.state, player, "Anger", Zone::Graveyard);
        let elves = scene.new_elves();
        scene.dress_down();
        scene.check(elves, true);
    }
}

/// An older version let Elves without haste attack and then asked whom they attack.
/// Such a save stops at that question, before an answer counts. With the other Elves
/// it goes on. This version never lets the new Elves attack, so the save is built by
/// hand: Dress Down enters while the question is open.
#[test]
fn issue1749_an_older_save_that_asks_whom_a_creature_without_haste_attacks_stops() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for legal in [false, true] {
            let mut scene = Scene::new(player);
            scene.discard_anger();
            let elves = scene.new_elves();
            let oko = put(
                &mut scene.state,
                opponent,
                "Oko, Thief of Crowns",
                Zone::Hand,
            );
            enter(&mut scene.state, oko);
            let dress = put(&mut scene.state, opponent, "Dress Down", Zone::Hand);
            let attacker = if legal { scene.ready } else { elves };
            assert!(eligible_attackers(&mut scene.state).contains(&attacker));
            act(&mut scene.state, Action::DeclareAttackers(vec![attacker]));
            let question = next(&mut scene.state);
            assert!(matches!(&question,
                Decision::ChooseAttackTarget { attacker: asked, .. } if *asked == attacker
            ));

            enter(&mut scene.state, dress);
            // The game records the effect with the next triggers, which wait here.
            let timestamp = scene.state.engine.next_effect_timestamp;
            scene.state.engine.next_effect_timestamp += 1;
            let link = ObjectLinkV4 {
                object: dress,
                zone_change_count: scene.state.objects.get(dress).zone_change_count,
            };
            let eternal = scene.state.eternal_v1.get_or_insert_with(Default::default);
            eternal.e7a.dress_downs.push((link, timestamp));
            let answer = Action::ChooseAttackTarget(Target::Object(oko));
            for mut old in [scene.state.clone(), reload(&scene.state)] {
                let mut direct = old.clone();
                let answered = engine::step(&mut direct, answer.clone());
                assert_eq!(answered.is_ok(), legal);
                if !legal {
                    assert_eq!(direct.engine.combat, old.engine.combat);
                    assert!(!direct.objects.get(attacker).tapped);
                }
                let decision = engine::advance_until_decision(&mut old);
                if legal {
                    assert_eq!(decision, question);
                } else {
                    assert!(matches!(
                        decision,
                        Decision::Halted {
                            mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                            ..
                        }
                    ));
                }
                assert!(!old.objects.get(attacker).tapped);
            }
        }
    }
}
