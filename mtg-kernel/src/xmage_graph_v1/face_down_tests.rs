//! Issue #1724: the graph of a player who may not look at a face-down card
//! must not depend on which card it is.
//!
//! Each test plays the same game several times. Only one hidden card differs.
//! At each kept decision, a player who may not look has to get the same menu
//! and the same graph every time, with a face-down card in it. A player who
//! may look has to see the card.
//! Both seats are checked, live and after a reload, with and without names.
//! Attacks and blocks are asked in both combat styles. The paper run uses
//! `CombatDecisionsV1::Xmage`.

use super::*;
use crate::engine::CastMode;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::policy_surface_v5::CombatDecisionsV1;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

/// A decision of a play, kept to be encoded later.
struct Moment {
    what: &'static str,
    player: PlayerId,
    may_look: bool,
    /// Whether it asks for attackers or blockers.
    combat: bool,
    state: GameState,
}

struct Play {
    state: GameState,
    /// The card that differs between the plays.
    card: ObjectId,
    seen: Vec<Moment>,
}

impl Play {
    /// `active`'s first main phase, with twelve Forests in each library.
    fn new(active: PlayerId) -> Self {
        let mut state = ready_state_for(active);
        for _ in 0..12 {
            for player in SEATS {
                put(&mut state, player, "Forest", Zone::Library);
            }
        }
        Self {
            state,
            card: ObjectId(0),
            seen: Vec::new(),
        }
    }

    fn put(&mut self, owner: PlayerId, name: &str, zone: Zone) -> ObjectId {
        put(&mut self.state, owner, name, zone)
    }

    fn put_on_top(&mut self, owner: PlayerId, name: &str) -> ObjectId {
        let top = self.put(owner, name, Zone::Library);
        let library = &mut self.state.players[owner.index()].library;
        library.retain(|&card| card != top);
        library.insert(0, top);
        top
    }

    fn mana(&mut self, player: PlayerId, mana: &[(ManaColor, u8)]) {
        for &(color, amount) in mana {
            self.state.players[player.index()].mana_pool[color.pool_index()] += amount;
        }
    }

    fn next(&mut self) -> Decision {
        engine::advance_until_decision(&mut self.state)
    }

    fn act(&mut self, action: Action) {
        let shown = format!("{action:?}");
        engine::issue_and_step_for_test(&mut self.state, action)
            .unwrap_or_else(|error| panic!("{shown}: {error}"));
    }

    /// Passes and gives the plainest answers until `stop`.
    fn run(&mut self, stop: impl Fn(&GameState, &Decision) -> bool) {
        for _ in 0..400 {
            let decision = self.next();
            if stop(&self.state, &decision) {
                return;
            }
            let card = Target::Object(self.card);
            self.act(match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                // Manifest dread and hideaway: the card that differs.
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&card) =>
                {
                    Action::ChooseEffectTarget(card)
                }
                other => panic!("unexpected decision: {other:?}"),
            });
        }
        panic!("the play did not get there");
    }

    /// To `player`'s priority with an empty stack.
    fn settle(&mut self, player: PlayerId) {
        self.run(|state, decision| state.stack.is_empty() && has_priority(decision, player));
    }

    /// To the first main phase of `player`'s own next turn.
    fn reach_main_phase(&mut self, player: PlayerId) {
        assert_ne!(self.state.active_player, player);
        self.run(|state, decision| {
            state.active_player == player
                && state.step == Step::Main1
                && state.stack.is_empty()
                && has_priority(decision, player)
        });
    }

    fn aim(&mut self, target: Target) {
        match self.next() {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
            }
            other => panic!("expected a target choice: {other:?}"),
        }
        self.act(Action::ChooseTarget(target));
    }

    /// Keeps the open decision, which has to be `player`'s.
    fn look(&mut self, what: &'static str, player: PlayerId, may_look: bool) {
        let decision = self.next();
        let combat = matches!(
            decision,
            Decision::DeclareAttackers { .. } | Decision::DeclareBlockers { .. }
        );
        let decider =
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(decision)).actor(&self.state);
        assert_eq!(decider, Some(player), "{what}");
        let looks = match self.state.objects.get(self.card).v4.face_down_v1 {
            Some(face) => face.lookers & (1 << player.index()) != 0,
            None => true,
        };
        assert_eq!(looks, may_look, "{what}: who may look");
        self.seen.push(Moment {
            what,
            player,
            may_look,
            combat,
            state: self.state.clone(),
        });
    }

    /// The player with priority, then the other one after a pass.
    fn look_both(&mut self, what: &'static str, first: (PlayerId, bool), second: bool) {
        self.look(what, first.0, first.1);
        self.act(Action::Pass);
        self.look(what, first.0.opponent(), second);
    }
}

fn has_priority(decision: &Decision, wanted: PlayerId) -> bool {
    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == wanted)
}

/// The player's menu, and the graph with its candidates in the same order.
fn view(
    moment: &Moment,
    style: CombatDecisionsV1,
    reload: bool,
    debug: bool,
) -> (Vec<String>, Option<XmageGraphV1>) {
    let mut state = if reload {
        serde_json::from_slice(&serde_json::to_vec(&moment.state).unwrap()).unwrap()
    } else {
        moment.state.clone()
    };
    let mut surface = PolicySurfaceV5::new();
    surface.set_combat_decisions_v1(style).unwrap();
    let decision = match engine::advance_until_decision(&mut state) {
        // Attacks and blocks are asked creature by creature.
        Decision::DeclareAttackers { .. } | Decision::DeclareBlockers { .. } => {
            surface.next_decision(&mut state).unwrap()
        }
        other => PolicyDecisionV5::Surface(SurfaceDecision::Decision(other)),
    };
    let what = moment.what;
    assert_eq!(decision.actor(&state), Some(moment.player), "{what}");
    let candidates = crate::rl::core_policy_action_candidates_v5(&decision, &state)
        .unwrap_or_else(|error| panic!("{what}: {error:?}"));
    let menu = candidates
        .iter()
        .map(|candidate| format!("{:?}", candidate.semantic))
        .collect();
    let graph = encode_decision_v1(
        &state,
        &surface,
        moment.player,
        &decision,
        &candidates,
        debug,
    );
    (menu, graph)
}

/// The names of the parts in which two graphs differ.
fn differences(left: &XmageGraphV1, right: &XmageGraphV1) -> Vec<&'static str> {
    let mut parts = vec![
        ("ids", left.ids == right.ids),
        ("values", left.values == right.values),
        ("edge children", left.edge_child == right.edge_child),
        ("edge parents", left.edge_parent == right.edge_parent),
        ("edge labels", left.edge_label == right.edge_label),
        ("decision type", left.decision_type == right.decision_type),
        ("candidates", left.candidates == right.candidates),
    ];
    match (&left.debug, &right.debug) {
        (Some(left), Some(right)) => parts.extend([
            ("node names", left.node_names == right.node_names),
            ("edge label names", left.edge_labels == right.edge_labels),
            ("action names", left.actions == right.actions),
        ]),
        (None, None) => {}
        _ => parts.push(("names on or off", false)),
    }
    parts
        .into_iter()
        .filter_map(|(part, same)| (!same).then_some(part))
        .collect()
}

/// Plays the game once for each of `cards` and compares the first play with
/// every other one. Reports all differences together.
fn check(cards: &[&str], play: impl Fn(PlayerId, &str) -> Play) {
    let mut wrong = Vec::new();
    for blind in SEATS {
        let plays: Vec<Play> = cards.iter().map(|card| play(blind, card)).collect();
        for (card, other) in cards.iter().zip(&plays).skip(1) {
            assert!(!other.seen.is_empty());
            assert_eq!(plays[0].seen.len(), other.seen.len());
            for (first, second) in plays[0].seen.iter().zip(&other.seen) {
                assert_eq!(
                    (first.what, first.player, first.may_look),
                    (second.what, second.player, second.may_look)
                );
                let styles: &[CombatDecisionsV1] = if first.combat {
                    &[CombatDecisionsV1::Legacy, CombatDecisionsV1::Xmage]
                } else {
                    &[CombatDecisionsV1::Legacy]
                };
                for (&style, reload, debug) in styles.iter().flat_map(|style| {
                    [(false, false), (false, true), (true, false), (true, true)]
                        .map(|(reload, debug)| (style, reload, debug))
                }) {
                    let place = format!(
                        "{}, {:?}, may look: {}, {} or {card}, {style:?}, reload: {reload}, names: {debug}",
                        first.what, first.player, first.may_look, cards[0]
                    );
                    let (left_menu, left) = view(first, style, reload, debug);
                    let (right_menu, right) = view(second, style, reload, debug);
                    let (Some(left), Some(right)) = (left, right) else {
                        wrong.push(format!("{place}: no graph"));
                        continue;
                    };
                    for (menu, graph) in [(&left_menu, &left), (&right_menu, &right)] {
                        if graph.debug.is_some() != debug {
                            wrong.push(format!("{place}: wrong debug mode"));
                        }
                        if menu.len() != graph.candidates.len() {
                            wrong.push(format!("{place}: the graph has other actions"));
                        }
                        let named = graph.debug.as_ref().map(|names| &names.actions);
                        if named.is_some_and(|actions| actions != menu) {
                            wrong.push(format!("{place}: the actions have another order"));
                        }
                    }
                    let parts = differences(&left, &right);
                    if !first.may_look {
                        if left_menu != right_menu {
                            wrong.push(format!("{place}: the menu differs"));
                        }
                        if !parts.is_empty() {
                            wrong.push(format!("{place}: {parts:?} differ"));
                        }
                        let seen = left.debug.as_ref().is_none_or(|names| {
                            names.node_names.iter().any(|n| n.contains("Face-down"))
                        });
                        if !seen {
                            wrong.push(format!("{place}: no face-down card is shown"));
                        }
                        continue;
                    }
                    if parts.is_empty() {
                        wrong.push(format!("{place}: the graphs are the same"));
                    }
                    for (name, graph) in [(&cards[0], &left), (card, &right)] {
                        let named = graph
                            .debug
                            .as_ref()
                            .is_none_or(|names| names.node_names.iter().any(|n| n.contains(*name)));
                        if !named {
                            wrong.push(format!("{place}: {name} is not named"));
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// At `blind`'s upkeep the opponent's Abhorrent Oculus manifests the top card
/// of the opponent's library. Stops in `blind`'s first main phase.
fn manifested(blind: PlayerId, card: &str) -> Play {
    let looker = blind.opponent();
    let mut play = Play::new(looker);
    play.put(looker, "Abhorrent Oculus", Zone::Battlefield);
    play.card = play.put_on_top(looker, card);
    play.reach_main_phase(blind);
    let live = play.state.objects.get(play.card);
    assert_eq!(live.zone, Zone::Battlefield);
    assert!(live.v4.face_down_v1.is_some());
    play
}

/// `blind`'s opponent casts a creature with morph face down and has priority
/// with the spell on the stack.
fn morph_spell(blind: PlayerId, card: &str) -> Play {
    let looker = blind.opponent();
    let mut play = Play::new(looker);
    play.card = play.put(looker, card, Zone::Hand);
    play.mana(looker, &[(ManaColor::C, 3)]);
    play.act(Action::CastSpell(play.card));
    play.run(|state, decision| !state.stack.is_empty() && has_priority(decision, looker));
    let live = play.state.objects.get(play.card);
    assert_eq!(live.zone, Zone::Stack);
    assert!(live.v4.face_down_v1.is_some());
    play
}

#[test]
fn issue1724_a_manifested_creature_looks_the_same_to_the_opponent() {
    let cards = [
        "Island",
        "Lotus Petal",
        "Lightning Bolt",
        "Masked Vandal",
        "Exalted Angel",
    ];
    check(&cards, |blind, card| {
        let mut play = manifested(blind, card);
        play.look_both("a manifested creature", (blind, false), true);
        play
    });
}

#[test]
fn issue1724_a_morph_spell_and_its_creature_look_the_same_to_the_opponent() {
    let cards = [
        "Exalted Angel",
        "Birchlore Rangers",
        "Bane of the Living",
        "Nantuko Vigilante",
    ];
    check(&cards, |blind, card| {
        let looker = blind.opponent();
        let mut play = morph_spell(blind, card);
        play.look_both("a morph spell", (looker, true), false);
        play.settle(looker);
        assert_eq!(
            play.state.objects.get(play.card).zone,
            Zone::Battlefield,
            "{card}"
        );
        play.look_both("a morph creature", (looker, true), false);
        play
    });
}

/// An ability or a target can refer to an object that is gone. The creature is
/// hidden as itself and as the spell that it was, but not as an earlier
/// permanent with the same card, which was revealed when it left (708.9).
#[test]
fn issue1724_an_earlier_permanent_of_a_hidden_card_keeps_its_name() {
    for blind in SEATS {
        let looker = blind.opponent();
        let mut play = morph_spell(blind, "Exalted Angel");
        play.settle(looker);
        let count = play.state.objects.get(play.card).zone_change_count;
        for (viewer, zone, count, hidden) in [
            (blind, Zone::Battlefield, count, true),
            (blind, Zone::Stack, count - 1, true),
            (blind, Zone::Battlefield, count - 1, false),
            (looker, Zone::Battlefield, count, false),
            (looker, Zone::Stack, count - 1, false),
        ] {
            assert_eq!(
                hidden_name_at(&play.state, viewer, play.card, zone, count),
                hidden.then_some("Face-down creature"),
                "{viewer:?}, {zone:?}, {count}"
            );
        }
    }
}

#[test]
fn issue1724_countering_a_morph_spell_does_not_name_it() {
    check(&["Exalted Angel", "Birchlore Rangers"], |blind, card| {
        let mut play = morph_spell(blind, card);
        let counterspell = play.put(blind, "Counterspell", Zone::Hand);
        play.mana(blind, &[(ManaColor::U, 2)]);
        play.act(Action::Pass);
        play.act(Action::CastSpell(counterspell));
        play.look("choosing a spell to counter", blind, false);
        let Decision::ChooseTargets { legal_targets, .. } = play.next() else {
            panic!("expected Counterspell's target");
        };
        let [target] = legal_targets[..] else {
            panic!("only the morph spell is on the stack: {legal_targets:?}");
        };
        play.aim(target);
        play.look_both("Counterspell on the stack", (blind, false), true);
        play
    });
}

#[test]
fn issue1724_burning_a_manifested_creature_does_not_name_it() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let mut play = manifested(blind, card);
        let firebolt = play.put(blind, "Firebolt", Zone::Hand);
        play.mana(blind, &[(ManaColor::R, 1)]);
        play.act(Action::CastSpell(firebolt));
        play.look("choosing a creature to burn", blind, false);
        play.aim(Target::Object(play.card));
        play.look_both("Firebolt on the stack", (blind, false), true);
        play
    });
}

/// Sheltered by Ghosts gives the manifested creature ward {2}.
#[test]
fn issue1724_paying_for_ward_does_not_name_the_face_down_creature() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = manifested(blind, card);
        let collar = play.put(blind, "Basilisk Collar", Zone::Battlefield);
        play.reach_main_phase(looker);
        let aura = play.put(looker, "Sheltered by Ghosts", Zone::Hand);
        play.mana(looker, &[(ManaColor::W, 1), (ManaColor::C, 1)]);
        play.act(Action::CastSpell(aura));
        play.aim(Target::Object(play.card));
        // The Aura's own exile ability needs a target.
        play.run(|_, decision| matches!(decision, Decision::ChooseTargets { .. }));
        play.aim(Target::Object(collar));
        play.settle(looker);
        assert_eq!(play.state.objects.get(aura).zone, Zone::Battlefield);
        play.look_both("a creature with ward", (looker, true), false);

        let bolt = play.put(blind, "Lightning Bolt", Zone::Hand);
        play.mana(blind, &[(ManaColor::R, 1), (ManaColor::C, 2)]);
        play.act(Action::CastSpell(bolt));
        play.aim(Target::Object(play.card));
        play.run(|_, decision| has_priority(decision, blind));
        assert_eq!(play.state.stack.len(), 2, "the Bolt and ward");
        play.look("ward on the stack", blind, false);
        play.run(|_, decision| !matches!(decision, Decision::CastSpellOrPass { .. }));
        play.look("paying for ward", blind, false);
        play
    });
}

/// Viridian Longbow's ability stands after the printed ones: index 0 on an
/// Island, 1 on a Mogg Fanatic. Only a player who may look gets the index.
#[test]
fn issue1724_a_granted_ability_does_not_count_the_hidden_cards_own() {
    check(&["Island", "Mogg Fanatic"], |blind, card| {
        let looker = blind.opponent();
        let mut play = manifested(blind, card);
        let bow = play.put(looker, "Viridian Longbow", Zone::Battlefield);
        play.reach_main_phase(looker);
        play.mana(looker, &[(ManaColor::C, 3)]);
        play.act(Action::ActivateAbility(bow, 0));
        play.aim(Target::Object(play.card));
        play.settle(looker);
        let index = u8::from(card == "Mogg Fanatic");
        let Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } = play.next()
        else {
            panic!("expected priority");
        };
        assert!(
            activatable_abilities.contains(&(play.card, index)),
            "{activatable_abilities:?}"
        );
        play.act(Action::ActivateAbility(play.card, index));
        play.look("aiming the granted ability", looker, true);
        play.aim(Target::Player(blind));
        play.look_both("the granted ability on the stack", (looker, true), false);
        let item = play.state.stack.last().unwrap();
        assert_eq!(
            stack_rule_sub(&play.state, looker, item),
            format!("{card}#activated{index}")
        );
        play
    });
}

/// Use both Cauldron triggers on the manifest, even though Oculus is also legal.
fn lend_to_manifest(play: &mut Play, cauldron: ObjectId, name: &str) -> ObjectId {
    let host = play.card;
    let before = play.state.objects.get(host).counters.plus1_plus1;
    let owner = play.state.objects.get(host).controller.opponent();
    let donor = play.put(owner, name, Zone::Graveyard);
    play.act(Action::ActivateAbility(cauldron, 0));
    play.aim(Target::Object(donor));
    play.run(|_, decision| {
        matches!(
            decision,
            Decision::ChooseTargets { .. } | Decision::ChooseEffectTargets { .. }
        )
    });
    let target = Target::Object(host);
    match play.next() {
        Decision::ChooseTargets { .. } => play.aim(target),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&target));
            play.act(Action::ChooseEffectTarget(target));
        }
        _ => unreachable!(),
    }
    play.settle(play.state.active_player);
    assert_eq!(play.state.objects.get(donor).zone, Zone::Exile);
    assert_eq!(
        play.state.objects.get(host).counters.plus1_plus1,
        before + 1
    );
    donor
}

/// Figure's first ability makes a Scout. Kellan's turns that Scout into
/// a Human. Remove the Cauldron so its other grants cannot mask a bad key.
fn make_blue_human(play: &mut Play, actor: PlayerId) {
    use crate::standard_cards_v1::cauldron_granted_abilities;
    use ManaColor::{C, G, R, U, W};

    let host = play.card;
    let cauldron = play.put(actor, "Agatha's Soul Cauldron", Zone::Battlefield);
    let figure = lend_to_manifest(play, cauldron, "Figure of Fable");
    play.reach_main_phase(actor);
    let kellan = lend_to_manifest(play, cauldron, "Kellan, Planar Trailblazer");
    for (donor, color, generic, kind) in [
        (figure, G, 0, Subtype::Scout),
        (kellan, R, 1, Subtype::Human),
    ] {
        play.mana(actor, &[(color, 1), (C, generic)]);
        let Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } = play.next()
        else {
            panic!("expected priority");
        };
        let (slot, _, _, _) = cauldron_granted_abilities(&play.state, host)
            .into_iter()
            .find(|(slot, source, local, _)| {
                *source == donor && *local == 0 && activatable_abilities.contains(&(host, *slot))
            })
            .expect("the first borrowed ability is offered");
        play.act(Action::ActivateAbility(host, slot));
        assert!(has_priority(&play.next(), actor));
        assert_eq!(play.state.stack.len(), 1);
        let grant = play.state.stack[0].v4.cauldron_grant.0.unwrap();
        assert_eq!((grant.donor.source, grant.local_index), (donor, 0));
        play.settle(actor);
        assert!(engine::has_effective_subtype(&play.state, host, kind));
    }
    let disenchant = play.put(actor, "Disenchant", Zone::Hand);
    play.mana(actor, &[(W, 1), (C, 1)]);
    play.act(Action::CastSpell(disenchant));
    play.aim(Target::Object(cauldron));
    play.settle(actor);
    assert_eq!(play.state.objects.get(cauldron).zone, Zone::Graveyard);
    assert!(cauldron_granted_abilities(&play.state, host).is_empty());

    let painter = play.put(actor, "Painter's Servant", Zone::Hand);
    play.mana(actor, &[(C, 2)]);
    play.act(Action::CastSpell(painter));
    play.run(|_, decision| matches!(decision, Decision::ChooseEffectOption { .. }));
    play.act(Action::ChooseEffectOption(1));
    play.settle(actor);
    assert_eq!(play.state.objects.get(painter).v4.chosen_color, Some(U));
}

fn check_blue_tap(play: &mut Play, actor: PlayerId, incarnation: u32) {
    use crate::event::CommittedEvent;
    use ManaColor::U;

    let host = play.card;
    let decision = PolicyDecisionV5::Surface(SurfaceDecision::Decision(play.next()));
    let state = &play.state;
    assert_eq!(decision.actor(state), Some(actor));
    let live = state.objects.get(host);
    assert_eq!(live.zone_change_count, incarnation);
    assert!(!live.tapped && live.v4.face_down_v1.is_some());
    assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
    let (choices, replaced) = engine::mana_activation_choices_v1(actor, host, state);
    assert_eq!(choices, [U]);
    assert!(replaced.is_empty());
    assert_eq!(
        engine::mana_action_ability_v1(state, host, U),
        Some((U, true))
    );

    let rows = crate::rl::core_policy_action_candidates_v5(&decision, state).unwrap();
    let mut taps = rows.iter().filter(|row| {
        matches!(
            &row.semantic,
            ActionSemanticV1::ActivateManaAbility { source, .. } if source.arena_id == host.0
        )
    });
    let row = taps.next().expect("Katilda's tap");
    assert!(taps.next().is_none());
    assert!(matches!(
        &row.policy_action,
        PolicyActionV5::Surface(SurfaceAction::Action(Action::ActivateManaAbility(id)))
            if *id == host
    ));
    assert!(matches!(
        &row.semantic,
        ActionSemanticV1::ActivateManaAbility {
            source,
            mana_choice: Some(U),
            cost_target: None,
            ..
        } if source.zone_change_count == incarnation && source.card_db_id != live.card_def
    ));
    // A missing graph alone could mean some other row failed.
    assert!(matches!(
        candidate(state, DecisionTypeV1::Priority, row),
        CandKey::Invalid
    ));
    let surface = PolicySurfaceV5::new();
    for debug in [false, true] {
        assert!(encode_decision_v1(state, &surface, actor, &decision, &rows, debug).is_none());
    }

    let start = state.engine.event_history.len();
    play.act(Action::ActivateManaAbility(host));
    let live = play.state.objects.get(host);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(live.zone_change_count, incarnation);
    assert!(live.tapped && live.v4.face_down_v1.is_some());
    let mut pool = [0; 6];
    pool[U.pool_index()] = 1;
    assert_eq!(play.state.players[actor.index()].mana_pool, pool);
    let events = play.state.engine.event_history.range_v2(start..);
    let mana: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::Tap { .. } | CommittedEvent::ManaAdded { .. }
            )
        })
        .cloned()
        .collect();
    assert_eq!(
        mana,
        [
            CommittedEvent::Tap { object: host },
            CommittedEvent::ManaAdded {
                player: actor,
                colors: vec![U],
            },
        ]
    );
}

#[test]
fn issue1724_a_creature_type_change_keeps_the_manifested_land_type_hidden() {
    check(&["Island", "Forest"], |blind, card| {
        let actor = blind.opponent();
        let mut play = manifested(blind, card);
        play.act(Action::Pass);
        make_blue_human(&mut play, actor);
        play.look_both("after changing creature types", (actor, true), false);

        // Just dropping all subtypes would make the two graphs equal too.
        let moment = play.seen.last().unwrap();
        for reload in [false, true] {
            let (_, graph) = view(moment, CombatDecisionsV1::Legacy, reload, true);
            let graph = graph.expect("opponent's graph");
            let names = &graph.debug.as_ref().unwrap().node_names;
            let edges = || graph.edge_parent.iter().zip(&graph.edge_child);
            let manifest = edges()
                .find(|&(&parent, &child)| {
                    names[parent as usize] == "PERMANENT"
                        && names[child as usize].starts_with("Face-down ")
                })
                .map(|(&parent, _)| parent)
                .expect("the manifested permanent");
            let has = |kind: &str| {
                edges().any(|(&parent, &child)| parent == manifest && names[child as usize] == kind)
            };
            assert!(has("HUMAN") && has("FAERIE") && has("DETECTIVE"));
            assert!(!has("ISLAND") && !has("FOREST"));
        }
        play
    });
}

#[test]
fn issue1724_a_granted_tap_on_a_manifest_does_not_name_its_printed_ability() {
    check(&["Lotus Petal", "Sol Ring"], |blind, card| {
        let actor = blind.opponent();
        let mut play = manifested(blind, card);
        let incarnation = play.state.objects.get(play.card).zone_change_count;
        play.look_both("the manifest", (blind, false), true);
        make_blue_human(&mut play, actor);

        let before = play.state.clone();
        play.look_both("before Katilda", (actor, true), false);
        play.state = before;
        let katilda = play.put(actor, "Katilda, Dawnhart Prime", Zone::Battlefield);
        play.state.objects.get_mut(katilda).tapped = true;
        let granted = play.state.clone();
        play.act(Action::Pass);
        play.look("while Katilda grants a tap", blind, false);

        let saved = serde_json::to_vec(&granted).unwrap();
        let restored = serde_json::from_slice(&saved).unwrap();
        for (what, state) in [
            ("after tapping", granted),
            ("after reloading and tapping", restored),
        ] {
            play.state = state;
            check_blue_tap(&mut play, actor, incarnation);
            play.look_both(what, (actor, true), false);
        }
        play
    });
}

#[test]
fn issue1724_an_attacking_manifested_creature_looks_the_same_to_the_opponent() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = manifested(blind, card);
        let elves = play.put(blind, "Llanowar Elves", Zone::Battlefield);
        play.run(|state, decision| {
            state.active_player == looker && matches!(decision, Decision::DeclareAttackers { .. })
        });
        play.look("choosing attackers", looker, true);
        play.act(Action::DeclareAttackers(vec![play.card]));
        play.run(|_, decision| has_priority(decision, blind));
        play.look("attacked", blind, false);
        play.run(|_, decision| matches!(decision, Decision::DeclareBlockers { .. }));
        play.look("choosing blockers", blind, false);
        play.act(Action::DeclareBlockers(vec![(elves, play.card)]));
        play.run(|_, decision| has_priority(decision, blind));
        play.look("blocking the creature", blind, false);
        play
    });
}

#[test]
fn issue1724_a_blocking_manifested_creature_looks_the_same_to_the_opponent() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = manifested(blind, card);
        let elves = play.put(blind, "Llanowar Elves", Zone::Battlefield);
        play.run(|_, decision| matches!(decision, Decision::DeclareAttackers { .. }));
        play.look("choosing attackers beside the creature", blind, false);
        play.act(Action::DeclareAttackers(vec![elves]));
        play.run(|_, decision| matches!(decision, Decision::DeclareBlockers { .. }));
        play.look("choosing blockers", looker, true);
        play.act(Action::DeclareBlockers(vec![(play.card, elves)]));
        play.run(|_, decision| has_priority(decision, blind));
        play.look("blocked by the creature", blind, false);
        play
    });
}

#[test]
fn issue1724_a_hand_exiled_by_memory_jar_looks_the_same_to_the_opponent() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = Play::new(looker);
        let jar = play.put(looker, "Memory Jar", Zone::Battlefield);
        play.card = play.put(looker, card, Zone::Hand);
        play.put(blind, "Swamp", Zone::Hand);
        play.act(Action::ActivateAbility(jar, 0));
        play.settle(looker);
        assert_eq!(play.state.objects.get(play.card).zone, Zone::Exile);
        play.look_both("Memory Jar's exile", (looker, true), false);
        play
    });
}

#[test]
fn issue1724_a_card_exiled_by_headliner_scarlett_looks_the_same_to_the_opponent() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = Play::new(blind);
        play.put(looker, "Headliner Scarlett", Zone::Battlefield);
        play.card = play.put_on_top(looker, card);
        play.reach_main_phase(looker);
        assert_eq!(play.state.objects.get(play.card).zone, Zone::Exile);
        play.look_both("Headliner Scarlett's exile", (looker, true), false);
        play
    });
}

/// The opponent hides a card with Shelldock Isle. Then Dack Fayden takes the
/// Isle, which Liquimetal Coating made an artifact, and both may look.
#[test]
fn issue1724_a_card_hidden_by_shelldock_isle_is_shown_only_with_the_isle() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = Play::new(looker);
        let isle = play.put(looker, "Shelldock Isle", Zone::Hand);
        let coating = play.put(blind, "Liquimetal Coating", Zone::Battlefield);
        let dack = play.put(blind, "Dack Fayden", Zone::Hand);
        play.card = play.put_on_top(looker, card);
        play.act(Action::PlayLand(isle));
        play.settle(looker);
        assert_eq!(play.state.objects.get(play.card).zone, Zone::Exile);
        play.look_both("Shelldock Isle's exile", (looker, true), false);

        play.reach_main_phase(blind);
        play.mana(
            blind,
            &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
        );
        play.act(Action::CastSpell(dack));
        play.settle(blind);
        play.act(Action::ActivateAbility(coating, 0));
        play.aim(Target::Object(isle));
        play.settle(blind);
        play.act(Action::ActivateAbility(dack, 1));
        play.aim(Target::Object(isle));
        play.settle(blind);
        assert_eq!(play.state.objects.get(isle).controller, blind);
        play.look_both("the Isle after it was taken", (blind, true), true);
        play
    });
}

#[test]
fn issue1724_a_foretold_card_looks_the_same_to_the_opponent() {
    let cards = ["Behold the Multiverse", "Delayed Blast Fireball"];
    check(&cards, |blind, card| {
        let looker = blind.opponent();
        let mut play = Play::new(looker);
        play.card = play.put(looker, card, Zone::Hand);
        play.mana(looker, &[(ManaColor::C, 2)]);
        play.act(Action::ActivateAbility(play.card, 0));
        play.settle(looker);
        assert_eq!(play.state.objects.get(play.card).zone, Zone::Exile);
        play.look_both("a foretold card", (looker, true), false);
        play
    });
}

/// Here the owner is the player who may not look. The full run finds this
/// test by `popular_`.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1724_popular_a_card_taken_by_outrageous_robbery_looks_the_same_to_its_owner() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let looker = blind.opponent();
        let mut play = Play::new(looker);
        let robbery = play.put(looker, "Outrageous Robbery", Zone::Hand);
        play.card = play.put_on_top(blind, card);
        play.mana(looker, &[(ManaColor::B, 2), (ManaColor::C, 1)]);
        play.act(Action::CastSpell(robbery));
        loop {
            match play.next() {
                Decision::ChooseTargets { .. } => play.aim(Target::Player(blind)),
                Decision::ChooseEffectOption { .. }
                | Decision::ChooseFullRangeCastXValueV59 { .. } => {
                    play.act(Action::ChooseEffectOption(1));
                }
                _ => break,
            }
        }
        play.settle(looker);
        assert_eq!(play.state.objects.get(play.card).zone, Zone::Exile);
        play.look_both("Outrageous Robbery's exile", (looker, true), false);
        play
    });
}

#[test]
fn issue1724_a_creature_turned_face_up_is_named_for_both_players() {
    check(&["Exalted Angel", "Birchlore Rangers"], |blind, card| {
        let looker = blind.opponent();
        let mut play = morph_spell(blind, card);
        play.settle(looker);
        // Enough for either morph cost.
        play.mana(
            looker,
            &[(ManaColor::W, 2), (ManaColor::G, 1), (ManaColor::C, 2)],
        );
        play.act(Action::ActivateAbility(play.card, 255));
        play.settle(looker);
        let live = play.state.objects.get(play.card);
        assert!(live.v4.face_down_v1.is_none());
        play.look_both("a creature turned face up", (looker, true), true);
        play
    });
}

#[test]
fn issue1724_a_face_down_creature_that_dies_is_named_for_both_players() {
    check(&["Island", "Lotus Petal"], |blind, card| {
        let mut play = manifested(blind, card);
        let firebolt = play.put(blind, "Firebolt", Zone::Hand);
        play.mana(blind, &[(ManaColor::R, 1)]);
        play.act(Action::CastSpell(firebolt));
        play.aim(Target::Object(play.card));
        play.settle(blind);
        let live = play.state.objects.get(play.card);
        assert_eq!(live.zone, Zone::Graveyard);
        play.look_both("the creature's card in the graveyard", (blind, true), true);
        play
    });
}

/// A face-up copy of a face-down creature has no name (CR 707.2, 708.2a): as a
/// permanent, as the target that a spell has lost, and as the source of an
/// ability that waits after the copy has left (CR 113.7a). The player who may
/// look at the original sees its card, so for that player nothing is left that
/// the graph could call a face-down creature.
#[test]
fn issue1676_a_face_up_copy_of_a_face_down_creature_has_no_name() {
    for blind in SEATS {
        let looker = blind.opponent();
        let mut play = manifested(blind, "Island");
        let image = play.put(blind, "Phantasmal Image", Zone::Hand);
        play.mana(blind, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        play.act(Action::CastSpell(image));
        play.run(|_, decision| {
            matches!(decision, Decision::ChooseEffectOption { source, .. } if *source == image)
        });
        // Option 0 copies nothing. The others are the creatures, P0's first.
        let option = SEATS
            .iter()
            .flat_map(|seat| &play.state.players[seat.index()].battlefield)
            .filter(|&&id| {
                id != image && engine::object_has_type(&play.state, id, CardType::Creature)
            })
            .position(|&id| id == play.card)
            .unwrap();
        play.act(Action::ChooseEffectOption(
            u16::try_from(option + 1).unwrap(),
        ));
        play.settle(looker);
        assert!(crate::copy_entry_v1::is_face_up_form(&play.state, image));
        play.look("a face-up copy", looker, true);

        // Each spell makes the copy trigger. The later trigger resolves first
        // and sacrifices the copy. Then both spells and the other trigger wait.
        let swords = [(); 2].map(|()| play.put(looker, "Swords to Plowshares", Zone::Hand));
        play.mana(looker, &[(ManaColor::W, 2)]);
        for spell in swords {
            play.act(Action::CastSpell(spell));
            play.aim(Target::Object(image));
            assert!(has_priority(&play.next(), looker));
        }
        play.run(|state, decision| {
            state.objects.get(image).zone == Zone::Graveyard && has_priority(decision, looker)
        });
        let stack = &play.state.stack;
        let sources: Vec<_> = stack.iter().map(|item| item.source).collect();
        assert_eq!(sources, [swords[0], image, swords[1]]);
        for viewer in SEATS {
            assert_eq!(seen_source_name(&play.state, viewer, &stack[1]), "");
            assert_eq!(stack_rule_sub(&play.state, viewer, &stack[1]), "#triggered");
        }
        play.look("the copy is gone", looker, true);

        for moment in &play.seen {
            for reload in [false, true] {
                let (_, graph) = view(moment, CombatDecisionsV1::Legacy, reload, true);
                let names = graph.unwrap().debug.unwrap().node_names;
                let wrong: Vec<_> = names.iter().filter(|n| n.contains("Face-down")).collect();
                let place = format!("{}, {looker:?}, reload: {reload}", moment.what);
                assert!(wrong.is_empty(), "{place}: {wrong:?}");
                assert!(names.iter().any(|name| name.is_empty()), "{place}");
                let waits = names.iter().any(|name| name == "#triggered");
                assert_eq!(waits, !moment.state.stack.is_empty(), "{place}");
            }
        }
    }
}
