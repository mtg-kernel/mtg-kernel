use super::*;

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
        let mut s = open(&d).unwrap();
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
            let mut play = |t: &mut TableV1, a: &ArmV1| {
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
