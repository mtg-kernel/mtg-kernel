use super::*;
use crate::effect::library_choice_search_v2::plan_future_v3;
use crate::regret_census_v1::stage4a::world::sample;

fn arm(name: &str, rule: Option<RuleV1>) -> ArmV1 {
    ArmV1 {
        name: name.into(),
        rule,
    }
}

/// A short rule that changes moves often, for the fixture policy.
fn eager() -> RuleV1 {
    RuleV1 {
        cap: 3_000,
        width: 3,
        worlds: 2,
        probe: 4,
        margin: 1,
        pairs: 4,
        verify: 6,
        reject_at: 0,
        net: 1,
        ratio: 1,
        extra: 0,
    }
}

fn table() -> TableV1 {
    let policy = Policy::training_fixture_v4();
    TableV1::new(&policy, &policy).unwrap()
}

/// A network with the opposite taste, a hundred times as strong. The
/// fixture's scores lie about 0.02 apart, so it plays nearly at random, and a
/// network close to it would draw the same moves.
fn contrary() -> Policy {
    let mut policy = Policy::training_fixture_v4();
    let mut parameters = policy.training_parameters_v3();
    let last = parameters.iter_mut().find(|p| p.name == "scorer.2.weight");
    for weight in &mut last.unwrap().values {
        *weight *= -100.0;
    }
    policy.replace_training_parameters_v3(&parameters).unwrap();
    policy
}

/// The record without its times.
fn timeless(mut g: GameV1) -> GameV1 {
    (g.search_us, g.slowest_us) = (0, 0);
    g
}

#[test]
fn sixty_four_deals_hold_every_ordered_pairing_once() {
    let mut pairs: Vec<[&str; 2]> = (0..64)
        .map(|i| deal("n", i).decks.map(|k| RUNTIME_DECKS[k].id))
        .collect();
    assert_eq!(pairs[1], ["Wildfire", "Rally"]);
    assert_eq!(pairs[8], ["Rally", "Wildfire"]);
    pairs.sort_unstable();
    pairs.dedup();
    assert_eq!(pairs.len(), 64);
    assert!(pairs.iter().flatten().all(|d| POOL.contains(d)));
    // The next 64 repeat the pairings with new cards and new draws.
    let (a, b) = (deal("n", 3), deal("n", 67));
    assert_eq!(a.decks, b.decks);
    let of = |d: DealV1| [d.seed, d.streams[0], d.streams[1]];
    let mut seeds: Vec<u64> = [of(a), of(b), of(deal("m", 3))].concat();
    seeds.sort_unstable();
    seeds.dedup();
    assert_eq!(seeds.len(), 9);
}

#[test]
fn a_panel_is_parsed_strictly() {
    let rule = serde_json::to_value(eager()).unwrap();
    let good = json!({"namespace": "n", "opponent": "o.json",
        "arms": [{"name": "none", "rule": null}, {"name": "a", "rule": rule}]});
    let parse = |v: &Value| serde_json::from_value::<PanelV1>(v.clone());
    assert!(parse(&good).unwrap().validate().is_ok());
    let changed = |path: &str, v: Value| {
        let mut p = good.clone();
        *p.pointer_mut(path).unwrap() = v;
        parse(&p).unwrap().validate()
    };
    assert!(changed("/namespace", json!("")).is_err());
    assert!(changed("/arms", json!([])).is_err());
    assert!(changed("/arms/1/name", json!("none")).is_err());
    assert!(changed("/arms/1/rule/worlds", json!(0)).is_err());
    let mut extra = good.clone();
    extra["seed"] = json!(1);
    assert!(parse(&extra).is_err());
}

/// Without a rule the game is the two policies' own draws, written out here
/// on the engine alone.
#[test]
fn an_arm_without_a_rule_is_plain_play() {
    let policy = Policy::training_fixture_v4();
    let mut t = table();
    for (i, seat) in [(9, 0), (9, 1), (46, 0)] {
        let (game, actions) = t.play("plain", i, seat, &arm("none", None)).unwrap();
        let d = deal("plain", i);
        let mut s = open(&d, MAX_STEPS).unwrap();
        let mut seats = [
            policy.fork_for_collection_v3().unwrap(),
            policy.fork_for_collection_v3().unwrap(),
        ];
        for p in &mut seats {
            p.reset_sampling_v1(d.streams);
        }
        let mut by_hand = Vec::new();
        while let Some(at) = decision(&s) {
            let a = if at.legal_action_count < 2 {
                0
            } else {
                let who = usize::from(acting(&at).0);
                seats[who].select_fast_session_v1(&s).unwrap()
            };
            s.step(at.episode_id, at.step, a).unwrap();
            by_hand.push(a);
        }
        assert_eq!(actions, by_hand);
        let won = matches!(
            play::terminal(&s, PlayerId(seat)),
            Some(End::Natural { win: true, .. })
        );
        assert_eq!(game.end == "win", won);
        assert_eq!((game.actions, game.spent), (by_hand.len(), 0));
        assert!(game.changes.is_empty() && game.stages.is_empty());
    }
}

/// The other seat plays the opponent's network. The search never learns which
/// one that is: it answers alike whoever sits there.
#[test]
fn the_other_seat_plays_the_opponents_network() {
    let (a, b) = (Policy::training_fixture_v4(), contrary());
    let plain = |ours: &Policy, theirs: &Policy, seat: u8| {
        let mut t = TableV1::new(ours, theirs).unwrap();
        t.play("two", 9, seat, &arm("none", None)).unwrap().1
    };
    let game = plain(&a, &b, 0);
    assert_eq!(game, plain(&b, &a, 1));
    assert!(game != plain(&a, &a, 0) && game != plain(&b, &b, 0));

    let searching = arm("a", Some(eager()));
    let deal = deal("two", 9);
    let prior = DeckPrior::new(&[deal.decks[1]]);
    let mut tables = [&a, &b].map(|theirs| {
        let mut t = TableV1::new(&a, theirs).unwrap();
        let (record, _) = t.play("two", 9, 0, &searching).unwrap();
        (t, timeless(record))
    });
    let (mut s, mut asked) = (open(&deal, MAX_STEPS).unwrap(), 0);
    for (at, &raw) in game.iter().enumerate() {
        let d = decision(&s).unwrap();
        if acting(&d) == PlayerId(0) && d.legal_action_count >= 2 && asked < 12 {
            let [one, two] = &mut tables;
            let answers = [one, two].map(|(t, record)| {
                let mut g = GameV1 {
                    spent: 0,
                    changes: Vec::new(),
                    stages: BTreeMap::new(),
                    ..record.clone()
                };
                (g.worlds, g.rollouts, g.inference, g.largest) = (0, 0, 0, 0);
                let pick = t.think(&s, &prior, &format!("two/{at}"), raw, at, &mut g);
                (
                    pick,
                    g.changes,
                    g.stages,
                    g.spent,
                    g.worlds,
                    g.rollouts,
                    g.inference,
                )
            });
            asked += u32::from(answers[0].4 > 0);
            assert_eq!(answers[0], answers[1], "decision {at}");
        }
        s.step(d.episode_id, d.step, raw).unwrap();
    }
    assert!(asked > 5, "{asked}");
}

/// A simulated game that the engine cuts off decides nothing. The drawn move
/// stays, in the second stage too, where an alternative already leads.
#[test]
fn a_cut_off_simulation_keeps_the_drawn_move() {
    const STEPS: u64 = 90;
    let policy = Policy::training_fixture_v4();
    let rule = RuleV1 {
        probe: 1,
        verify: 64,
        ..eager()
    };
    let mut searcher = SearcherV1::new(&policy, rule).unwrap();
    let mut player = policy.fork_for_collection_v3().unwrap();
    let mut cut = [0, 0];
    for i in [1, 30, 46] {
        let deal = deal("short", i);
        let mut s = open(&deal, STEPS).unwrap();
        player.reset_sampling_v1(deal.streams);
        let mut at = 0;
        while let Some(d) = decision(&s) {
            let (who, many) = (acting(&d), d.legal_action_count >= 2);
            let raw = if many {
                player.select_fast_session_v1(&s).unwrap()
            } else {
                0
            };
            if many && at + 40 > STEPS {
                let prior = DeckPrior::new(&[deal.decks[who.opponent().index()]]);
                let (named, id) = ([String::new(), String::new()], format!("short/{i}/{at}"));
                let found = searcher.search_at(&s, who, &prior, named, &id, raw, 0);
                let a = found.unwrap();
                if a.nonnatural > 0 {
                    assert_eq!((a.stage, a.pick), (StageV1::NoWorld, raw), "{id}");
                    cut[usize::from(!a.totals.is_empty())] += 1;
                }
            }
            s.step(d.episode_id, d.step, raw).unwrap();
            at += 1;
        }
        assert_eq!(play::terminal(&s, PlayerId(0)), Some(End::NonNatural));
    }
    eprintln!("cut off in the first and in the second stage: {cut:?}");
    assert!(cut[0] > 0 && cut[1] > 0, "{cut:?}");
}

/// A search that fails leaves the drawn move and the count, and is noted.
#[test]
fn a_failed_search_leaves_the_drawn_move() {
    let mut t = table();
    let rule = arm("a", Some(eager()));
    let (mut game, _) = t.play("fault", 9, 0, &rule).unwrap();
    assert!(game.faults.is_empty());
    let (deal, past) = (deal("fault", 9), eager().cap + 1);
    let (s, prior) = (
        open(&deal, MAX_STEPS).unwrap(),
        DeckPrior::new(&[deal.decks[1]]),
    );
    game.spent = past;
    for raw in [0, 1] {
        assert_eq!(t.think(&s, &prior, "x", raw, 5, &mut game), raw);
    }
    assert_eq!(game.spent, past);
    assert_eq!(game.faults, ["5: the game is past its cap"; 2]);
    assert_eq!(game.stages["Fault"], 2);
}

/// Games repeat exactly whatever was played before them, and an arm's game is
/// the plain game up to its first changed move.
#[test]
fn arms_share_a_deal_up_to_their_first_change() {
    let (mut used, mut changed, mut won) = (table(), 0, 0);
    let wider = RuleV1 {
        worlds: 3,
        ..eager()
    };
    for i in [1, 30] {
        for seat in 0..2 {
            let play = |t: &mut TableV1, a: &ArmV1| {
                let (g, moves) = t.play("shared", i, seat, a).unwrap();
                (timeless(g), moves)
            };
            let (_, plain) = play(&mut used, &arm("none", None));
            for a in [arm("a", Some(eager())), arm("b", Some(wider))] {
                let (g, moves) = play(&mut used, &a);
                assert_eq!((g.clone(), moves.clone()), play(&mut table(), &a));
                assert!(g.faults.is_empty(), "{:?}", g.faults);
                assert!(g.spent <= eager().cap && g.largest <= g.spent);
                let first = g.changes.first().map_or(plain.len(), |c| c.0);
                assert_eq!(moves[..first], plain[..first]);
                for c in &g.changes {
                    assert!(c.1 != c.2 && moves[c.0] == c.2);
                    assert!(eager().accepts(c.3, c.4));
                }
                let accepted = g.stages.get("Accepted").copied().unwrap_or(0);
                assert_eq!(accepted as usize, g.changes.len());
                changed += g.changes.len();
                won += u32::from(g.end == "win");
            }
        }
    }
    eprintln!("{changed} changed moves, {won} of 8 games won");
    assert!(changed > 8, "{changed}");
}

/// Cards the searcher has not seen cannot inform it: with the hidden cards,
/// the library orders and the engine's randomness of the live game replaced,
/// a search gives the same answer and the same receipt. In every sampled
/// world the menu means the same, index for index, and the cards the searcher
/// knows stay what and where they are.
#[test]
fn hidden_cards_cannot_inform_a_search() {
    let policy = Policy::training_fixture_v4();
    let mut searcher = SearcherV1::new(&policy, eager()).unwrap();
    let mut players = [
        policy.fork_for_collection_v3().unwrap(),
        policy.fork_for_collection_v3().unwrap(),
    ];
    let hand = |s: &Session, owner: PlayerId| {
        let st = s.game_state();
        let cards = st.players[owner.index()].hand.iter();
        let mut cards: Vec<u16> = cards.map(|&o| st.objects.get(o).card_def).collect();
        cards.sort_unstable();
        cards
    };
    let (mut compared, mut searched, mut redrawn, mut hands) = (0, 0, 0, 0);
    let (mut known, mut looks) = (0, 0);
    for i in [28, 38] {
        let deal = deal("hidden", i);
        let mut s = open(&deal, MAX_STEPS).unwrap();
        for p in &mut players {
            p.reset_sampling_v1(deal.streams);
        }
        let mut at = 0_u64;
        while let Some(d) = decision(&s) {
            let who = acting(&d);
            let raw = if d.legal_action_count < 2 {
                0
            } else {
                let p = &mut players[who.index()];
                p.select_fast_session_v1(&s).unwrap()
            };
            if d.legal_action_count >= 2 && at.is_multiple_of(11) {
                let prior = DeckPrior::new(&[deal.decks[who.opponent().index()]]);
                let mut ask = |root: &Session, id: &str| {
                    let named = [String::new(), String::new()];
                    let answer = searcher.search_at(root, who, &prior, named, id, raw, 0);
                    answer.unwrap_or_else(|e| panic!("{id}: {e:?}"))
                };
                let id = format!("hidden/{i}/{at}");
                let answer = ask(&s, &id);
                searched += u32::from(answer.worlds > 0);
                redrawn += u32::from(ask(&s, "another name").totals != answer.totals);
                let mut others = vec![s.diagnostic_certificate_perturbed_clone_v1(None, true)];
                // A player searching a library sees its order: only then is it no hidden fact.
                let seen = !matches!(plan_future_v3(s.game_state(), who), Ok(None));
                looks += u32::from(seen);
                for owner in (0..2).filter(|_| !seen) {
                    others.push(s.diagnostic_certificate_perturbed_clone_v1(Some(owner), false));
                }
                for seed in 0..2 {
                    others.push(sample(&s, 1000 * at + seed, &prior).map(|x| x.world));
                }
                for other in others.into_iter().flatten() {
                    assert_ne!(other.diagnostic_state_hash(), s.diagnostic_state_hash());
                    let unlike = hand(&other, who.opponent()) != hand(&s, who.opponent());
                    hands += u32::from(unlike);
                    assert_eq!(ask(&other, &id), answer, "{id}");
                    compared += 1;
                }
                known += known_cards_stay(&s, who, &prior, at);
            }
            s.step(d.episode_id, d.step, raw).unwrap();
            at += 1;
        }
    }
    eprintln!(
        "{compared} other worlds, {hands} with another hand; {searched} searches, {redrawn} \
         change with their name; {known} known cards; {looks} library searches"
    );
    assert!(compared > 60 && hands > 20 && searched > 15 && redrawn > 5 && known > 0);
}

/// Samples three worlds; returns how many cards of the opponent's hand or of
/// either library the searcher knew.
fn known_cards_stay(s: &Session, who: PlayerId, prior: &DeckPrior, at: u64) -> u32 {
    let (menu, live) = (s.diagnostic_current_action_semantics(), s.game_state());
    let mut worlds = PreparedRootSampler::new(s, prior);
    let mut known = 0;
    for seed in 0..3 {
        let Ok(x) = worlds.sample_recorded(s, 1000 * at + seed, prior, &mut None) else {
            continue;
        };
        assert_eq!(x.world.diagnostic_current_action_semantics(), menu);
        let st = x.world.game_state();
        for owner in [who, who.opponent()] {
            let (was, is) = (&live.players[owner.index()], &st.players[owner.index()]);
            let same = |o, moves| {
                assert_eq!(st.objects.get(o).card_def, live.objects.get(o).card_def);
                live.objects.get(o).zone_change_count == moves
            };
            for k in live.known_hand_cards(who, owner) {
                if was.hand.contains(&k.object) && same(k.object, k.zone_change_count) {
                    assert!(is.hand.contains(&k.object));
                    known += u32::from(owner != who);
                }
            }
            for k in live.known_library_cards(who, owner) {
                let place = k.position as usize;
                if was.library.get(place) == Some(&k.object) && same(k.object, k.zone_change_count)
                {
                    assert_eq!(is.library.get(place), Some(&k.object));
                    known += 1;
                }
            }
        }
    }
    known
}
