//! A mana pool holds 255 of each color, and mana that doesn't fit stops the
//! game. So a mana action is only offered if everything it makes fits: its own
//! mana, and what other permanents add when its source is tapped (#1683). That
//! goes for an additional ability like Mana Confluence's too (#1684). If the
//! ability costs {1}, paying it can make the room (#1661).
//!
//! Some priority windows opened only because of such a tap, or because of a
//! tapped Lotus Petal (#1618): its mana was wrong, or trying it stopped the
//! game. The last tests here show what a player can still do in them, under each
//! rule for priority windows.
//!
//! Every position is played for both seats, live and with a reload before
//! each decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, ManaSpendRestrictionDef, CARD_DEFS};
use mtg_kernel::effect::{self, EffectOp, ExecCtx};
use mtg_kernel::engine::{self, Action, Decision, ReplacedManaAbilityV1};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor::{self, B, C, G, R, U, W};
use mtg_kernel::priority_action_windows_v1::{mana_enables_action_v1, SeatPriorityWindowsV1};
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{
    AbilitySourceContractV4, GameObject, GameState, ObjectLinkV4, ObjectStateV4, Step, Target, Zone,
};
use mtg_kernel::surface::HarnessSurfaceV1;
use mtg_kernel::surface_v2::{
    HarnessSurfaceV2, PriorityModeV1, Suppression, SuppressionAuditMode, SuppressionReason,
    SurfaceAction, SurfaceDecision,
};

const CUB: &str = "Badgermole Cub";
const GROWTH: &str = "Wild Growth";
const KATILDA: &str = "Katilda, Dawnhart Prime";
const FIVE_COLORS: [ManaColor; 5] = [W, U, B, R, G];

/// Mana by color.
type Mana = Vec<(ManaColor, u8)>;

struct Game {
    state: GameState,
    player: PlayerId,
    reload: bool,
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// A mana pool in the engine's order.
fn pool(mana: &[(ManaColor, u8)]) -> [u8; 6] {
    let mut pool = [0; 6];
    for &(color, amount) in mana {
        pool[color.pool_index()] += amount;
    }
    pool
}

/// Every seat, live and reloaded: `player`'s first main phase, with twenty
/// Islands in each library.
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
                0x1683,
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
    fn put_for(&mut self, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
        let card_def = id(name);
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
            v4: ObjectStateV4::from_card_def(card_def),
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

    /// A permanent of the player's.
    fn put(&mut self, name: &str) -> ObjectId {
        self.put_for(self.player, name, Zone::Battlefield)
    }

    /// An Aura of the player's on `host`.
    fn enchant(&mut self, name: &str, host: ObjectId) -> ObjectId {
        let aura = self.put(name);
        let link = ObjectLinkV4 {
            object: host,
            zone_change_count: self.state.objects.get(host).zone_change_count,
        };
        self.state.objects.get_mut(host).attachments.push(aura);
        self.state.objects.get_mut(aura).v4.attached_to = Some(link);
        aura
    }

    fn sprawl(&mut self, host: ObjectId, color: ManaColor) {
        let aura = self.enchant("Utopia Sprawl", host);
        self.state.objects.get_mut(aura).v4.chosen_color = Some(color);
    }

    /// Makes an artifact a 3/3 creature, as Tezzeret, Cruel Captain's emblem
    /// does.
    fn make_robot(&mut self, artifact: ObjectId) {
        let object = self.state.objects.get_mut(artifact);
        object.counters.plus1_plus1 = 3;
        let link = ObjectLinkV4 {
            object: artifact,
            zone_change_count: object.zone_change_count,
        };
        let eternal = self.state.eternal_v1.get_or_insert_with(Default::default);
        eternal.vintage.robots.push(link);
    }

    /// Turns a transforming permanent to its other face.
    fn transform(&mut self, permanent: ObjectId) {
        let mut ctx = ExecCtx::no_targets(permanent, self.player);
        let contract = AbilitySourceContractV4::capture(&self.state, permanent);
        ctx.ability_source_contract = Some(contract);
        effect::execute(&EffectOp::TransformSourceInPlace, &ctx, &mut self.state);
        assert_eq!(self.state.objects.get(permanent).v4.face_index, 1);
    }

    /// Casts a permanent spell with exactly `mana`, and lets it resolve.
    fn cast(&mut self, name: &str, mana: &[(ManaColor, u8)]) {
        let spell = self.put_for(self.player, name, Zone::Hand);
        self.set_mana(mana);
        self.act(Action::CastSpell(spell));
        for _ in 0..20 {
            match self.next() {
                Decision::CastSpellOrPass { .. } if self.state.stack.is_empty() => return,
                Decision::CastSpellOrPass { .. } => self.act(Action::Pass),
                other => panic!("{other:?}"),
            }
        }
        panic!("{name} never resolved");
    }

    fn set_mana(&mut self, mana: &[(ManaColor, u8)]) {
        self.state.players[self.player.index()].mana_pool = pool(mana);
    }

    fn mana(&self) -> [u8; 6] {
        self.state.players[self.player.index()].mana_pool
    }

    fn life(&self) -> i32 {
        self.state.players[self.player.index()].life
    }

    /// The colors of the player's mana for legendary spells only.
    fn legendary_mana(&self) -> Vec<ManaColor> {
        let units = &self.state.players[self.player.index()]
            .restricted_mana_pool
            .0;
        units
            .iter()
            .map(|unit| {
                assert_eq!(unit.restriction, ManaSpendRestrictionDef::LegendarySpell);
                unit.color
            })
            .collect()
    }

    /// The colors of the mana outside the ordinary pool, all from `source`.
    fn moved(&self, source: ObjectId) -> Vec<ManaColor> {
        let units = &self.state.players[self.player.index()]
            .restricted_mana_pool
            .0;
        units
            .iter()
            .map(|unit| {
                assert_eq!(unit.source.object, source);
                unit.color
            })
            .collect()
    }

    /// The same game, to try one line without changing the other.
    fn copy(&self) -> Game {
        Game {
            state: self.state.clone(),
            ..*self
        }
    }

    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = engine::advance_until_decision(&mut self.state);
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{:?}, reload {}: {decision:?}",
            self.player,
            self.reload
        );
        decision
    }

    fn act(&mut self, action: Action) {
        self.next();
        engine::step(&mut self.state, action.clone())
            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }

    /// The mana actions the priority menu offers from `source`, in order.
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
                            | Action::ActivateManaAbilityWithCostTarget(id, ..)
                            | Action::ActivateLandTypeManaV1(id, _)
                            | Action::ActivateReplacedManaAbilityV1(id, ..)
                            if *id == source
                    ) =>
                {
                    Some(action)
                }
                _ => None,
            })
            .collect()
    }

    /// Tries `source` with `floating` mana. The menu has to be the one with an
    /// empty pool, in the same order and form, less the actions that are not
    /// in `expected`. Each action in `expected` adds the mana given there. The
    /// others are refused and change nothing.
    ///
    /// Returns the game after each action in `expected`.
    #[track_caller]
    fn check(
        &self,
        source: ObjectId,
        floating: &[(ManaColor, u8)],
        expected: &[(Action, Mana)],
    ) -> Vec<Game> {
        let rows: Vec<(Action, [u8; 6])> = expected
            .iter()
            .map(|(action, mana)| (action.clone(), pool(&[floating, &mana[..]].concat())))
            .collect();
        self.check_pools(source, &[], floating, &rows)
    }

    /// `check` where the menu to compare with is the one with `roomy` mana,
    /// and `expected` has the whole pool after each action.
    #[track_caller]
    fn check_pools(
        &self,
        source: ObjectId,
        roomy: &[(ManaColor, u8)],
        floating: &[(ManaColor, u8)],
        expected: &[(Action, [u8; 6])],
    ) -> Vec<Game> {
        let name = CARD_DEFS[self.state.objects.get(source).card_def as usize].name;
        let label = format!(
            "{name}, {:?}, reload {}, {floating:?}",
            self.player, self.reload
        );
        let mut empty = self.copy();
        empty.set_mana(roomy);
        let all = empty.taps(source);
        for (action, _) in expected {
            assert!(all.contains(action), "{label}: {action:?} not in {all:?}");
        }
        let offered = |action: &Action| expected.iter().any(|(row, _)| row == action);

        let mut game = self.copy();
        game.set_mana(floating);
        let mut left = all.clone();
        left.retain(offered);
        assert_eq!(game.taps(source), left, "{label}");
        for action in all.iter().filter(|action| !offered(action)) {
            game.next();
            let before = game.state.diagnostic_state_hash();
            assert!(
                engine::step(&mut game.state, action.clone()).is_err(),
                "{label}: {action:?}"
            );
            assert_eq!(
                game.state.diagnostic_state_hash(),
                before,
                "{label}: {action:?}"
            );
        }
        expected
            .iter()
            .map(|(action, after)| {
                let mut played = game.copy();
                played.act(action.clone());
                assert_eq!(played.mana(), *after, "{label}: {action:?}");
                played.next();
                played
            })
            .collect()
    }

    /// `check` for a source whose only mana action makes no mana now.
    #[track_caller]
    fn check_empty(&self, source: ObjectId, floating: &[(ManaColor, u8)]) -> Vec<Game> {
        let action = Action::ActivateManaAbility(source);
        self.check(source, floating, &[(action, vec![])])
    }
}

/// `check` for a source that takes its color in the action.
#[track_caller]
fn check_colors(
    game: &Game,
    source: ObjectId,
    floating: &[(ManaColor, u8)],
    made: &[(ManaColor, Mana)],
) {
    let expected: Vec<(Action, Mana)> = made
        .iter()
        .map(|(color, mana)| {
            let action = Action::ActivateManaAbilityChoice(source, *color);
            (action, mana.clone())
        })
        .collect();
    game.check(source, floating, &expected);
}

/// `check` for a source with only one mana ability of one color.
#[track_caller]
fn check_single(game: &Game, source: ObjectId, floating: &[(ManaColor, u8)], made: Option<Mana>) {
    let expected = made.map(|mana| (Action::ActivateManaAbility(source), mana));
    game.check(source, floating, expected.as_slice());
}

/// One mana of each color in `colors`, and `green` more from other permanents.
fn each(colors: &[ManaColor], green: u8) -> Vec<(ManaColor, Mana)> {
    let made = |&color: &ManaColor| (color, vec![(color, 1), (G, green)]);
    colors.iter().map(made).collect()
}

/// Each of the player's Cubs adds {G} to a creature's mana, whatever its
/// color. An opponent's Cub adds nothing.
#[test]
fn issue1683_a_cub_needs_room_for_its_green_beside_any_color() {
    for mut game in games() {
        let birds = game.put("Birds of Paradise");
        let mut opposed = game.copy();
        opposed.put_for(game.player.opponent(), CUB, Zone::Battlefield);
        check_colors(&opposed, birds, &[(G, 254)], &each(&FIVE_COLORS, 0));
        check_colors(&opposed, birds, &[(G, 255)], &each(&[W, U, B, R], 0));

        for cubs in 1..=2 {
            game.put(CUB);
            check_colors(&game, birds, &[(G, 100)], &each(&FIVE_COLORS, cubs));
            let green = 255 - cubs;
            check_colors(&game, birds, &[(G, green - 1)], &each(&FIVE_COLORS, cubs));
            check_colors(&game, birds, &[(G, green)], &each(&[W, U, B, R], cubs));
            check_colors(&game, birds, &[(G, green + 1)], &[]);
        }
    }
}

/// If the Cub's {G} leaves only one color, its action keeps the form it had
/// beside the others. A color that is full itself drops as before: then the
/// last one takes the action that names no color.
#[test]
fn issue1683_the_last_color_keeps_its_form() {
    for mut game in games() {
        let birds = game.put("Birds of Paradise");
        let full = |green| vec![(W, 255), (U, 255), (B, 255), (R, 255), (G, green)];
        let single = [Action::ActivateManaAbility(birds)];
        let mut alone = game.copy();
        alone.set_mana(&full(254));
        assert_eq!(alone.taps(birds), single);
        alone.act(single[0].clone());
        assert_eq!(alone.mana(), [255, 255, 255, 255, 255, 0]);
        assert!(alone.taps(birds).is_empty());

        game.put(CUB);
        let floating = vec![(W, 255), (U, 255), (B, 255), (G, 254)];
        check_colors(&game, birds, &floating, &each(&[R], 1));
        check_colors(&game, birds, &full(254), &[]);
        game.set_mana(&full(253));
        assert_eq!(game.taps(birds), single);
        game.act(single[0].clone());
        assert_eq!(game.mana(), [255, 255, 255, 255, 255, 0]);
        game.next();
    }
}

#[test]
fn issue1683_a_green_creature_needs_room_for_both_green() {
    for mut game in games() {
        let elves = game.put("Llanowar Elves");
        game.put(CUB);
        check_single(&game, elves, &[(G, 253)], Some(vec![(G, 2)]));
        check_single(&game, elves, &[(G, 254)], None);
        check_single(&game, elves, &[(G, 255)], None);
    }
}

/// Saruli Caretaker taps another creature as well. Only its own tap makes
/// mana, so the Cub adds one {G}, even if the Cub is that creature.
#[test]
fn issue1683_a_second_creature_in_the_cost_adds_nothing() {
    for mut game in games() {
        let caretaker = game.put("Saruli Caretaker");
        let cub = game.put(CUB);
        for (green, colors) in [
            (253, &FIVE_COLORS[..]),
            (254, &FIVE_COLORS[..4]),
            (255, &FIVE_COLORS[..0]),
        ] {
            let expected: Vec<(Action, Mana)> = each(colors, 1)
                .into_iter()
                .map(|(color, mana)| {
                    let action = Action::ActivateManaAbilityWithCostTarget(caretaker, color, cub);
                    (action, mana)
                })
                .collect();
            game.check(caretaker, &[(G, green)], &expected);
        }
    }
}

/// An untapped Lotus Petal is no creature here, so a Cub adds nothing for it.
/// It is left out only in a color that is full itself, as before.
#[test]
fn issue1683_an_untapped_lotus_petal_loses_only_a_full_color() {
    for mut game in games() {
        let petal = game.put("Lotus Petal");
        for cub in [false, true] {
            if cub {
                game.put(CUB);
            }
            check_colors(&game, petal, &[], &each(&FIVE_COLORS, 0));
            check_colors(&game, petal, &[(G, 254)], &each(&FIVE_COLORS, 0));
            check_colors(&game, petal, &[(G, 255)], &each(&[W, U, B, R], 0));
        }
    }
}

/// Wild Growth counts only for the land it enchants. Another Island keeps its
/// action.
#[test]
fn issue1683_wild_growth_counts_for_its_own_land() {
    for mut game in games() {
        let enchanted = game.put("Island");
        let other = game.put("Island");
        game.enchant(GROWTH, enchanted);
        let blue = Some(vec![(U, 1)]);
        check_single(&game, enchanted, &[(G, 254)], Some(vec![(U, 1), (G, 1)]));
        check_single(&game, enchanted, &[(G, 255)], None);
        check_single(&game, enchanted, &[(U, 255)], None);
        check_single(&game, other, &[(G, 255)], blue);
    }
}

/// Under Blood Moon a Volcanic Island only makes {R}, and automatic payments
/// take its colors from the list that the menu uses. Underworld Breach costs
/// {1}{R}. A floating green pays the {1} before the land is tapped, so Wild
/// Growth's {G} has room, although tapping the land by hand has none.
#[test]
fn issue1683_a_payment_can_still_make_room_for_the_added_green() {
    for mut game in games() {
        let volcanic = game.put("Volcanic Island");
        game.cast("Blood Moon", &[(R, 1), (C, 2)]);
        assert!(!game.state.objects.get(volcanic).tapped);
        game.enchant(GROWTH, volcanic);
        check_single(&game, volcanic, &[(G, 254)], Some(vec![(R, 1), (G, 1)]));
        check_single(&game, volcanic, &[(G, 255)], None);

        let breach = game.put_for(game.player, "Underworld Breach", Zone::Hand);
        game.set_mana(&[(G, 255)]);
        game.act(Action::CastSpell(breach));
        game.next();
        assert_eq!(game.state.stack.last().unwrap().source, breach);
        assert!(game.state.objects.get(volcanic).tapped);
        assert_eq!(game.mana(), pool(&[(G, 255)]));
    }
}

/// The same land and a Lightning Bolt, with no other red mana. The Bolt costs
/// only {R}, so no green is spent first. With 254 green the added {G} fits.
/// With 255 it doesn't, so the Bolt can't be cast and nothing is paid.
#[test]
fn issue1683_a_payment_that_makes_no_room_is_refused() {
    for mut game in games() {
        let volcanic = game.put("Volcanic Island");
        game.cast("Blood Moon", &[(R, 1), (C, 2)]);
        game.enchant(GROWTH, volcanic);
        let bolt = game.put_for(game.player, "Lightning Bolt", Zone::Hand);
        for (green, castable) in [(254, true), (255, false)] {
            let mut copy = game.copy();
            copy.set_mana(&[(G, green)]);
            let decision = copy.next();
            let Decision::CastSpellOrPass {
                castable_spells, ..
            } = &decision
            else {
                panic!("{decision:?}");
            };
            assert_eq!(castable_spells.contains(&bolt), castable, "{green}");
            if castable {
                copy.act(Action::CastSpell(bolt));
                copy.act(Action::ChooseTarget(Target::Player(game.player.opponent())));
                copy.next();
                assert_eq!(copy.state.stack.last().unwrap().source, bolt);
                assert!(copy.state.objects.get(volcanic).tapped);
                assert_eq!(copy.mana(), pool(&[(G, 255)]));
            } else {
                let before = copy.state.diagnostic_state_hash();
                assert!(engine::step(&mut copy.state, Action::CastSpell(bolt)).is_err());
                assert_eq!(copy.state.diagnostic_state_hash(), before);
                assert!(!copy.state.objects.get(volcanic).tapped);
            }
        }
    }
}

/// Arcane Laboratory allows no second spell this turn, but plotting a card
/// isn't casting it. The Forest's tap has no room, so the plot is all that is
/// left, and the engine still offers it. Whether a player is asked then is up
/// to the rule for their priority windows (#1708).
#[test]
fn issue1683_a_plot_stays_when_the_last_mana_action_goes() {
    for mut game in games() {
        let forest = game.put("Forest");
        game.enchant(GROWTH, forest);
        game.put("Arcane Laboratory");
        let paladin = game.put_for(game.player, "Spinewoods Paladin", Zone::Hand);
        game.state.players[game.player.index()].spells_cast_this_turn = 1;
        for (floating, tap) in [(253, true), (254, false), (255, false)] {
            game.set_mana(&[(G, floating)]);
            let mut copy = game.copy();
            let Decision::CastSpellOrPass {
                castable_spells,
                mana_abilities,
                land_drops,
                activatable_abilities,
                plot_actions,
                ..
            } = copy.next()
            else {
                panic!("priority");
            };
            assert!(castable_spells.is_empty());
            assert_eq!(mana_abilities.contains(&forest), tap, "{floating}");
            assert_eq!(mana_abilities.len(), usize::from(tap));
            assert!(land_drops.is_empty());
            assert!(activatable_abilities.is_empty());
            assert_eq!(plot_actions, [paladin]);
            copy.act(Action::PlotSpell(paladin));
            assert_eq!(copy.mana(), pool(&[(G, floating - 4)]));
            assert_eq!(copy.state.objects.get(paladin).zone, Zone::Exile);
            copy.next();
        }
    }
}

/// Utopia Sprawl adds its chosen color, which need not be green.
#[test]
fn issue1683_utopia_sprawl_needs_room_for_its_chosen_color() {
    for mut game in games() {
        let forest = game.put("Forest");
        game.sprawl(forest, B);
        let made = Some(vec![(G, 1), (B, 1)]);
        check_single(&game, forest, &[(G, 254), (B, 254)], made);
        check_single(&game, forest, &[(B, 255)], None);

        let island = game.put("Tropical Island");
        game.sprawl(island, U);
        let green = (G, vec![(G, 1), (U, 1)]);
        let blue = (U, vec![(U, 2)]);
        check_colors(&game, island, &[(U, 253)], &[green.clone(), blue]);
        check_colors(&game, island, &[(U, 254)], &[green]);
        check_colors(&game, island, &[(U, 255)], &[]);
    }
}

/// Nissa adds {G} for a Forest. Dryad Arbor is a creature too, so a Cub adds
/// another one.
#[test]
fn issue1683_nissa_needs_room_for_her_green() {
    for mut game in games() {
        game.cast("Nissa, Who Shakes the World", &[(G, 2), (C, 3)]);
        let tropical = game.put("Tropical Island");
        let arbor = game.put("Dryad Arbor");
        check_colors(&game, tropical, &[(G, 253)], &each(&[G, U], 1));
        check_colors(&game, tropical, &[(G, 254)], &each(&[U], 1));
        check_colors(&game, tropical, &[(G, 255)], &[]);

        game.put(CUB);
        check_single(&game, arbor, &[(G, 252)], Some(vec![(G, 3)]));
        check_single(&game, arbor, &[(G, 253)], None);
    }
}

/// A fixed amount, a counted amount and a fixed pair of colors.
#[test]
fn issue1683_a_larger_amount_needs_room_for_the_added_green_too() {
    for mut game in games() {
        let tomb = game.put("Ancient Tomb");
        let chamber = game.put("Simic Growth Chamber");
        let cradle = game.put("Gaea's Cradle");
        game.put("Birds of Paradise");
        game.put("Birds of Paradise");
        for land in [tomb, chamber, cradle] {
            game.enchant(GROWTH, land);
        }
        check_single(&game, tomb, &[(G, 254)], Some(vec![(C, 2), (G, 1)]));
        check_single(&game, tomb, &[(G, 255)], None);
        check_single(&game, chamber, &[(G, 253)], Some(vec![(U, 1), (G, 2)]));
        check_single(&game, chamber, &[(G, 254)], None);
        check_single(&game, cradle, &[(G, 252)], Some(vec![(G, 3)]));
        check_single(&game, cradle, &[(G, 253)], None);
    }
}

/// Fanatic of Rhonas makes {G}, or {G}{G}{G}{G} beside a creature with power
/// 4. The action for the four names {C}. At 253 green the four have no room by
/// themselves, so then, as without a Cub, the action for {G} names no color.
#[test]
fn issue1683_an_additional_ability_with_a_fixed_amount_counts_the_cub() {
    for mut game in games() {
        let fanatic = game.put("Fanatic of Rhonas");
        game.put("Alpha Deathclaw");
        game.put(CUB);
        let one = (G, vec![(G, 2)]);
        let four = (C, vec![(G, 5)]);
        check_colors(&game, fanatic, &[(G, 250)], &[one.clone(), four]);
        check_colors(&game, fanatic, &[(G, 251)], &[one]);
        check_colors(&game, fanatic, &[(G, 254)], &[]);

        game.set_mana(&[(G, 253)]);
        let only = Action::ActivateManaAbility(fanatic);
        assert_eq!(game.taps(fanatic), std::slice::from_ref(&only));
        game.act(only);
        assert_eq!(game.mana(), pool(&[(G, 255)]));
        game.next();
    }
}

/// A granted tap makes mana like a printed one: Katilda's for a Human, and
/// Yavimaya's for a land. Horizon Canopy has its own paid {G}, so there the
/// granted {G} is a separate action.
#[test]
fn issue1683_a_granted_tap_needs_room_for_the_added_green() {
    for mut game in games() {
        let katilda = game.put(KATILDA);
        game.put(CUB);
        check_colors(&game, katilda, &[(G, 253)], &each(&[G, W], 1));
        check_colors(&game, katilda, &[(G, 254)], &each(&[W], 1));
        check_colors(&game, katilda, &[(G, 255)], &[]);

        let tomb = game.put("Ancient Tomb");
        let canopy = game.put("Horizon Canopy");
        game.put("Yavimaya, Cradle of Growth");
        game.enchant(GROWTH, tomb);
        game.enchant(GROWTH, canopy);
        let two = (C, vec![(C, 2), (G, 1)]);
        let green = (G, vec![(G, 2)]);
        check_colors(&game, tomb, &[(G, 253)], &[two.clone(), green.clone()]);
        check_colors(&game, tomb, &[(G, 254)], &[two]);
        check_colors(&game, tomb, &[(G, 255)], &[]);

        let white = Action::ActivateManaAbilityChoice(canopy, W);
        let white = (white, vec![(W, 1), (G, 1)]);
        let expected = [
            white.clone(),
            (
                Action::ActivateManaAbilityChoice(canopy, G),
                green.1.clone(),
            ),
            (Action::ActivateLandTypeManaV1(canopy, G), green.1),
        ];
        game.check(canopy, &[(G, 253)], &expected);
        game.check(canopy, &[(G, 254)], &[white]);
        game.check(canopy, &[(G, 255)], &[]);
    }
}

/// Katilda gives Urza "{T}: Add {U}", and Urza can also tap an artifact for
/// {U}. Only Urza's own tap is a creature tapped for mana. So if the Cub's {G}
/// has no room, the action names the artifact, and the Cub adds nothing.
#[test]
fn issue1683_a_printed_cost_pays_if_the_granted_tap_has_no_room() {
    for mut game in games() {
        game.put(KATILDA);
        game.put(CUB);
        let urza = game.put("Urza, Lord High Artificer");
        let ring = game.put("Sol Ring");
        let own = Action::ActivateManaAbility(urza);
        game.set_mana(&[(G, 254)]);
        assert_eq!(game.taps(urza), std::slice::from_ref(&own));
        let mut tapped = game.copy();
        tapped.act(own.clone());
        assert_eq!(tapped.mana(), pool(&[(U, 1), (G, 255)]));
        tapped.next();

        game.set_mana(&[(G, 255)]);
        let action = Action::ActivateManaAbilityWithCostTarget(urza, U, ring);
        assert_eq!(game.taps(urza), std::slice::from_ref(&action));
        game.next();
        let before = game.state.diagnostic_state_hash();
        assert!(engine::step(&mut game.state, own).is_err());
        assert_eq!(game.state.diagnostic_state_hash(), before);
        game.act(action);
        assert_eq!(game.mana(), pool(&[(U, 1), (G, 255)]));
        assert!(!game.state.objects.get(urza).tapped);
        assert!(game.state.objects.get(ring).tapped);
        assert!(game.taps(urza).is_empty());
    }
}

/// Tablet of Discovery makes {R}, or {R}{R} for instants and sorceries only.
/// The Cub's {G} needs room for both.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1683_popular_tablet_needs_room_for_the_added_green() {
    for mut game in games() {
        let tablet = game.put("Tablet of Discovery");
        game.put(CUB);
        game.make_robot(tablet);
        let one = (Action::ActivateManaAbility(tablet), vec![(R, 1), (G, 1)]);
        let two = (Action::ActivateManaAbilityChoice(tablet, R), vec![(G, 1)]);
        let units = |game: &Game| {
            let seat = &game.state.players[game.player.index()];
            seat.restricted_mana_pool.0.len()
        };
        let played = game.check(tablet, &[(G, 254)], &[one, two.clone()]);
        assert_eq!([units(&played[0]), units(&played[1])], [0, 2]);
        let played = game.check(tablet, &[(R, 255), (G, 254)], &[two]);
        assert_eq!(units(&played[0]), 2);
        game.check(tablet, &[(G, 255)], &[]);
    }
}

/// Delighted Halfling's colored mana is only for legendary spells and takes no
/// room in the ordinary pool. The Cub's {G} is ordinary mana and does.
#[test]
fn issue1683_restricted_mana_needs_room_only_for_the_added_green() {
    for mut game in games() {
        let halfling = game.put("Delighted Halfling");
        let choice = |color| Action::ActivateManaAbilityChoice(halfling, color);
        let rows = |green: u8| -> Vec<(Action, Mana)> {
            let mut rows = vec![(choice(C), vec![(C, 1), (G, green)])];
            rows.extend(FIVE_COLORS.map(|color| (choice(color), vec![(G, green)])));
            rows
        };
        let restricted = |games: Vec<Game>| {
            assert!(games[0].legendary_mana().is_empty());
            for (color, game) in FIVE_COLORS.iter().zip(&games[1..]) {
                assert_eq!(game.legendary_mana(), [*color]);
            }
        };
        restricted(game.check(halfling, &[(G, 255)], &rows(0)));
        game.put(CUB);
        restricted(game.check(halfling, &[(G, 254)], &rows(1)));
        game.check(halfling, &[(G, 255)], &[]);
    }
}

/// The mana of these sources moves from the ordinary pool to the restricted one
/// before other permanents add theirs. So the two need room one after the
/// other: first the source's own mana, then the added mana. They make {C}, and
/// what is added is {G}.
#[test]
fn issue1683_colorless_mana_that_moves_out_needs_its_own_room() {
    for mut game in games() {
        let workshop = game.put("Mishra's Workshop");
        game.enchant(GROWTH, workshop);
        let stone = game.put("The Mightstone and Weakstone");
        let token = game.put("Powerstone Token");
        game.make_robot(stone);
        game.make_robot(token);
        game.put(CUB);
        for (source, own) in [(workshop, 3), (stone, 2), (token, 1)] {
            let fits = [(C, 255 - own), (G, 254)];
            let action = Action::ActivateManaAbility(source);
            let played = game.check(source, &fits, &[(action, vec![(G, 1)])]);
            assert_eq!(played[0].moved(source), vec![C; usize::from(own)]);
            check_single(&game, source, &[(C, 255 - own + 1)], None);
            check_single(&game, source, &[(G, 255)], None);
        }
    }
}

/// Barracks of the Thousand's {W} moves out in the same way, so that casting
/// with it can be seen. Yavimaya makes the Barracks a Forest for Utopia
/// Sprawl, and gives it a {G} tap whose mana stays.
#[test]
fn issue1683_barracks_of_the_thousand_makes_room_for_the_added_white() {
    for mut game in games() {
        game.put("Yavimaya, Cradle of Growth");
        let barracks = game.put("Thousand Moons Smithy");
        game.transform(barracks);
        let try_all = |game: &Game, white: u8, colors: &[ManaColor], added: u8| {
            let rows: Vec<(Action, Mana)> = colors
                .iter()
                .map(|&color| {
                    let action = Action::ActivateManaAbilityChoice(barracks, color);
                    (action, vec![(G, u8::from(color == G)), (W, added)])
                })
                .collect();
            let played = game.check(barracks, &[(W, white)], &rows);
            for (&color, played) in colors.iter().zip(played) {
                let own = if color == W { vec![W] } else { vec![] };
                assert_eq!(played.moved(barracks), own, "{white}, {color:?}");
            }
        };
        // Its own {W} needs room for a moment. With no room, the action
        // for the last color left names no color.
        try_all(&game, 254, &[W, G], 0);
        game.set_mana(&[(W, 255)]);
        assert_eq!(game.taps(barracks), [Action::ActivateManaAbility(barracks)]);
        // Then only the added {W} does.
        game.sprawl(barracks, W);
        try_all(&game, 254, &[W, G], 1);
        try_all(&game, 255, &[], 1);
        game.sprawl(barracks, W);
        try_all(&game, 253, &[W, G], 2);
        try_all(&game, 254, &[], 2);
    }
}

/// Great Hall of the Biblioplex pays 1 life for a color, and that mana moves
/// out too. Its {C} stays.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1683_popular_great_hall_makes_room_for_the_added_green() {
    for mut game in games() {
        let hall = game.put("Great Hall of the Biblioplex");
        let try_all = |game: &Game, green: u8, colors: &[ManaColor], added: u8| {
            let rows: Vec<(Action, Mana)> = colors
                .iter()
                .map(|&color| {
                    let action = Action::ActivateManaAbilityChoice(hall, color);
                    (action, vec![(C, u8::from(color == C)), (G, added)])
                })
                .collect();
            let played = game.check(hall, &[(G, green)], &rows);
            for (&color, played) in colors.iter().zip(played) {
                let own = if color == C { vec![] } else { vec![color] };
                assert_eq!(played.moved(hall), own, "{green}, {color:?}");
                let paid = i32::from(color != C);
                assert_eq!(played.life(), game.life() - paid, "{green}, {color:?}");
            }
        };
        let all = [C, W, U, B, R, G];
        // Its own {G} needs room for a moment.
        try_all(&game, 254, &all, 0);
        try_all(&game, 255, &[C, W, U, B, R], 0);
        // Then only the added {G} does.
        game.enchant(GROWTH, hall);
        try_all(&game, 254, &all, 1);
        try_all(&game, 255, &[], 1);
        game.enchant(GROWTH, hall);
        try_all(&game, 253, &all, 2);
        try_all(&game, 254, &[], 2);
    }
}

/// Sources with a free additional ability for a chosen color. The full color
/// is left out, and every other color stays. Life is what a color costs.
#[test]
fn issue1684_a_full_color_is_left_out_of_an_additional_ability() {
    for (name, free, colors, life) in [
        ("Mana Confluence", None, &FIVE_COLORS[..], 1),
        ("Underground River", Some(C), &[U, B][..], 1),
        ("Talisman of Dominance", Some(C), &[U, B][..], 1),
        ("Horizon Canopy", None, &[G, W][..], 1),
        ("Tainted Field", Some(C), &[W, B][..], 0),
        ("Pentad Prism", None, &FIVE_COLORS[..], 0),
    ] {
        for mut game in games() {
            game.put("Swamp");
            let source = game.put(name);
            if name == "Pentad Prism" {
                game.state.objects.get_mut(source).counters.charge = 2;
            }
            let all: Vec<ManaColor> = free.into_iter().chain(colors.iter().copied()).collect();
            for &held in &all {
                for amount in [100, 254, 255] {
                    let floating = [(held, amount)];
                    let expected: Vec<(Action, Mana)> = all
                        .iter()
                        .filter(|&&color| color != held || amount < 255)
                        .map(|&color| {
                            let action = Action::ActivateManaAbilityChoice(source, color);
                            (action, vec![(color, 1)])
                        })
                        .collect();
                    let played = game.check(source, &floating, &expected);
                    for ((action, _), played) in expected.iter().zip(&played) {
                        let label = format!("{floating:?}, {action:?}");
                        let is_free =
                            free.map(|color| Action::ActivateManaAbilityChoice(source, color));
                        let paid = if is_free.as_ref() == Some(action) {
                            0
                        } else {
                            life
                        };
                        assert_eq!(played.life(), game.life() - paid, "{name}, {label}");
                        if name == "Pentad Prism" {
                            let prism = played.state.objects.get(source);
                            assert_eq!(prism.counters.charge, 1, "{label}");
                        }
                    }
                }
            }
        }
    }
}

/// The last color that fits keeps the action that names it, because the
/// others are only left out for want of room.
#[test]
fn issue1684_the_last_color_keeps_its_form() {
    for mut game in games() {
        let confluence = game.put("Mana Confluence");
        let talisman = game.put("Talisman of Dominance");
        let mut floating = vec![(W, 255), (U, 255), (B, 255), (R, 255)];
        check_colors(&game, confluence, &floating, &each(&[G], 0));
        check_colors(&game, talisman, &floating, &each(&[C], 0));
        floating.push((G, 255));
        check_colors(&game, confluence, &floating, &[]);
    }
}

/// Beside an Island, Reflecting Pool has one ability of one color.
#[test]
fn issue1684_a_single_additional_color_needs_room_too() {
    for mut game in games() {
        game.put("Island");
        let reflecting = game.put("Reflecting Pool");
        check_single(&game, reflecting, &[(U, 254)], Some(vec![(U, 1)]));
        check_single(&game, reflecting, &[(U, 255)], None);
    }
}

/// Plaza of Heroes makes a color of a legendary permanent as ordinary mana. It
/// also makes any color for legendary spells only, and one action stands for
/// both. With no room for the ordinary mana, the action makes the restricted
/// mana.
#[test]
fn issue1684_plaza_of_heroes_falls_back_to_its_restricted_mana() {
    for mut game in games() {
        let plaza = game.put("Plaza of Heroes");
        let rows = |ordinary: &[ManaColor], green: u8| -> Vec<(Action, Mana)> {
            [C, W, U, B, R, G]
                .into_iter()
                .map(|color| {
                    let own = u8::from(color == C || ordinary.contains(&color));
                    let action = Action::ActivateManaAbilityChoice(plaza, color);
                    (action, vec![(color, own), (G, green)])
                })
                .collect()
        };
        let try_all = |game: &Game, floating: Mana, ordinary: &[ManaColor], green: u8| {
            let expected = rows(ordinary, green);
            let played = game.check(plaza, &floating, &expected);
            for (color, played) in [C, W, U, B, R, G].into_iter().zip(played) {
                let restricted = (color != C && !ordinary.contains(&color)).then_some(color);
                assert_eq!(
                    played.legendary_mana(),
                    restricted.as_slice(),
                    "{floating:?}, {color:?}"
                );
            }
        };
        try_all(&game, vec![(G, 255)], &[], 0);

        // Katilda is green and white.
        game.put(KATILDA);
        try_all(&game, vec![(G, 254)], &[G, W], 0);
        try_all(&game, vec![(G, 255)], &[W], 0);
        try_all(&game, vec![(W, 255)], &[G], 0);
        try_all(&game, vec![(W, 255), (G, 255)], &[], 0);

        // Wild Growth's {G} is ordinary mana in either case (#1683).
        game.enchant(GROWTH, plaza);
        try_all(&game, vec![(G, 253)], &[G, W], 1);
        try_all(&game, vec![(G, 254)], &[W], 1);
        game.check(plaza, &[(G, 255)], &[]);
    }
}

/// Both limits at once: Mana Confluence's own color and Wild Growth's {G}.
#[test]
fn issue1684_an_additional_ability_counts_wild_growth() {
    for mut game in games() {
        let confluence = game.put("Mana Confluence");
        game.enchant(GROWTH, confluence);
        check_colors(&game, confluence, &[(G, 253)], &each(&FIVE_COLORS, 1));
        check_colors(
            &game,
            confluence,
            &[(U, 255), (G, 254)],
            &each(&[W, B, R], 1),
        );
        check_colors(&game, confluence, &[(G, 255)], &[]);
    }
}

/// Gaea's Cradle without a creature and Tolarian Academy without an artifact
/// make no mana. Tapping them for mana is still legal (106.12). But Wild
/// Growth triggers only if the ability produces mana (106.12a), so it adds
/// nothing, and a full pool is no reason to leave the action out. With one
/// creature or artifact the land makes its mana, and Wild Growth adds {G}.
#[test]
fn issue1700_a_land_that_makes_no_mana_triggers_nothing() {
    for (name, color, counted) in [
        ("Gaea's Cradle", G, "Llanowar Elves"),
        ("Tolarian Academy", U, "Sol Ring"),
    ] {
        for mut game in games() {
            let land = game.put(name);
            game.enchant(GROWTH, land);
            let empty = |game: &Game, floating: &[(ManaColor, u8)]| {
                for played in game.check_empty(land, floating) {
                    assert!(played.state.objects.get(land).tapped, "{name}");
                    assert!(played.state.stack.is_empty(), "{name}");
                }
            };
            empty(&game, &[]);
            for full in [G, U] {
                empty(&game, &[(full, 255)]);
            }

            game.put(counted);
            let made = vec![(color, 1), (G, 1)];
            check_single(&game, land, &[], Some(made.clone()));
            let needed = 1 + u8::from(color == G);
            let last = 255 - needed;
            check_single(&game, land, &[(G, last)], Some(made));
            check_single(&game, land, &[(G, last + 1)], None);
        }
    }
}

/// Everflowing Chalice without a counter makes no mana either. As a
/// creature it then gets nothing from Badgermole Cub, and {G} with one counter.
#[test]
fn issue1700_an_artifact_creature_that_makes_no_mana_triggers_nothing() {
    for mut game in games() {
        let chalice = game.put("Everflowing Chalice");
        game.put(CUB);
        game.make_robot(chalice);
        for played in game.check_empty(chalice, &[(G, 255)]) {
            assert!(played.state.objects.get(chalice).tapped);
        }
        game.state.objects.get_mut(chalice).counters.charge = 1;
        check_single(&game, chalice, &[(G, 254)], Some(vec![(C, 1), (G, 1)]));
        check_single(&game, chalice, &[(G, 255)], None);
    }
}

/// Mox Amber has no color to make here, so it makes no mana. The animated
/// Amber is a legendary creature itself, but it is colorless.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1700_popular_mox_amber_without_a_color_triggers_nothing() {
    for mut game in games() {
        let amber = game.put("Mox Amber");
        game.put(CUB);
        game.make_robot(amber);
        for floating in [vec![], vec![(G, 255)]] {
            for played in game.check_empty(amber, &floating) {
                assert!(played.state.objects.get(amber).tapped);
            }
        }
    }
}

/// These lands have "{T}: Add {C}" and "{1}, {T}: Add one mana of any color."
const PAID_LANDS: [&str; 4] = [
    "Heap Gate",
    "Conduit Pylons",
    "Planar Nexus",
    "Talon Gates of Madara",
];

/// An action, the mana that pays its {1} if it has that cost, and the mana it
/// makes.
type Paid = (Action, Option<ManaColor>, Mana);

/// `check` for a land with a paid ability. The menu to compare with has one
/// colorless mana for the {1} and room for everything.
#[track_caller]
fn check_paid(game: &Game, land: ObjectId, floating: &[(ManaColor, u8)], rows: &[Paid]) {
    let expected: Vec<(Action, [u8; 6])> = rows
        .iter()
        .map(|(action, paid, made)| {
            let mut after = pool(floating);
            if let Some(paid) = paid {
                after[paid.pool_index()] -= 1;
            }
            for (total, added) in after.iter_mut().zip(pool(made)) {
                *total += added;
            }
            (action.clone(), after)
        })
        .collect();
    for played in game.check_pools(land, &[(C, 1)], floating, &expected) {
        assert!(played.state.objects.get(land).tapped);
    }
}

/// One mana of `color`, and what other permanents add to it.
fn with_extra(color: ManaColor, extra: &[(ManaColor, u8)]) -> Mana {
    let mut made = vec![(color, 1)];
    made.extend(extra);
    made
}

/// The free tap for {C}.
fn free_tap(land: ObjectId, extra: &[(ManaColor, u8)]) -> Paid {
    let action = Action::ActivateManaAbilityChoice(land, C);
    (action, None, with_extra(C, extra))
}

/// The paid tap for each color in `made`, all paid with `paid`.
fn paid_taps(
    land: ObjectId,
    made: &[ManaColor],
    paid: ManaColor,
    extra: &[(ManaColor, u8)],
) -> Vec<Paid> {
    made.iter()
        .map(|&color| {
            let action = Action::ActivateManaAbilityChoice(land, color);
            (action, Some(paid), with_extra(color, extra))
        })
        .collect()
}

/// `FIVE_COLORS` without `color`.
fn others(color: ManaColor) -> Vec<ManaColor> {
    FIVE_COLORS.into_iter().filter(|&c| c != color).collect()
}

/// The colorless mana usually pays. With 255 of a color floating, the land can
/// still make that color, because one of the 255 pays for it.
#[test]
fn issue1661_a_paid_lands_cost_makes_room_for_its_mana() {
    for name in PAID_LANDS {
        for mut game in games() {
            let land = game.put(name);
            let free = free_tap(land, &[]);
            for held in FIVE_COLORS {
                for floating in [100, 254] {
                    let mut rows = paid_taps(land, &FIVE_COLORS, C, &[]);
                    rows.push(free.clone());
                    check_paid(&game, land, &[(held, floating), (C, 1)], &rows);
                }
                let mut rows = paid_taps(land, &others(held), C, &[]);
                rows.extend(paid_taps(land, &[held], held, &[]));
                rows.push(free.clone());
                check_paid(&game, land, &[(held, 255), (C, 1)], &rows);

                let mut rows = paid_taps(land, &FIVE_COLORS, held, &[]);
                rows.push(free.clone());
                check_paid(&game, land, &[(held, 255)], &rows);
            }
            // The free tap has no cost that could make room.
            let rows = paid_taps(land, &FIVE_COLORS, C, &[]);
            check_paid(&game, land, &[(C, 255)], &rows);
        }
    }
}

/// Skycloud Expanse has only "{1}, {T}: Add {W}{U}." The {1} can make room in
/// one of the two colors, not in both.
#[test]
fn issue1661_skycloud_expanses_cost_makes_room_for_one_of_its_colors() {
    for mut game in games() {
        let land = game.put("Skycloud Expanse");
        let cases: [(Mana, Option<ManaColor>); 8] = [
            (vec![(C, 1)], Some(C)),
            (vec![(W, 254), (U, 254), (C, 1)], Some(C)),
            (vec![(W, 255), (C, 1)], Some(W)),
            (vec![(U, 255), (C, 1)], Some(U)),
            (vec![(W, 255), (U, 254), (C, 1)], Some(W)),
            (vec![(W, 255)], Some(W)),
            (vec![(G, 255), (C, 1)], Some(C)),
            (vec![(W, 255), (U, 255), (C, 1)], None),
        ];
        for (floating, paid) in cases {
            let made = vec![(W, 1), (U, 1)];
            let row = paid.map(|paid| (Action::ActivateManaAbility(land), Some(paid), made));
            check_paid(&game, land, &floating, row.as_slice());
        }
    }
}

/// The rules for a player's priority windows, and whether each asks if a plot
/// is all that is left (#1708).
const WINDOW_RULES: [(SeatPriorityWindowsV1, bool); 4] = [
    (SeatPriorityWindowsV1::HarnessV2, false),
    (SeatPriorityWindowsV1::ActionWindowsEndStepV1, false),
    (SeatPriorityWindowsV1::ActionWindowsV1, true),
    (SeatPriorityWindowsV1::EngineWindowsV1, true),
];

/// Which of `WINDOW_RULES` ask if only `EngineWindowsV1` does.
const ENGINE_ONLY: [bool; 4] = [false, false, false, true];

/// Which of `WINDOW_RULES` ask if only `ActionWindowsV1` doesn't.
const ALL_BUT_ACTION_WINDOWS: [bool; 4] = [true, true, false, true];

/// A surface on which both seats play by `rule`.
fn surface(rule: SeatPriorityWindowsV1) -> HarnessSurfaceV2 {
    if rule == SeatPriorityWindowsV1::EngineWindowsV1 {
        return HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Full,
        );
    }
    let mut surface = HarnessSurfaceV2::new();
    surface.set_action_window_seats_v1([rule; 2]).unwrap();
    surface
}

/// With 255 white and 255 blue mana, no payment makes room for Skycloud
/// Expanse's {W}{U}, so it isn't offered. Under Arcane Laboratory a plot is
/// then all that is left. It can be taken in the engine and under the two
/// rules that ask. The other two pass over it, as they do without the land. So
/// does `HarnessSurfaceV1`, the older surface, which is no rule for a seat.
#[test]
fn issue1661_the_only_plot_beside_a_full_skycloud_expanse_can_be_taken() {
    for expanse in [true, false] {
        for mut game in games() {
            let player = game.player;
            if expanse {
                game.put("Skycloud Expanse");
            }
            game.put("Arcane Laboratory");
            let paladin = game.put_for(player, "Spinewoods Paladin", Zone::Hand);
            game.state.players[player.index()].spells_cast_this_turn = 1;
            game.set_mana(&[(W, 255), (U, 255), (G, 1)]);
            let only_the_plot = Decision::CastSpellOrPass {
                player,
                castable_spells: Vec::new(),
                mana_abilities: Vec::new(),
                land_drops: Vec::new(),
                activatable_abilities: Vec::new(),
                plot_actions: vec![paladin],
            };
            let check_plotted = |state: &GameState| {
                let card = state.objects.get(paladin);
                assert_eq!(card.zone, Zone::Exile);
                assert!(card.plotted_turn.is_some());
                let mana = state.players[player.index()].mana_pool.map(u32::from);
                assert_eq!(mana[G.pool_index()], 0);
                assert_eq!(mana.iter().sum::<u32>(), 507);
            };

            let mut raw = game.copy();
            assert_eq!(raw.next(), only_the_plot);
            raw.act(Action::PlotSpell(paladin));
            check_plotted(&raw.state);
            raw.next();

            let start = || {
                let state = game.state.clone();
                if !game.reload {
                    return state;
                }
                let saved = serde_json::to_vec(&state).unwrap();
                serde_json::from_slice(&saved).unwrap()
            };
            let check_passed = |state: &GameState,
                                decision: SurfaceDecision,
                                suppressions: &[Suppression],
                                label: &str| {
                let reason = suppressions[0].reason;
                assert_eq!(reason, SuppressionReason::NoRealOption, "{label}");
                // The mana is gone, and the opponent may play the Island they
                // drew for their own turn.
                let opponent = player.opponent();
                assert_eq!(state.active_player, opponent, "{label}");
                let mana = state.players[player.index()].mana_pool;
                assert_eq!(mana, [0; 6], "{label}");
                assert_eq!(state.objects.get(paladin).zone, Zone::Hand, "{label}");
                let island = Decision::CastSpellOrPass {
                    player: opponent,
                    castable_spells: Vec::new(),
                    mana_abilities: Vec::new(),
                    land_drops: state.players[opponent.index()].hand.clone(),
                    activatable_abilities: Vec::new(),
                    plot_actions: Vec::new(),
                };
                assert_eq!(state.players[opponent.index()].hand.len(), 1, "{label}");
                assert_eq!(decision, SurfaceDecision::Decision(island), "{label}");
            };

            let mut state = start();
            let mut older = HarnessSurfaceV1::new();
            let decision = older.next_decision(&mut state);
            let label = format!("older, {player:?}, reload {}, {expanse}", game.reload);
            check_passed(&state, decision, older.suppressions(), &label);

            for (rule, asks) in WINDOW_RULES {
                let label = format!("{rule:?}, {player:?}, reload {}, {expanse}", game.reload);
                let mut state = start();
                let mut surface = surface(rule);
                let decision = surface.next_decision(&mut state);
                if !asks {
                    check_passed(&state, decision, surface.suppressions(), &label);
                    continue;
                }
                assert_eq!(
                    decision,
                    SurfaceDecision::Decision(only_the_plot.clone()),
                    "{label}"
                );
                let plot = SurfaceAction::Action(Action::PlotSpell(paladin));
                assert!(
                    legal_action_candidates_v1(&decision, &state)
                        .unwrap()
                        .iter()
                        .any(|row| row.surface_action == plot),
                    "{label}"
                );
                surface
                    .apply(&mut state, plot)
                    .unwrap_or_else(|error| panic!("{label}: {error}"));
                check_plotted(&state);
            }
        }
    }
}

/// Wild Growth adds {G} to each tap, whatever the land makes. One mana pays, so
/// it can make room for the land's mana or for that {G}, not for both.
#[test]
fn issue1661_a_paid_lands_cost_makes_room_for_wild_growths_green() {
    let green = [(G, 1)];
    for name in PAID_LANDS {
        for mut game in games() {
            let land = game.put(name);
            game.enchant(GROWTH, land);
            let free = free_tap(land, &green);

            let mut rows = paid_taps(land, &FIVE_COLORS, C, &green);
            rows.push(free.clone());
            check_paid(&game, land, &[(G, 253), (C, 1)], &rows);

            let mut rows = paid_taps(land, &others(G), C, &green);
            rows.extend(paid_taps(land, &[G], G, &green));
            rows.push(free.clone());
            check_paid(&game, land, &[(G, 254), (C, 1)], &rows);

            let mut rows = paid_taps(land, &[W, B, R], C, &green);
            rows.extend(paid_taps(land, &[U], U, &green));
            rows.extend(paid_taps(land, &[G], G, &green));
            rows.push(free);
            check_paid(&game, land, &[(U, 255), (G, 254), (C, 1)], &rows);

            let rows = paid_taps(land, &others(G), G, &green);
            check_paid(&game, land, &[(G, 255), (C, 1)], &rows);

            let rows = paid_taps(land, &[W, B, R], G, &green);
            check_paid(&game, land, &[(U, 255), (G, 255), (C, 1)], &rows);
        }
    }

    for mut game in games() {
        let land = game.put("Skycloud Expanse");
        game.enchant(GROWTH, land);
        let cases: [(Mana, Option<ManaColor>); 4] = [
            (vec![(G, 254), (C, 1)], Some(C)),
            (vec![(G, 255), (C, 1)], Some(G)),
            (vec![(W, 255), (G, 254), (C, 1)], Some(W)),
            (vec![(W, 255), (G, 255), (C, 1)], None),
        ];
        for (floating, paid) in cases {
            let made = vec![(W, 1), (U, 1), (G, 1)];
            let row = paid.map(|paid| (Action::ActivateManaAbility(land), Some(paid), made));
            check_paid(&game, land, &floating, row.as_slice());
        }
    }
}

/// Yavimaya makes the land a Forest. So it also has a free {G} of its own, and
/// Utopia Sprawl and Nissa see it.
#[test]
fn issue1661_a_paid_forest_makes_room_for_sprawl_and_nissa() {
    for mut game in games() {
        game.put("Yavimaya, Cradle of Growth");
        let mut nissa = game.copy();

        let land = game.put("Heap Gate");
        game.sprawl(land, B);
        let black = [(B, 1)];
        let forest = Action::ActivateLandTypeManaV1(land, G);
        let mut rows = paid_taps(land, &others(B), C, &black);
        rows.extend(paid_taps(land, &[B], B, &black));
        rows.push(free_tap(land, &black));
        rows.push((forest, None, with_extra(G, &black)));
        check_paid(&game, land, &[(B, 254), (C, 1)], &rows);
        let rows = paid_taps(land, &others(B), B, &black);
        check_paid(&game, land, &[(B, 255), (C, 1)], &rows);

        nissa.cast("Nissa, Who Shakes the World", &[(G, 2), (C, 3)]);
        let land = nissa.put("Heap Gate");
        let green = [(G, 1)];
        let mut rows = paid_taps(land, &others(G), C, &green);
        rows.extend(paid_taps(land, &[G], G, &green));
        rows.push(free_tap(land, &green));
        check_paid(&nissa, land, &[(G, 254), (C, 1)], &rows);
        let rows = paid_taps(land, &others(G), G, &green);
        check_paid(&nissa, land, &[(G, 255), (C, 1)], &rows);
    }
}

/// Under Contamination each of the land's two abilities makes one {B}. The {1}
/// makes room for that {B} or for Wild Growth's {G}. How much of the ability's
/// own color floats doesn't matter.
#[test]
fn issue1661_a_paid_land_under_contamination_makes_room_for_its_black() {
    for mut game in games() {
        game.put_for(game.player.opponent(), "Contamination", Zone::Battlefield);
        let land = game.put("Talon Gates of Madara");
        let expanse = game.put("Skycloud Expanse");
        let paid_tap =
            Action::ActivateReplacedManaAbilityV1(land, ReplacedManaAbilityV1::Printed(W), None);
        let rows = |extra: &[(ManaColor, u8)], free: bool, paid: Option<ManaColor>| {
            let made = with_extra(B, extra);
            let mut rows: Vec<Paid> = Vec::new();
            if free {
                rows.push((Action::ActivateManaAbility(land), None, made.clone()));
            }
            if paid.is_some() {
                rows.push((paid_tap.clone(), paid, made));
            }
            rows
        };
        check_paid(&game, land, &[(B, 254), (C, 1)], &rows(&[], true, Some(C)));
        check_paid(&game, land, &[(W, 255), (C, 1)], &rows(&[], true, Some(C)));
        check_paid(&game, land, &[(B, 255), (C, 1)], &rows(&[], false, Some(B)));

        let cases: [(Mana, ManaColor); 2] = [
            (vec![(W, 255), (U, 255), (C, 1)], C),
            (vec![(B, 255), (C, 1)], B),
        ];
        for (floating, paid) in cases {
            let row = (
                Action::ActivateManaAbility(expanse),
                Some(paid),
                vec![(B, 1)],
            );
            check_paid(&game, expanse, &floating, &[row]);
        }

        game.enchant(GROWTH, land);
        let green = [(G, 1)];
        check_paid(
            &game,
            land,
            &[(G, 254), (C, 1)],
            &rows(&green, true, Some(C)),
        );
        check_paid(
            &game,
            land,
            &[(G, 255), (C, 1)],
            &rows(&green, false, Some(G)),
        );
        let full = [(B, 255), (G, 255), (C, 1)];
        check_paid(&game, land, &full, &rows(&green, false, None));
    }
}

/// Damping Sphere turns Skycloud Expanse's two mana into one {C}. A tap for one
/// mana stays as it is.
#[test]
fn issue1661_a_paid_land_under_damping_sphere_makes_room_for_what_it_adds() {
    for mut game in games() {
        game.put_for(game.player.opponent(), "Damping Sphere", Zone::Battlefield);
        let gates = game.put("Talon Gates of Madara");
        let mut rows = paid_taps(gates, &others(U), C, &[]);
        rows.extend(paid_taps(gates, &[U], U, &[]));
        rows.push(free_tap(gates, &[]));
        check_paid(&game, gates, &[(U, 255), (C, 1)], &rows);

        let land = game.put("Skycloud Expanse");
        let tap = Action::ActivateManaAbility(land);
        let pools: [Mana; 2] = [vec![(C, 255)], vec![(W, 255), (U, 255), (C, 1)]];
        for floating in pools {
            let row = (tap.clone(), Some(C), vec![(C, 1)]);
            check_paid(&game, land, &floating, &[row]);
        }
        game.enchant(GROWTH, land);
        for (green, paid) in [(254, C), (255, G)] {
            let row = (tap.clone(), Some(paid), vec![(C, 1), (G, 1)]);
            check_paid(&game, land, &[(G, green), (C, 1)], &[row]);
        }
    }
}

/// A game that goes on from one window, with both seats under the same rule
/// for priority windows, or in the engine itself.
struct Table {
    state: GameState,
    surface: Option<HarnessSurfaceV2>,
    reload: bool,
    label: String,
}

impl Table {
    fn next(&mut self) -> Decision {
        if self.reload {
            let saved = serde_json::to_vec(&self.state).unwrap();
            self.state = serde_json::from_slice(&saved).unwrap();
        }
        let decision = match &mut self.surface {
            Some(surface) => match surface.next_decision(&mut self.state) {
                SurfaceDecision::Decision(decision) => decision,
                other => panic!("{}: {other:?}", self.label),
            },
            None => engine::advance_until_decision(&mut self.state),
        };
        assert!(
            !matches!(decision, Decision::Halted { .. }),
            "{}: {decision:?}",
            self.label
        );
        decision
    }

    /// Answers the open decision and returns the next one.
    fn act(&mut self, action: Action) -> Decision {
        let result = match &mut self.surface {
            Some(surface) => surface.apply(&mut self.state, SurfaceAction::Action(action.clone())),
            None => engine::step(&mut self.state, action.clone()),
        };
        result.unwrap_or_else(|error| panic!("{}: {action:?}: {error}", self.label));
        self.next()
    }

    /// Both players pass from `decision` on, until something else is asked.
    fn pass_on(&mut self, mut decision: Decision) -> Decision {
        for _ in 0..4 {
            if !matches!(decision, Decision::CastSpellOrPass { .. }) {
                return decision;
            }
            decision = self.act(Action::Pass);
        }
        panic!("{}: only priority is asked", self.label);
    }

    /// Whether `decision` gives the player priority in the window where
    /// `game` stands.
    fn asks(&self, game: &Game, decision: &Decision) -> bool {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == game.player)
            && self.state.active_player == game.state.active_player
            && self.state.step == game.state.step
            && self.state.stack.len() == game.state.stack.len()
    }

    fn mana(&self, player: PlayerId) -> [u8; 6] {
        self.state.players[player.index()].mana_pool
    }

    fn zone(&self, object: ObjectId) -> Zone {
        self.state.objects.get(object).zone
    }
}

impl Game {
    /// Both players pass and attack with nobody until this player may act in
    /// `step` of a turn of `active`.
    fn pass_until(&mut self, active: PlayerId, step: Step) {
        for _ in 0..200 {
            let action = match self.next() {
                Decision::CastSpellOrPass { player, .. }
                    if player == self.player
                        && self.state.active_player == active
                        && self.state.step == step =>
                {
                    return;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("{other:?}"),
            };
            self.act(action);
        }
        panic!("the game never got there");
    }

    /// This window under `rule`, or in the engine itself without one.
    fn table(&self, rule: Option<SeatPriorityWindowsV1>) -> Table {
        Table {
            state: self.state.clone(),
            surface: rule.map(surface),
            reload: self.reload,
            label: format!("{rule:?}, {:?}, reload {}", self.player, self.reload),
        }
    }

    /// The player can only make mana in this window. The mana test says
    /// whether that enables a spell or an ability. It needs exactly `tries`
    /// activations for that, and doesn't give up at its limit of 64, where it
    /// would ask in any case.
    #[track_caller]
    fn check_mana_test(&self, enables: bool, tries: u32) {
        let mut game = self.copy();
        let Decision::CastSpellOrPass {
            player,
            castable_spells,
            mana_abilities,
            land_drops,
            activatable_abilities,
            plot_actions,
        } = game.next()
        else {
            panic!("nobody has priority");
        };
        assert_eq!(player, game.player);
        assert!(castable_spells.is_empty() && plot_actions.is_empty());
        assert!(land_drops.is_empty() && activatable_abilities.is_empty());
        let test = mana_enables_action_v1(&game.state, player, &mana_abilities, false);
        let label = format!("{player:?}, reload {}: {test:?}", self.reload);
        assert_eq!(test.enables, enables, "{label}");
        assert_eq!(test.activations, tries, "{label}");
        assert!(!test.cap_reached, "{label}");
    }

    /// Opens this window under each of `WINDOW_RULES` and in the engine.
    /// `kept` says under which rules the player is asked. The engine always
    /// asks. Returns the games where the player is asked now, and the others
    /// with the next decision in them.
    #[track_caller]
    fn windows(&self, kept: [bool; 4]) -> (Vec<Table>, Vec<(Table, Decision)>) {
        let mut raw = self.table(None);
        let decision = raw.next();
        assert!(raw.asks(self, &decision), "{}: {decision:?}", raw.label);
        let mut asked = vec![raw];
        let mut passed = Vec::new();
        for ((rule, _), kept) in WINDOW_RULES.into_iter().zip(kept) {
            let mut table = self.table(Some(rule));
            let decision = table.next();
            let asks = table.asks(self, &decision);
            assert_eq!(asks, kept, "{}: {decision:?}", table.label);
            if kept {
                asked.push(table);
            } else {
                passed.push((table, decision));
            }
        }
        (asked, passed)
    }
}

/// Where Wild Growth is, beside an Ancient Tomb and a Gaea's Cradle without a
/// creature.
#[derive(Clone, Copy)]
enum Growth {
    /// The Cradle makes no mana, so Wild Growth adds nothing (#1700).
    OnCradle,
    /// The Tomb makes {C}{C}, so Wild Growth adds {G}.
    OnTomb,
    Gone,
}

impl Growth {
    fn enchant(self, game: &mut Game, cradle: ObjectId, tomb: ObjectId) {
        let host = match self {
            Growth::OnCradle => cradle,
            Growth::OnTomb => tomb,
            Growth::Gone => return,
        };
        game.enchant(GROWTH, host);
    }
}

/// The opponent's end step. The player's Ancestral Recall is on the stack, and
/// the opponent's Spell Pierce on it. The player may act. Returns the Recall.
fn await_spell_pierce_on_recall(game: &mut Game) -> ObjectId {
    let player = game.player;
    let opponent = player.opponent();
    game.state.active_player = opponent;
    game.state.priority_player = opponent;
    game.put("Island");
    let recall = game.put_for(player, "Ancestral Recall", Zone::Hand);
    game.put_for(opponent, "Island", Zone::Battlefield);
    let pierce = game.put_for(opponent, "Spell Pierce", Zone::Hand);

    game.pass_until(opponent, Step::End);
    game.act(Action::CastSpell(recall));
    game.act(Action::ChooseTarget(Target::Player(player)));
    game.act(Action::Pass);
    game.act(Action::CastSpell(pierce));
    game.act(Action::ChooseTarget(Target::Object(recall)));
    game.act(Action::Pass);
    game.next();
    assert_eq!(game.state.stack.len(), 2);
    assert_eq!(game.mana(), [0; 6]);
    recall
}

/// The same with an untapped Tomb and Cradle, and Veil of Summer in hand.
/// Returns the Recall and the Tomb.
fn await_spell_pierce(game: &mut Game, growth: Growth) -> (ObjectId, ObjectId) {
    let tomb = game.put("Ancient Tomb");
    let cradle = game.put("Gaea's Cradle");
    growth.enchant(game, cradle, tomb);
    game.put_for(game.player, "Veil of Summer", Zone::Hand);
    (await_spell_pierce_on_recall(game), tomb)
}

/// The Tomb's mana can pay for Spell Pierce if the player taps it before Spell
/// Pierce resolves. The mana test doesn't look at that payment.
///
/// `ActionWindowsV1` and `ActionWindowsEndStepV1` asked here before #1700, only
/// because the test counted Wild Growth's {G} for the empty Cradle and found
/// Veil of Summer. Now they pass, and Spell Pierce counters the Recall. Without
/// Wild Growth they always passed. `HarnessV2` never asks in an end step. The
/// engine and `EngineWindowsV1` ask, now as before. What happened before #1700
/// comes from reading that code, not from a run.
#[test]
fn issue1700_an_empty_cradle_opens_no_window_to_pay_for_spell_pierce() {
    for game in games() {
        for (growth, kept, enables, tries) in [
            (Growth::OnCradle, ENGINE_ONLY, false, 4),
            (Growth::Gone, ENGINE_ONLY, false, 4),
            // The Tomb and Wild Growth really make {G} for Veil of Summer.
            (Growth::OnTomb, [false, true, true, true], true, 1),
        ] {
            let mut game = game.copy();
            let (recall, tomb) = await_spell_pierce(&mut game, growth);
            let player = game.player;
            game.check_mana_test(enables, tries);
            let (asked, passed) = game.windows(kept);
            if enables {
                continue;
            }
            for mut table in asked {
                let label = table.label.clone();
                let decision = table.act(Action::ActivateManaAbility(tomb));
                assert_eq!(table.mana(player), pool(&[(C, 2)]), "{label}");
                let life = table.state.players[player.index()].life;
                assert_eq!(life, game.life() - 2, "{label}");
                let decision = table.pass_on(decision);
                assert!(
                    matches!(&decision, Decision::ChooseEffectBoolean { player: payer, .. }
                        if *payer == player),
                    "{label}: {decision:?}"
                );
                table.act(Action::ChooseEffectBoolean(true));
                assert_eq!(table.mana(player), [0; 6], "{label}");
                assert_eq!(table.zone(recall), Zone::Stack, "{label}");
                table.act(Action::Pass);
                table.act(Action::Pass);
                assert_eq!(table.zone(recall), Zone::Graveyard, "{label}");
                // Veil of Summer and three new cards.
                let hand = &table.state.players[player.index()].hand;
                assert_eq!(hand.len(), 4, "{label}");
            }
            for (table, decision) in passed {
                let label = format!("{}: {decision:?}", table.label);
                assert_eq!(table.zone(recall), Zone::Graveyard, "{label}");
                assert_eq!(table.state.active_player, player, "{label}");
                assert_eq!(table.state.step, Step::Main1, "{label}");
                // Veil of Summer and the card for the turn.
                let hand = &table.state.players[player.index()].hand;
                assert_eq!(hand.len(), 2, "{label}");
            }
        }
    }
}

/// The player's first main phase, after they played Ancient Tomb and tapped two
/// Forests for {G}{G}. They have a Cradle without a creature, and Spinewoods
/// Paladin in hand. Returns the Paladin and the Tomb.
fn await_paladin(game: &mut Game, growth: Growth) -> (ObjectId, ObjectId) {
    let cradle = game.put("Gaea's Cradle");
    let forests = [0; 2].map(|_| game.put("Forest"));
    let paladin = game.put_for(game.player, "Spinewoods Paladin", Zone::Hand);
    let tomb = game.put_for(game.player, "Ancient Tomb", Zone::Hand);
    game.act(Action::PlayLand(tomb));
    growth.enchant(game, cradle, tomb);
    for forest in forests {
        game.act(Action::ActivateManaAbility(forest));
    }
    game.next();
    assert_eq!(game.mana(), pool(&[(G, 2)]));
    (paladin, tomb)
}

/// With the Tomb's {C}{C} the player can plot Spinewoods Paladin for {3}{G}, but
/// not cast it for {4}{G}. The mana test looks for a spell and doesn't look at
/// the plot (#1708).
///
/// `ActionWindowsV1` asked here before #1700, only because the test counted Wild
/// Growth's {G} for the empty Cradle as the fifth mana. Now it passes, and the
/// plot is lost for this turn. Without Wild Growth it always passed. The other
/// three rules and the engine ask, now as before, and the plot can be taken
/// there. What happened before #1700 comes from reading that code, not from a
/// run.
#[test]
fn issue1700_an_empty_cradle_opens_no_window_to_plot_with_a_tomb() {
    for game in games() {
        for (growth, kept, enables, tries) in [
            (Growth::OnCradle, ALL_BUT_ACTION_WINDOWS, false, 4),
            (Growth::Gone, ALL_BUT_ACTION_WINDOWS, false, 4),
            // The Tomb and Wild Growth really make the fifth mana.
            (Growth::OnTomb, [true; 4], true, 2),
        ] {
            let mut game = game.copy();
            let (paladin, tomb) = await_paladin(&mut game, growth);
            let player = game.player;
            game.check_mana_test(enables, tries);
            let (asked, passed) = game.windows(kept);
            if enables {
                continue;
            }
            for mut table in asked {
                let label = table.label.clone();
                let decision = table.act(Action::ActivateManaAbility(tomb));
                assert_eq!(table.mana(player), pool(&[(G, 2), (C, 2)]), "{label}");
                assert!(table.asks(&game, &decision), "{label}: {decision:?}");
                let Decision::CastSpellOrPass {
                    castable_spells,
                    plot_actions,
                    ..
                } = decision
                else {
                    unreachable!();
                };
                assert!(castable_spells.is_empty(), "{label}");
                assert_eq!(plot_actions, [paladin], "{label}");
                table.act(Action::PlotSpell(paladin));
                assert_eq!(table.zone(paladin), Zone::Exile, "{label}");
                let plotted = table.state.objects.get(paladin).plotted_turn;
                assert!(plotted.is_some(), "{label}");
                assert_eq!(table.mana(player), [0; 6], "{label}");
            }
            for (table, decision) in passed {
                let label = format!("{}: {decision:?}", table.label);
                assert_eq!(table.state.active_player, player.opponent(), "{label}");
                assert_eq!(table.zone(paladin), Zone::Hand, "{label}");
                assert_eq!(table.mana(player), [0; 6], "{label}");
            }
        }
    }
}

/// With 255 green mana, an Island with Wild Growth has no room and isn't
/// offered. One spell was cast under Arcane Laboratory, so Highway Robbery can
/// only be plotted, for {1}{R}, and only Black Lotus makes that {R}. The mana
/// test doesn't look at the plot (#1708).
///
/// Before #1683 `ActionWindowsV1` asked here, only because trying the Island
/// stopped the game, and the mana test takes that for something to do. Now it
/// passes, and the plot is lost for this turn. Without the Island it always
/// passed. The other three rules and the engine ask, now as before.
///
/// Once the Lotus has made {R}, the plot is all that is left. `HarnessV2` and
/// `ActionWindowsEndStepV1` pass such a window, so the plot is lost there too,
/// as it always was without the Island. Before #1683 the Island's tap, which
/// stopped the game, still kept that window open. What happened before #1683
/// comes from reading that code, not from a run.
#[test]
fn issue1683_an_island_without_room_opens_no_window_to_plot_with_a_lotus() {
    for game in games() {
        for (with_island, spell_cast, kept) in [
            (true, true, ALL_BUT_ACTION_WINDOWS),
            (false, true, ALL_BUT_ACTION_WINDOWS),
            // Without an earlier spell, the Lotus can pay to cast the Robbery.
            (true, false, [true; 4]),
        ] {
            let mut game = game.copy();
            let player = game.player;
            if spell_cast {
                game.cast("Arcane Laboratory", &[(U, 1), (C, 2)]);
            } else {
                game.put("Arcane Laboratory");
            }
            let island = with_island.then(|| {
                let island = game.put("Island");
                game.enchant(GROWTH, island);
                island
            });
            let lotus = game.put("Black Lotus");
            let robbery = game.put_for(player, "Highway Robbery", Zone::Hand);
            let full = [(G, 255)];
            game.set_mana(&full);
            if let Some(island) = island {
                check_single(&game, island, &full, None);
            }
            // The Lotus makes {W}, {U}, {B} or {R}. Green is full.
            game.check_mana_test(!spell_cast, 4);
            let (asked, passed) = game.windows(kept);
            if !spell_cast {
                continue;
            }

            // The engine, `HarnessV2`, `ActionWindowsEndStepV1` and
            // `EngineWindowsV1`.
            for (mut table, offers_a_plot) in asked.into_iter().zip([true, false, false, true]) {
                let label = table.label.clone();
                let decision = table.act(Action::ActivateManaAbilityChoice(lotus, R));
                assert_eq!(table.zone(lotus), Zone::Graveyard, "{label}");
                if !offers_a_plot {
                    assert!(!table.asks(&game, &decision), "{label}: {decision:?}");
                    assert!(
                        matches!(&decision, Decision::CastSpellOrPass { plot_actions, .. }
                            if plot_actions.is_empty()),
                        "{label}: {decision:?}"
                    );
                    assert_eq!(table.mana(player), [0; 6], "{label}");
                    assert_eq!(table.zone(robbery), Zone::Hand, "{label}");
                    continue;
                }
                assert_eq!(table.mana(player), pool(&[(R, 3), (G, 255)]), "{label}");
                assert!(table.asks(&game, &decision), "{label}: {decision:?}");
                let only_the_plot = Decision::CastSpellOrPass {
                    player,
                    castable_spells: Vec::new(),
                    mana_abilities: Vec::new(),
                    land_drops: Vec::new(),
                    activatable_abilities: Vec::new(),
                    plot_actions: vec![robbery],
                };
                assert_eq!(decision, only_the_plot, "{label}");
                table.act(Action::PlotSpell(robbery));
                assert_eq!(table.zone(robbery), Zone::Exile, "{label}");
                let plotted = table.state.objects.get(robbery).plotted_turn;
                assert!(plotted.is_some(), "{label}");
                let left: u32 = table.mana(player).map(u32::from).iter().sum();
                assert_eq!(left, 256, "{label}");
            }
            for (table, decision) in passed {
                let label = format!("{}: {decision:?}", table.label);
                assert_eq!(table.state.active_player, player.opponent(), "{label}");
                assert_eq!(table.zone(robbery), Zone::Hand, "{label}");
                assert_eq!(table.zone(lotus), Zone::Battlefield, "{label}");
                assert_eq!(table.mana(player), [0; 6], "{label}");
            }
        }
    }
}

/// The same Island beside Phyrexian Tower, Dryad Arbor and Crucible of Worlds,
/// with a land drop left and no land in hand or graveyard. The player can
/// sacrifice the Arbor to the Tower for {B}{B} and play it again. The mana test
/// doesn't look at a land to play.
///
/// Before #1683 `ActionWindowsV1` asked here, only because trying the Island
/// stopped the game. Now it passes, and the land play is lost for this turn.
/// Without Wild Growth the Island's {U} fits, and it always passed. The other
/// three rules and the engine ask, now as before. What happened before #1683
/// comes from reading that code, not from a run.
#[test]
fn issue1683_an_island_without_room_opens_no_window_to_play_a_sacrificed_land() {
    for game in games() {
        for (growth, ritual, kept, tries) in [
            // The Tower's {C}, and its {B}{B}.
            (true, false, ALL_BUT_ACTION_WINDOWS, 2),
            // The Island and either tap of the Tower, alone and in both orders.
            (false, false, ALL_BUT_ACTION_WINDOWS, 7),
            // The Tower's {B}{B} can pay for Dark Ritual.
            (true, true, [true; 4], 2),
        ] {
            let mut game = game.copy();
            let player = game.player;
            game.put("Crucible of Worlds");
            let island = game.put("Island");
            if growth {
                game.enchant(GROWTH, island);
            }
            let tower = game.put("Phyrexian Tower");
            let arbor = game.put("Dryad Arbor");
            if ritual {
                game.put_for(player, "Dark Ritual", Zone::Hand);
            }
            let full = [(G, 255)];
            game.set_mana(&full);
            let blue = (!growth).then(|| vec![(U, 1)]);
            check_single(&game, island, &full, blue);
            game.check_mana_test(ritual, tries);
            let (asked, passed) = game.windows(kept);
            if ritual {
                continue;
            }

            for mut table in asked {
                let label = table.label.clone();
                let sacrifice = Action::ActivateManaAbilityWithCostTarget(tower, B, arbor);
                let decision = table.act(sacrifice);
                assert_eq!(table.mana(player), pool(&[(B, 2), (G, 255)]), "{label}");
                assert_eq!(table.zone(arbor), Zone::Graveyard, "{label}");
                assert!(table.asks(&game, &decision), "{label}: {decision:?}");
                let Decision::CastSpellOrPass { land_drops, .. } = decision else {
                    unreachable!();
                };
                assert_eq!(land_drops, [arbor], "{label}");
                table.act(Action::PlayLand(arbor));
                assert_eq!(table.zone(arbor), Zone::Battlefield, "{label}");
            }
            for (mut table, decision) in passed {
                let label = table.label.clone();
                // Only the Arbor's attack is asked in the rest of the turn.
                assert!(
                    matches!(decision, Decision::DeclareAttackers { .. }),
                    "{label}: {decision:?}"
                );
                let decision = table.act(Action::DeclareAttackers(Vec::new()));
                let label = format!("{label}: {decision:?}");
                assert_eq!(table.state.active_player, player.opponent(), "{label}");
                assert_eq!(table.zone(arbor), Zone::Battlefield, "{label}");
                assert!(!table.state.objects.get(tower).tapped, "{label}");
                assert_eq!(table.mana(player), [0; 6], "{label}");
            }
        }
    }
}

/// The opponent's end step, with both players at 3 life. The opponent's
/// Lightning Bolt at the player is on the stack, and they have passed. The
/// player has tapped Gaea's Cradle. They have a Bolt too, a plain Forest and
/// one with Utopia Sprawl for {R}. If the player taps that one, their own Bolt
/// resolves first and wins.
///
/// The mana test takes the two Forests for the same: one card, one color and
/// no cost target. It tries only the one with the lower object number. If that
/// is the plain one and its {G} fills the pool, the other one has no room
/// after it, and the test finds nothing (#1708).
///
/// Before #1683 `ActionWindowsV1` and `ActionWindowsEndStepV1` asked here, only
/// because the first Forest had Wild Growth. It was offered without room for
/// Wild Growth's {G}, and it was the one Forest that the test tried. That
/// stopped the simulated game, and the mana test takes that for something to
/// do. It never saw the {R}. Now they pass, and the player loses. Without that
/// Forest they always passed. `HarnessV2` never asks in an end step. The engine
/// and `EngineWindowsV1` ask, now as before. What happened before #1683 comes
/// from reading that code, not from a run.
#[test]
fn issue1683_a_forest_without_room_opens_no_window_for_a_second_forests_red() {
    for game in games() {
        for (with_growth, sprawl_first, goblins, kept, enables, tries) in [
            // Only the plain Forest is tried.
            (true, false, 254, ENGINE_ONLY, false, 1),
            (false, false, 254, ENGINE_ONLY, false, 1),
            // The Forest with Sprawl is the one that is tried.
            (true, true, 254, [false, true, true, true], true, 1),
            // The plain Forest leaves room for the other one after it.
            (false, false, 253, [false, true, true, true], true, 2),
        ] {
            let mut game = game.copy();
            let player = game.player;
            let opponent = player.opponent();
            game.state.active_player = opponent;
            game.state.priority_player = opponent;
            // `pass_until` waits for the priority of `game.player`.
            game.player = opponent;
            game.pass_until(opponent, Step::End);
            game.player = player;

            for seat in &mut game.state.players {
                seat.life = 3;
            }
            let with_growth = with_growth.then(|| {
                let forest = game.put("Forest");
                game.enchant(GROWTH, forest);
                forest
            });
            let forests = [0; 2].map(|_| game.put("Forest"));
            let red = forests[usize::from(!sprawl_first)];
            let plain = forests[usize::from(sprawl_first)];
            game.sprawl(red, R);
            let cradle = game.put("Gaea's Cradle");
            for _ in 0..goblins {
                game.put("Goblin Token");
            }
            let bolt = game.put_for(player, "Lightning Bolt", Zone::Hand);
            game.put_for(opponent, "Mountain", Zone::Battlefield);
            let their_bolt = game.put_for(opponent, "Lightning Bolt", Zone::Hand);
            game.act(Action::CastSpell(their_bolt));
            game.act(Action::ChooseTarget(Target::Player(player)));
            game.act(Action::Pass);
            game.act(Action::ActivateManaAbility(cradle));
            game.next();
            assert_eq!(game.state.stack.len(), 1);
            let floating = [(G, goblins)];
            assert_eq!(game.mana(), pool(&floating));

            // The same card in the same form, but not the same mana.
            let objects = &game.state.objects;
            assert_eq!(objects.get(plain).card_def, objects.get(red).card_def);
            assert_eq!(plain < red, !sprawl_first);
            check_single(&game, plain, &floating, Some(vec![(G, 1)]));
            check_single(&game, red, &floating, Some(vec![(G, 1), (R, 1)]));
            if let Some(forest) = with_growth {
                assert!(forest < plain && forest < red);
                check_single(&game, forest, &floating, None);
            }
            // After the plain one, the other one fits only with 253 Goblins.
            let mut after = game.copy();
            after.act(Action::ActivateManaAbility(plain));
            assert_eq!(after.mana(), pool(&[(G, goblins + 1)]));
            assert_eq!(after.taps(red).is_empty(), goblins == 254);

            game.check_mana_test(enables, tries);
            let (asked, passed) = game.windows(kept);
            if enables {
                continue;
            }
            for mut table in asked {
                let label = table.label.clone();
                let decision = table.act(Action::ActivateManaAbility(red));
                let floating = pool(&[(R, 1), (G, 255)]);
                assert_eq!(table.mana(player), floating, "{label}");
                assert!(table.asks(&game, &decision), "{label}: {decision:?}");
                table.act(Action::CastSpell(bolt));
                let decision = table.act(Action::ChooseTarget(Target::Player(opponent)));
                assert_eq!(table.mana(player), pool(&[(G, 255)]), "{label}");
                let decision = table.pass_on(decision);
                let winner = Some(player);
                assert_eq!(decision, Decision::GameOver { winner }, "{label}");
                assert_eq!(table.zone(their_bolt), Zone::Stack, "{label}");
                assert_eq!(table.state.players[player.index()].life, 3, "{label}");
            }
            for (table, decision) in passed {
                let label = &table.label;
                let winner = Some(opponent);
                assert_eq!(decision, Decision::GameOver { winner }, "{label}");
                assert_eq!(table.zone(bolt), Zone::Hand, "{label}");
                assert_eq!(table.state.players[opponent.index()].life, 3, "{label}");
            }
        }
    }
}

const TREASURE: &str = "Treasure Token";

/// What the player has beside Karmic Guide's echo.
struct GuidesUpkeep {
    guide: ObjectId,
    /// The Treasure or Lotus Petal that is a creature.
    source: ObjectId,
    cradle: ObjectId,
    diamond: ObjectId,
}

/// The player casts the creature `name` with `mana`. Its echo is on the stack
/// in their next upkeep.
fn await_echo(game: &mut Game, name: &str, mana: &[(ManaColor, u8)]) -> ObjectId {
    let player = game.player;
    game.cast(name, mana);
    let battlefield = &game.state.players[player.index()].battlefield;
    let creature = *battlefield.last().unwrap();
    game.pass_until(player, Step::Upkeep);
    assert_eq!(game.state.stack.last().unwrap().source, creature);
    creature
}

/// Karmic Guide's echo {3}{W}{W} is on the stack in the player's upkeep. They
/// have a Cub, the artifact `source` as a creature, Gaea's Cradle, Lion's Eye
/// Diamond and `goblins` Goblins. Nothing is tapped.
fn await_guides_echo(game: &mut Game, source: &str, goblins: usize) -> GuidesUpkeep {
    let guide = await_echo(game, "Karmic Guide", &[(W, 2), (C, 3)]);
    game.put(CUB);
    let source = game.put(source);
    game.make_robot(source);
    let cradle = game.put("Gaea's Cradle");
    let diamond = game.put("Lion's Eye Diamond");
    for _ in 0..goblins {
        game.put("Goblin Token");
    }
    game.next();
    assert_eq!(game.mana(), [0; 6]);
    GuidesUpkeep {
        guide,
        source,
        cradle,
        diamond,
    }
}

/// `await_guides_echo`, and then the player taps the Cradle for the Goblins,
/// the Guide, the Cub and `source`. `tapped` is for `source`.
fn await_guides_echo_with_green(
    game: &mut Game,
    source: &str,
    goblins: usize,
    tapped: bool,
) -> GuidesUpkeep {
    let upkeep = await_guides_echo(game, source, goblins);
    game.state.objects.get_mut(upkeep.source).tapped = tapped;
    game.act(Action::ActivateManaAbility(upkeep.cradle));
    game.next();
    let green = u8::try_from(goblins + 3).unwrap();
    assert_eq!(game.mana(), pool(&[(G, green)]));
    upkeep
}

/// Whether `decision` asks how the echo of `creature` resolves.
fn is_echo(decision: &Decision, creature: ObjectId) -> bool {
    matches!(decision, Decision::ChooseEffectOption { source, .. } if *source == creature)
}

/// The echo of `creature` is on the stack, and the mana test finds nothing after
/// `tries` activations. The engine and `EngineWindowsV1` ask. There each of
/// `payers` can be sacrificed for three mana of its color, which pays for the
/// echo and leaves `left` mana. The other rules pass, and the creature is
/// sacrificed.
#[track_caller]
fn check_lost_echo(
    game: &Game,
    creature: ObjectId,
    tries: u32,
    payers: &[(ObjectId, ManaColor)],
    left: u32,
) {
    let player = game.player;
    game.check_mana_test(false, tries);
    for &(payer, color) in payers {
        let (asked, passed) = game.windows(ENGINE_ONLY);
        for mut table in asked {
            let label = table.label.clone();
            let mut floating = game.mana();
            floating[color.pool_index()] += 3;
            let decision = table.act(Action::ActivateManaAbilityChoice(payer, color));
            assert_eq!(table.mana(player), floating, "{label}");
            assert_eq!(table.zone(payer), Zone::Graveyard, "{label}");
            let decision = table.pass_on(decision);
            assert!(is_echo(&decision, creature), "{label}: {decision:?}");
            table.act(Action::ChooseEffectOption(0));
            assert_eq!(table.state.step, Step::Upkeep, "{label}");
            assert_eq!(table.zone(creature), Zone::Battlefield, "{label}");
            let mana: u32 = table.mana(player).map(u32::from).iter().sum();
            assert_eq!(mana, left, "{label}");
        }
        for (mut table, decision) in passed {
            let label = table.label.clone();
            assert!(is_echo(&decision, creature), "{label}: {decision:?}");
            table.act(Action::ChooseEffectOption(0));
            assert_eq!(table.zone(creature), Zone::Graveyard, "{label}");
            assert_eq!(table.zone(payer), Zone::Battlefield, "{label}");
        }
    }
}

/// The player tapped the Cradle with 255 creatures. The Diamond's {W}{W}{W} can
/// now pay for the echo, if it is sacrificed before the echo resolves. The
/// player discards the Bolt for it, and the mana test doesn't look at the
/// payment.
///
/// `ActionWindowsV1` asked here before #1619, only because the Treasure's {R}
/// for the Bolt left out the Cub's {G}. The pool has no room for that {G}. Now
/// the rule passes, and the Guide is sacrificed. With a tapped Treasure it
/// always passed. `HarnessV2` and `ActionWindowsEndStepV1` never ask in an
/// upkeep. The engine and `EngineWindowsV1` ask, now as before. What happened
/// before #1619 comes from reading that code, not from a run.
#[test]
fn issue1619_a_treasure_without_room_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (goblins, tapped, kept, enables) in [
            (252, false, ENGINE_ONLY, false),
            (252, true, ENGINE_ONLY, false),
            // With one Goblin less, the Treasure's {R} and the Cub's {G} fit.
            (251, false, [false, false, true, true], true),
        ] {
            let mut game = game.copy();
            let upkeep = await_guides_echo_with_green(&mut game, TREASURE, goblins, tapped);
            let player = game.player;
            let bolt = game.put_for(player, "Lightning Bolt", Zone::Hand);
            // Without room only the Diamond is tried, once for each of four
            // colors. With room the Treasure's {W}, {U} and {B} come first,
            // each with the Diamond's four colors after it, and then its {R}.
            game.check_mana_test(enables, if enables { 16 } else { 4 });
            let (asked, passed) = game.windows(kept);
            if enables {
                continue;
            }
            for mut table in asked {
                let label = table.label.clone();
                let white = Action::ActivateManaAbilityChoice(upkeep.diamond, W);
                let decision = table.act(white);
                let floating = pool(&[(W, 3), (G, 255)]);
                assert_eq!(table.mana(player), floating, "{label}");
                assert_eq!(table.zone(bolt), Zone::Graveyard, "{label}");
                let decision = table.pass_on(decision);
                assert!(is_echo(&decision, upkeep.guide), "{label}: {decision:?}");
                table.act(Action::ChooseEffectOption(0));
                assert_eq!(table.state.step, Step::Upkeep, "{label}");
                assert_eq!(table.zone(upkeep.guide), Zone::Battlefield, "{label}");
                let left: u32 = table.mana(player).map(u32::from).iter().sum();
                assert_eq!(left, 253, "{label}");
            }
            for (mut table, decision) in passed {
                let label = table.label.clone();
                assert!(is_echo(&decision, upkeep.guide), "{label}: {decision:?}");
                table.act(Action::ChooseEffectOption(0));
                assert_eq!(table.zone(upkeep.guide), Zone::Graveyard, "{label}");
                assert_eq!(table.zone(upkeep.diamond), Zone::Battlefield, "{label}");
            }
        }
    }
}

/// Avalanche Riders' echo {3}{R}, with 255 green mana from the Cradle. Black
/// Lotus can still make {R}{R}{R} for it. An Island with Wild Growth has no
/// room, so its tap isn't offered. The mana test doesn't look at the payment.
///
/// Before #1683 `ActionWindowsV1` asked here, only because trying the Island
/// stopped the game, and the mana test takes that for something to do. Now it
/// passes, and the Riders are sacrificed. Without Wild Growth the Island's {U}
/// fits, and it always passed. `HarnessV2` and `ActionWindowsEndStepV1` never
/// ask in an upkeep. The engine and `EngineWindowsV1` ask, now as before. What
/// happened before #1683 comes from reading that code, not from a run.
#[test]
fn issue1683_an_island_without_room_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (goblins, growth, charm, tries) in [
            // Only the Lotus is tried, for {W}, {U}, {B} and {R}.
            (254, true, false, 4),
            (254, true, true, 4),
            // The Island and the Lotus, alone and in both orders.
            (254, false, false, 13),
            // With one Goblin less the Island and Wild Growth fit. Then the
            // Lotus' fourth color, {R}, can pay for Prismari Charm.
            (253, true, true, 5),
        ] {
            let mut game = game.copy();
            let riders = await_echo(&mut game, "Avalanche Riders", &[(R, 1), (C, 3)]);
            let island = game.put("Island");
            if growth {
                game.enchant(GROWTH, island);
            }
            let cradle = game.put("Gaea's Cradle");
            let lotus = game.put("Black Lotus");
            for _ in 0..goblins {
                game.put("Goblin Token");
            }
            if charm {
                game.put_for(game.player, "Prismari Charm", Zone::Hand);
            }
            game.act(Action::ActivateManaAbility(cradle));
            game.next();
            // The Goblins and the Riders.
            let floating = [(G, u8::try_from(goblins + 1).unwrap())];
            assert_eq!(game.mana(), pool(&floating));

            let made = match (goblins, growth) {
                (254, true) => None,
                (_, true) => Some(vec![(U, 1), (G, 1)]),
                (_, false) => Some(vec![(U, 1)]),
            };
            check_single(&game, island, &floating, made);
            if goblins == 253 {
                game.check_mana_test(true, tries);
                game.windows([false, false, true, true]);
            } else {
                check_lost_echo(&game, riders, tries, &[(lotus, R)], 254);
            }
        }
    }
}

/// Karmic Guide's echo, with 255 green and one colorless mana. Heap Gate wears
/// Wild Growth. Its free {C} has no room for Wild Growth's {G}, and its {G} has
/// room for only one of the two. Those taps aren't offered. The other four
/// colors are, because green mana can pay the {1}. The Diamond can still pay for
/// the echo.
///
/// Before #1683 `ActionWindowsV1` asked here, only because trying the free {C}
/// stopped the game. Now it passes, and the Guide is sacrificed. Without Wild
/// Growth the free {C} fits, and it always passed. What happened before #1683
/// comes from reading that code, not from a run.
#[test]
fn issue1683_a_gate_without_room_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (growth, bolt, tries) in [
            // Four taps of the Diamond and four of the Gate, alone and in both
            // orders.
            (true, false, 40),
            // Four of the Diamond and six of the Gate.
            (false, false, 58),
            // The Diamond's 20 lines find nothing, because it discards the Bolt.
            // The Gate's fourth color, {R}, can pay for it.
            (true, true, 36),
        ] {
            let mut game = game.copy();
            let guide = await_echo(&mut game, "Karmic Guide", &[(W, 2), (C, 3)]);
            let cradle = game.put("Gaea's Cradle");
            let mine = game.put("Urza's Mine");
            let diamond = game.put("Lion's Eye Diamond");
            let gate = game.put("Heap Gate");
            if growth {
                game.enchant(GROWTH, gate);
            }
            for _ in 0..254 {
                game.put("Goblin Token");
            }
            if bolt {
                game.put_for(game.player, "Lightning Bolt", Zone::Hand);
            }
            game.act(Action::ActivateManaAbility(cradle));
            game.act(Action::ActivateManaAbility(mine));
            game.next();
            let floating = [(G, 255), (C, 1)];
            assert_eq!(game.mana(), pool(&floating));

            if growth {
                let rows = paid_taps(gate, &others(G), G, &[(G, 1)]);
                check_paid(&game, gate, &floating, &rows);
            }
            if bolt {
                game.check_mana_test(true, tries);
                game.windows([false, false, true, true]);
            } else {
                check_lost_echo(&game, guide, tries, &[(diamond, W)], 254);
            }
        }
    }
}

/// Karmic Guide's echo, with 255 green mana. The creature Treasure wears two
/// Rancors. Its tap has no room for the Cub's {G}, so it isn't offered. The
/// Diamond can still pay for the echo.
///
/// Before #1619 `ActionWindowsV1` asked here, only because the Treasure's tap
/// left out the Cub's {G}, and the two Rancors then asked for their order. Now
/// it passes, and the Guide is sacrificed. With a tapped Treasure it always
/// passed. What happened before #1619 comes from reading that code, not from a
/// run.
#[test]
fn issue1619_two_rancors_on_a_treasure_open_no_window_to_pay_for_echo() {
    for game in games() {
        for (goblins, tapped, tries) in [
            // Only the Diamond is tried, once for each of four colors.
            (252, false, 4),
            (252, true, 4),
            // With one Goblin less, the Treasure's {W} and the Cub's {G} fit.
            (251, false, 1),
        ] {
            let mut game = game.copy();
            let upkeep = await_guides_echo_with_green(&mut game, TREASURE, goblins, tapped);
            for _ in 0..2 {
                game.enchant("Rancor", upkeep.source);
            }
            if goblins == 252 {
                if !tapped {
                    check_colors(&game, upkeep.source, &[(G, 255)], &[]);
                }
                let payers = [(upkeep.diamond, W)];
                check_lost_echo(&game, upkeep.guide, tries, &payers, 253);
                continue;
            }
            game.check_mana_test(true, tries);
            game.windows([false, false, true, true]);
            game.act(Action::ActivateManaAbilityChoice(upkeep.source, W));
            let decision = game.next();
            assert_eq!(game.mana(), pool(&[(W, 1), (G, 255)]));
            assert!(
                matches!(&decision, Decision::OrderTriggers { player, pending }
                    if *player == game.player && pending.len() == 2),
                "{decision:?}"
            );
        }
    }
}

/// Karmic Guide's echo, with 254 green mana, an Island with Wild Growth, and
/// Prismari Charm {U}{R} in hand. The creature Treasure and the Island each add
/// one {G}, from the Cub and from Wild Growth. There is room for either of
/// them, not for both. The Diamond can still pay for the echo.
///
/// Before #1619 `ActionWindowsV1` asked here, only because the Treasure's {R}
/// left out the Cub's {G}. That kept the room for the Island and so found the
/// Charm. Now it passes, and the Guide is sacrificed. With a tapped Treasure it
/// always passed. What happened before #1619 comes from reading that code, not
/// from a run.
#[test]
fn issue1619_a_cubs_green_in_an_islands_room_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (goblins, tapped, tries) in [
            // The Treasure or the Island, and the Diamond, alone and in both
            // orders. The Treasure and the Diamond have four colors each.
            (251, false, 49),
            // The Island and the Diamond.
            (251, true, 13),
            // With one Goblin less both fit. The Treasure's {W}, {U} and {B}
            // take 14 tries each, and then its {R} and the Island pay for the
            // Charm.
            (250, false, 43),
        ] {
            let mut game = game.copy();
            let upkeep = await_guides_echo_with_green(&mut game, TREASURE, goblins, tapped);
            let island = game.put("Island");
            game.enchant(GROWTH, island);
            game.put_for(game.player, "Prismari Charm", Zone::Hand);
            if goblins == 250 {
                game.check_mana_test(true, tries);
                game.windows([false, false, true, true]);
                continue;
            }

            let floating = [(G, 254)];
            check_single(&game, island, &floating, Some(vec![(U, 1), (G, 1)]));
            if !tapped {
                let made = each(&[W, U, B, R], 1);
                check_colors(&game, upkeep.source, &floating, &made);
                let mut after_red = game.copy();
                after_red.act(Action::ActivateManaAbilityChoice(upkeep.source, R));
                assert!(after_red.taps(island).is_empty());
                let mut after_blue = game.copy();
                after_blue.act(Action::ActivateManaAbility(island));
                assert!(after_blue.taps(upkeep.source).is_empty());
            }
            check_lost_echo(&game, upkeep.guide, tries, &[(upkeep.diamond, W)], 252);
        }
    }
}

/// Karmic Guide's echo, with 255 green mana and an empty hand. The Diamond or
/// Black Lotus can pay for it. The creature Treasure's tap has no room for the
/// Cub's {G}, so it isn't offered.
///
/// Before #1619 `ActionWindowsV1` asked here, only because the Treasure's taps
/// left out the Cub's {G}. With them there are 492 lines to try. The mana test
/// made its 64 tries and a 65th was left, and then it asks in any case. Now 40
/// tries are all there are. It passes, and the Guide is sacrificed. With a
/// tapped Treasure it always passed. What happened before #1619 comes from
/// reading that code, not from a run.
#[test]
fn issue1619_a_search_that_ends_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (tapped, bolt, tries) in [
            // Four taps of the Diamond and four of the Lotus, alone and in both
            // orders.
            (false, false, 40),
            (true, false, 40),
            // The Diamond's 20 lines find nothing, because it discards the Bolt.
            // The Lotus' fourth color, {R}, can pay for it.
            (false, true, 36),
        ] {
            let mut game = game.copy();
            let upkeep = await_guides_echo_with_green(&mut game, TREASURE, 252, tapped);
            let lotus = game.put("Black Lotus");
            if !tapped {
                check_colors(&game, upkeep.source, &[(G, 255)], &[]);
            }
            if bolt {
                game.put_for(game.player, "Lightning Bolt", Zone::Hand);
                game.check_mana_test(true, tries);
                game.windows([false, false, true, true]);
            } else {
                let payers = [(upkeep.diamond, W), (lotus, W)];
                check_lost_echo(&game, upkeep.guide, tries, &payers, 253);
            }
        }
    }
}

/// Karmic Guide's echo under `ActionWindowsV1`, with Lightning Bolt in hand and
/// before the Cradle is tapped. If the Treasure makes {R} first, the Cub's {G}
/// fits, and the Cradle's 254 creatures then fill the pool exactly. The floating
/// {R} for the Bolt keeps each window open, and the Diamond's mana pays for the
/// echo. If the Cradle is tapped first, the next window is passed, and the Guide
/// is lost.
#[test]
fn issue1619_a_treasure_used_before_the_cradle_keeps_the_window_for_echo() {
    for mut game in games() {
        let upkeep = await_guides_echo(&mut game, TREASURE, 252);
        let player = game.player;
        game.put_for(player, "Lightning Bolt", Zone::Hand);
        let start = || {
            let mut table = game.table(Some(SeatPriorityWindowsV1::ActionWindowsV1));
            let decision = table.next();
            assert!(
                table.asks(&game, &decision),
                "{}: {decision:?}",
                table.label
            );
            table
        };
        let red = Action::ActivateManaAbilityChoice(upkeep.source, R);
        let cradle = Action::ActivateManaAbility(upkeep.cradle);
        let white = Action::ActivateManaAbilityChoice(upkeep.diamond, W);

        let mut table = start();
        let label = table.label.clone();
        for (action, green) in [(red, 1), (cradle.clone(), 255)] {
            let decision = table.act(action);
            let floating = pool(&[(R, 1), (G, green)]);
            assert_eq!(table.mana(player), floating, "{label}");
            assert!(table.asks(&game, &decision), "{label}: {decision:?}");
        }
        // The Bolt is gone now, so the next window is passed.
        let decision = table.act(white);
        assert!(is_echo(&decision, upkeep.guide), "{label}: {decision:?}");
        let floating = pool(&[(W, 3), (R, 1), (G, 255)]);
        assert_eq!(table.mana(player), floating, "{label}");
        table.act(Action::ChooseEffectOption(0));
        assert_eq!(table.zone(upkeep.guide), Zone::Battlefield, "{label}");

        let mut table = start();
        let decision = table.act(cradle);
        assert!(is_echo(&decision, upkeep.guide), "{label}: {decision:?}");
        table.act(Action::ChooseEffectOption(0));
        assert_eq!(table.zone(upkeep.guide), Zone::Graveyard, "{label}");
        for unused in [upkeep.source, upkeep.diamond] {
            assert_eq!(table.zone(unused), Zone::Battlefield, "{label}");
        }
    }
}

const PETAL: &str = "Lotus Petal";
const CONSTRUCT: &str = "Karn Construct Token";

/// Artifacts beside Urza, Lord High Artificer, who can tap each for {U}.
struct UrzasArtifacts {
    /// "Tap `source`": it could make {R} itself while it was untapped.
    tap_source: Action,
    /// "Tap `helper`": it makes no mana without Urza.
    tap_helper: Action,
    source: ObjectId,
}

/// Puts Urza, `helper` and `source` onto the battlefield, and a second Petal if
/// `spare`. Lightning Bolt is in hand.
fn put_urza(game: &mut Game, source: &str, helper: &str, spare: bool) -> UrzasArtifacts {
    let urza = game.put("Urza, Lord High Artificer");
    let helper = game.put(helper);
    let source = game.put(source);
    if spare {
        game.put(PETAL);
    }
    game.put_for(game.player, "Lightning Bolt", Zone::Hand);
    let tap = |artifact| Action::ActivateManaAbilityWithCostTarget(urza, U, artifact);
    UrzasArtifacts {
        tap_source: tap(source),
        tap_helper: tap(helper),
        source,
    }
}

/// The artifacts in the two tests below: the one that Urza taps first, the one
/// that is left for him, and whether there is a second Petal.
///
/// A tapped Mox Ruby was never offered. So with it nothing changes, and it
/// shows what the rules for priority windows do without the Petal's fault.
/// Winter Orb can take the Construct's place. A second, untapped Petal is a
/// real source of {R} for the Bolt.
const BESIDE_URZA: [(&str, &str, bool); 4] = [
    (PETAL, CONSTRUCT, false),
    (PETAL, "Winter Orb", false),
    ("Mox Ruby", CONSTRUCT, false),
    (PETAL, CONSTRUCT, true),
];

impl Table {
    /// Spell Pierce resolves and asks for {2}. The player pays with {U}{U}, and
    /// `recall` resolves.
    fn check_pierce_is_paid(&mut self, player: PlayerId, decision: Decision, recall: ObjectId) {
        let decision = self.pass_on(decision);
        assert!(
            matches!(&decision, Decision::ChooseEffectBoolean { player: payer, .. }
                if *payer == player),
            "{}: {decision:?}",
            self.label
        );
        assert_eq!(self.mana(player), pool(&[(U, 2)]), "{}", self.label);
        self.act(Action::ChooseEffectBoolean(true));
        for _ in 0..2 {
            if self.zone(recall) == Zone::Stack {
                self.act(Action::Pass);
            }
        }
        assert_eq!(self.zone(recall), Zone::Graveyard, "{}", self.label);
        // Three cards for the Recall, and maybe one for the turn.
        let library = self.state.players[player.index()].library.len();
        assert!(library <= 17, "{}: {library}", self.label);
    }

    /// Spell Pierce countered `recall`. The player drew at most the card for
    /// the turn.
    fn check_recall_is_countered(&self, player: PlayerId, recall: ObjectId) {
        assert_eq!(self.zone(recall), Zone::Graveyard, "{}", self.label);
        let library = self.state.players[player.index()].library.len();
        assert!(library >= 19, "{}: {library}", self.label);
    }

    /// `paladin` can be plotted in the window that `decision` opens, but
    /// nothing can be cast. The player plots it with their last four mana.
    fn check_plot(&mut self, player: PlayerId, decision: &Decision, paladin: ObjectId) {
        let Decision::CastSpellOrPass {
            castable_spells,
            plot_actions,
            ..
        } = decision
        else {
            panic!("{}: {decision:?}", self.label);
        };
        assert!(castable_spells.is_empty(), "{}", self.label);
        assert_eq!(*plot_actions, [paladin], "{}", self.label);
        self.act(Action::PlotSpell(paladin));
        assert_eq!(self.zone(paladin), Zone::Exile, "{}", self.label);
        let plotted = self.state.objects.get(paladin).plotted_turn;
        assert!(plotted.is_some(), "{}", self.label);
        assert_eq!(self.mana(player), [0; 6], "{}", self.label);
    }

    /// The main phase is over. `paladin` is still in hand, and the mana is gone.
    fn check_plot_is_lost(&self, player: PlayerId, paladin: ObjectId) {
        assert_ne!(self.state.step, Step::Main1, "{}", self.label);
        assert_eq!(self.zone(paladin), Zone::Hand, "{}", self.label);
        assert_eq!(self.mana(player), [0; 6], "{}", self.label);
    }
}

/// The opponent's end step, with Spell Pierce on the player's Ancestral Recall.
/// Urza can make {U}{U} for it with two artifacts. The first window opens for
/// the Bolt, because the Petal can make {R}. After Urza taps the Petal, the
/// mana test finds nothing to cast, and it doesn't look at the payment.
///
/// `ActionWindowsV1` and `ActionWindowsEndStepV1` asked there before #1618, only
/// because the test counted {R} from the tapped Petal. Now they pass, and Spell
/// Pierce counters the Recall. With Mox Ruby they always passed. `HarnessV2`
/// never asks in an end step. The engine and `EngineWindowsV1` ask, now as
/// before. If Urza taps the other artifact first, all of them but `HarnessV2`
/// let the player pay. No card can be plotted in an end step, so an open plot
/// can't keep this window. What happened before #1618 comes from reading that
/// code, not from a run.
#[test]
fn issue1618_a_petal_tapped_for_urza_opens_no_window_to_pay_for_spell_pierce() {
    // `HarnessV2` never asks here.
    let all_others = [false, true, true, true];
    for game in games() {
        for (source, helper, spare) in BESIDE_URZA {
            let mut game = game.copy();
            let urza = put_urza(&mut game, source, helper, spare);
            let recall = await_spell_pierce_on_recall(&mut game);
            let player = game.player;

            let (before, _) = game.windows(all_others);
            if !spare {
                // The engine, the two rules in the order of `WINDOW_RULES`, and
                // `EngineWindowsV1`.
                for (mut table, still_asks) in before.into_iter().zip([true, false, false, true]) {
                    let decision = table.act(urza.tap_source.clone());
                    let asks = table.asks(&game, &decision);
                    assert_eq!(asks, still_asks, "{}: {decision:?}", table.label);
                    if !asks {
                        table.check_recall_is_countered(player, recall);
                    }
                }
                // The other order.
                for mut table in game.windows(all_others).0 {
                    let decision = table.act(urza.tap_helper.clone());
                    let asks = table.asks(&game, &decision);
                    assert!(asks, "{}: {decision:?}", table.label);
                    let decision = table.act(urza.tap_source.clone());
                    table.check_pierce_is_paid(player, decision, recall);
                }
            }

            game.act(urza.tap_source);
            assert!(game.taps(urza.source).is_empty(), "{source}");
            assert_eq!(game.mana(), pool(&[(U, 1)]));
            // Urza's tap of the Construct or the Orb is tried first. Then he
            // can tap the second Petal, or it makes {W}, {U}, {B} or {R}.
            game.check_mana_test(spare, if spare { 6 } else { 1 });
            let (asked, passed) = game.windows(if spare { all_others } else { ENGINE_ONLY });
            if spare {
                continue;
            }
            for mut table in asked {
                let decision = table.act(urza.tap_helper.clone());
                table.check_pierce_is_paid(player, decision, recall);
            }
            for (table, _) in passed {
                table.check_recall_is_countered(player, recall);
            }
        }
    }
}

/// The player's first main phase, with {G}{G} floating and Spinewoods Paladin
/// in hand (plot {3}{G}). Urza can make the other two mana with two artifacts.
/// The first window opens for the Bolt, because the Petal can make {R}. After
/// Urza taps the Petal, the mana test finds nothing to cast, and it doesn't
/// look at the plot (#1708).
///
/// `ActionWindowsV1` asked there before #1618, only because the test counted {R}
/// from the tapped Petal. Now it passes, and the plot is lost for this turn.
/// With Mox Ruby it always passed. The other three rules and the engine ask,
/// now as before. With a third {G} the plot is open right after the Petal is
/// tapped. Then all of them ask.
///
/// Once Urza has tapped both artifacts, in either order, the plot is all that is
/// left. The engine, `ActionWindowsV1` and `EngineWindowsV1` ask. `HarnessV2`
/// and `ActionWindowsEndStepV1` pass, as they always do with only a plot
/// (#1708). Before #1618 the tapped Petal kept that window open for them too.
/// What happened before #1618 comes from reading that code, not from a run.
#[test]
fn issue1618_a_petal_tapped_for_urza_opens_no_window_to_plot_with_his_construct() {
    // The engine, and then the order of `WINDOW_RULES`.
    let after_source = [true, true, true, false, true];
    let after_both = [true, false, false, true, true];
    for game in games() {
        for (source, helper, spare) in BESIDE_URZA {
            let mut game = game.copy();
            let urza = put_urza(&mut game, source, helper, spare);
            let player = game.player;
            let paladin = game.put_for(player, "Spinewoods Paladin", Zone::Hand);
            for forest in [0; 2].map(|_| game.put("Forest")) {
                game.act(Action::ActivateManaAbility(forest));
            }
            game.next();
            assert_eq!(game.mana(), pool(&[(G, 2)]));

            let (before, _) = game.windows([true; 4]);
            if !spare {
                for (mut table, still_asks) in before.into_iter().zip(after_source) {
                    let decision = table.act(urza.tap_source.clone());
                    let asks = table.asks(&game, &decision);
                    assert_eq!(asks, still_asks, "{}: {decision:?}", table.label);
                    if !asks {
                        table.check_plot_is_lost(player, paladin);
                    }
                }
                // The other order.
                for (mut table, still_asks) in game.windows([true; 4]).0.into_iter().zip(after_both)
                {
                    let decision = table.act(urza.tap_helper.clone());
                    let asks = table.asks(&game, &decision);
                    assert!(asks, "{}: {decision:?}", table.label);
                    let decision = table.act(urza.tap_source.clone());
                    let asks = table.asks(&game, &decision);
                    assert_eq!(asks, still_asks, "{}: {decision:?}", table.label);
                    if asks {
                        table.check_plot(player, &decision, paladin);
                    } else {
                        table.check_plot_is_lost(player, paladin);
                    }
                }
                // The plot is open with a third {G}, and Urza can still tap
                // the other artifact.
                let mut open = game.copy();
                let forest = open.put("Forest");
                open.act(Action::ActivateManaAbility(forest));
                open.act(urza.tap_source.clone());
                let decision = open.next();
                assert!(open.taps(urza.source).is_empty(), "{source}");
                for mut table in open.windows([true; 4]).0 {
                    table.check_plot(player, &decision, paladin);
                }
            }

            game.act(urza.tap_source);
            assert!(game.taps(urza.source).is_empty(), "{source}");
            assert_eq!(game.mana(), pool(&[(G, 2), (U, 1)]));
            // Without the second Petal, only Urza's other tap is tried. With
            // it, two more of his taps make five mana for the Paladin.
            game.check_mana_test(spare, if spare { 2 } else { 1 });
            let (asked, passed) = game.windows([true, true, spare, true]);
            if spare {
                continue;
            }
            // `ActionWindowsV1` isn't among them.
            for (mut table, still_asks) in asked.into_iter().zip([true, false, false, true]) {
                let decision = table.act(urza.tap_helper.clone());
                let asks = table.asks(&game, &decision);
                assert_eq!(asks, still_asks, "{}: {decision:?}", table.label);
                if asks {
                    table.check_plot(player, &decision, paladin);
                } else {
                    table.check_plot_is_lost(player, paladin);
                }
            }
            for (table, _) in passed {
                table.check_plot_is_lost(player, paladin);
            }
        }
    }
}

/// Karmic Guide's echo, with 255 green mana and Lightning Bolt in hand. Lotus
/// Petal is a creature. Its tap has no room for the Cub's {G}, so it isn't
/// offered, and a tapped Petal makes no mana at all. The Diamond can still pay
/// for the echo. The mana test doesn't look at the payment.
///
/// `ActionWindowsV1` asked here before #1618, only because the Petal's {R} for
/// the Bolt left out the Cub's {G}, and even a tapped Petal made it. Now it
/// passes, and the Guide is sacrificed. With a tapped Treasure in the Petal's
/// place it always passed. `HarnessV2` and `ActionWindowsEndStepV1` never ask in
/// an upkeep. The engine and `EngineWindowsV1` ask, now as before. What happened
/// before #1618 comes from reading that code, not from a run.
#[test]
fn issue1618_a_petal_without_room_opens_no_window_to_pay_for_echo() {
    for game in games() {
        for (source, goblins, tapped, tries) in [
            // Only the Diamond is tried, once for each of four colors.
            (PETAL, 252, false, 4),
            (PETAL, 252, true, 4),
            (TREASURE, 252, true, 4),
            // With one Goblin less, the Petal's {R} and the Cub's {G} fit. The
            // Petal's {W}, {U} and {B} come first, each with the Diamond's four
            // colors after it.
            (PETAL, 251, false, 16),
        ] {
            let mut game = game.copy();
            let upkeep = await_guides_echo_with_green(&mut game, source, goblins, tapped);
            game.put_for(game.player, "Lightning Bolt", Zone::Hand);
            if goblins == 251 {
                let made = each(&[W, U, B, R], 1);
                check_colors(&game, upkeep.source, &[(G, 254)], &made);
                game.check_mana_test(true, tries);
                game.windows([false, false, true, true]);
                continue;
            }
            assert!(game.taps(upkeep.source).is_empty());
            check_colors(&game, upkeep.source, &[(G, 255)], &[]);
            let payers = [(upkeep.diamond, W)];
            check_lost_echo(&game, upkeep.guide, tries, &payers, 253);
        }
    }
}

impl Game {
    /// The player casts Harrier Strix, which taps `target` as it enters.
    fn tap_with_strix(&mut self, target: ObjectId) {
        let strix = self.put_for(self.player, "Harrier Strix", Zone::Hand);
        self.set_mana(&[(U, 1)]);
        self.act(Action::CastSpell(strix));
        for _ in 0..10 {
            let action = match self.next() {
                Decision::CastSpellOrPass { .. } if self.state.stack.is_empty() => {
                    assert!(self.state.objects.get(target).tapped);
                    return;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
                other => panic!("{other:?}"),
            };
            self.act(action);
        }
        panic!("Harrier Strix never resolved");
    }
}

/// The opponent's end step, with both players at 3 life. The opponent's
/// Lightning Bolt at the player is on the stack, and they have passed. The
/// player has tapped Gaea's Cradle for 254 green mana. They have a Bolt too, a
/// plain Forest and one with Utopia Sprawl for {R}. Earlier in the turn the
/// opponent's Harrier Strix tapped the player's Lotus Petal.
///
/// The mana test takes the two Forests for the same and tries only the one with
/// the lower object number. If that is the plain one, its {G} fills the pool,
/// and the other one has no room after it (#1708).
///
/// `ActionWindowsV1` and `ActionWindowsEndStepV1` asked here before #1618, only
/// because the test counted {R} from the tapped Petal. It got there at the
/// seventh try: the Petal's {W}, {U} and {B} came first, each with the plain
/// Forest after it. Now they pass, and the player loses. Without a Petal they
/// always passed. `HarnessV2` never asks in an end step. The engine and
/// `EngineWindowsV1` ask, now as before, and the player can win by tapping the
/// other Forest. What happened before #1618 comes from reading that code, not
/// from a run.
#[test]
fn issue1618_a_tapped_petal_opens_no_window_for_a_second_forests_red() {
    let all_others = [false, true, true, true];
    for game in games() {
        for (petal, sprawl_first, goblins, kept, tries) in [
            // Only the plain Forest is tried.
            (Some(true), false, 254, ENGINE_ONLY, 1),
            (None, false, 254, ENGINE_ONLY, 1),
            // The Forest with Sprawl is the one that is tried.
            (Some(true), true, 254, all_others, 1),
            // The plain Forest leaves room for the other one after it.
            (Some(true), false, 253, all_others, 2),
            // An untapped Petal really makes {R}, at the seventh try.
            (Some(false), false, 254, all_others, 7),
        ] {
            let mut game = game.copy();
            let player = game.player;
            let opponent = player.opponent();
            let petal = petal.map(|tapped| (game.put(PETAL), tapped));
            game.state.active_player = opponent;
            game.state.priority_player = opponent;
            // `tap_with_strix` and `pass_until` play for `game.player`.
            game.player = opponent;
            if let Some((petal, true)) = petal {
                game.tap_with_strix(petal);
            }
            game.pass_until(opponent, Step::End);
            game.player = player;

            for seat in &mut game.state.players {
                seat.life = 3;
            }
            let forests = [0; 2].map(|_| game.put("Forest"));
            let red = forests[usize::from(!sprawl_first)];
            let plain = forests[usize::from(sprawl_first)];
            game.sprawl(red, R);
            let cradle = game.put("Gaea's Cradle");
            for _ in 0..goblins {
                game.put("Goblin Token");
            }
            let bolt = game.put_for(player, "Lightning Bolt", Zone::Hand);
            game.put_for(opponent, "Mountain", Zone::Battlefield);
            let their_bolt = game.put_for(opponent, "Lightning Bolt", Zone::Hand);
            game.act(Action::CastSpell(their_bolt));
            game.act(Action::ChooseTarget(Target::Player(player)));
            game.act(Action::Pass);
            game.act(Action::ActivateManaAbility(cradle));
            game.next();
            assert_eq!(game.state.stack.len(), 1);
            let floating = [(G, goblins)];
            assert_eq!(game.mana(), pool(&floating));

            assert_eq!(plain < red, !sprawl_first);
            check_single(&game, plain, &floating, Some(vec![(G, 1)]));
            check_single(&game, red, &floating, Some(vec![(G, 1), (R, 1)]));
            if let Some((petal, tapped)) = petal {
                assert!(petal < plain && petal < red);
                assert_eq!(game.state.objects.get(petal).tapped, tapped);
                assert_eq!(game.copy().taps(petal).is_empty(), tapped);
            }

            game.check_mana_test(kept == all_others, tries);
            let (asked, passed) = game.windows(kept);
            if kept == all_others {
                continue;
            }
            for mut table in asked {
                let label = table.label.clone();
                let decision = table.act(Action::ActivateManaAbility(red));
                let floating = pool(&[(R, 1), (G, 255)]);
                assert_eq!(table.mana(player), floating, "{label}");
                assert!(table.asks(&game, &decision), "{label}: {decision:?}");
                table.act(Action::CastSpell(bolt));
                let decision = table.act(Action::ChooseTarget(Target::Player(opponent)));
                assert_eq!(table.mana(player), pool(&[(G, 255)]), "{label}");
                let decision = table.pass_on(decision);
                let winner = Some(player);
                assert_eq!(decision, Decision::GameOver { winner }, "{label}");
                assert_eq!(table.zone(their_bolt), Zone::Stack, "{label}");
            }
            for (table, decision) in passed {
                let label = &table.label;
                let winner = Some(opponent);
                assert_eq!(decision, Decision::GameOver { winner }, "{label}");
                assert_eq!(table.zone(bolt), Zone::Hand, "{label}");
            }
        }
    }
}
