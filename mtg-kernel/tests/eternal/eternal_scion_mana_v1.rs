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
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1;
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Target, Zone};
use mtg_kernel::surface_v2::{HarnessSurfaceV2, SurfaceAction, SurfaceDecision};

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
        self.put_for(self.player, name, zone)
    }

    fn put_for(&mut self, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
        let mut v4 = ObjectStateV4::from_card_def(card_def);
        v4.is_token = CARD_DEFS[card_def as usize].is_token;
        let object = self.state.objects.push(GameObject {
            card_def,
            name: CARD_DEFS[card_def as usize].object_name.into(),
            owner: player,
            controller: player,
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
        let seat = &mut self.state.players[player.index()];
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

    /// Answers with `target` until everything has resolved.
    fn resolve(&mut self, target: ObjectId) {
        let target = Target::Object(target);
        for _ in 0..20 {
            match self.next() {
                Decision::ChooseTargets { .. } => self.act(Action::ChooseTarget(target)),
                Decision::ChooseEffectTargets { .. } => {
                    self.act(Action::ChooseEffectTarget(target));
                }
                Decision::CastSpellOrPass { .. }
                    if self.state.stack.is_empty()
                        && self.state.engine.pending_triggers.is_empty() =>
                {
                    return;
                }
                Decision::CastSpellOrPass { .. } => self.act(Action::Pass),
                other => panic!("{other:?}"),
            }
        }
        panic!("the stack never emptied");
    }

    /// Saheeli, Sublime Artificer makes the artifact `host` a copy of
    /// `original` until the end of the turn. The mana pool is empty then.
    fn copy_with_saheeli(&mut self, host: ObjectId, original: ObjectId) {
        let saheeli = self.put("Saheeli, Sublime Artificer", Zone::Hand);
        self.set_colorless(1);
        let pool = &mut self.state.players[self.player.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = 1;
        pool[ManaColor::R.pool_index()] = 1;
        self.act(Action::CastSpell(saheeli));
        self.resolve(host);
        self.act(Action::ActivateAbility(saheeli, 0));
        self.act(Action::ChooseTarget(Target::Object(host)));
        self.resolve(original);
        let card_def = |object| self.state.objects.get(object).card_def;
        assert_eq!(card_def(host), card_def(original), "{}", self.label());
        assert_eq!(self.mana(), [0; 6], "{}", self.label());
    }

    /// Liquimetal Coating makes `host` an artifact until the end of the turn.
    fn coat(&mut self, host: ObjectId) {
        let coating = self.put("Liquimetal Coating", Zone::Battlefield);
        self.act(Action::ActivateAbility(coating, 0));
        self.act(Action::ChooseTarget(Target::Object(host)));
        self.resolve(host);
    }

    /// The restricted mana that floats in the player's pool.
    fn restricted(&self) -> usize {
        let seat = &self.state.players[self.player.index()];
        seat.restricted_mana_pool.0.len()
    }

    /// An action that isn't offered is refused and changes nothing.
    fn refuse(&mut self, action: Action) {
        self.next();
        let before = self.state.diagnostic_state_hash();
        let label = format!("{action:?}, {}", self.label());
        assert!(engine::step(&mut self.state, action).is_err(), "{label}");
        assert_eq!(self.state.diagnostic_state_hash(), before, "{label}");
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
                            | Action::ActivateManaAbilityWithCostTarget(id, _, _)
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
                assert_eq!(game.taps(scion), std::slice::from_ref(&action), "{label}");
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
                game.refuse(action.clone());
                game.set_colorless(254);
                assert_eq!(game.taps(token), std::slice::from_ref(&action), "{label}");
                game.act(action);
                assert_eq!(game.mana(), colorless(255), "{label}");
                assert!(game.battlefield(name).is_empty(), "{label}");
            }
        }
    }
}

/// The ability makes only {C}, and it can be used once. An answer from before
/// is refused afterwards.
#[test]
fn issue1651_a_scions_ability_works_once_and_only_for_colorless() {
    for mut game in games() {
        let scion = game.put(SCION, Zone::Battlefield);
        for color in [ManaColor::W, ManaColor::G] {
            game.refuse(Action::ActivateManaAbilityChoice(scion, color));
        }
        let action = Action::ActivateManaAbility(scion);
        game.act(action.clone());
        game.refuse(action);
        assert_eq!(game.mana(), colorless(1), "{}", game.label());
    }
}

/// Saheeli makes a tapped Sol Ring a copy of the Scion. It then has the
/// Scion's ability and not its own.
#[test]
fn issue1651_a_copy_of_a_scion_has_its_ability() {
    for mut game in games() {
        let ring = game.put("Sol Ring", Zone::Battlefield);
        let scion = game.put(SCION, Zone::Battlefield);
        game.state.objects.get_mut(ring).tapped = true;
        let label = game.label();
        assert!(game.taps(ring).is_empty(), "{label}");
        game.copy_with_saheeli(ring, scion);
        assert_eq!(game.battlefield(SCION), [ring, scion], "{label}");

        let action = Action::ActivateManaAbility(ring);
        assert_eq!(game.taps(ring), std::slice::from_ref(&action), "{label}");
        game.act(action);
        assert_eq!(game.mana(), colorless(1), "{label}");
        assert_eq!(game.battlefield(SCION), [scion], "{label}");
        assert_eq!(game.state.objects.get(ring).zone, Zone::Graveyard);
    }
}

/// The first chapter of Urza's Saga gives it "{T}: Add {C}", and it keeps
/// that as a copy of a Scion or Spawn. While it can be tapped, that ability
/// makes the mana. Tapped, or a creature that came this turn, it has only the
/// copied ability left and is sacrificed for that. Badgermole Cub adds {G}
/// for the tap and nothing for the sacrifice.
#[test]
fn issue1651_a_tapped_saga_that_copies_a_scion_is_sacrificed() {
    let green = ManaColor::G.pool_index();
    for name in [SCION, SPAWN] {
        for (tapped, new, cubs) in [
            (true, false, 0),
            (true, false, 1),
            (false, true, 1),
            (false, false, 0),
            (false, false, 1),
        ] {
            for mut game in games() {
                let saga = game.put("Urza's Saga", Zone::Hand);
                game.act(Action::PlayLand(saga));
                game.resolve(saga);
                assert_eq!(game.taps(saga), [Action::ActivateManaAbility(saga)]);
                let token = game.put(name, Zone::Battlefield);
                game.coat(saga);
                game.copy_with_saheeli(saga, token);
                for _ in 0..cubs {
                    game.put("Badgermole Cub", Zone::Battlefield);
                }
                let live = game.state.objects.get_mut(saga);
                live.tapped = tapped;
                live.summoning_sick = new;
                let label = format!(
                    "{name}, tapped {tapped}, new {new}, {cubs} Cubs, {}",
                    game.label()
                );
                let action = Action::ActivateManaAbility(saga);
                let mut made = colorless(0);
                if !tapped && !new {
                    assert_eq!(game.taps(saga), std::slice::from_ref(&action), "{label}");
                    game.act(action.clone());
                    made = colorless(1);
                    made[green] = cubs;
                    assert_eq!(game.mana(), made, "{label}");
                    assert!(game.state.objects.get(saga).tapped, "{label}");
                    assert!(game.battlefield(name).contains(&saga), "{label}");
                }
                assert_eq!(game.taps(saga), std::slice::from_ref(&action), "{label}");
                game.act(action.clone());
                made[ManaColor::C.pool_index()] += 1;
                assert_eq!(game.mana(), made, "{label}");
                assert_eq!(game.battlefield(name), [token], "{label}");
                assert_eq!(game.state.objects.get(saga).zone, Zone::Graveyard);
                game.refuse(action);
            }
        }
    }
}

/// With 254 colorless mana, only the Saga's tap beside Badgermole Cub makes
/// the {G} for Llanowar Elves: after the token's sacrifice the pool is full
/// and the tap doesn't fit. A player who is asked only when mana helps is
/// asked, whichever of the two is older. Without the Cub nothing helps, and
/// the window is passed.
#[test]
fn issue1651_a_window_opens_for_a_sagas_tap_beside_a_scion() {
    let green = ManaColor::G.pool_index();
    for name in [SCION, SPAWN] {
        for (saga_first, cub) in [(false, true), (true, true), (false, false), (true, false)] {
            for mut game in games() {
                let older = (!saga_first).then(|| game.put(name, Zone::Battlefield));
                let saga = game.put("Urza's Saga", Zone::Hand);
                let token = older.unwrap_or_else(|| game.put(name, Zone::Battlefield));
                game.put("Tuktuk Rubblefort", Zone::Battlefield);
                game.act(Action::PlayLand(saga));
                game.resolve(saga);
                game.coat(saga);
                game.copy_with_saheeli(saga, token);
                if cub {
                    game.put("Badgermole Cub", Zone::Battlefield);
                }
                let elves = game.put("Llanowar Elves", Zone::Hand);
                game.set_colorless(254);
                let label = format!(
                    "{name}, Saga first {saga_first}, Cub {cub}, {}",
                    game.label()
                );
                assert_eq!(saga.0 < token.0, saga_first, "{label}");
                let action = Action::ActivateManaAbility(saga);
                assert_eq!(game.taps(saga), std::slice::from_ref(&action), "{label}");
                assert!(!game.castable(elves), "{label}");

                let mut surface = HarnessSurfaceV2::new();
                let rules = [SeatPriorityWindowsV1::ActionWindowsV1; 2];
                surface.set_action_window_seats_v1(rules).unwrap();
                let mut later = game.state.clone();
                let decision = surface.next_decision(&mut later);
                let asked = later.step == Step::Main1
                    && matches!(
                        &decision,
                        SurfaceDecision::Decision(Decision::CastSpellOrPass { player, .. })
                            if *player == game.player
                    );
                assert_eq!(asked, cub, "{label}: {decision:?}");
                if cub {
                    game.act(action);
                    assert_eq!(game.mana()[green], 1, "{label}");
                    assert!(game.castable(elves), "{label}");
                }
            }
        }
    }
}

/// Katilda gives Urza "{T}: Add {U}", and Urza can also tap an untapped
/// artifact for {U}. While Urza can be tapped, Katilda's ability makes the
/// mana. Once Urza is tapped, or if Urza came this turn, an artifact pays.
#[test]
fn issue1651_a_tapped_urza_with_katilda_taps_an_artifact() {
    let blue = ManaColor::U.pool_index();
    for (tapped, new) in [(true, false), (false, true), (false, false)] {
        for mut game in games() {
            game.put("Katilda, Dawnhart Prime", Zone::Battlefield);
            let urza = game.put("Urza, Lord High Artificer", Zone::Battlefield);
            let ring = game.put("Sol Ring", Zone::Battlefield);
            let live = game.state.objects.get_mut(urza);
            live.tapped = tapped;
            live.summoning_sick = new;
            let label = format!("tapped {tapped}, new {new}, {}", game.label());
            let own = Action::ActivateManaAbility(urza);
            let mut made = 0;
            if !tapped && !new {
                assert_eq!(game.taps(urza), std::slice::from_ref(&own), "{label}");
                game.act(own.clone());
                made = 1;
                assert_eq!(game.mana()[blue], made, "{label}");
                assert!(game.state.objects.get(urza).tapped, "{label}");
                assert!(!game.state.objects.get(ring).tapped, "{label}");
            }
            let action = Action::ActivateManaAbilityWithCostTarget(urza, ManaColor::U, ring);
            assert_eq!(game.taps(urza), std::slice::from_ref(&action), "{label}");
            game.refuse(own);
            game.act(action);
            assert_eq!(game.mana()[blue], made + 1, "{label}");
            assert!(game.state.objects.get(ring).tapped, "{label}");
            assert!(game.taps(urza).is_empty(), "{label}");
        }
    }
}

/// The mana of these three is restricted, but as a copy of a Scion or Spawn
/// they make ordinary mana. The sacrifice ends the copy. That restricts
/// neither the new mana nor what was floating before: two ordinary mana, and
/// one restricted mana from another Powerstone. Nothing is tapped for it, so
/// Badgermole Cub adds no {G}.
#[test]
fn issue1651_a_sacrificed_copy_restricts_no_mana() {
    for name in [SCION, SPAWN] {
        for host in [
            "The Mightstone and Weakstone",
            "Powerstone Token",
            "Mishra's Workshop",
        ] {
            for (cub, mut game) in [false, true]
                .into_iter()
                .flat_map(|cub| games().map(move |game| (cub, game)))
            {
                let source = game.put(host, Zone::Battlefield);
                let token = game.put(name, Zone::Battlefield);
                game.coat(source);
                game.copy_with_saheeli(source, token);
                if cub {
                    game.put("Badgermole Cub", Zone::Battlefield);
                }
                let label = format!("{name}, {host}, Cub {cub}, {}", game.label());
                let wail = game.put("Warping Wail", Zone::Hand);
                assert!(!game.castable(wail), "{label}");
                game.set_colorless(2);
                let powerstone = game.put("Powerstone Token", Zone::Battlefield);
                game.act(Action::ActivateManaAbility(powerstone));
                assert_eq!(game.mana(), colorless(2), "{label}");
                assert_eq!(game.restricted(), 1, "{label}");
                assert!(game.castable(wail), "{label}");

                game.act(Action::ActivateManaAbility(source));
                assert_eq!(game.battlefield(name), [token], "{label}");
                assert_eq!(game.mana(), colorless(3), "{label}");
                assert_eq!(game.restricted(), 1, "{label}");
                assert!(game.castable(wail), "{label}");
            }
        }
    }
}

/// The Wondrous Wasp takes the ability away, and an opponent's Cursed Totem
/// stops it for every creature. The Spawn shows the same.
#[test]
fn issue1651_a_scion_can_lose_its_ability() {
    for name in [SCION, SPAWN] {
        for mut game in games() {
            let stung = game.put(name, Zone::Battlefield);
            let other = game.put(name, Zone::Battlefield);
            let wasp = game.put("The Wondrous Wasp", Zone::Hand);
            game.set_colorless(1);
            let blue = ManaColor::U.pool_index();
            game.state.players[game.player.index()].mana_pool[blue] = 1;
            game.act(Action::CastSpell(wasp));
            game.resolve(stung);
            let label = format!("{name}, {}", game.label());
            assert!(game.taps(stung).is_empty(), "{label}");
            game.refuse(Action::ActivateManaAbility(stung));
            let action = Action::ActivateManaAbility(other);
            assert_eq!(game.taps(other), std::slice::from_ref(&action), "{label}");

            game.put_for(game.player.opponent(), "Cursed Totem", Zone::Battlefield);
            assert!(game.taps(other).is_empty(), "{label}");
            game.refuse(action);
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

/// Paying for a spell never sacrifices a Scion unasked. Without other mana
/// the spell can't be cast until the player sacrifices the Scion. With an
/// Island the spell is paid automatically, and the Scion stays.
#[test]
fn issue1651_an_automatic_payment_leaves_a_scion_alone() {
    for mut game in games() {
        let scion = game.put(SCION, Zone::Battlefield);
        let ring = game.put("Sol Ring", Zone::Hand);
        let label = game.label();
        assert!(!game.castable(ring), "{label}");
        let mut other = Game {
            state: game.state.clone(),
            ..game
        };
        game.act(Action::ActivateManaAbility(scion));
        assert!(game.castable(ring), "{label}");

        let island = other.put("Island", Zone::Battlefield);
        assert!(other.castable(ring), "{label}");
        other.act(Action::CastSpell(ring));
        other.resolve(ring);
        assert!(other.state.objects.get(island).tapped, "{label}");
        assert_eq!(other.battlefield("Sol Ring"), [ring], "{label}");
        assert_eq!(other.battlefield(SCION), [scion], "{label}");
        assert_eq!(other.mana(), [0; 6], "{label}");
    }
}
