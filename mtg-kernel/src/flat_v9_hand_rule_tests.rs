//! A game that keeps hands by name (issue 1400), beside the same moments of a
//! game that keeps them card by card.
//!
//! By name, the observer knows that the opponent holds a card of some name,
//! never which copy. So each place that shows a card from the opponent's hand
//! (a stack entry, the effect in progress, a paid cost) has a row of its own
//! and names no known hand card. The export names the rule, so that the Python
//! reference does the same. Real engine play leads to each moment, for both
//! seats, and all of them join the Python export.

use super::*;
use crate::engine::CastMode;
use crate::flat_policy_v2::FlatObjectGroupV2;

/// One moment. The observer decides, after the opponent has used a card from
/// the hand.
struct MomentV1 {
    /// Its name in the export's labels.
    name: &'static str,
    /// The observer, and whether the game keeps hands by name.
    play: fn(PlayerId, bool) -> RunV1,
    /// How many places show a card from the opponent's hand.
    places: usize,
    /// Whether the rule card by card gives such a place a known card's row.
    linked: bool,
}

const MOMENTS_V1: [MomentV1; 14] = [
    // The attacker that a Ninjutsu returned is a paid cost in the hand.
    MomentV1 {
        name: "ninjutsu-seen",
        play: |observer, by_name| ninjutsu_v1(observer, by_name, true, 1),
        places: 2,
        linked: true,
    },
    MomentV1 {
        name: "ninjutsu-unseen",
        play: |observer, by_name| ninjutsu_v1(observer, by_name, false, 1),
        places: 2,
        linked: true,
    },
    MomentV1 {
        name: "ninjutsu-twice",
        play: |observer, by_name| ninjutsu_v1(observer, by_name, true, 2),
        places: 4,
        linked: true,
    },
    MomentV1 {
        name: "channel",
        play: |observer, by_name| channel_v1(observer, by_name, false).0,
        places: 1,
        linked: false,
    },
    // The ability stays on the stack while it resolves: a stack entry and the
    // effect in progress.
    MomentV1 {
        name: "channel-choice",
        play: channel_choice_v1,
        places: 2,
        linked: false,
    },
    MomentV1 {
        name: "channel-target-menu",
        play: |observer, by_name| channel_targeted_v1(observer, by_name, false),
        places: 1,
        linked: false,
    },
    MomentV1 {
        name: "channel-targeted",
        play: |observer, by_name| channel_targeted_v1(observer, by_name, true),
        places: 1,
        linked: false,
    },
    MomentV1 {
        name: "ward-mana",
        play: |observer, by_name| ward_v1(observer, by_name, "Kappa Cannoneer"),
        places: 1,
        linked: false,
    },
    MomentV1 {
        name: "ward-life",
        play: |observer, by_name| ward_v1(observer, by_name, "Sedgemoor Witch"),
        places: 1,
        linked: false,
    },
    MomentV1 {
        name: "landcycling",
        play: landcycling_v1,
        places: 1,
        linked: false,
    },
    // The exiled card is public, so no place shows a card from the hand.
    MomentV1 {
        name: "force-of-will-seen",
        play: |observer, by_name| force_of_will_exile_v1(observer, by_name, true),
        places: 0,
        linked: false,
    },
    MomentV1 {
        name: "force-of-will-unseen",
        play: |observer, by_name| force_of_will_exile_v1(observer, by_name, false),
        places: 0,
        linked: false,
    },
    MomentV1 {
        name: "revealed-cost-seen",
        play: |observer, by_name| revealed_cost_v1(observer, by_name, true),
        places: 1,
        linked: true,
    },
    MomentV1 {
        name: "revealed-cost-unseen",
        play: |observer, by_name| revealed_cost_v1(observer, by_name, false),
        places: 1,
        linked: true,
    },
];

/// The cases for the Python reference: each of `sessions` again in a game by
/// name, every moment under both rules, and the order of known hand cards.
pub(super) fn hand_rule_sessions_v1(
    observer: PlayerId,
    sessions: &[(String, FastActorSessionV1)],
) -> Vec<(String, FastActorSessionV1)> {
    let seat = label_v1("", observer);
    let mut cases: Vec<_> = sessions
        .iter()
        .map(|(label, session)| {
            let name = label.strip_suffix(&seat).unwrap();
            (
                label_v1(&format!("{name}-by-name"), observer),
                by_name_twin_v1(session),
            )
        })
        .collect();
    for moment in &MOMENTS_V1 {
        for (by_name, rule) in [(false, ""), (true, "-by-name")] {
            cases.push((
                label_v1(&format!("p-hand-{}{rule}", moment.name), observer),
                (moment.play)(observer, by_name).session,
            ));
        }
    }
    // Only by name: under the other rule the frozen Python reference keeps the
    // observation's order, a known difference (`BASE_DIFFERENCES` there).
    cases.push((
        label_v1("p-hand-order-by-name", observer),
        known_order_v1(observer).session,
    ));
    cases
}

/// `session`'s decision from the same state in a game that keeps hands by
/// name.
fn by_name_twin_v1(session: &FastActorSessionV1) -> FastActorSessionV1 {
    let mut state = session.game_state().clone();
    state.enable_hand_knowledge_by_name_v2();
    let (identity, _) = renumbering_v1(&state, 0);
    imported_session_v1(session, state, &identity)
}

// ---- The moments ---------------------------------------------------------------

/// `active`'s first main phase, in a game by name or card by card.
fn start_v1(active: PlayerId, by_name: bool) -> GameState {
    let mut state = ready_v1(active);
    if by_name {
        state.enable_hand_knowledge_by_name_v2();
    }
    assert_eq!(state.hand_knowledge_by_name_v2, by_name);
    state
}

/// The observer's opponent holds two cards of one name, and the observer has
/// seen the first. Returns the one that the opponent will use.
fn two_copies_v1(
    state: &mut GameState,
    observer: PlayerId,
    name: &str,
    use_the_seen: bool,
) -> ObjectId {
    let owner = observer.opponent();
    let [seen, unseen] = [0, 1].map(|_| put(state, owner, name, Zone::Hand));
    state.reveal_hand_card(observer, owner, seen).unwrap();
    if use_the_seen {
        seen
    } else {
        unseen
    }
}

/// A Lightning Bolt with its mana, for a choice when `seat` has priority.
fn bolt_v1(state: &mut GameState, seat: PlayerId) -> ObjectId {
    add_mana_v1(state, seat, &[(ManaColor::R, 1)]);
    put(state, seat, "Lightning Bolt", Zone::Hand)
}

/// Both players pass until the observer may cast `answer`.
fn until_answer_v1(run: &mut RunV1, answer: ObjectId) {
    run.pass_until("the observer's answer", |menu| {
        menu.iter().any(cast_v1(answer))
    });
}

fn pays_with_v1(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseCostTarget { candidate, .. }
            if candidate.arena_id == card.0)
    }
}

/// The opponent uses the Ninjutsu of a Ninja of the Deep Hours, `times` times
/// with the one card. It stays in the hand until the ability resolves.
fn ninjutsu_v1(observer: PlayerId, by_name: bool, use_the_seen: bool, times: u8) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(owner, by_name);
    // The returned attackers are known hand cards too. Created first and in
    // this order, they stand in the canonical order of `known_order_v1`.
    let attackers = ["Faerie Miscreant", "Faerie Seer"].map(|name| {
        let id = put(&mut state, owner, name, Zone::Battlefield);
        state.objects.get_mut(id).tapped = true;
        id
    });
    let ninja = two_copies_v1(
        &mut state,
        observer,
        "Ninja of the Deep Hours",
        use_the_seen,
    );
    state.step = Step::DeclareBlockers;
    let combat = &mut state.engine.combat;
    combat.attackers_declared = true;
    combat.blockers_declared = true;
    combat.attackers = attackers.to_vec();
    add_mana_v1(&mut state, owner, &[(ManaColor::U, 2 * times)]);
    let bolt = bolt_v1(&mut state, observer);
    let mut run = RunV1::new(label_v1("hand-ninjutsu", observer), observer, state);
    for &attacker in &attackers[..usize::from(times)] {
        run.take("use Ninjutsu", activate_v1(ninja, None));
        // The game asks only while there is more than one attacker to return.
        if let Some(index) = run.menu().iter().position(pays_with_v1(attacker)) {
            run.answer(index);
        }
    }
    until_answer_v1(&mut run, bolt);
    assert_eq!(run.state().stack.len(), usize::from(times));
    assert_eq!(run.state().objects.get(ninja).zone, Zone::Hand);
    run
}

/// The opponent channels a Boseiju, Who Endures at the observer's Polluted
/// Delta. Its cost discards the card, and the ability still names it as a card
/// from the hand. Returns the run and that card.
fn channel_v1(observer: PlayerId, by_name: bool, use_the_seen: bool) -> (RunV1, ObjectId) {
    let owner = observer.opponent();
    let mut state = start_v1(owner, by_name);
    let boseiju = two_copies_v1(&mut state, observer, "Boseiju, Who Endures", use_the_seen);
    add_mana_v1(&mut state, owner, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    let delta = put(&mut state, observer, "Polluted Delta", Zone::Battlefield);
    put(&mut state, observer, "Island", Zone::Library);
    let tidebinder = put(&mut state, observer, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(
        &mut state,
        observer,
        &[(ManaColor::U, 1), (ManaColor::C, 2)],
    );
    let mut run = RunV1::new(label_v1("hand-channel", observer), observer, state);
    run.take("channel Boseiju", activate_v1(boseiju, None));
    run.take("destroy the Delta", object_target_v1(delta));
    until_answer_v1(&mut run, tidebinder);
    assert_eq!(run.state().objects.get(boseiju).zone, Zone::Graveyard);
    (run, boseiju)
}

/// The channel ability resolves and asks the observer whether to search for a
/// land.
fn channel_choice_v1(observer: PlayerId, by_name: bool) -> RunV1 {
    let (mut run, boseiju) = channel_v1(observer, by_name, true);
    run.pass_until("the observer's search", |menu| {
        effect_source_v1(menu) == Some(boseiju)
    });
    run
}

/// The observer answers the channel ability with Tishana's Tidebinder. Its
/// trigger asks for a target or, with `placed`, waits above the ability.
fn channel_targeted_v1(observer: PlayerId, by_name: bool, placed: bool) -> RunV1 {
    let (mut run, boseiju) = channel_v1(observer, by_name, true);
    run.take("cast Tishana's Tidebinder", |row| {
        matches!(row, ActionSemanticV1::CastSpell { .. })
    });
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(boseiju))
    });
    if placed {
        run.take("target the channel ability", stack_target_v1(boseiju));
        run.finish_if_offered();
        while player_of_v1(decision_v1(&run.session).acting_player) != observer {
            run.take("pass", is_pass_v1);
        }
        assert_eq!(run.state().stack.len(), 2);
    }
    run
}

/// The opponent channels an Otawara, Soaring City at the observer's `warded`
/// creature. Its Ward trigger waits above the channel ability.
fn ward_v1(observer: PlayerId, by_name: bool, warded: &str) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(owner, by_name);
    let otawara = two_copies_v1(&mut state, observer, "Otawara, Soaring City", true);
    add_mana_v1(&mut state, owner, &[(ManaColor::U, 1), (ManaColor::C, 3)]);
    let creature = put(&mut state, observer, warded, Zone::Battlefield);
    let bolt = bolt_v1(&mut state, observer);
    let mut run = RunV1::new(label_v1("hand-ward", observer), observer, state);
    run.take("channel Otawara", activate_v1(otawara, None));
    run.take("return the creature", object_target_v1(creature));
    until_answer_v1(&mut run, bolt);
    assert_eq!(run.state().stack.len(), 2);
    run
}

/// The opponent cycles a Troll of Khazad-dum for a Swamp.
fn landcycling_v1(observer: PlayerId, by_name: bool) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(owner, by_name);
    let troll = two_copies_v1(&mut state, observer, "Troll of Khazad-dum", false);
    add_mana_v1(&mut state, owner, &[(ManaColor::C, 1)]);
    let bolt = bolt_v1(&mut state, observer);
    let mut run = RunV1::new(label_v1("hand-landcycling", observer), observer, state);
    run.take("cycle the Troll", activate_v1(troll, None));
    until_answer_v1(&mut run, bolt);
    assert_eq!(run.state().stack.len(), 1);
    assert_eq!(run.state().objects.get(troll).zone, Zone::Graveyard);
    run
}

/// The opponent answers the observer's Lightning Bolt with Force of Will and
/// exiles one of two Brainstorms for it.
fn force_of_will_exile_v1(observer: PlayerId, by_name: bool, use_the_seen: bool) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(observer, by_name);
    let bolts = [0, 1].map(|_| bolt_v1(&mut state, observer));
    let force = put(&mut state, owner, "Force of Will", Zone::Hand);
    let exiled = two_copies_v1(&mut state, observer, "Brainstorm", use_the_seen);
    let mut run = RunV1::new(label_v1("hand-force-of-will", observer), observer, state);
    run.take("cast Lightning Bolt", cast_v1(bolts[0]));
    run.take("target the opponent", player_target_v1(owner));
    run.pass_until("the opponent's answer", |menu| {
        menu.iter().any(cast_v1(force))
    });
    run.take("cast Force of Will", cast_v1(force));
    // Its cost, its target and the exiled card, then the opponent's pass.
    while !run.menu().iter().any(cast_v1(bolts[1])) {
        run.take("Force of Will or a pass", |row| match row {
            ActionSemanticV1::ChooseCastMode { mode, .. } => *mode == CastMode::Alternative,
            _ => object_target_v1(bolts[0])(row) || pays_with_v1(exiled)(row) || is_pass_v1(row),
        });
    }
    assert_eq!(run.state().stack.len(), 2);
    assert_eq!(run.state().objects.get(exiled).zone, Zone::Exile);
    run
}

/// The opponent casts Monstrous Emergence and reveals an Avenging Hunter for
/// it. The card stays in the hand.
fn revealed_cost_v1(observer: PlayerId, by_name: bool, use_the_seen: bool) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(owner, by_name);
    let spell = put(&mut state, owner, "Monstrous Emergence", Zone::Hand);
    let hunter = two_copies_v1(&mut state, observer, "Avenging Hunter", use_the_seen);
    put(&mut state, owner, "Sacred Cat", Zone::Battlefield);
    add_mana_v1(&mut state, owner, &[(ManaColor::G, 2)]);
    let target = put(&mut state, observer, "Tinder Wall", Zone::Battlefield);
    let bolt = bolt_v1(&mut state, observer);
    let mut run = RunV1::new(label_v1("hand-revealed-cost", observer), observer, state);
    run.take("cast Monstrous Emergence", cast_v1(spell));
    run.take("target Tinder Wall", object_target_v1(target));
    run.expect("a creature in play or a card in the hand", |menu| {
        options_of_v1(menu, spell, 2)
    });
    run.answer(1);
    run.take("reveal Avenging Hunter", pays_with_v1(hunter));
    until_answer_v1(&mut run, bolt);
    assert_eq!(run.state().objects.get(hunter).zone, Zone::Hand);
    run
}

/// The observer knows three cards in the opponent's hand. Their order in the
/// rows goes by the card number's digits, not by the order they were created.
fn known_order_v1(observer: PlayerId) -> RunV1 {
    let owner = observer.opponent();
    let mut state = start_v1(observer, true);
    for name in ["Counterspell", "Brainstorm", "Avenging Hunter"] {
        let card = put(&mut state, owner, name, Zone::Hand);
        state.reveal_hand_card(observer, owner, card).unwrap();
    }
    bolt_v1(&mut state, observer);
    let known = state.known_hand_cards(observer, owner);
    let digits: Vec<_> = known
        .iter()
        .map(|entry| state.objects.get(entry.object).card_def.to_string())
        .collect();
    assert!(!digits.is_sorted(), "{digits:?}");
    RunV1::new(label_v1("hand-order", observer), observer, state)
}

// ---- What the rows hold ----------------------------------------------------------

/// How many places of `observation` show a card from the opponent's hand. A
/// waiting trigger isn't one: its row is its own under both rules.
fn places_v1(observation: &serde_json::Value) -> usize {
    let array = |value: &serde_json::Value| value.as_array().unwrap().clone();
    let records = array(&observation["extensions"]["historical_public_sources"])
        .into_iter()
        .filter(|record| record["context"]["kind"] != "pending_trigger")
        .map(|record| record["source"].clone());
    let paid = array(&observation["projection"]["stack"])
        .into_iter()
        .flat_map(|item| array(&item["paid_cost_refs"]));
    records
        .chain(paid)
        .filter(|card| card["zone"] == "Hand" && card["owner"] != observation["acting_player"])
        .count()
}

/// How many edges and action references touch a known card in the opponent's
/// hand, without each card's own edge.
fn links_to_known_cards_v1(session: &FastActorSessionV1) -> usize {
    let (tensor, _) = encode_v1(session).unwrap();
    let known = |node: i64| {
        let group = tensor.object_groups[usize::try_from(node).unwrap()];
        group == FlatObjectGroupV2::KnownOpponentHand as i64
    };
    let cards = (0..)
        .take(tensor.object_groups.len())
        .filter(|&node| known(node))
        .count();
    let edges = tensor
        .edge_source_indices
        .iter()
        .zip(&tensor.edge_target_indices)
        .filter(|&(&from, &to)| known(from) || known(to))
        .count();
    let references = tensor
        .action_ref_node_indices
        .iter()
        .filter(|&&node| known(node))
        .count();
    (edges + references)
        .checked_sub(cards)
        .expect("each known card has its own edge")
}

/// `run`'s decision in a saved and restored game.
fn reloaded_v1(run: &RunV1) -> FastActorSessionV1 {
    let saved = serde_json::to_string(run.state()).unwrap();
    let state = serde_json::from_str(&saved).unwrap();
    let (identity, _) = renumbering_v1(&state, 0);
    let substeps = &run.visits.last().unwrap().substeps;
    rebuilt_at_v1(&run.session, state, &identity, substeps).unwrap()
}

/// The export names the rule exactly in a game by name. There no known hand
/// card has a link, while the other rule links the places that a known card
/// still explains. A saved and restored game gives the same case, so the
/// Python export holds the live one alone.
#[test]
fn flat_v9_hand_rule_gives_each_shown_card_a_row_of_its_own() {
    for observer in SEATS {
        for moment in &MOMENTS_V1 {
            for by_name in [false, true] {
                let mut run = (moment.play)(observer, by_name);
                let what = format!("{} for {observer:?}, by name: {by_name}", moment.name);
                run.visit();
                assert_eq!(run.refusals(), Vec::new(), "{what}\n{}", run.text());
                assert_eq!(run.invariance, Vec::new(), "{what}");
                let case = case_export_v1(&run.session, String::new()).unwrap();
                let observation = without_hand_rule_v1(&case["observation"], by_name);
                assert_eq!(places_v1(&observation), moment.places, "{what}");
                assert_eq!(
                    links_to_known_cards_v1(&run.session) > 0,
                    moment.linked && !by_name,
                    "{what}"
                );
                let reloaded = case_export_v1(&reloaded_v1(&run), String::new()).unwrap();
                let mut differences = Vec::new();
                differing_paths_v1(&case, &reloaded, String::new(), &mut differences);
                assert!(
                    differences.is_empty(),
                    "{what}, the restored game: {differences:#?}"
                );
            }
        }
    }
}
