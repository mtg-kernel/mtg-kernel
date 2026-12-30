//! Paid spell fixtures using the shared card prefix across catalogs.

use super::next;
use mtg_kernel::card_def::{card_id_by_name, mana_colors_mask, TargetSpec};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    CastMethodV4, GameState, StackItemKind, StackSourceContractV4, StackTargetContractV4, Step,
    Target, Zone,
};

pub(super) fn main_phase(player: PlayerId) -> GameState {
    let library = [card_id_by_name("Island").unwrap(); 16];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library,
        &library,
        |_| "Island".into(),
        1465,
        player,
    );
    state.step = Step::Main1;
    state
}

// Both games take every action. Reload only the second game from its own
// state at every decision, including target choice and response priority.
pub(super) struct Replay {
    pub(super) live: GameState,
    restored: GameState,
    decision: Decision,
}

impl Replay {
    pub(super) fn new(mut live: GameState) -> Self {
        let decision = next(&mut live);
        let mut game = Self {
            restored: live.clone(),
            live,
            decision,
        };
        game.checkpoint();
        game
    }

    fn checkpoint(&mut self) {
        self.restored =
            serde_json::from_slice(&serde_json::to_vec(&self.restored).unwrap()).unwrap();
        assert_eq!(next(&mut self.restored), self.decision);
        assert_eq!(self.live, self.restored);
    }

    fn advance(&mut self) {
        self.decision = next(&mut self.live);
        assert_eq!(next(&mut self.restored), self.decision);
        self.checkpoint();
    }

    pub(super) fn act(&mut self, action: Action) {
        engine::step(&mut self.live, action.clone()).unwrap();
        engine::step(&mut self.restored, action).unwrap();
        self.advance();
    }

    pub(super) fn pass_both(&mut self) {
        self.act(Action::Pass);
        self.act(Action::Pass);
    }

    pub(super) fn float(&mut self, player: PlayerId, cost: &[ManaColor]) {
        for state in [&mut self.live, &mut self.restored] {
            assert_eq!(state.priority_player, player);
            let pool = &mut state.players[player.index()].mana_pool;
            assert_eq!(*pool, [0; 6]);
            for color in cost {
                pool[color.pool_index()] += 1;
            }
        }
        self.advance();
    }

    pub(super) fn offered(&self, spell: ObjectId) -> bool {
        let Decision::CastSpellOrPass {
            player,
            castable_spells,
            ..
        } = &self.decision
        else {
            panic!("expected priority, got {:?}", self.decision);
        };
        assert_eq!(*player, self.live.objects.get(spell).owner);
        castable_spells.contains(&spell)
    }

    pub(super) fn assert_paid(&self, spell: ObjectId, method: CastMethodV4) {
        let object = self.live.objects.get(spell);
        let item = self.live.stack.last().unwrap();
        assert!(matches!(self.decision, Decision::CastSpellOrPass { .. }));
        assert_eq!(self.live.players[object.owner.index()].mana_pool, [0; 6]);
        assert_eq!(object.zone, Zone::Stack);
        assert!(object.spell_copy_origin.is_none());
        let origin = object.v4.spell_cast_origin.unwrap();
        assert_eq!(origin.origin_zone, Zone::Hand);
        assert_eq!(origin.finalized_method, Some(method));
        assert_eq!(item.kind, StackItemKind::Spell);
        assert_eq!(item.source, spell);
        assert_eq!(item.controller, object.owner);
        assert_ne!(item.v4.stack_item_id, StackItemId::default());
        assert!(!item.is_copy);
        assert_eq!(item.v4.cast_method, Some(method));
        assert_eq!(
            item.v4.source_contract,
            Some(StackSourceContractV4::capture(&self.live, spell, method))
        );
    }

    pub(super) fn cast_at(&mut self, spell: ObjectId, target: ObjectId, legal: &[Target]) {
        assert!(self.offered(spell));
        let player = self.live.priority_player;
        let contract = StackTargetContractV4::of_object(&self.live, target);
        self.act(Action::CastSpell(spell));
        assert_eq!(
            self.decision,
            Decision::ChooseTargets {
                player,
                spell,
                remaining: 1,
                legal_targets: legal.to_vec(),
                can_finish: false,
            }
        );
        self.act(Action::ChooseTarget(Target::Object(target)));
        self.assert_paid(spell, CastMethodV4::Normal);
        let item = self.live.stack.last().unwrap();
        assert_eq!(item.targets, [Target::Object(target)]);
        assert_eq!(item.v4.target_contracts, [contract]);
    }

    pub(super) fn colors(&self, id: ObjectId, zone: Zone, colors: &[ManaColor]) {
        for state in [&self.live, &self.restored] {
            assert!(state.text_color_changes_v1.is_none());
            assert_eq!(state.objects.get(id).zone, zone);
            assert_eq!(
                engine::object_color_mask(state, id),
                mana_colors_mask(colors)
            );
        }
    }

    pub(super) fn targets(&self, spec: TargetSpec, expected: &[Target]) {
        for state in [&self.live, &self.restored] {
            assert_eq!(engine::legal_targets_for(spec, &[], state), expected);
        }
    }
}
