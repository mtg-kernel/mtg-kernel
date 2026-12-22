//! Ward on the token that a copied Sage of the Skies becomes (#1696).
//!
//! The token remembers which spell it was copied from. An opponent's spell
//! may target it (#970), and a ward given to it must then work as on any
//! other creature. Ward comes from five cards in this build.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::effect::{EffectBooleanChoicePurpose, EffectOp};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::state::{
    GameObject, GameState, ObjectStateV4, SpellCopyOriginV4, StackItemKind, StackTargetContractV4,
    Step, Target, Zone,
};
use serde_json::{json, Value};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const SAGE: &str = "Sage of the Skies";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// `active`'s first main phase, with schema 5's public observation.
fn game(active: PlayerId) -> GameState {
    let ids = vec![id("Island"); 20];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x1696,
    );
    state.active_player = active;
    state.priority_player = active;
    state.step = Step::Main1;
    mtg_kernel::rl::enable_public_shroud_v1(&mut state);
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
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
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        _ => panic!("helper zone"),
    }
    object
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}",
        state.stack
    );
    decision
}

fn reload(state: &GameState) -> GameState {
    let bytes = serde_json::to_vec(state).unwrap();
    let reloaded: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&reloaded).unwrap(), bytes);
    assert_eq!(reloaded.state_hash(), state.state_hash());
    reloaded
}

/// Takes `action` in the game and in a reload of it. Both must offer the same
/// decisions and reach the same state.
fn act(state: &mut GameState, action: Action) {
    let before = next(state);
    let mut reloaded = reload(state);
    assert_eq!(next(&mut reloaded), before);
    for game in [&mut *state, &mut reloaded] {
        engine::step(game, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }
    assert_eq!(next(state), next(&mut reloaded));
    assert_eq!(*state, reloaded);
}

/// Mana for one spell or ability, and what it costs.
type Mana<'a> = (&'a [ManaColor], u8);

fn add_mana(state: &mut GameState, player: PlayerId, (colored, generic): Mana) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += generic;
}

/// Passes until `player` has priority.
fn priority_to(state: &mut GameState, player: PlayerId) {
    for _ in 0..4 {
        match next(state) {
            Decision::CastSpellOrPass { player: now, .. } if now == player => return,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("expected priority, got {other:?}"),
        }
    }
    panic!("{player:?} never had priority");
}

/// `player` casts `name` at `targets`, and it waits on the stack with
/// whatever it triggered.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: Mana,
    targets: &[Target],
) -> ObjectId {
    let spell = put(state, player, name, Zone::Hand);
    add_mana(state, player, mana);
    priority_to(state, player);
    act(state, Action::CastSpell(spell));
    for &target in targets {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{name}: {legal_targets:?}");
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("{name}: expected its target, got {other:?}"),
        }
    }
    let decision = next(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{name}: {decision:?}"
    );
    assert_eq!(state.objects.get(spell).zone, Zone::Stack, "{name}");
    spell
}

/// Passes until `spell` has left the stack.
fn resolve(state: &mut GameState, spell: ObjectId) {
    for _ in 0..20 {
        let decision = next(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        if state.objects.get(spell).zone != Zone::Stack {
            return;
        }
        act(state, Action::Pass);
    }
    panic!("the spell never resolved");
}

/// A battlefield on which `owner`'s Sage of the Skies has copied itself.
#[derive(Clone)]
struct Sages {
    state: GameState,
    owner: PlayerId,
    /// The Lightning Bolt cast first, now in a graveyard.
    first_spell: ObjectId,
    card: ObjectId,
    token: ObjectId,
}

impl Sages {
    /// `owner` casts Lightning Bolt at the other player, then the Sage.
    fn new(owner: PlayerId) -> Self {
        let mut state = game(owner);
        let first_spell = cast(
            &mut state,
            owner,
            "Lightning Bolt",
            (&[ManaColor::R], 0),
            &[Target::Player(owner.opponent())],
        );
        resolve(&mut state, first_spell);
        let card = cast(&mut state, owner, SAGE, (&[ManaColor::W], 2), &[]);
        resolve(&mut state, card);
        let sages: Vec<ObjectId> = state.players[owner.index()].battlefield.clone();
        let [first, second] = sages[..] else {
            panic!("expected the Sage and its copy: {sages:?}");
        };
        let token = if first == card { second } else { first };
        for (sage, is_token) in [(card, false), (token, true)] {
            let live = state.objects.get(sage);
            assert_eq!(live.card_def, id(SAGE));
            assert_eq!(live.v4.is_token, is_token);
            assert_eq!(live.spell_copy_origin.is_some(), is_token);
        }
        Self {
            state,
            owner,
            first_spell,
            card,
            token,
        }
    }

    fn payer(&self) -> PlayerId {
        self.owner.opponent()
    }

    /// `owner` casts `name` at `host`, and it resolves.
    fn enchant(&mut self, name: &str, mana: Mana, host: ObjectId) {
        let targets = [Target::Object(host)];
        let aura = cast(&mut self.state, self.owner, name, mana, &targets);
        resolve(&mut self.state, aura);
        let attached = self.state.objects.get(aura).v4.attached_to;
        assert_eq!(attached.map(|link| link.object), Some(host), "{name}");
    }
}

#[derive(Clone, Copy)]
enum Cost {
    Mana(u8),
    Life(u8),
}

impl Cost {
    fn shown(self) -> Value {
        match self {
            Self::Mana(amount) => json!({"kind": "generic", "amount": amount}),
            Self::Life(amount) => json!({"kind": "life", "amount": amount}),
        }
    }
}

/// How the ward gets onto the Sage, what it costs, and the opponent's spell.
struct Ward {
    give: fn(&mut Sages, ObjectId),
    cost: Cost,
    spell: &'static str,
    spell_mana: Mana<'static>,
}

const BOLT: (&str, Mana) = ("Lightning Bolt", (&[ManaColor::R], 0));

const SHELTERED_BY_GHOSTS: Ward = Ward {
    give: |sages, host| sages.enchant("Sheltered by Ghosts", (&[ManaColor::W], 1), host),
    cost: Cost::Mana(2),
    spell: BOLT.0,
    spell_mana: BOLT.1,
};

/// Swift Reconfiguration makes the Sage an artifact, and no creature.
const HARDLIGHT_CONTAINMENT: Ward = Ward {
    give: |sages, host| {
        sages.enchant("Swift Reconfiguration", (&[ManaColor::W], 0), host);
        sages.enchant("Hardlight Containment", (&[ManaColor::W], 0), host);
    },
    cost: Cost::Mana(1),
    spell: "Disenchant",
    spell_mana: (&[ManaColor::W], 1),
};

const INNKEEPERS_TALENT: Ward = Ward {
    give: |sages, host| {
        let (state, owner) = (&mut sages.state, sages.owner);
        let talent = put(state, owner, "Innkeeper's Talent", Zone::Battlefield);
        add_mana(state, owner, (&[ManaColor::G], 0));
        priority_to(state, owner);
        act(state, Action::ActivateAbility(talent, 0));
        while !state.stack.is_empty() {
            act(state, Action::Pass);
        }
        state.objects.get_mut(host).counters.plus1_plus1 = 1;
    },
    cost: Cost::Mana(1),
    spell: BOLT.0,
    spell_mana: BOLT.1,
};

const COPPERCOAT_VANGUARD: Ward = Ward {
    give: |sages, _| {
        let owner = sages.owner;
        put(
            &mut sages.state,
            owner,
            "Coppercoat Vanguard",
            Zone::Battlefield,
        );
    },
    cost: Cost::Mana(1),
    spell: BOLT.0,
    spell_mana: BOLT.1,
};

const HEXING_SQUELCHER: Ward = Ward {
    give: |sages, _| {
        let owner = sages.owner;
        put(
            &mut sages.state,
            owner,
            "Hexing Squelcher",
            Zone::Battlefield,
        );
    },
    cost: Cost::Life(2),
    spell: BOLT.0,
    spell_mana: BOLT.1,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    CannotPay,
    Declines,
    Pays,
}

const ANSWERS: [Answer; 3] = [Answer::CannotPay, Answer::Declines, Answer::Pays];

/// The opponent's spell targets a Sage, and the ward trigger waits above it.
#[derive(Clone)]
struct Waiting {
    sages: Sages,
    host: ObjectId,
    spell: ObjectId,
    cost: Cost,
    /// The Sage as both players saw it when the ward triggered.
    host_shown: Value,
    life: i32,
}

impl Waiting {
    fn new(mut sages: Sages, host: ObjectId, ward: &Ward, can_pay: bool) -> Self {
        (ward.give)(&mut sages, host);
        let payer = sages.payer();
        match ward.cost {
            Cost::Mana(amount) if can_pay => add_mana(&mut sages.state, payer, (&[], amount)),
            Cost::Life(_) if !can_pay => sages.state.players[payer.index()].life = 1,
            _ => {}
        }
        let life = sages.state.players[payer.index()].life;
        let live = sages.state.objects.get(host);
        let seat = |player| if player == P0 { "p0" } else { "p1" };
        let host_shown = json!({"arena_id": host.0, "card_db_id": live.card_def,
            "controller": seat(live.controller), "owner": seat(live.owner),
            "zone": serde_json::to_value(live.zone).unwrap(),
            "zone_change_count": live.zone_change_count});
        let targets = [Target::Object(host)];
        let spell = cast(
            &mut sages.state,
            payer,
            ward.spell,
            ward.spell_mana,
            &targets,
        );
        let waiting = Self {
            sages,
            host,
            spell,
            cost: ward.cost,
            host_shown,
            life,
        };
        waiting.assert_trigger_waits(2);
        waiting
    }

    /// The ward trigger, from the targeted Sage, is on top of `size` items.
    fn assert_trigger_waits(&self, size: usize) {
        let stack = &self.sages.state.stack;
        assert_eq!(stack.len(), size);
        let trigger = &stack[size - 1];
        assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
        assert_eq!(
            (trigger.source, trigger.controller),
            (self.host, self.sages.owner)
        );
    }

    /// Only the payer is asked. They see the cost, the spell and the Sage as
    /// it was on the battlefield, and both answers name that Sage.
    fn assert_payment_shown(&self) {
        let mut state = self.sages.state.clone();
        let mut surface = PolicySurfaceV5::new();
        let decision = surface.next_decision(&mut state).unwrap();
        let payer = self.sages.payer();
        assert_eq!(decision.actor(&state), Some(payer));
        let observation =
            mtg_kernel::rl::observe_policy_v5(&state, &surface, payer, 0, 0, 0, 1).unwrap();
        let observation = serde_json::to_value(&observation).unwrap();
        let pending = &observation["projection"]["ward_payments"]["pending"];
        assert_eq!(pending["ward_source"], self.host_shown);
        assert_eq!(pending["cost"], self.cost.shown());
        let index = pending["targeting_stack_index"].as_u64().unwrap() as usize;
        let row = &observation["projection"]["stack"][index];
        assert_eq!(row["source"]["arena_id"], self.spell.0);
        let answers: Vec<(Value, Value)> =
            mtg_kernel::rl::legal_action_candidates_v5(&decision, &state)
                .unwrap()
                .into_iter()
                .map(|candidate| {
                    let record = serde_json::to_value(&candidate.record).unwrap();
                    let semantic = &record["semantic"];
                    (semantic["source"].clone(), semantic["value"].clone())
                })
                .collect();
        let expected = [false, true].map(|value| (self.host_shown.clone(), json!(value)));
        assert_eq!(answers, expected);
    }

    /// Plays until the stack is empty, with a reload before every action.
    /// Returns how many payments were asked for.
    fn finish(&mut self, answer: Answer) -> usize {
        let mut asked = 0;
        for _ in 0..30 {
            let action = match next(&mut self.sages.state) {
                Decision::CastSpellOrPass { .. } if self.sages.state.stack.is_empty() => {
                    return asked;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectBoolean {
                    purpose:
                        EffectBooleanChoicePurpose::CounterUnlessPaysGeneric { .. }
                        | EffectBooleanChoicePurpose::CounterUnlessPaysLife { .. },
                    ..
                } => {
                    self.assert_payment_shown();
                    asked += 1;
                    Action::ChooseEffectBoolean(answer == Answer::Pays)
                }
                other => panic!("unexpected decision: {other:?}"),
            };
            act(&mut self.sages.state, action);
        }
        panic!("the stack never emptied");
    }

    /// The payer's mana and life after `answer`.
    fn assert_paid(&self, answer: Answer) {
        let payer = &self.sages.state.players[self.sages.payer().index()];
        let left: u8 = payer.mana_pool.iter().sum();
        let (mana, life) = match (self.cost, answer) {
            (Cost::Mana(amount), Answer::Declines) => (amount, 0),
            (Cost::Life(amount), Answer::Pays) => (0, amount),
            _ => (0, 0),
        };
        assert_eq!(left, mana, "{answer:?}");
        assert_eq!(payer.life, self.life - i32::from(life), "{answer:?}");
    }
}

/// Without the cost, the ward counters the spell and nobody is asked. With
/// it, declining counters the spell and paying lets it resolve.
fn check_ward(ward: &Ward, on: fn(&Sages) -> ObjectId) {
    for owner in [P0, P1] {
        for answer in ANSWERS {
            let sages = Sages::new(owner);
            let host = on(&sages);
            let mut waiting = Waiting::new(sages, host, ward, answer != Answer::CannotPay);
            let asked = waiting.finish(answer);
            let at = format!("{owner:?}'s Sage, {answer:?}");
            assert_eq!(asked, usize::from(answer != Answer::CannotPay), "{at}");
            waiting.assert_paid(answer);
            let objects = &waiting.sages.state.objects;
            assert_eq!(objects.get(waiting.spell).zone, Zone::Graveyard, "{at}");
            let sage = objects.get(host);
            let hit = sage.zone != Zone::Battlefield || sage.damage == 3;
            assert_eq!(hit, answer == Answer::Pays, "{at}: the spell resolved");
        }
    }
}

#[test]
fn issue1696_a_copied_sage_has_ward_from_sheltered_by_ghosts() {
    check_ward(&SHELTERED_BY_GHOSTS, |sages| sages.token);
}

#[test]
fn issue1696_a_copied_sage_has_ward_from_hardlight_containment() {
    check_ward(&HARDLIGHT_CONTAINMENT, |sages| sages.token);
}

#[test]
fn issue1696_a_copied_sage_has_ward_from_innkeepers_talent() {
    check_ward(&INNKEEPERS_TALENT, |sages| sages.token);
}

#[test]
fn issue1696_a_copied_sage_has_ward_from_coppercoat_vanguard() {
    check_ward(&COPPERCOAT_VANGUARD, |sages| sages.token);
}

#[test]
fn issue1696_a_copied_sage_has_ward_from_hexing_squelcher() {
    check_ward(&HEXING_SQUELCHER, |sages| sages.token);
}

/// The Sage card is no copy. Its ward works today and must stay the same.
#[test]
fn issue1696_the_sage_card_has_ward_from_every_source() {
    for ward in [
        SHELTERED_BY_GHOSTS,
        HARDLIGHT_CONTAINMENT,
        INNKEEPERS_TALENT,
        COPPERCOAT_VANGUARD,
        HEXING_SQUELCHER,
    ] {
        check_ward(&ward, |sages| sages.card);
    }
}

/// The token's owner exiles it or returns it to their hand while its ward
/// waits. The ward no longer needs the token (113.7a): it still asks for its
/// payment, and it names the token as it was on the battlefield.
#[test]
fn issue1696_the_ward_of_a_copied_sage_resolves_after_the_sage_left() {
    let removals: [(&str, Mana); 2] = [
        ("Swords to Plowshares", (&[ManaColor::W], 0)),
        ("Snap", (&[ManaColor::U], 1)),
    ];
    for owner in [P0, P1] {
        for ward in [SHELTERED_BY_GHOSTS, HEXING_SQUELCHER] {
            for (removal, mana) in removals {
                for answer in ANSWERS {
                    let sages = Sages::new(owner);
                    let token = sages.token;
                    let can_pay = answer != Answer::CannotPay;
                    let mut waiting = Waiting::new(sages, token, &ward, can_pay);
                    let state = &mut waiting.sages.state;
                    let removal = cast(state, owner, removal, mana, &[Target::Object(token)]);
                    resolve(state, removal);
                    let sage = state.objects.get(token);
                    assert_ne!(sage.zone, Zone::Battlefield);
                    waiting.assert_trigger_waits(2);

                    let asked = waiting.finish(answer);
                    let at = format!("{owner:?}'s Sage, {answer:?}");
                    assert_eq!(asked, usize::from(can_pay), "{at}");
                    waiting.assert_paid(answer);
                    let spell = waiting.sages.state.objects.get(waiting.spell);
                    assert_eq!(spell.zone, Zone::Graveyard, "{at}");
                }
            }
        }
    }
}

/// The token's owner counters the Bolt while the ward waits above it. The
/// ward has nothing left to counter and asks for no payment.
fn after_counterspell(owner: PlayerId, ward: &Ward) -> Waiting {
    let sages = Sages::new(owner);
    let token = sages.token;
    let mut waiting = Waiting::new(sages, token, ward, true);
    let counterspell = cast(
        &mut waiting.sages.state,
        owner,
        "Counterspell",
        (&[ManaColor::U, ManaColor::U], 0),
        &[Target::Object(waiting.spell)],
    );
    resolve(&mut waiting.sages.state, counterspell);
    let spell = waiting.sages.state.objects.get(waiting.spell);
    assert_eq!(spell.zone, Zone::Graveyard);
    waiting.assert_trigger_waits(1);
    waiting
}

#[test]
fn issue1696_the_ward_of_a_copied_sage_does_nothing_after_the_spell_left() {
    for owner in [P0, P1] {
        for ward in [SHELTERED_BY_GHOSTS, HEXING_SQUELCHER] {
            let mut waiting = after_counterspell(owner, &ward);
            assert_eq!(waiting.finish(Answer::Pays), 0, "{owner:?}'s Sage");
            // As if the payment had been declined: nothing was paid.
            waiting.assert_paid(Answer::Declines);
            let token = waiting.sages.state.objects.get(waiting.host);
            assert_eq!((token.zone, token.damage), (Zone::Battlefield, 0));
        }
    }
}

/// The ward's record of the permanent it belongs to.
fn ward_record(state: &mut GameState) -> &mut StackTargetContractV4 {
    match &mut state.stack.last_mut().unwrap().inline_effect {
        Some(
            EffectOp::CounterUnlessPaysGeneric { ward_target, .. }
            | EffectOp::CounterUnlessPaysLifeWithChoice { ward_target, .. },
        ) => ward_target,
        other => panic!("expected a ward trigger, got {other:?}"),
    }
}

fn copied_from(record: &mut StackTargetContractV4) -> &mut Option<SpellCopyOriginV4> {
    match record {
        StackTargetContractV4::Object {
            spell_copy_origin, ..
        } => spell_copy_origin,
        other => panic!("expected a permanent, got {other:?}"),
    }
}

/// Passes until the game stops or refuses to go on. Nobody may be asked to
/// pay, and the ward may not leave the stack.
fn assert_refused(mut state: GameState, what: &str) {
    let ward = state.stack.last().unwrap().v4.stack_item_id;
    for _ in 0..6 {
        match engine::advance_until_decision(&mut state) {
            Decision::Halted { .. } => return,
            Decision::CastSpellOrPass { .. }
                if state.stack.iter().any(|item| item.v4.stack_item_id == ward) => {}
            other => panic!("{what} was accepted: {other:?}"),
        }
        if engine::step(&mut state, Action::Pass).is_err() {
            return;
        }
    }
    panic!("{what}: the game never stopped");
}

/// A ward whose record doesn't belong to its permanent stops the game, with
/// its target on the stack and after that target was countered.
#[test]
fn issue1696_a_ward_record_of_another_permanent_is_refused() {
    type Change = fn(&mut GameState, &Sages);
    let changes: [(&str, Change); 7] = [
        ("a record without the copied spell", |state, _| {
            *copied_from(ward_record(state)) = None;
        }),
        ("a record of a copy of another spell", |state, sages| {
            let origin = copied_from(ward_record(state)).as_mut().unwrap();
            origin.parent = sages.first_spell;
        }),
        ("a record of a copy from another cast", |state, _| {
            let origin = copied_from(ward_record(state)).as_mut().unwrap();
            origin.parent_stack_zone_change_count += 1;
        }),
        ("a record of the Sage card", |state, sages| {
            let StackTargetContractV4::Object { object, .. } = ward_record(state) else {
                panic!("expected a permanent");
            };
            *object = sages.card;
        }),
        ("a record of a later token", |state, _| {
            let StackTargetContractV4::Object {
                zone_change_count, ..
            } = ward_record(state)
            else {
                panic!("expected a permanent");
            };
            *zone_change_count += 1;
        }),
        ("a record of the other player's token", |state, _| {
            let StackTargetContractV4::Object { controller, .. } = ward_record(state) else {
                panic!("expected a permanent");
            };
            *controller = controller.opponent();
        }),
        // The token, the ward and the Bolt agree, but the spell that they
        // name was never a Sage.
        ("a token made from another spell", |state, sages| {
            let origin = &mut state.objects.get_mut(sages.token).spell_copy_origin;
            origin.as_mut().unwrap().parent = sages.first_spell;
            let forged = *origin;
            *copied_from(ward_record(state)) = forged;
            for item in &mut state.stack {
                for target in &mut item.v4.target_contracts {
                    *copied_from(target) = forged;
                }
            }
        }),
    ];
    for owner in [P0, P1] {
        for ward in [SHELTERED_BY_GHOSTS, HEXING_SQUELCHER] {
            let sages = Sages::new(owner);
            let token = sages.token;
            for (at, waiting) in [
                (
                    "the Bolt waits",
                    Waiting::new(sages.clone(), token, &ward, true),
                ),
                ("the Bolt is gone", after_counterspell(owner, &ward)),
            ] {
                for (what, change) in changes {
                    let mut state = waiting.sages.state.clone();
                    change(&mut state, &waiting.sages);
                    assert_refused(state, &format!("{at}: {what}"));
                }
            }

            // The Sage card was no copy, so its ward can't name one.
            let origin = sages.state.objects.get(token).spell_copy_origin;
            assert!(origin.is_some());
            let card = sages.card;
            let mut state = Waiting::new(sages, card, &ward, true).sages.state;
            *copied_from(ward_record(&mut state)) = origin;
            assert_refused(state, "the Sage card's ward as a copy's");
        }
    }
}
