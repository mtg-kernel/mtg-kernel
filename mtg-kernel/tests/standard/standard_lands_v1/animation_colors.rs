//! Land animation colors at targeting, resolution and cleanup.

use super::*;
use mtg_kernel::card_def::{mana_colors_mask, TargetSpec};
use mtg_kernel::combat_damage_v1::enable_foundations_combat_v1;
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1;
use mtg_kernel::state::StackItemKind;
use mtg_kernel::surface::{SurfaceAction, SurfaceDecision};
use mtg_kernel::surface_v2::{HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode};
use ManaColor::{B, C, G, R, U, W};

// Float exactly the printed cost for each activation. C pays generic costs.
const VINESTALK_MANA: &[ManaColor] = &[C, C, C, G, U];
const REEF_MANA: &[ManaColor] = &[C, C, U, B];

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

// Keep the same two games throughout. Only the second one crosses JSON at
// every decision, including priority with a paid activation on the stack.
#[derive(Clone)]
struct Replay {
    live: GameState,
    restored: GameState,
    decision: Decision,
}

impl Replay {
    fn new(mut live: GameState) -> Self {
        let decision = next(&mut live);
        let mut restored = reload(&live);
        assert_eq!(next(&mut restored), decision);
        assert_eq!(live, restored);
        Self {
            live,
            restored,
            decision,
        }
    }

    fn advance(&mut self) {
        self.decision = next(&mut self.live);
        assert_eq!(next(&mut self.restored), self.decision);
        self.restored = reload(&self.restored);
        assert_eq!(next(&mut self.restored), self.decision);
        assert_eq!(self.live, self.restored);
    }

    fn act(&mut self, action: Action) {
        engine::step(&mut self.live, action.clone())
            .unwrap_or_else(|err| panic!("{action:?} at {:?}: {err}", self.decision));
        if let Action::ActivateAbility(source, index) = action {
            let pending = self.live.engine.pending_activation.as_ref().unwrap();
            assert_eq!((pending.source, pending.ability_index), (source, index));
        }
        engine::step(&mut self.restored, action).unwrap();
        if self.live.engine.pending_activation.is_some() {
            // Resume the announcement before the driver takes payment, too.
            self.restored = reload(&self.restored);
            assert_eq!(self.live, self.restored);
        }
        self.advance();
    }

    fn pass_both(&mut self) {
        self.act(Action::Pass);
        self.act(Action::Pass);
    }

    fn float(&mut self, player: PlayerId, mana: &[ManaColor]) {
        for state in [&mut self.live, &mut self.restored] {
            assert_eq!(pool(state, player), [0; 6]);
            for color in mana {
                state.players[player.index()].mana_pool[color.pool_index()] += 1;
            }
        }
        self.advance();
    }

    fn target(&mut self, source: ObjectId, target: ObjectId) {
        let target = Target::Object(target);
        assert!(matches!(&self.decision,
            Decision::ChooseTargets { spell, legal_targets, .. }
                if *spell == source && legal_targets.contains(&target)
        ));
        self.act(Action::ChooseTarget(target));
    }

    fn cast_at_only_target(&mut self, spell: ObjectId, target: ObjectId, mode: u8) {
        let player = self.live.objects.get(spell).owner;
        assert!(matches!(&self.decision,
            Decision::CastSpellOrPass { player: p, castable_spells, .. }
                if *p == player && castable_spells.contains(&spell)
        ));
        self.act(Action::CastSpell(spell));
        let target = Target::Object(target);
        assert_eq!(
            self.decision,
            Decision::ChooseTargets {
                player,
                spell,
                remaining: 1,
                legal_targets: vec![target],
                can_finish: false,
            }
        );
        self.act(Action::ChooseTarget(target));
        assert_eq!(pool(&self.live, player), [0; 6]);
        assert_eq!(self.live.stack.len(), 1);
        let item = &self.live.stack[0];
        assert_eq!(item.kind, StackItemKind::Spell);
        assert_eq!(item.source, spell);
        assert_eq!(item.mode_chosen, mode);
        assert_eq!(item.targets, [target]);
    }

    fn resolve_spell(&mut self, spell: ObjectId) {
        assert_eq!(self.live.stack.len(), 1);
        assert_eq!(self.live.stack[0].source, spell);
        self.pass_both();
        assert!(self.live.stack.is_empty());
        assert_eq!(self.live.objects.get(spell).zone, Zone::Graveyard);
    }

    fn activate(
        &mut self,
        source: ObjectId,
        index: u8,
        cost: &[ManaColor],
        target: Option<ObjectId>,
    ) {
        let player = self.live.objects.get(source).controller;
        if self.live.priority_player != player {
            self.act(Action::Pass);
        }
        if !cost.is_empty() {
            self.float(player, cost);
        }
        assert!(matches!(&self.decision,
            Decision::CastSpellOrPass { player: p, activatable_abilities, .. }
                if *p == player && activatable_abilities.contains(&(source, index))
        ));
        self.act(Action::ActivateAbility(source, index));
        if let Some(target) = target {
            self.target(source, target);
        }
        assert_eq!(pool(&self.live, player), [0; 6]);
        assert!(matches!(self.decision, Decision::CastSpellOrPass { .. }));
        let top = self.live.stack.last().unwrap();
        assert_eq!(top.kind, StackItemKind::ActivatedAbility);
        assert_eq!(top.source, source);
        assert_eq!(top.v4.activated_ability_index, Some(index));
    }

    fn colors(&self, id: ObjectId, expected: &[ManaColor]) {
        for state in [&self.live, &self.restored] {
            assert_eq!(state.objects.get(id).zone, Zone::Battlefield);
            assert_eq!(
                (
                    engine::object_color_mask(state, id),
                    engine::object_is_monocolored(state, id)
                ),
                (mana_colors_mask(expected), expected.len() == 1),
                "{id:?} should be {expected:?} at {:?}",
                state.step
            );
        }
    }

    fn animate(&mut self, land: ObjectId, cost: &[ManaColor], prior: &[ManaColor]) {
        let before = self.live.objects.get(land).v4.animation_timestamp;
        self.activate(land, 0, cost, None);
        self.colors(land, prior);
        assert_eq!(self.live.objects.get(land).v4.animation_timestamp, before);
        self.pass_both();
        let object = self.live.objects.get(land);
        assert!(object.v4.animation_timestamp > before);
        assert!(!object.tapped);
        assert!(engine::object_has_type(
            &self.live,
            land,
            CardType::Creature
        ));
    }

    fn through_cleanup(&mut self, land: ObjectId) {
        let active = self.live.active_player;
        let generation = self.live.objects.get(land).zone_change_count;
        assert_eq!(self.live.step, Step::Main2);
        self.pass_both();
        self.pass_both();
        assert_eq!(self.live.active_player, active.opponent());
        assert_eq!(self.live.step, Step::Upkeep);
        let object = self.live.objects.get(land);
        assert_eq!(object.zone_change_count, generation);
        assert!(object.v4.animation_timestamp.is_none());
        assert!(engine::object_has_type(&self.live, land, CardType::Land));
        assert!(!engine::object_has_type(
            &self.live,
            land,
            CardType::Creature
        ));
    }
}

struct Cauldron {
    artifact: ObjectId,
    donor: ObjectId,
}

impl Cauldron {
    fn put(state: &mut GameState, player: PlayerId) -> Self {
        Self {
            artifact: put(state, player, "Agatha's Soul Cauldron", Zone::Battlefield),
            donor: put(state, player, "Surge Engine", Zone::Graveyard),
        }
    }

    fn grant(&self, game: &mut Replay, land: ObjectId) {
        game.activate(self.artifact, 0, &[], Some(self.donor));
        assert!(game.live.objects.get(self.artifact).tapped);
        game.pass_both();
        assert_eq!(game.live.objects.get(self.donor).zone, Zone::Exile);
        game.target(self.artifact, land);
        game.pass_both();
        assert_eq!(game.live.objects.get(land).counters.plus1_plus1, 1);
        assert!(!engine::has_effective_keyword(
            &game.live,
            land,
            Keywords::DEFENDER
        ));
    }

    fn blue(&self, game: &mut Replay, land: ObjectId) {
        // One reserved slot follows the printed abilities. Surge's second
        // ability is already legal without buying the first one.
        let printed = CARD_DEFS[game.live.objects.get(land).card_def as usize]
            .activated_abilities
            .len();
        game.activate(land, printed as u8 + 2, &[C, C, U], None);
        let grant = game.live.stack.last().unwrap().v4.cauldron_grant.0.unwrap();
        assert_eq!(grant.host.source, land);
        assert_eq!((grant.donor.source, grant.local_index), (self.donor, 1));
        game.pass_both();
        game.colors(land, &[U]);
    }
}

#[test]
fn ordinary_vinestalk_loses_both_colors_at_cleanup() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_at(player, Step::Main2);
        let land = put(&mut state, player, "Restless Vinestalk", Zone::Battlefield);
        let mut game = Replay::new(state);
        game.colors(land, &[]);
        game.animate(land, VINESTALK_MANA, &[]);
        game.colors(land, &[G, U]);
        game.through_cleanup(land);
        game.colors(land, &[]);
    }
}

#[test]
fn vinestalk_and_granted_surge_blue_follow_resolution_order() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_at(player, Step::Main2);
        let land = put(&mut state, player, "Restless Vinestalk", Zone::Battlefield);
        let cauldron = Cauldron::put(&mut state, player);
        let mut game = Replay::new(state);
        game.colors(land, &[]);
        game.animate(land, VINESTALK_MANA, &[]);
        game.colors(land, &[G, U]);
        cauldron.grant(&mut game, land);
        game.colors(land, &[G, U]);

        let mut blue_last = game.clone();
        blue_last.animate(land, VINESTALK_MANA, &[G, U]);
        blue_last.colors(land, &[G, U]);
        cauldron.blue(&mut blue_last, land);
        blue_last.through_cleanup(land);
        blue_last.colors(land, &[U]);

        cauldron.blue(&mut game, land);
        game.animate(land, VINESTALK_MANA, &[U]);
        game.colors(land, &[G, U]);
        game.through_cleanup(land);
        game.colors(land, &[U]);
        assert_eq!(game.live.objects.get(land).counters.plus1_plus1, 1);
    }
}

#[test]
fn foundry_animation_without_a_color_instruction_keeps_surge_blue() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_at(player, Step::Main2);
        let land = put(&mut state, player, "Mishra's Foundry", Zone::Battlefield);
        let cauldron = Cauldron::put(&mut state, player);
        let mut game = Replay::new(state);
        game.animate(land, &[C, C], &[]);
        game.colors(land, &[]);
        cauldron.grant(&mut game, land);
        cauldron.blue(&mut game, land);
        game.animate(land, &[C, C], &[U]);
        game.colors(land, &[U]);
    }
}

#[test]
fn skrelv_allows_blue_vinestalk_to_block_until_it_turns_green_again() {
    for attacker in [PlayerId::P0, PlayerId::P1] {
        let defender = attacker.opponent();
        let mut state = ready_at(attacker, Step::Main1);
        let skrelv = put(
            &mut state,
            attacker,
            "Skrelv, Defector Mite",
            Zone::Battlefield,
        );
        let hajar = put(
            &mut state,
            attacker,
            "Hajar, Loyal Bodyguard",
            Zone::Battlefield,
        );
        let land = put(
            &mut state,
            defender,
            "Restless Vinestalk",
            Zone::Battlefield,
        );
        let brute = put(&mut state, defender, "Gingerbrute", Zone::Battlefield);
        let cauldron = Cauldron::put(&mut state, defender);
        let mut game = Replay::new(state);
        game.activate(skrelv, 0, &[W], Some(hajar));
        game.pass_both();
        assert!(matches!(
            game.decision,
            Decision::ChooseEffectOption {
                option_count: 5,
                ..
            }
        ));
        game.act(Action::ChooseEffectOption(G.pool_index() as u16));
        let rules = mtg_kernel::standard_legends_v1::characteristics(&game.live, hajar).unwrap();
        assert_eq!(rules.cant_be_blocked_by_color_mask, mana_colors_mask(&[G]));
        game.pass_both(); // Beginning of combat.
        game.pass_both(); // Declare attackers.
        game.act(Action::DeclareAttackers(vec![hajar]));

        game.animate(land, VINESTALK_MANA, &[]);
        cauldron.grant(&mut game, land);
        cauldron.blue(&mut game, land);
        let check_blockers = |mut branch: Replay, expected: Vec<ObjectId>| {
            assert_eq!(branch.live.step, Step::DeclareAttackers);
            assert!(!branch.live.objects.get(land).tapped);
            branch.pass_both();
            let Decision::DeclareBlockers {
                player,
                attackers,
                legal_blockers,
            } = branch.decision
            else {
                panic!("expected blockers, got {:?}", branch.decision);
            };
            assert_eq!(player, defender);
            assert_eq!(attackers, [hajar]);
            assert_eq!(legal_blockers, [(hajar, expected)]);
        };
        check_blockers(game.clone(), vec![land, brute]);
        game.animate(land, VINESTALK_MANA, &[U]);
        check_blockers(game, vec![brute]);
    }
}

/// An animated land with more paid activations on the stack. Collector's Cage
/// has just put Witness Protection on it in response.
struct PendingLand {
    game: Replay,
    land: ObjectId,
    aura: ObjectId,
    attached: u64,
}

fn reef_pending_under_witness(state: GameState, player: PlayerId, waiting: usize) -> PendingLand {
    land_pending_under_witness(
        state,
        player,
        ("Restless Reef", REEF_MANA, &[U, B], 4),
        waiting,
    )
}

/// The land called `name` costs `cost` to animate, which gives it `colors` and
/// `power`. `waiting` of those activations are on the stack.
fn land_pending_under_witness(
    mut state: GameState,
    player: PlayerId,
    (name, cost, colors, power): (&str, &[ManaColor], &[ManaColor], i32),
    waiting: usize,
) -> PendingLand {
    let land = put(&mut state, player, name, Zone::Battlefield);
    let one = put(&mut state, player, "Gingerbrute", Zone::Battlefield);
    let two = put(&mut state, player, "Gingerbrute", Zone::Battlefield);
    let cage = put(&mut state, player, "Collector's Cage", Zone::Hand);
    let aura = put(&mut state, player, "Witness Protection", Zone::Library);
    let mut game = Replay::new(state);
    game.float(player, &[C, W]);
    game.act(Action::CastSpell(cage));
    assert_eq!(pool(&game.live, player), [0; 6]);
    game.pass_both(); // Cage enters.
    game.pass_both(); // Hideaway 5.
    let Decision::ChooseEffectTargets {
        source,
        legal_targets,
        ..
    } = &game.decision
    else {
        panic!("expected hideaway, got {:?}", game.decision);
    };
    assert_eq!(*source, cage);
    assert_eq!(legal_targets.len(), 5);
    assert!(legal_targets.contains(&Target::Object(aura)));
    game.act(Action::ChooseEffectTarget(Target::Object(aura)));
    assert_eq!(game.live.objects.get(aura).zone, Zone::Exile);
    assert!(game.live.objects.get(aura).v4.face_down_v1.is_some());

    game.animate(land, cost, &[]);
    game.colors(land, colors);
    let first = game.live.objects.get(land).v4.animation_timestamp.unwrap();
    for _ in 0..waiting {
        game.activate(land, 0, cost, None);
        game.colors(land, colors);
    }
    let pending = game.live.stack.last().unwrap().v4.stack_item_id;
    game.activate(cage, 0, &[C], Some(two));
    assert!(game.live.objects.get(cage).tapped);
    game.pass_both();
    assert_eq!(
        [one, two, land].map(|id| engine::effective_power(&game.live, id)),
        [1, 2, power]
    );
    assert!(
        matches!(game.decision, Decision::ChooseEffectBoolean { source, .. } if source == cage)
    );
    game.act(Action::ChooseEffectBoolean(true));
    game.target(aura, land);
    assert_eq!(game.live.stack.len(), waiting + 1);
    assert_eq!(game.live.stack[waiting].kind, StackItemKind::Spell);
    assert_eq!(game.live.stack[waiting].source, aura);
    game.pass_both();
    assert_eq!(game.live.stack.len(), waiting);
    assert_eq!(game.live.stack[waiting - 1].v4.stack_item_id, pending);
    assert!(game.live.objects.get(land).attachments.contains(&aura));
    let attached = game.live.objects.get(aura).v4.layer_timestamp.unwrap();
    assert!(attached > first);
    game.colors(land, &[G, W]);
    PendingLand {
        game,
        land,
        aura,
        attached,
    }
}

#[test]
fn pending_reef_animation_sets_blue_black_after_hidden_witness_protection() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let PendingLand {
            mut game,
            land: reef,
            aura,
            attached,
        } = reef_pending_under_witness(ready_at(player, Step::Main1), player, 1);
        game.pass_both();
        assert!(game.live.stack.is_empty());
        assert!(game.live.objects.get(reef).attachments.contains(&aura));
        assert!(game.live.objects.get(reef).v4.animation_timestamp.unwrap() > attached);
        game.colors(reef, &[U, B]);
    }
}

/// The later activation applies after the Aura in layers 4, 6 and 7b (CR
/// 613.7). "It's still a land" retains every earlier type and subtype (CR
/// 205.1b), so Shark joins the Aura's Citizen. It does not give back the
/// Land type the Aura had already removed.
#[test]
fn issue1442_later_reef_activation_keeps_deathtouch_and_shark_over_witness_protection() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_at(player, Step::Main1);
        let angler = put(
            &mut state,
            player.opponent(),
            "Gurmag Angler",
            Zone::Battlefield,
        );
        let PendingLand {
            mut game,
            land: reef,
            aura,
            attached,
        } = reef_pending_under_witness(state, player, 1);
        let generation = game.live.objects.get(reef).zone_change_count;
        let check = |game: &Replay, animated: bool| {
            for state in [&game.live, &game.restored] {
                let object = state.objects.get(reef);
                assert_eq!(object.zone, Zone::Battlefield);
                assert_eq!(object.zone_change_count, generation);
                assert_eq!(object.attachments, [aura]);
                assert_eq!(
                    engine::has_effective_keyword(state, reef, Keywords::DEATHTOUCH),
                    animated
                );
                assert_eq!(
                    engine::effective_keywords(state, reef, Keywords::DEATHTOUCH)
                        .has(Keywords::DEATHTOUCH),
                    animated
                );
                let mut subtypes = vec![Subtype::Citizen.stable_id()];
                if animated {
                    subtypes.push(Subtype::Shark.stable_id());
                }
                subtypes.sort_unstable();
                assert_eq!(engine::effective_subtype_ids(state, reef), subtypes);
                let size = if animated { 4 } else { 1 };
                assert_eq!(engine::effective_power(state, reef), size);
                assert_eq!(engine::effective_toughness(state, reef), size);
                assert!(engine::object_has_type(state, reef, CardType::Creature));
                assert!(!engine::object_has_type(state, reef, CardType::Land));
            }
        };
        // The Aura is later than the first activation.
        check(&game, false);
        game.pass_both();
        assert!(game.live.stack.is_empty());
        assert!(game.live.objects.get(reef).v4.animation_timestamp.unwrap() > attached);
        check(&game, true);
        game.colors(reef, &[U, B]);

        // The printed abilities stay lost, even with mana for a third activation.
        let mut paid = game.clone();
        paid.float(player, REEF_MANA);
        let Decision::CastSpellOrPass {
            mana_abilities,
            activatable_abilities,
            ..
        } = &paid.decision
        else {
            panic!("expected priority, got {:?}", paid.decision);
        };
        assert!(!mana_abilities.contains(&reef));
        assert!(activatable_abilities.iter().all(|&(id, _)| id != reef));

        // Four deathtouch damage destroys a 5/5 blocker.
        let mut combat = game.clone();
        combat.pass_both(); // Beginning of combat.
        combat.pass_both(); // Declare attackers.
        combat.act(Action::DeclareAttackers(vec![reef]));
        // Reef's printed attack trigger is lost, too.
        assert!(combat.live.stack.is_empty());
        combat.pass_both();
        assert!(matches!(
            combat.decision,
            Decision::DeclareBlockers { player: p, .. } if p == player.opponent()
        ));
        combat.act(Action::DeclareBlockers(vec![(angler, reef)]));
        combat.pass_both();
        for id in [angler, reef] {
            assert_eq!(combat.live.objects.get(id).zone, Zone::Graveyard);
        }

        while game.live.active_player == player {
            let action = match &game.decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                other => panic!("unexpected decision: {other:?}"),
            };
            game.act(action);
        }
        let ended = game.live.objects.get(reef).v4.animation_timestamp;
        assert_eq!(ended, None);
        check(&game, false);
        game.colors(reef, &[G, W]);
    }
}

/// The same Reef, blocked by Gurmag Angler and Llanowar Elves, deals its damage
/// to the Elves. Without deathtouch, a game saved before #1442 kept five as
/// lethal for the Angler. That matters only for trample, which Reef doesn't
/// have, so the choice goes on as in a new save.
#[test]
fn issue1442_an_old_save_with_another_lethal_amount_plays_on_without_trample() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        let mut state = ready_at(player, Step::Main1);
        enable_foundations_combat_v1(&mut state).unwrap();
        let blockers = ["Gurmag Angler", "Llanowar Elves"]
            .map(|name| put(&mut state, opponent, name, Zone::Battlefield));
        let PendingLand {
            mut game,
            land: reef,
            ..
        } = reef_pending_under_witness(state, player, 1);
        game.pass_both();
        game.pass_both(); // Beginning of combat.
        game.pass_both(); // Declare attackers.
        game.act(Action::DeclareAttackers(vec![reef]));
        game.pass_both();
        game.act(Action::DeclareBlockers(
            blockers.map(|blocker| (blocker, reef)).to_vec(),
        ));
        game.pass_both();

        let mut old = serde_json::to_value(&game.live).unwrap();
        let damage = &mut old["engine"]["combat"]["foundations_v1"]["pending"]["creatures"][0];
        assert_eq!(damage["trample"], false);
        let lethal = &mut damage["recipients"][0]["lethal"];
        assert_eq!(*lethal, 1);
        *lethal = 5.into();
        let old: GameState = serde_json::from_value(old).unwrap();
        for mut loaded in [old, reload(&game.live)] {
            for maximum in [4, 2, 1] {
                match next(&mut loaded) {
                    Decision::ChooseCombatDamageRange {
                        player: chooser,
                        recipient,
                        minimum,
                        maximum: most,
                        ..
                    } => {
                        assert_eq!(chooser, player);
                        assert_eq!(recipient, Target::Object(blockers[0]));
                        assert_eq!((minimum, most), (0, maximum));
                    }
                    other => panic!("expected the Angler's damage, got {other:?}"),
                }
                let less = Action::ChooseCombatDamageRange { upper_half: false };
                engine::step(&mut loaded, less).unwrap();
            }
            next(&mut loaded);
            assert_eq!(loaded.objects.get(blockers[0]).zone, Zone::Battlefield);
            assert_eq!(loaded.objects.get(blockers[0]).damage, 0);
            assert_eq!(loaded.objects.get(blockers[1]).zone, Zone::Graveyard);
            assert_eq!(loaded.objects.get(reef).zone, Zone::Graveyard);
        }
    }
}

/// Tishana's Tidebinder counters another activation of the same Reef and
/// takes its abilities. That is later than the animation, so the Shark has no
/// deathtouch any more (CR 613.7) and Gurmag Angler survives it.
#[test]
fn issue1442_a_later_tidebinder_takes_deathtouch_from_a_reef_over_witness_protection() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        let mut state = ready_at(player, Step::Main1);
        let angler = put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield);
        let tidebinder = put(&mut state, opponent, "Tishana's Tidebinder", Zone::Hand);
        let PendingLand {
            mut game,
            land: reef,
            ..
        } = reef_pending_under_witness(state, player, 2);
        let check = |game: &Replay, deathtouch: bool| {
            for state in [&game.live, &game.restored] {
                assert_eq!(
                    engine::has_effective_keyword(state, reef, Keywords::DEATHTOUCH),
                    deathtouch
                );
                assert_eq!(
                    engine::effective_keywords(state, reef, Keywords::DEATHTOUCH)
                        .has(Keywords::DEATHTOUCH),
                    deathtouch
                );
                assert!(engine::effective_subtype_ids(state, reef)
                    .contains(&Subtype::Shark.stable_id()));
                assert_eq!(engine::effective_power(state, reef), 4);
                assert_eq!(engine::effective_toughness(state, reef), 4);
            }
        };
        game.pass_both();
        assert_eq!(game.live.stack.len(), 1);
        check(&game, true);

        let waiting = Target::StackItem(game.live.stack[0].v4.stack_item_id);
        game.act(Action::Pass);
        game.float(opponent, &[C, C, U]);
        game.act(Action::CastSpell(tidebinder));
        assert_eq!(pool(&game.live, opponent), [0; 6]);
        game.pass_both();
        assert!(matches!(&game.decision,
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&waiting)
        ));
        game.act(Action::ChooseTarget(waiting));
        game.pass_both();
        assert!(game.live.stack.is_empty());
        check(&game, false);

        game.pass_both(); // Beginning of combat.
        game.pass_both(); // Declare attackers.
        game.act(Action::DeclareAttackers(vec![reef]));
        game.pass_both();
        game.act(Action::DeclareBlockers(vec![(angler, reef)]));
        game.pass_both();
        for state in [&game.live, &game.restored] {
            assert_eq!(state.objects.get(reef).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(angler).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(angler).damage, 4);
        }
    }
}

/// Passes and declares no attackers until `active`'s first main phase.
fn pass_to_main(game: &mut Replay, active: PlayerId) {
    while game.live.active_player != active || game.live.step != Step::Main1 {
        let action = match &game.decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => panic!("unexpected decision: {other:?}"),
        };
        game.act(action);
    }
}

/// Assimilation Aegis made a Restless Reef Llanowar Elves over the end of the turn.
/// The Reef's animation was over then. On the next turn the Aegis moves on, and the
/// Reef has no deathtouch and is no Shark. Gurmag Angler survives the block.
///
/// The size and the colors are still those of the old animation, as before #1442: at
/// the end of the turn the game looked at Llanowar Elves, which has none.
#[test]
fn issue1442_a_reef_back_from_an_aegis_copy_has_no_expired_deathtouch() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        let mut state = ready_at(player, Step::Main1);
        let angler = put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield);
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let aegis = put(&mut state, player, "Assimilation Aegis", Zone::Hand);
        let PendingLand {
            mut game,
            land: reef,
            aura,
            ..
        } = reef_pending_under_witness(state, player, 1);
        let check = |game: &Replay, card: &str, size: i32, colors: &[ManaColor]| {
            for state in [&game.live, &game.restored] {
                let object = state.objects.get(reef);
                assert_eq!(object.name, card);
                assert!(object.attachments.contains(&aura));
                assert!(!engine::has_effective_keyword(
                    state,
                    reef,
                    Keywords::DEATHTOUCH
                ));
                assert!(
                    !engine::effective_keywords(state, reef, Keywords::DEATHTOUCH)
                        .has(Keywords::DEATHTOUCH)
                );
                assert_eq!(
                    engine::effective_subtype_ids(state, reef),
                    [Subtype::Citizen.stable_id()]
                );
                assert_eq!(engine::effective_power(state, reef), size);
                assert_eq!(engine::effective_toughness(state, reef), size);
                assert!(engine::object_has_type(state, reef, CardType::Creature));
                assert!(!engine::object_has_type(state, reef, CardType::Land));
            }
            game.colors(reef, colors);
        };
        game.pass_both();
        assert!(game.live.stack.is_empty());

        game.float(player, &[C, W, U]);
        game.act(Action::CastSpell(aegis));
        game.pass_both();
        game.target(aegis, elves);
        if matches!(game.decision, Decision::ChooseTargets { .. }) {
            game.act(Action::FinishEffectSelection);
        }
        game.pass_both();
        assert_eq!(game.live.objects.get(elves).zone, Zone::Exile);
        let equip = |game: &mut Replay, creature: ObjectId| {
            game.activate(aegis, 0, &[C, C], Some(creature));
            // The equip ability, then the copy.
            while !game.live.stack.is_empty() {
                game.pass_both();
            }
            assert_eq!(game.live.objects.get(creature).name, "Llanowar Elves");
        };
        equip(&mut game, reef);
        check(&game, "Llanowar Elves", 1, &[G, W]);

        pass_to_main(&mut game, opponent);
        pass_to_main(&mut game, player);
        check(&game, "Llanowar Elves", 1, &[G, W]);
        let brute = *game.live.players[player.index()]
            .battlefield
            .iter()
            .find(|&&id| game.live.objects.get(id).name == "Gingerbrute")
            .unwrap();
        equip(&mut game, brute);
        check(&game, "Restless Reef", 4, &[U, B]);

        game.pass_both(); // Beginning of combat.
        game.pass_both(); // Declare attackers.
        game.act(Action::DeclareAttackers(vec![reef]));
        assert!(game.live.stack.is_empty());
        game.pass_both();
        game.act(Action::DeclareBlockers(vec![(angler, reef)]));
        game.pass_both();
        for state in [&game.live, &game.restored] {
            assert_eq!(state.objects.get(reef).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(angler).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(angler).damage, 4);
        }
    }
}

/// Restless Reef has its deathtouch over Witness Protection and kills Gurmag Angler.
/// The Angler is then the top card of the graveyard of an opponent with Volrath's
/// Shapeshifter. The game doesn't support it as that card's text and stops, as it
/// always did for a Reef without the Aura. The Reef dies in the same combat. With
/// Eternal Dragon, which is supported, the game goes on.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1442_a_reef_over_witness_protection_can_reach_the_shapeshifter_stop() {
    use mtg_kernel::engine::UnsupportedMechanic;

    for player in [PlayerId::P0, PlayerId::P1] {
        for (name, supported) in [("Gurmag Angler", false), ("Eternal Dragon", true)] {
            let opponent = player.opponent();
            let mut state = ready_at(player, Step::Main1);
            let blocker = put(&mut state, opponent, name, Zone::Battlefield);
            let shapeshifter = put(
                &mut state,
                opponent,
                "Volrath's Shapeshifter",
                Zone::Battlefield,
            );
            let PendingLand {
                mut game,
                land: reef,
                ..
            } = reef_pending_under_witness(state, player, 1);
            game.pass_both();
            assert!(game.live.stack.is_empty());
            game.pass_both(); // Beginning of combat.
            game.pass_both(); // Declare attackers.
            game.act(Action::DeclareAttackers(vec![reef]));
            game.pass_both();
            game.act(Action::DeclareBlockers(vec![(blocker, reef)]));
            game.act(Action::Pass);

            // The last pass can end in the stop, which `Replay` doesn't allow.
            let ends = [&game.live, &game.restored].map(|state| {
                let mut state = state.clone();
                engine::step(&mut state, Action::Pass).unwrap();
                let decision = engine::advance_until_decision(&mut state);
                (decision, state)
            });
            assert!(ends[0] == ends[1], "{name}: live and restored differ");
            for (decision, state) in ends {
                assert_eq!(state.objects.get(reef).zone, Zone::Graveyard, "{name}");
                assert_eq!(state.players[opponent.index()].graveyard, [blocker]);
                let stop = Decision::Halted {
                    mechanic: UnsupportedMechanic::FullTextDonorOutsideSetV1,
                    source: shapeshifter,
                };
                if supported {
                    assert!(
                        matches!(decision, Decision::CastSpellOrPass { .. }),
                        "{name}: {decision:?}"
                    );
                    assert_eq!(engine::effective_power(&state, shapeshifter), 5);
                    assert_eq!(engine::effective_toughness(&state, shapeshifter), 5);
                    assert!(engine::has_effective_keyword(
                        &state,
                        shapeshifter,
                        Keywords::FLYING
                    ));
                } else {
                    assert_eq!(decision, stop, "{name}");
                    let mut again = reload(&state);
                    assert_eq!(engine::advance_until_decision(&mut again), stop);
                }
            }
        }
    }
}

/// Soulstone Sanctuary's later animation gives it every creature type over
/// Witness Protection. Kellan's ability, borrowed later still, replaces them
/// all (CR 613.7), so Kaito's emblem no longer counts it as a Ninja and four
/// damage kills it.
#[test]
fn issue1442_kellans_later_types_replace_an_animation_over_witness_protection() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let opponent = player.opponent();
        let mut state = ready_at(player, Step::Main1);
        let kaito = put(&mut state, player, "Kaito, Bane of Nightmares", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(kaito, Zone::Battlefield),
        );
        let cauldron = Cauldron {
            artifact: put(&mut state, player, "Agatha's Soul Cauldron", Zone::Hand),
            donor: put(
                &mut state,
                player,
                "Kellan, Planar Trailblazer",
                Zone::Graveyard,
            ),
        };
        let burst = put(&mut state, opponent, "Burst Lightning", Zone::Hand);
        // +1: an emblem with "Ninjas you control get +1/+1."
        next(&mut state);
        for action in [
            Action::ActivateAbility(kaito, 0),
            Action::Pass,
            Action::Pass,
        ] {
            engine::step(&mut state, action).unwrap();
            next(&mut state);
        }
        assert!(state.stack.is_empty());

        let PendingLand {
            mut game,
            land,
            aura,
            ..
        } = land_pending_under_witness(
            state,
            player,
            ("Soulstone Sanctuary", &[C, C, C, C], &[], 4),
            1,
        );
        let check = |game: &Replay, subtypes: &[Subtype], size: i32| {
            for state in [&game.live, &game.restored] {
                assert_eq!(state.objects.get(land).attachments, [aura]);
                for &subtype in subtypes {
                    assert!(engine::has_effective_subtype(state, land, subtype));
                }
                assert_eq!(engine::effective_power(state, land), size);
                assert_eq!(engine::effective_toughness(state, land), size);
            }
        };
        check(&game, &[Subtype::Citizen], 1);
        game.pass_both();
        assert!(game.live.stack.is_empty());
        // 3/3, and +1/+1 as a Ninja.
        check(&game, &[Subtype::Scout, Subtype::Ninja], 4);

        // The Cauldron is newer than Witness Protection, so its grant stays.
        game.float(player, &[C, C]);
        game.act(Action::CastSpell(cauldron.artifact));
        game.pass_both();
        assert_eq!(
            game.live.objects.get(cauldron.artifact).zone,
            Zone::Battlefield
        );
        cauldron.grant(&mut game, land);
        check(&game, &[Subtype::Scout, Subtype::Ninja], 5);

        let printed = CARD_DEFS[game.live.objects.get(land).card_def as usize]
            .activated_abilities
            .len();
        game.activate(land, printed as u8 + 1, &[C, R], None);
        game.pass_both();
        let detective = [Subtype::Human, Subtype::Faerie, Subtype::Detective];
        check(&game, &detective, 4);
        for state in [&game.live, &game.restored] {
            assert_eq!(engine::effective_subtype_ids(state, land).len(), 3);
        }

        game.act(Action::Pass);
        game.float(opponent, &[C, C, C, C, R]);
        game.act(Action::CastSpell(burst));
        assert!(matches!(game.decision, Decision::ChooseKicker { spell, .. } if spell == burst));
        game.act(Action::ChooseKicker(true));
        game.target(burst, land);
        assert_eq!(pool(&game.live, opponent), [0; 6]);
        game.resolve_spell(burst);
        for state in [&game.live, &game.restored] {
            assert_eq!(state.objects.get(land).zone, Zone::Graveyard);
        }
    }
}

/// A surface on which both players use `mode`.
fn surface_with(mode: SeatPriorityWindowsV1) -> HarnessSurfaceV2 {
    if mode == SeatPriorityWindowsV1::EngineWindowsV1 {
        return HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Full,
        );
    }
    let mut surface = HarnessSurfaceV2::new();
    surface.set_action_window_seats_v1([mode; 2]).unwrap();
    surface
}

/// `player` has Shoot the Sheriff and Spinewoods Paladin in hand and {B}{G}{C}{C}
/// floating: enough to shoot, or to plot the Paladin for {3}{G}, but not to cast it.
/// Soulstone Sanctuary has every creature type from an activation over Witness
/// Protection, so it is an outlaw and Shoot the Sheriff can't target it. `main` left it
/// a Citizen only, offered the spell and asked. Two modes never look at a plot (#1708).
/// They pass now, as they do without a creature. With the opponent's Llanowar Elves as
/// a right target every mode asks.
#[test]
fn issue1442_two_modes_pass_over_a_plot_as_a_spell_loses_its_wrong_target() {
    use SeatPriorityWindowsV1::{
        ActionWindowsEndStepV1, ActionWindowsV1, EngineWindowsV1, HarnessV2,
    };
    let modes = [
        HarnessV2,
        ActionWindowsEndStepV1,
        ActionWindowsV1,
        EngineWindowsV1,
    ];
    for player in [PlayerId::P0, PlayerId::P1] {
        for (with_sanctuary, with_elves) in [(true, false), (false, false), (true, true)] {
            let mut state = ready_at(player, Step::Main1);
            let sheriff = put(&mut state, player, "Shoot the Sheriff", Zone::Hand);
            let paladin = put(&mut state, player, "Spinewoods Paladin", Zone::Hand);
            let mut targets = Vec::new();
            if with_elves {
                let opponent = player.opponent();
                let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
                targets.push(Target::Object(elves));
            }
            let mut game = if with_sanctuary {
                let PendingLand { mut game, land, .. } = land_pending_under_witness(
                    state,
                    player,
                    ("Soulstone Sanctuary", &[C, C, C, C], &[], 3),
                    1,
                );
                game.pass_both();
                assert!(game.live.stack.is_empty());
                assert!(engine::object_has_type(
                    &game.live,
                    land,
                    CardType::Creature
                ));
                // The Gingerbrutes would be targets, and their abilities a reason to ask.
                let brutes: Vec<ObjectId> = game.live.players[player.index()]
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|&id| game.live.objects.get(id).name == "Gingerbrute")
                    .collect();
                assert_eq!(brutes.len(), 2);
                for brute in brutes {
                    game.activate(brute, 1, &[C, C], None);
                    game.pass_both();
                    assert_eq!(game.live.objects.get(brute).zone, Zone::Graveyard);
                }
                game
            } else {
                Replay::new(state)
            };
            game.float(player, &[B, G, C, C]);

            // Nothing else is on the menu.
            assert_eq!(
                game.decision,
                Decision::CastSpellOrPass {
                    player,
                    castable_spells: if with_elves { vec![sheriff] } else { vec![] },
                    mana_abilities: vec![],
                    land_drops: vec![],
                    activatable_abilities: vec![],
                    plot_actions: vec![paladin],
                }
            );
            for state in [&game.live, &game.restored] {
                assert_eq!(
                    engine::legal_targets_for(TargetSpec::NonOutlawCreature, &[], state),
                    targets
                );
                let asked = modes.map(|mode| {
                    let mut surface = surface_with(mode);
                    let decision = surface.next_decision(&mut state.clone());
                    let asked = surface.suppressions().is_empty();
                    if asked {
                        assert!(matches!(
                            decision,
                            SurfaceDecision::Decision(Decision::CastSpellOrPass { player: p, .. })
                                if p == player
                        ));
                    }
                    asked
                });
                assert_eq!(asked, [with_elves, with_elves, true, true]);

                // The plot stays: by the engine alone and through `EngineWindowsV1`.
                let plot = Action::PlotSpell(paladin);
                let mut by_engine = state.clone();
                engine::step(&mut by_engine, plot.clone()).unwrap();
                next(&mut by_engine);
                let mut by_surface = state.clone();
                let mut surface = surface_with(EngineWindowsV1);
                surface.next_decision(&mut by_surface);
                surface
                    .apply(&mut by_surface, SurfaceAction::Action(plot))
                    .unwrap_or_else(|error| panic!("{error}"));
                surface.next_decision(&mut by_surface);
                assert_eq!(by_engine.state_hash(), by_surface.state_hash());
                let card = by_engine.objects.get(paladin);
                assert_eq!(card.zone, Zone::Exile);
                assert_eq!(card.plotted_turn, Some(by_engine.turn));
                assert_eq!(pool(&by_engine, player), [0; 6]);
            }
        }
    }
}

// The spells and printed-color controls are shared Pauper prefix fixtures.
// These are engine interactions, independent of Standard deck legality.
#[test]
fn reef_color_targets_follow_paid_animation_through_cleanup() {
    for player in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_at(player, Step::Main2);
        let seer = put(&mut state, player, "Faerie Seer", Zone::Battlefield);
        let hawk = put(&mut state, player, "Glint Hawk", Zone::Battlefield);
        let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
        let reef = put(&mut state, player, "Restless Reef", Zone::Battlefield);
        let mut game = Replay::new(state);
        let check = |game: &Replay, animated: bool| {
            game.colors(seer, &[U]);
            game.colors(hawk, &[W]);
            game.colors(angler, &[B]);
            game.colors(reef, if animated { &[U, B] } else { &[] });
            let mut blue = vec![Target::Object(seer)];
            if animated {
                blue.push(Target::Object(reef));
            }
            for state in [&game.live, &game.restored] {
                assert!(state.text_color_changes_v1.is_none());
                assert!(engine::object_has_type(state, reef, CardType::Land));
                assert_eq!(
                    engine::object_has_type(state, reef, CardType::Creature),
                    animated
                );
                assert_eq!(
                    engine::legal_targets_for(TargetSpec::BluePermanent, &[], state),
                    blue
                );
                assert_eq!(
                    engine::legal_targets_for(TargetSpec::NonblackCreature, &[], state),
                    [Target::Object(seer), Target::Object(hawk)]
                );
            }
        };
        check(&game, false);
        game.activate(reef, 0, REEF_MANA, None);
        check(&game, false);
        game.pass_both();
        check(&game, true);
        game.through_cleanup(reef);
        check(&game, false);
    }
}

#[test]
fn reef_animation_makes_red_elemental_blast_castable() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let caster = owner.opponent();
        let mut state = ready_at(caster, Step::Main2);
        let reef = put(&mut state, owner, "Restless Reef", Zone::Battlefield);
        let blast = put(&mut state, caster, "Red Elemental Blast", Zone::Hand);
        let mut game = Replay::new(state);
        game.float(caster, &[R]);
        assert!(matches!(&game.decision,
            Decision::CastSpellOrPass { castable_spells, .. } if !castable_spells.contains(&blast)
        ));
        game.animate(reef, REEF_MANA, &[]);
        game.colors(reef, &[U, B]);
        game.cast_at_only_target(blast, reef, 1);
        game.resolve_spell(blast);
        assert_eq!(game.live.objects.get(reef).zone, Zone::Graveyard);
    }
}

#[test]
fn reef_animation_leaves_only_the_nonblack_control_for_snuff_out() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let caster = owner.opponent();
        let mut state = ready_at(caster, Step::Main2);
        let reef = put(&mut state, owner, "Restless Reef", Zone::Battlefield);
        let hawk = put(&mut state, owner, "Glint Hawk", Zone::Battlefield);
        let snuff = put(&mut state, caster, "Snuff Out", Zone::Hand);
        let mut game = Replay::new(state);
        game.animate(reef, REEF_MANA, &[]);
        game.colors(reef, &[U, B]);
        game.float(caster, &[C, C, C, B]);
        game.cast_at_only_target(snuff, hawk, 0);
        game.resolve_spell(snuff);
        assert_eq!(game.live.objects.get(hawk).zone, Zone::Graveyard);
        game.colors(reef, &[U, B]);
    }
}

#[test]
fn reef_animating_in_response_changes_pyroblast_resolution() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let caster = owner.opponent();
        let mut state = ready_at(caster, Step::Main2);
        let reef = put(&mut state, owner, "Restless Reef", Zone::Battlefield);
        let blast = put(&mut state, caster, "Pyroblast", Zone::Hand);
        let mut game = Replay::new(state);
        game.colors(reef, &[]);
        game.float(caster, &[R]);
        game.cast_at_only_target(blast, reef, 1);
        let pending = game.live.stack[0].v4.stack_item_id;

        let mut unchanged = game.clone();
        unchanged.resolve_spell(blast);
        unchanged.colors(reef, &[]);

        game.animate(reef, REEF_MANA, &[]);
        game.colors(reef, &[U, B]);
        assert_eq!(game.live.stack[0].v4.stack_item_id, pending);
        game.resolve_spell(blast);
        assert_eq!(game.live.objects.get(reef).zone, Zone::Graveyard);
    }
}
