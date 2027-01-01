//! A land's animation loses its keywords to a later Tishana's Tidebinder (#1840).

use super::*;
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::standard_creatures_v1::TidebinderSuppressionV1;
use mtg_kernel::state::ObjectLinkV4;

const TIDEBINDER: &str = "Tishana's Tidebinder";
const REEF: (&str, &[ManaColor], Keywords) = ("Restless Reef", REEF_MANA, Keywords::DEATHTOUCH);
const VINESTALK: (&str, &[ManaColor], Keywords) =
    ("Restless Vinestalk", VINESTALK_MANA, Keywords::TRAMPLE);
const SANCTUARY: (&str, &[ManaColor], Keywords) =
    ("Soulstone Sanctuary", &[C, C, C, C], Keywords::VIGILANCE);

/// `player` has the animated `land` and Shoot the Sheriff in hand. The opponent
/// has `blockers` and Tishana's Tidebinder in hand.
struct Scene {
    game: Replay,
    player: PlayerId,
    land: ObjectId,
    keyword: Keywords,
    blockers: Vec<ObjectId>,
    tidebinder: ObjectId,
    sheriff: ObjectId,
}

impl Scene {
    fn new(
        player: PlayerId,
        (name, cost, keyword): (&str, &[ManaColor], Keywords),
        blockers: &[&str],
    ) -> Self {
        let opponent = player.opponent();
        let mut state = ready_at(player, Step::Main1);
        enable_foundations_combat_v1(&mut state).unwrap();
        let land = put(&mut state, player, name, Zone::Battlefield);
        let blockers = blockers
            .iter()
            .map(|name| put(&mut state, opponent, name, Zone::Battlefield))
            .collect();
        let tidebinder = put(&mut state, opponent, TIDEBINDER, Zone::Hand);
        let sheriff = put(&mut state, player, "Shoot the Sheriff", Zone::Hand);
        let mut game = Replay::new(state);
        game.animate(land, cost, &[]);
        let scene = Self {
            game,
            player,
            land,
            keyword,
            blockers,
            tidebinder,
            sheriff,
        };
        scene.check(true);
        scene
    }

    /// The land is a creature. It has its keyword if `keyword`.
    fn check(&self, keyword: bool) {
        for state in [&self.game.live, &self.game.restored] {
            assert!(engine::object_has_type(
                state,
                self.land,
                CardType::Creature
            ));
            assert!(engine::object_has_type(state, self.land, CardType::Land));
            assert_eq!(
                engine::has_effective_keyword(state, self.land, self.keyword),
                keyword
            );
            assert_eq!(
                engine::effective_keywords(state, self.land, self.keyword).has(self.keyword),
                keyword
            );
        }
    }

    /// The land attacks, and its attack trigger waits with `target`.
    fn attack(&mut self, target: Target) {
        self.game.pass_both(); // Beginning of combat.
        self.game.pass_both(); // Declare attackers.
        self.game.act(Action::DeclareAttackers(vec![self.land]));
        self.game.act(Action::ChooseTarget(target));
        if matches!(self.game.decision, Decision::ChooseTargets { .. }) {
            self.game.act(Action::FinishEffectSelection);
        }
        assert_eq!(self.game.live.stack.len(), 1);
        let trigger = &self.game.live.stack[0];
        assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
        assert_eq!(trigger.source, self.land);
    }

    /// The opponent casts Tishana's Tidebinder. Its trigger can target the ability
    /// on top of the stack. It does so and counters it, or it targets nothing.
    fn tidebinder(&mut self, counters: bool) {
        let game = &mut self.game;
        let waiting = game.live.stack.last().unwrap().v4.stack_item_id;
        let others = game.live.stack.len() - 1;
        game.act(Action::Pass);
        game.float(self.player.opponent(), &[C, C, U]);
        game.act(Action::CastSpell(self.tidebinder));
        assert_eq!(pool(&game.live, self.player.opponent()), [0; 6]);
        game.pass_both();
        let target = Target::StackItem(waiting);
        assert!(matches!(&game.decision,
            Decision::ChooseTargets { legal_targets, can_finish: true, .. }
                if legal_targets.contains(&target)
        ));
        if counters {
            game.act(Action::ChooseTarget(target));
            game.pass_both();
            assert_eq!(game.live.stack.len(), others);
        } else {
            game.act(Action::FinishEffectSelection);
            while !game.live.stack.is_empty() {
                game.pass_both();
            }
        }
        let tidebinder = game.live.objects.get(self.tidebinder);
        assert_eq!(tidebinder.zone, Zone::Battlefield);
    }

    fn shoot_tidebinder(&mut self) {
        self.game.float(self.player, &[C, B]);
        self.game.act(Action::CastSpell(self.sheriff));
        self.game.target(self.sheriff, self.tidebinder);
        self.game.resolve_spell(self.sheriff);
        let tidebinder = self.game.live.objects.get(self.tidebinder);
        assert_eq!(tidebinder.zone, Zone::Graveyard);
    }

    /// All `blockers` block, and both players pass until combat damage.
    fn block(&mut self) {
        self.declare_blocks();
        self.game.pass_both();
    }

    fn declare_blocks(&mut self) {
        self.game.pass_both();
        assert!(matches!(
            self.game.decision,
            Decision::DeclareBlockers { player, .. } if player == self.player.opponent()
        ));
        let blocks = self.blockers.iter().map(|&id| (id, self.land)).collect();
        self.game.act(Action::DeclareBlockers(blocks));
    }

    fn check_zones(&self, land: Zone, blocker: Zone) {
        for state in [&self.game.live, &self.game.restored] {
            assert_eq!(state.objects.get(self.land).zone, land);
            assert_eq!(state.objects.get(self.blockers[0]).zone, blocker);
        }
    }
}

const LOWER_HALF: Action = Action::ChooseCombatDamageRange { upper_half: false };

/// Restless Reef attacks, and Tishana's Tidebinder counters its trigger. The
/// Tidebinder's effect is later than the animation, so the Reef has no deathtouch
/// (CR 613.1f, 613.7), and Gurmag Angler survives four damage. The rest of the
/// animation stays. If the Tidebinder dies before blocks, deathtouch is back.
#[test]
fn issue1840_tidebinder_takes_deathtouch_from_an_attacking_reef_while_it_remains() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        for shot in [false, true] {
            let mut scene = Scene::new(player, REEF, &["Gurmag Angler"]);
            let library = scene.game.live.players[opponent.index()].library.clone();
            scene.attack(Target::Player(opponent));
            scene.check(true);
            scene.tidebinder(true);
            scene.check(false);
            scene.game.colors(scene.land, &[U, B]);
            for state in [&scene.game.live, &scene.game.restored] {
                assert_eq!(state.players[opponent.index()].library, library);
                assert!(engine::effective_subtype_ids(state, scene.land)
                    .contains(&Subtype::Shark.stable_id()));
                assert_eq!(engine::effective_power(state, scene.land), 4);
                assert_eq!(engine::effective_toughness(state, scene.land), 4);
            }
            if shot {
                scene.shoot_tidebinder();
                scene.check(true);
            }

            scene.block();
            let angler = if shot {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            };
            scene.check_zones(Zone::Graveyard, angler);
            if !shot {
                let angler = scene.game.live.objects.get(scene.blockers[0]);
                assert_eq!(angler.damage, 4);
            }
        }
    }
}

/// The same for Restless Vinestalk's trample. Without it all five damage goes to
/// Llanowar Elves, and nobody is asked. In the other two games the attacker's
/// controller divides the damage and gives the Elves as little as possible: one, or
/// three if the attack trigger made them a 3/3.
#[test]
fn issue1840_tidebinder_takes_trample_from_an_attacking_vinestalk_while_it_remains() {
    for player in [PlayerId::P0, PlayerId::P1] {
        for (counters, shot, life) in [(true, false, 20), (true, true, 16), (false, false, 18)] {
            let mut scene = Scene::new(player, VINESTALK, &["Llanowar Elves"]);
            scene.attack(Target::Object(scene.blockers[0]));
            scene.tidebinder(counters);
            scene.check(!counters);
            if shot {
                scene.shoot_tidebinder();
                scene.check(true);
            }

            scene.block();
            let asked = matches!(
                scene.game.decision,
                Decision::ChooseCombatDamageRange { player: p, .. } if p == player
            );
            assert_eq!(asked, life != 20);
            while matches!(
                scene.game.decision,
                Decision::ChooseCombatDamageRange { .. }
            ) {
                scene.game.act(LOWER_HALF);
            }
            scene.check_zones(Zone::Battlefield, Zone::Graveyard);
            for state in [&scene.game.live, &scene.game.restored] {
                assert_eq!(state.players[player.opponent().index()].life, life);
            }
        }
    }
}

/// Soulstone Sanctuary is a creature when Tishana's Tidebinder counters its second
/// activation, so it loses vigilance. Its animation has no end, and neither has the
/// loss: it taps to attack on its controller's next turn. If the Tidebinder dies
/// first, it stays untapped.
#[test]
fn issue1840_tidebinder_takes_vigilance_from_a_sanctuary_on_later_turns_too() {
    for player in [PlayerId::P0, PlayerId::P1] {
        for shot in [false, true] {
            let mut scene = Scene::new(player, SANCTUARY, &[]);
            scene.game.activate(scene.land, 0, SANCTUARY.1, None);
            scene.tidebinder(true);
            scene.check(false);

            pass_to_main(&mut scene.game, player.opponent());
            pass_to_main(&mut scene.game, player);
            scene.check(false);
            if shot {
                scene.shoot_tidebinder();
                scene.check(true);
            }
            scene.game.pass_both(); // Beginning of combat.
            scene.game.pass_both(); // Declare attackers.
            let attack = Action::DeclareAttackers(vec![scene.land]);
            scene.game.act(attack);
            for state in [&scene.game.live, &scene.game.restored] {
                assert_eq!(state.engine.combat.attackers, [scene.land]);
                assert_eq!(state.objects.get(scene.land).tapped, !shot);
            }
        }
    }
}

/// Two more activations wait when Tishana's Tidebinder counters the upper one. The
/// lower one resolves later than the Tidebinder's effect, so it gives the keyword
/// again although the Tidebinder remains (CR 613.7).
#[test]
fn issue1840_an_activation_that_resolves_after_tidebinder_gives_the_keyword_again() {
    for player in [PlayerId::P0, PlayerId::P1] {
        for land in [REEF, VINESTALK, SANCTUARY] {
            let mut scene = Scene::new(player, land, &[]);
            for _ in 0..2 {
                scene.game.activate(scene.land, 0, land.1, None);
            }
            scene.tidebinder(true);
            scene.check(false);
            scene.game.pass_both();
            assert!(scene.game.live.stack.is_empty());
            scene.check(true);
        }
    }
}

/// Gurmag Angler and Llanowar Elves block the Reef that lost deathtouch. A game that
/// was saved while its damage was divided kept one as lethal for the Angler. That
/// matters only for trample, so the choice goes on as in a new save.
#[test]
fn issue1840_an_older_save_with_a_reefs_lethal_amount_plays_on() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut scene = Scene::new(player, REEF, &["Gurmag Angler", "Llanowar Elves"]);
        scene.attack(Target::Player(player.opponent()));
        scene.tidebinder(true);
        scene.block();

        let mut old = serde_json::to_value(&scene.game.live).unwrap();
        let damage = &mut old["engine"]["combat"]["foundations_v1"]["pending"]["creatures"][0];
        assert_eq!(damage["trample"], false);
        let lethal = &mut damage["recipients"][0]["lethal"];
        assert_eq!(*lethal, 5);
        *lethal = 1.into();
        let old: GameState = serde_json::from_value(old).unwrap();
        for mut loaded in [old, reload(&scene.game.live)] {
            for maximum in [4, 2, 1] {
                match next(&mut loaded) {
                    Decision::ChooseCombatDamageRange {
                        player: chooser,
                        recipient,
                        minimum,
                        maximum: most,
                        ..
                    } => {
                        assert_eq!(chooser, player);
                        assert_eq!(recipient, Target::Object(scene.blockers[0]));
                        assert_eq!((minimum, most), (0, maximum));
                    }
                    other => panic!("expected the Angler's damage, got {other:?}"),
                }
                engine::step(&mut loaded, LOWER_HALF).unwrap();
            }
            next(&mut loaded);
            assert_eq!(loaded.objects.get(scene.blockers[0]).damage, 0);
            let zones = [scene.blockers[0], scene.blockers[1], scene.land]
                .map(|id| loaded.objects.get(id).zone);
            assert_eq!(zones, [Zone::Battlefield, Zone::Graveyard, Zone::Graveyard]);
        }
    }
}

/// An older version still asked for the division of a Vinestalk that had lost trample.
/// The player isn't a recipient any more, so such a save stops at that question and
/// before an answer counts. This version never asks it. So the test takes the question
/// from a game in which the Tidebinder targeted nothing, and adds the lost abilities.
#[test]
fn issue1840_an_older_save_at_a_vinestalks_wrong_division_stops() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        let mut scene = Scene::new(player, VINESTALK, &["Llanowar Elves"]);
        scene.attack(Target::Object(scene.blockers[0]));
        scene.tidebinder(false);
        scene.block();
        let question = scene.game.decision.clone();
        assert!(matches!(
            question,
            Decision::ChooseCombatDamageRange { player: p, minimum: 3, maximum: 5, .. }
                if p == player
        ));
        assert_eq!(next(&mut reload(&scene.game.live)), question);

        let mut old = scene.game.live.clone();
        let timestamp = old.engine.next_effect_timestamp;
        old.engine.next_effect_timestamp += 1;
        let source = ObjectLinkV4 {
            object: scene.tidebinder,
            zone_change_count: old.objects.get(scene.tidebinder).zone_change_count,
        };
        old.objects
            .get_mut(scene.land)
            .v4
            .creature_upgrade
            .get_or_insert_with(Default::default)
            .suppressed_by
            .push(TidebinderSuppressionV1 { source, timestamp });

        check_stale_split(&old, opponent, scene.blockers[0]);
    }
}

/// The real counter leaves the Elves 1/1. Model the old Standard driver's
/// trample mistake only while it builds the split, then put the actual
/// Tidebinder effect back before saving or answering.
#[test]
fn issue1840_an_older_vinestalk_split_after_tidebinder_countered_the_trigger_stops() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut scene = Scene::new(player, VINESTALK, &["Llanowar Elves"]);
        let elves = scene.blockers[0];
        scene.attack(Target::Object(elves));
        scene.tidebinder(true);
        scene.declare_blocks();
        assert_eq!(engine::effective_toughness(&scene.game.live, elves), 1);
        let land = scene.land;
        let suppression = |state: &mut GameState| {
            state
                .objects
                .get_mut(land)
                .v4
                .creature_upgrade
                .as_mut()
                .unwrap()
                .suppressed_by
                .pop()
                .unwrap()
        };
        let effect = suppression(&mut scene.game.live);
        assert_eq!(effect.source.object, scene.tidebinder);
        assert_eq!(suppression(&mut scene.game.restored), effect);
        scene.game.pass_both();
        assert!(matches!(
            scene.game.decision,
            Decision::ChooseCombatDamageRange {
                player: p, recipient: Target::Object(target), minimum: 1, maximum: 5, ..
            } if p == player && target == elves
        ));
        let mut old = scene.game.live;
        old.objects
            .get_mut(land)
            .v4
            .creature_upgrade
            .as_mut()
            .unwrap()
            .suppressed_by
            .push(effect);
        check_stale_split(&old, player.opponent(), elves);
    }
}

fn check_stale_split(old: &GameState, opponent: PlayerId, blocker: ObjectId) {
    for mut loaded in [old.clone(), reload(old)] {
        let mut answered = loaded.clone();
        assert!(engine::step(&mut answered, LOWER_HALF).is_err());
        assert!(matches!(
            engine::advance_until_decision(&mut loaded),
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                ..
            }
        ));
        for state in [&answered, &loaded] {
            assert_eq!(state.players[opponent.index()].life, 20);
            let elves = state.objects.get(blocker);
            assert_eq!((elves.zone, elves.damage), (Zone::Battlefield, 0));
        }
    }
}
