//! What a player reads when a card asks about something optional: Delver of
//! Secrets' reveal, Cleansing Wildfire's search and miracle (#1775).

use super::*;
use crate::engine::{self, Action, Decision};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::observe_policy_v6;
use crate::rl_session::FastActorResponseV1;
use crate::state::{GameState, Step, Target, Zone};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

type Viewer = (&'static str, fn(PlayerSeatV1) -> HumanDecisionProjectorV1);

/// Every way to open a human seat.
const VIEWERS: [Viewer; 3] = [
    ("new", HumanDecisionProjectorV1::new),
    ("new_v4", HumanDecisionProjectorV1::new_v4),
    ("new_pauper_v4", HumanDecisionProjectorV1::new_pauper_v4),
];

/// The second card of the human's library. No question may name it.
const HIDDEN: &str = "Fireblast";

/// A game in which `me` is asked, and both players' views of it.
struct Table {
    session: FastActorSessionV1,
    me: PlayerId,
    mine: HumanDecisionProjectorV1,
    theirs: HumanDecisionProjectorV1,
}

impl Table {
    fn new(state: GameState, me: PlayerId, viewer: Viewer) -> Self {
        Self {
            session: FastActorSessionV1::from_v3_fixture_state(state),
            me,
            mine: viewer.1(me.into()),
            theirs: viewer.1(me.opponent().into()),
        }
    }

    fn state(&self) -> &GameState {
        self.session.game_state()
    }

    fn decision(&self) -> FastActorDecisionV1 {
        match self.session.current_response() {
            FastActorResponseV1::Decision(decision) => decision,
            other => panic!("expected a decision, got {other:?}"),
        }
    }

    /// The current question to `me`. It names no hidden card.
    fn prompt(&mut self) -> HumanDecisionV1 {
        let decision = self.decision();
        let prompt = self
            .mine
            .project_current(&self.session, decision)
            .unwrap_or_else(|error| panic!("no text for this choice: {error:?}"));
        assert!(!serde_json::to_string(&prompt).unwrap().contains(HIDDEN));
        prompt
    }

    /// Checks the question to `me` against `texts`, which come in the order
    /// of the menu. The opponent only learns that it isn't their turn.
    fn asks(&mut self, texts: [&str; 2]) {
        let prompt = self.prompt();
        let shown: Vec<String> = prompt.actions.iter().map(|a| plain(&a.label)).collect();
        assert_eq!(shown, texts);
        let decision = self.decision();
        assert_eq!(
            self.theirs.project_current(&self.session, decision),
            Err(HumanDecisionErrorV1::NotHumanTurn)
        );
    }

    fn choose(&mut self, matches: impl Fn(&str) -> bool) {
        let prompt = self.prompt();
        let action_index = prompt
            .actions
            .iter()
            .find(|action| matches(&plain(&action.label)))
            .unwrap_or_else(|| panic!("no such choice: {:?}", prompt.actions))
            .action_index;
        let request = HumanActionRequestV1 {
            prompt_seq: prompt.prompt_seq,
            action_index,
        };
        self.mine.submit(&mut self.session, request).unwrap();
    }

    /// The game went on, and `me` can act.
    fn goes_on(&mut self) {
        let prompt = self.prompt();
        assert!(prompt.actions.iter().any(|a| a.label == "Pass priority"));
    }

    /// Both players pass until someone has to decide something else.
    #[cfg(feature = "eternal-fixtures")]
    fn pass_to_a_question(&mut self) {
        for _ in 0..8 {
            let decision = self.decision();
            let viewer = if decision.acting_player == PlayerSeatV1::from(self.me) {
                &mut self.mine
            } else {
                &mut self.theirs
            };
            let prompt = viewer.project_current(&self.session, decision).unwrap();
            let Some(pass) = prompt.actions.iter().find(|a| a.label == "Pass priority") else {
                return;
            };
            let request = HumanActionRequestV1 {
                prompt_seq: prompt.prompt_seq,
                action_index: pass.action_index,
            };
            viewer.submit(&mut self.session, request).unwrap();
        }
        panic!("no question");
    }

    fn zone(&self, card: ObjectId) -> Zone {
        self.state().objects.get(card).zone
    }

    /// Whether the opponent's own view of the game names `card` anywhere.
    fn opponent_sees(&self, card: &str) -> bool {
        let surface = PolicySurfaceV5::new();
        let view =
            observe_policy_v6(self.state(), &surface, self.me.opponent(), 0, 0, 0, 1).unwrap();
        serde_json::to_string(&view).unwrap().contains(card)
    }
}

/// A choice without the numbers that tell cards apart: "Counterspell [c3]" is
/// "Counterspell".
fn plain(label: &str) -> String {
    let mut text = String::new();
    let mut rest = label;
    while let Some((before, after)) = rest.split_once(" [c") {
        text.push_str(before);
        rest = after.split_once(']').unwrap().1;
    }
    text + rest
}

/// `active` is in their first main phase. `me` can cast a spell throughout,
/// and has `library` from the top down.
fn game(active: PlayerId, me: PlayerId, library: &[&str]) -> GameState {
    let mut state = ready_state_for(active);
    put(&mut state, me, "Mountain", Zone::Battlefield);
    put(&mut state, me, "Lightning Bolt", Zone::Hand);
    for card in library {
        put(&mut state, me, card, Zone::Library);
    }
    for _ in 0..3 {
        put(&mut state, me.opponent(), "Island", Zone::Library);
    }
    state
}

/// Plays on until a card asks a player something. A spell that needs a target
/// takes `target`.
fn to_the_question(state: &mut GameState, target: Option<ObjectId>) {
    for _ in 0..64 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseEffectBoolean { .. } | Decision::ChooseEffectOption { .. } => return,
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target.unwrap())),
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => panic!("unexpected decision: {other:?}"),
        };
        engine::issue_and_step_for_test(state, action).unwrap();
    }
    panic!("no question");
}

/// Runs `check` with every viewer and both answers, in the game as it was
/// played and after saving and loading it at the question.
fn everywhere(state: &GameState, me: PlayerId, check: impl Fn(Table, bool)) {
    let saved = serde_json::to_vec(state).unwrap();
    let reloaded: GameState = serde_json::from_slice(&saved).unwrap();
    for viewer in VIEWERS {
        for (game, from) in [(state, "played"), (&reloaded, "reloaded")] {
            for yes in [false, true] {
                println!("{me:?}, {}, {from}, answer {yes}", viewer.0);
                check(Table::new(game.clone(), me, viewer), yes);
            }
        }
    }
}

/// Delver of Secrets: "At the beginning of your upkeep, look at the top card
/// of your library. You may reveal that card. If an instant or sorcery card is
/// revealed this way, transform this creature." The question names the card,
/// because its owner is looking at it. The opponent learns it from a reveal.
#[test]
fn issue1775_delver_of_secrets_names_the_card_it_may_reveal() {
    for me in SEATS {
        for (top, transforms) in [("Counterspell", true), ("Forest", false)] {
            let mut state = game(me, me, &[top, HIDDEN]);
            state.step = Step::Untap;
            let delver = put(&mut state, me, "Delver of Secrets", Zone::Battlefield);
            to_the_question(&mut state, None);
            everywhere(&state, me, |mut table, yes| {
                let keep = format!("Do not reveal {top} for Delver of Secrets");
                let reveal = format!("Reveal {top} for Delver of Secrets");
                table.asks([&keep, &reveal]);
                assert!(!table.opponent_sees(top));
                table.choose(|label| label == if yes { &reveal } else { &keep });
                assert_eq!(table.opponent_sees(top), yes);
                let face = table.state().objects.get(delver).v4.face_index;
                assert_eq!(face, u8::from(yes && transforms));
                table.goes_on();
            });
        }
    }
}

/// Cleansing Wildfire: "Destroy target land. Its controller may search their
/// library for a basic land card, put it onto the battlefield tapped, then
/// shuffle. Draw a card." The land's controller is asked, whoever cast it.
#[test]
fn issue1775_cleansing_wildfire_asks_the_lands_controller_about_the_search() {
    const SEARCH: &str = "Search your library for a basic land card for Cleansing Wildfire";
    const DECLINE: &str = "Do not search your library for Cleansing Wildfire";
    for me in SEATS {
        for caster in SEATS {
            let mut state = game(caster, me, &[HIDDEN, "Forest", HIDDEN]);
            let forest = state.players[me.index()].library[1];
            let land = put(&mut state, me, "Swamp", Zone::Battlefield);
            let wildfire = put(&mut state, caster, "Cleansing Wildfire", Zone::Hand);
            let pool = &mut state.players[caster.index()].mana_pool;
            pool[ManaColor::R.pool_index()] = 2;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(wildfire)).unwrap();
            to_the_question(&mut state, Some(land));
            everywhere(&state, me, |mut table, yes| {
                assert_eq!(table.zone(land), Zone::Graveyard);
                table.asks([DECLINE, SEARCH]);
                if yes {
                    table.choose(|label| label == SEARCH);
                    table.choose(|label| label.contains("Forest"));
                    assert_eq!(table.zone(forest), Zone::Battlefield);
                    assert!(table.state().objects.get(forest).tapped);
                } else {
                    table.choose(|label| label == DECLINE);
                    assert_eq!(table.zone(forest), Zone::Library);
                }
            });
        }
    }
}

/// `me` draws `card` as the first card of their turn, and is asked about its
/// miracle. Returns the game, the card and an untapped Plains. The second
/// Mountain can pay generic mana.
#[cfg(feature = "eternal-fixtures")]
fn first_draw(me: PlayerId, card: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(me.opponent(), me, &[card, HIDDEN]);
    let drawn = state.players[me.index()].library[0];
    let plains = put(&mut state, me, "Plains", Zone::Battlefield);
    put(&mut state, me, "Mountain", Zone::Battlefield);
    to_the_question(&mut state, None);
    assert_eq!((state.active_player, state.step), (me, Step::Draw));
    (state, drawn, plains)
}

#[cfg(feature = "eternal-fixtures")]
const REVEAL: &str = "Reveal Terminus for its miracle";
#[cfg(feature = "eternal-fixtures")]
const KEEP: &str = "Keep Terminus hidden in your hand";

/// Miracle: "You may reveal this card from your hand as you draw it if it's
/// the first card you've drawn this turn" (702.94a). The opponent learns the
/// card from a reveal.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_miracle_asks_whether_to_reveal_the_drawn_card() {
    for me in SEATS {
        let (state, terminus, _) = first_draw(me, "Terminus");
        everywhere(&state, me, |mut table, yes| {
            table.asks([KEEP, REVEAL]);
            assert!(!table.opponent_sees("Terminus"));
            table.choose(|label| label == if yes { REVEAL } else { KEEP });
            assert_eq!(table.opponent_sees("Terminus"), yes);
            assert_eq!(table.zone(terminus), Zone::Hand);
            table.goes_on();
        });
    }
}

/// The same question comes while a spell that draws the card still resolves.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_spell_that_draws_a_miracle_card_asks_too() {
    for me in SEATS {
        let mut state = game(me, me, &["Terminus", HIDDEN]);
        let terminus = state.players[me.index()].library[0];
        let spell = put(&mut state, me, "Accumulated Knowledge", Zone::Hand);
        state.players[me.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        to_the_question(&mut state, None);
        everywhere(&state, me, |mut table, yes| {
            table.asks([KEEP, REVEAL]);
            assert!(!table.opponent_sees("Terminus"));
            table.choose(|label| label == if yes { REVEAL } else { KEEP });
            assert_eq!(table.opponent_sees("Terminus"), yes);
            assert_eq!(table.zone(terminus), Zone::Hand);
            assert_eq!(table.zone(spell), Zone::Graveyard);
            table.goes_on();
        });
    }
}

/// The reveal leads to a second question, when the miracle's trigger
/// resolves: "you may cast it by paying [cost] rather than its mana cost"
/// (702.94a).
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_revealed_miracle_asks_for_its_cost() {
    for me in SEATS {
        for (name, cost) in [
            ("Terminus", "{W}"),
            ("Triumph of Saint Katherine", "{1}{W}"),
        ] {
            let pay = format!("Pay {cost} to cast {name}");
            let decline = format!("Do not cast {name}");
            let (state, card, plains) = first_draw(me, name);
            everywhere(&state, me, |mut table, yes| {
                table.choose(|label| label == format!("Reveal {name} for its miracle"));
                table.pass_to_a_question();
                table.asks([&decline, &pay]);
                table.choose(|label| label == if yes { &pay } else { &decline });
                // The game may still ask which card to cast, which can only
                // be this one.
                for _ in 0..2 {
                    if yes && table.zone(card) != Zone::Stack {
                        assert_eq!(table.prompt().actions.len(), 1);
                        table.choose(|label| label.contains(name));
                    }
                }
                let zone = if yes { Zone::Stack } else { Zone::Hand };
                assert_eq!(table.zone(card), zone);
                assert_eq!(table.state().objects.get(plains).tapped, yes);
                table.goes_on();
            });
        }
    }
}
