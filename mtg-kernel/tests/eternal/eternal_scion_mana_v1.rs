//! #1651: an Eldrazi Scion token has "Sacrifice this token: Add {C}." The
//! cost has no {T}, so a tapped token and one that has just arrived can pay
//! it too.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Zone};
use mtg_kernel::surface_v2::{SurfaceAction, SurfaceDecision};

const SCION: &str = "Eldrazi Scion Token";
const SPAWN: &str = "Eldrazi Spawn Token";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

struct Game {
    state: GameState,
    player: PlayerId,
    reload: bool,
}

/// Every seat, live and reloaded: `player`'s first main phase.
fn games() -> impl Iterator<Item = Game> {
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| [false, true].map(|reload| (player, reload)))
        .map(|(player, reload)| {
            let ids = vec![id("Island"); 20];
            let mut state = GameState::new_from_libraries(
                &ids,
                &ids,
                |id| CARD_DEFS[id as usize].object_name.into(),
                0x1651,
            );
            state.active_player = player;
            state.priority_player = player;
            state.step = Step::Main1;
            Game {
                state,
                player,
                reload,
            }
        })
}

impl Game {
    fn put(&mut self, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
        let mut v4 = ObjectStateV4::from_card_def(card_def);
        v4.is_token = CARD_DEFS[card_def as usize].is_token;
        let object = self.state.objects.push(GameObject {
            card_def,
            name: CARD_DEFS[card_def as usize].object_name.into(),
            owner: self.player,
            controller: self.player,
            zone,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Default::default(),
            attachments: Vec::new(),
            v4,
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        let seat = &mut self.state.players[self.player.index()];
        match zone {
            Zone::Hand => seat.hand.push(object),
            Zone::Battlefield => seat.battlefield.push(object),
            _ => panic!("helper zone"),
        }
        object
    }

    /// Sets the player's pool to `amount` colorless mana and nothing else.
    fn set_colorless(&mut self, amount: u8) {
        self.state.players[self.player.index()].mana_pool = colorless(amount);
    }

    fn mana(&self) -> [u8; 6] {
        self.state.players[self.player.index()].mana_pool
    }

    fn label(&self) -> String {
        format!("{:?}, reload {}", self.player, self.reload)
    }

    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = engine::advance_until_decision(&mut self.state);
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{}: {decision:?}",
            self.label()
        );
        decision
    }

    fn act(&mut self, action: Action) {
        self.next();
        engine::step(&mut self.state, action.clone())
            .unwrap_or_else(|error| panic!("{}: {action:?}: {error}", self.label()));
    }

    /// Casts `name` with `mana` colorless mana, takes `mode`, and resolves it.
    fn cast(&mut self, name: &str, mana: u8, mode: u8) {
        let card = self.put(name, Zone::Hand);
        self.set_colorless(mana);
        self.act(Action::CastSpell(card));
        for _ in 0..20 {
            match self.next() {
                Decision::ChooseSpellMode { legal_modes, .. } => {
                    assert!(legal_modes.contains(&mode), "{name}: {legal_modes:?}");
                    self.act(Action::ChooseSpellMode(mode));
                }
                Decision::CastSpellOrPass { .. } if self.state.stack.is_empty() => return,
                Decision::CastSpellOrPass { .. } => self.act(Action::Pass),
                other => panic!("{name}: {other:?}"),
            }
        }
        panic!("{name} never resolved");
    }

    fn battlefield(&self, name: &str) -> Vec<ObjectId> {
        let objects = self.state.players[self.player.index()].battlefield.iter();
        objects
            .copied()
            .filter(|&object| self.state.objects.get(object).card_def == id(name))
            .collect()
    }

    /// The mana actions that the priority menu offers from `source`.
    fn taps(&mut self, source: ObjectId) -> Vec<Action> {
        let decision = self.next();
        legal_action_candidates_v1(&SurfaceDecision::Decision(decision), &self.state)
            .unwrap()
            .into_iter()
            .filter_map(|row| match row.surface_action {
                SurfaceAction::Action(action)
                    if matches!(
                        &action,
                        Action::ActivateManaAbility(id)
                            | Action::ActivateManaAbilityChoice(id, _)
                            if *id == source
                    ) =>
                {
                    Some(action)
                }
                _ => None,
            })
            .collect()
    }

    fn castable(&mut self, spell: ObjectId) -> bool {
        match self.next() {
            Decision::CastSpellOrPass {
                castable_spells, ..
            } => castable_spells.contains(&spell),
            other => panic!("{other:?}"),
        }
    }
}

fn colorless(amount: u8) -> [u8; 6] {
    let mut pool = [0; 6];
    pool[ManaColor::C.pool_index()] = amount;
    pool
}

/// Warping Wail's third mode makes one Scion, and Eldrazi Confluence with that
/// mode three times makes three. Each is sacrificed on the turn it arrives.
#[test]
fn issue1651_a_new_scion_can_be_sacrificed_for_colorless_mana() {
    for (maker, cost, mode, count) in [("Warping Wail", 2, 2, 1), ("Eldrazi Confluence", 4, 9, 3)] {
        for mut game in games() {
            game.cast(maker, cost, mode);
            let label = format!("{maker}, {}", game.label());
            let scions = game.battlefield(SCION);
            assert_eq!(scions.len(), count, "{label}");
            assert_eq!(game.mana(), [0; 6], "{label}");
            for (made, scion) in (1..).zip(scions) {
                assert!(game.state.objects.get(scion).summoning_sick, "{label}");
                let action = Action::ActivateManaAbility(scion);
                assert_eq!(game.taps(scion), [action.clone()], "{label}");
                game.act(action);
                assert_eq!(game.mana(), colorless(made), "{label}");
                assert!(!game.battlefield(SCION).contains(&scion), "{label}");
            }
            assert!(game.battlefield(SCION).is_empty(), "{label}");
        }
    }
}

/// The Scion works like the Eldrazi Spawn token, tapped or not. A pool holds
/// 255 colorless mana, so then neither is offered.
#[test]
fn issue1651_a_scion_makes_mana_like_a_spawn() {
    for name in [SCION, SPAWN] {
        for tapped in [false, true] {
            for mut game in games() {
                let token = game.put(name, Zone::Battlefield);
                game.state.objects.get_mut(token).tapped = tapped;
                let label = format!("{name}, tapped {tapped}, {}", game.label());
                let action = Action::ActivateManaAbility(token);
                game.set_colorless(255);
                assert!(game.taps(token).is_empty(), "{label}");
                game.set_colorless(254);
                assert_eq!(game.taps(token), [action.clone()], "{label}");
                game.act(action);
                assert_eq!(game.mana(), colorless(255), "{label}");
                assert!(game.battlefield(name).is_empty(), "{label}");
            }
        }
    }
}

/// Nothing is tapped for this mana, so Badgermole Cub adds no {G}.
#[test]
fn issue1651_a_sacrificed_scion_is_not_tapped_for_mana() {
    for mut game in games() {
        game.put("Badgermole Cub", Zone::Battlefield);
        let scion = game.put(SCION, Zone::Battlefield);
        game.act(Action::ActivateManaAbility(scion));
        assert_eq!(game.mana(), colorless(1), "{}", game.label());
    }
}

/// Paying for a spell never sacrifices a Scion unasked. The player makes the
/// mana first, and then the spell can be cast.
#[test]
fn issue1651_an_automatic_payment_leaves_a_scion_alone() {
    for mut game in games() {
        let scion = game.put(SCION, Zone::Battlefield);
        let ring = game.put("Sol Ring", Zone::Hand);
        let label = game.label();
        assert!(!game.castable(ring), "{label}");
        game.act(Action::ActivateManaAbility(scion));
        assert!(game.castable(ring), "{label}");
    }
}
