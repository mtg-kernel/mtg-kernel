//! The first actual draw of the turn is the first of three, for either player.
//! Script the public choices. Only the shuffled deck order selects the seed.
use super::*;
use crate::event::CommittedEvent;
use crate::rl::PlayerSeatV1::{P0, P1};

const RECALL: &str = "Ancestral Recall";
const FANATIC: &str = "Metamorphosis Fanatic";

fn deal(drawer: PlayerId) -> ([Deck; 2], u64) {
    let decks = [PlayerId::P0, PlayerId::P1].map(|owner| {
        let mut pool = Vec::new();
        if owner == PlayerId::P0 {
            pool.push(id(RECALL));
        }
        if owner == drawer {
            pool.push(id(FANATIC));
        }
        let mut deck = Deck::default();
        for &card in &pool {
            deck.push(card, 1);
        }
        deck.push(id("Island"), 40 - pool.len() as u32);
        deck.entries.sort_unstable_by_key(|row| row.id);
        deck.validate(&pool).unwrap();
        deck
    });
    let cards = decks.each_ref().map(Deck::card_ids);
    let seed = (0..16_384)
        .map(|n| derive_seed(n, SeedStream::GameEnv, 0))
        .find(|&seed| {
            let mut rng = SplitMix64::seed(seed);
            let deals = cards.each_ref().map(|v| crate::rl::shuffled(v, &mut rng));
            deals[0][..7].contains(&id(RECALL)) && deals[drawer.index()][7] == id(FANATIC)
        })
        .unwrap();
    (decks, seed)
}

struct Wire {
    server: LimitedJsonlServerV1,
    d: Box<RlSessionDecisionV1>,
}

impl Wire {
    fn start(mut server: LimitedJsonlServerV1, decks: &[Deck; 2], seed: u64) -> Self {
        let schema = server.schema_version();
        let mut request = reset_request(decks, PlayerId::P0, schema);
        request["env_seed"] = json!(seed);
        let d = decision(&server.handle_line(&request.to_string()), "reset", schema);
        assert_eq!((d.step, d.episode_id), (0, SEED));
        Self { server, d }
    }

    fn submit(&mut self, index: usize) {
        let step = self.d.step;
        let row = &self.d.legal_actions[index];
        assert_eq!(row.selected_index, index as u32);
        let schema = self.server.schema_version();
        let name = format!("choice-{step}");
        let request = json!({
            "request_type": "step", "schema_version": schema, "request_id": name,
            "episode_id": SEED, "expected_step": step, "selected_index": index,
            "selected_action_id": row.stable_id,
        });
        let wire = self.server.handle_line(&request.to_string());
        self.d = decision(&wire, &name, schema);
        assert_eq!((self.d.step, self.d.episode_id), (step + 1, SEED));
        assert_eq!(self.server.cube_dealt_reset_v2(), Unconfirmed);
    }
}

fn same_menu(wire: &Wire, fast: &FastActorSessionV1) {
    let FastActorResponseV1::Decision(live) = fast.current_response() else {
        panic!("expected a Fast decision");
    };
    let d = &wire.d;
    assert_eq!(d.step, live.step);
    assert_eq!(d.physical_decision_id, live.physical_decision_id);
    assert_eq!(d.acting_player, live.acting_player);
    assert_eq!(d.legal_actions.len(), live.legal_action_count as usize);
    let menu = fast.diagnostic_current_action_semantics().unwrap();
    let actions = &d.legal_actions;
    let rows: Vec<_> = actions.iter().map(|r| r.semantic.clone()).collect();
    assert_eq!(rows, menu, "menu at step {}", d.step);
}

fn play_to_draw(
    dealt: &mut Wire,
    canonical: &mut Wire,
    handoff: &mut Wire,
    fast: &mut FastActorSessionV1,
    drawer: PlayerSeatV1,
) {
    let mut step = |pick: &dyn Fn(&Action) -> bool| {
        same_menu(dealt, fast);
        same_menu(canonical, fast);
        same_menu(handoff, fast);
        let d = &dealt.d;
        let menu = &d.legal_actions;
        let index = menu.iter().position(|r| pick(&r.semantic)).unwrap();
        fast.step(SEED, d.step, index as u32).unwrap();
        dealt.submit(index);
        canonical.submit(index);
        handoff.submit(index);
        state(&dealt.server).step
    };
    let keep = |actor| Action::ChooseLondonMulligan {
        actor,
        mulligan_count: 0,
        mulligan: false,
    };
    step(&|row| *row == keep(P0));
    assert_eq!(step(&|row| *row == keep(P1)), Step::Upkeep);
    let pass0 = |row: &Action| matches!(row, Action::Pass { actor: P0 });
    let pass1 = |row: &Action| matches!(row, Action::Pass { actor: P1 });
    step(&pass0);
    let mut phase = step(&pass1);
    if phase == Step::Draw {
        step(&pass0);
        phase = step(&pass1);
    }
    assert_eq!(phase, Step::Main1);
    step(&|row| match row {
        Action::PlayLand { source, .. } => source.card_db_id == id("Island"),
        _ => false,
    });
    step(&|row| match row {
        Action::CastSpell { source, .. } => source.card_db_id == id(RECALL),
        _ => false,
    });
    step(&|row| match row {
        Action::ChooseTarget {
            target: TargetRefV1::Player { player },
            ..
        } => *player == drawer,
        _ => false,
    });
    step(&pass0);
    step(&pass1);
}

fn draws(game: &GameState, drawer: PlayerId, from: usize, top: &[ObjectId], count: u32) {
    let seen = game
        .engine
        .event_history
        .iter()
        .skip(from)
        .filter_map(|event| match *event {
            CommittedEvent::Draw { player, object } if player == drawer => Some(object.unwrap()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(seen, top);
    let seat = &game.players[drawer.index()];
    assert_eq!(seat.draws_this_turn, count);
    assert!(top.iter().all(|card| seat.hand.contains(card)));
    assert_eq!(seat.library.len(), 33 - top.len());
}

fn first_draw(drawer: PlayerId) {
    let (decks, seed) = deal(drawer);
    let mut dealt = Wire::start(fixture_server(PROFILE).unwrap(), &decks, seed);
    // Isolate the handoff with two ordinary servers that both use canonical
    // effect rows and the original hand rule. Neither carries a Cube receipt.
    let ordinary = LimitedJsonlServerV1::new_with_canonical_effect_rows_v1();
    let mut canonical = Wire::start(ordinary, &decks, seed);
    let control = LimitedJsonlServerV1::new_with_london_handoff_v1();
    let mut handoff = Wire::start(control, &decks, seed);
    let mut fast = fast_reset(&decks, PlayerId::P0, true, seed);
    assert!(confirmed_pair(&dealt.server, &fast));
    assert_eq!(dealt.server.schema_version(), DEALT);
    assert_eq!(canonical.server.schema_version(), CANONICAL);
    assert_eq!(handoff.server.schema_version(), HANDOFF);
    assert_eq!(canonical.server.cube_dealt_reset_v2(), Unconfirmed);
    assert_eq!(handoff.server.cube_dealt_reset_v2(), Unconfirmed);
    for (wire, clears) in [(&canonical, false), (&handoff, true)] {
        let control = state(&wire.server);
        assert_eq!(control.london_handoff_v1, clears);
        assert!(!control.hand_knowledge_by_name_v2);
        assert!(!control.hand_departures_by_name_v1);
    }
    assert!(!state(&dealt.server).london_handoff_v1);
    let cards = opening_cards(fast.game_state());
    assert_eq!(cards, opening_cards(state(&dealt.server)));
    assert_eq!(cards, opening_cards(state(&canonical.server)));
    assert_eq!(cards, opening_cards(state(&handoff.server)));
    assert_eq!(cards[drawer.index()][7], id(FANATIC));
    let snapshot = |s: &GameState| {
        let top = s.players[drawer.index()].library[..3].to_vec();
        (s.engine.event_history.len(), top)
    };
    let (old_at, old) = snapshot(state(&dealt.server));
    let (six_at, six) = snapshot(state(&canonical.server));
    let (new_at, new) = snapshot(state(&handoff.server));
    let (fast_at, native) = snapshot(fast.game_state());
    play_to_draw(
        &mut dealt,
        &mut canonical,
        &mut handoff,
        &mut fast,
        drawer.into(),
    );

    // Both schemas 5 and 6 count the opening seven and finish without an offer.
    draws(state(&dealt.server), drawer, old_at, &old, 10);
    draws(state(&canonical.server), drawer, six_at, &six, 10);
    assert_eq!(canonical.d.step, dealt.d.step);
    assert_eq!(
        canonical.d.physical_decision_id,
        dealt.d.physical_decision_id
    );
    assert_eq!(canonical.d.acting_player, P0);
    assert_eq!(canonical.d.legal_actions, dealt.d.legal_actions);
    assert!(canonical.d.observation.projection.surface.stack.is_empty());
    assert_eq!(dealt.d.acting_player, P0);
    let surface = &dealt.d.observation.projection.surface;
    assert_eq!((surface.turn, surface.active_player), (1, P0));
    assert_eq!(state(&dealt.server).step, Step::Main1);
    assert!(surface.stack.is_empty());
    assert_eq!(dealt.d.legal_actions.len(), 1);
    let pass = Action::Pass { actor: P0 };
    assert_eq!(dealt.d.legal_actions[0].semantic, pass);

    // Both paths with a clean handoff pause on the first card.
    same_menu(&handoff, &fast);
    draws(state(&handoff.server), drawer, new_at, &new[..1], 1);
    draws(fast.game_state(), drawer, fast_at, &native[..1], 1);
    assert_eq!(handoff.d.acting_player, PlayerSeatV1::from(drawer));
    let source = crate::rl::card_ref(state(&handoff.server), new[0]).unwrap();
    assert_eq!(source.card_db_id, id(FANATIC));
    assert_eq!(handoff.d.legal_actions.len(), 2);
    for (i, row) in handoff.d.legal_actions.iter().enumerate() {
        assert_eq!(
            row.semantic,
            Action::ChooseEffectOption {
                actor: drawer.into(),
                source: source.clone(),
                option_index: i as u16,
                option_count: 2,
            }
        );
    }
    fast.step(SEED, handoff.d.step, 0).unwrap();
    handoff.submit(0);
    same_menu(&handoff, &fast);
    draws(state(&handoff.server), drawer, new_at, &new, 3);
    draws(fast.game_state(), drawer, fast_at, &native, 3);
    assert_eq!(handoff.d.acting_player, P0);
    assert_eq!(handoff.d.step, dealt.d.step + 1);
    assert_eq!(dealt.d.legal_actions, handoff.d.legal_actions);
    assert!(handoff.d.observation.projection.surface.stack.is_empty());
}

#[test]
fn issue1342_first_real_draw_under_recall_for_either_seat() {
    first_draw(PlayerId::P0);
    first_draw(PlayerId::P1);
}
