//! Controlled typed Swiss deals. Choose the two real land objects separately
//! and inspect the first decision returned to the observing player.
use super::*;
use crate::card_def::card_id_by_name;
use crate::cube_draft_v1::SESSION_SCHEMA_VERSION;
use crate::cube_pod_runner_v1::client_swiss::ClientSwiss;
use crate::cube_seat_v1::TypedUniformPilot;
use crate::ids::PlayerId;
use crate::limited_session_v1::{LimitedJsonlServerV1, LimitedReplyBodyV1, LimitedRequestV1};
use crate::rl::{shuffled, ActionSemanticV1 as Action, TargetRefV1, ZoneIndependentStepV1};
use crate::rl_session::RlSessionDecisionV1;
use crate::state::SplitMix64;

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

struct Table {
    server: LimitedJsonlServerV1,
    decision: Box<RlSessionDecisionV1>,
}

impl Table {
    fn choose(&mut self, select: impl Fn(&Action) -> bool) {
        let d = &self.decision;
        assert!(d.step < 180);
        let row = d
            .legal_actions
            .iter()
            .find(|row| select(&row.semantic))
            .unwrap();
        let request = LimitedRequestV1::Step {
            schema_version: SESSION_SCHEMA_VERSION,
            request_id: format!("step-{}", d.step),
            episode_id: d.episode_id,
            expected_step: d.step,
            selected_index: row.selected_index,
            selected_action_id: row.stable_id.clone(),
        };
        let reply = self.server.handle_request(&request);
        let LimitedReplyBodyV1::Decision { decision } = reply.body else {
            panic!("expected a live decision");
        };
        self.decision = decision;
    }

    fn pass(&mut self) {
        self.choose(|row| matches!(row, Action::Pass { .. }));
    }

    fn main_phase(&mut self, player: PlayerId) {
        loop {
            let view = &self.decision.observation.projection.surface;
            if view.active_player == player.into() && view.phase == ZoneIndependentStepV1::Main1 {
                return;
            }
            self.pass();
        }
    }
}

fn departure(spec: &AttemptSpec<'_>, observer: PlayerId, by_name: bool, shown: bool) -> usize {
    let mut server = if by_name {
        LimitedJsonlServerV1::new_for_cube_dealt_v2()
    } else {
        LimitedJsonlServerV1::new_with_public_shroud_v1()
    };
    let request = serde_json::from_value(json!({
        "schema_version": SESSION_SCHEMA_VERSION, "request_type": "reset", "request_id": "reset",
        "episode_id": spec.episode, "env_seed": spec.env_seed,
        "decks": spec.decks.map(Deck::to_session_json),
        "max_physical_decisions": A2_GAME_CAPS.max_physical_decisions,
        "max_policy_steps": A2_GAME_CAPS.max_policy_steps,
        "max_stack_objects": A2_GAME_CAPS.max_stack_objects,
    }))
    .unwrap();
    let LimitedReplyBodyV1::Decision { decision } = server.handle_request(&request).body else {
        panic!("expected London mulligans");
    };
    assert_eq!(
        server.cube_dealt_reset_v2() == CubeDealtResetV2::ConfirmedByNameV2,
        by_name
    );
    let mut game = Table { server, decision };
    let other = observer.opponent();
    for _ in 0..2 {
        game.choose(|row| {
            matches!(
                row,
                Action::ChooseLondonMulligan {
                    mulligan: false,
                    ..
                }
            )
        });
    }
    game.main_phase(observer);
    game.choose(
        |row| matches!(row, Action::PlayLand { source, .. } if source.card_db_id == id("Swamp")),
    );
    game.choose(
        |row| matches!(row, Action::CastSpell { source, .. } if source.card_db_id == id("Thoughtseize")),
    );
    game.choose(|row| {
        matches!(row, Action::ChooseTarget { target: TargetRefV1::Player { player }, .. }
            if *player == other.into())
    });
    game.pass();
    game.pass();
    game.choose(|row| {
        matches!(row, Action::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. }
            if object.card_db_id == id("Lightning Bolt"))
    });
    assert_eq!(game.decision.acting_player, observer.into());
    let known = |d: &RlSessionDecisionV1| {
        d.observation.known_hand_cards[other.index()]
            .iter()
            .filter(|card| card.stable.card_db_id == id("Island"))
            .map(|card| card.stable.arena_id)
            .collect::<Vec<_>>()
    };
    let revealed = known(&game.decision);
    assert_eq!(revealed.len(), 1);
    game.main_phase(other);
    let lands: Vec<_> = game
        .decision
        .observation
        .own_hand
        .iter()
        .filter(|card| card.stable.card_db_id == id("Island"))
        .map(|card| card.stable.arena_id)
        .collect();
    assert_eq!(lands.len(), 2);
    let land = *lands
        .iter()
        .find(|&&land| (land == revealed[0]) == shown)
        .unwrap();
    game.choose(|row| matches!(row, Action::PlayLand { source, .. } if source.arena_id == land));
    game.pass();
    assert_eq!(game.decision.acting_player, observer.into());
    let view = &game.decision.observation.projection.surface;
    assert!(view.battlefield[other.index()]
        .iter()
        .any(|card| card.stable.arena_id == land));
    known(&game.decision).len()
}

#[test]
fn issue1342_swiss_both_observers_forget_either_played_island() {
    for observer in [PlayerId::P0, PlayerId::P1] {
        let decks = [PlayerId::P0, PlayerId::P1].map(|seat| {
            let mut deck = Deck::default();
            if seat == observer {
                deck.push(id("Swamp"), 39);
                deck.push(id("Thoughtseize"), 1);
            } else {
                deck.push(id("Plains"), 32);
                deck.push(id("Island"), 7);
                deck.push(id("Lightning Bolt"), 1);
            }
            deck.entries.sort_unstable_by_key(|row| row.id);
            deck
        });
        // Select only on the opening shuffle, including the top private draw.
        let cards = decks.each_ref().map(Deck::card_ids);
        let island = id("Island");
        let bolt = id("Lightning Bolt");
        let spell = id("Thoughtseize");
        let pod = (0..50_000)
            .find(|&pod| {
                let play = pod_play_seed(CLIENT_NAMESPACE, "island", pod).unwrap();
                let mut rng = SplitMix64::seed(attempt_seeds(game_seed(play, 2), 1).1);
                let hands = cards.each_ref().map(|ids| shuffled(ids, &mut rng));
                let other = &hands[observer.opponent().index()];
                hands[observer.index()][..7].contains(&spell)
                    && other[..7].contains(&bolt)
                    && other[..7].iter().filter(|&&c| c == island).count() == 1
                    && other[7] == island
            })
            .unwrap();
        let round = ClientSwiss::new("island", pod, 0)
            .unwrap()
            .next_round()
            .unwrap()
            .unwrap();
        let table = round.tables[2];
        let (_, env_seed, action_seed) = attempt_seeds(table.game_seed, 1);
        let spec = AttemptSpec {
            decks: decks.each_ref(),
            seats: table.chairs,
            episode: u64::from(table.game),
            env_seed,
            action_seed,
        };
        let caps = GameCaps {
            max_decisions: 0,
            ..A2_GAME_CAPS
        };
        let (result, reset) = drive_client_swiss_attempt_v2(&spec, &caps);
        assert_eq!(reset, CubeDealtResetV2::ConfirmedByNameV2);
        assert_eq!(result, TypedUniformPilot.play(&spec, &caps));
        let play = |by_name| [true, false].map(|shown| departure(&spec, observer, by_name, shown));
        assert_eq!(play(false), [0, 1]);
        assert_eq!(play(true), [0, 0]);
    }
}
