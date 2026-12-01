//! Genuine native paid stages through the distinct owner. Support operands are
//! labelled and never substituted for a paid printing or a private journal.
use super::*;
use crate::ids::{ObjectId, PlayerId};
use crate::next_five_observation_v59::NextFiveObservationV59;
use crate::rl::{ActionSemanticV1, TargetRefV1};

pub(in crate::current_mixed_policy_v1) struct AuditSnapshot {
    owner: NextFiveSnapshot,
    native: crate::rl_session::FastActorSessionSnapshotV1,
}
#[path = "shared_ordinary_tests.rs"]
mod shared_ordinary;
impl NextFiveSession {
    fn decision_v59(&self) -> Result<NextFiveDecision> {
        let FastActorResponseV1::Decision(expected) = self.current_response() else {
            eprintln!("numeric V59 has no decision: {:?}", self.current_response());
            return Err(Error::NoDecision);
        };
        self.encode(expected)
    }
    fn fixture_state_v59(&self) -> &crate::state::GameState {
        self.fixture_state()
    }
    fn fixture_counts_v59(&self) -> (u64, u64) {
        self.fixture_counts()
    }
    fn snapshot_v59(&self) -> AuditSnapshot {
        AuditSnapshot {
            owner: self.snapshot(),
            native: self.inner.fixture_native_v59().snapshot_v1(),
        }
    }
    fn restore_v59(&mut self, saved: &AuditSnapshot) -> Result<()> {
        let mut reference = self.inner.fixture_native_v59();
        self.restore(&saved.owner)?;
        reference.restore_v1(&saved.native);
        assert_eq!(self.current_response(), reference.current_response());
        assert_eq!(self.fixture_state(), reference.next_five_fixture_state());
        assert_eq!(
            self.fixture_counts(),
            (
                reference.policy_step_count(),
                reference.physical_decision_count()
            )
        );
        Ok(())
    }
    fn step_v59(&mut self, d: &NextFiveDecision, index: u32) -> Result<FastActorResponseV1> {
        self.apply(d, index)
    }
    fn validate_decision_v59(&self, d: &NextFiveDecision) -> Result<()> {
        self.inner
            .validate_decision_v59(&d.backend)
            .map_err(|e| Error::Projection(e.to_string()))
    }
}
impl NextFiveDecision {
    fn observation(&self) -> &NextFiveObservationV59 {
        self.backend.observation()
    }
    fn actions(&self) -> &[ActionSemanticV1] {
        self.backend.actions()
    }
    fn expected(&self) -> FastActorDecisionV1 {
        self.backend.expected()
    }
}

use crate::{
    card_def::{self, CARD_DEFS},
    engine::{self, Action, Decision},
    event::{self, ProposedEvent},
    next_five_public_v59::tests as native,
    policy_observation_v6::tests::put,
    state::{GameState, Target, Zone},
};

fn ready(actor: PlayerId) -> GameState {
    let mut state = native::ready(actor);
    // A genuine available land drop keeps the intended priority windows open.
    for player in [actor, actor.opponent()] {
        put(&mut state, player, "Forest", Zone::Hand);
    }
    state
}
fn own(state: GameState) -> NextFiveSession {
    NextFiveSession::from_session(FastActorSessionV1::from_next_five_v59_fixture_state(state))
        .unwrap()
}
fn state(owner: &NextFiveSession) -> &GameState {
    owner.fixture_state_v59()
}
fn gameplay(owner: &NextFiveSession) -> (Vec<u8>, (u64, u64)) {
    (
        serde_json::to_vec(state(owner)).unwrap(),
        owner.fixture_counts_v59(),
    )
}
fn act(owner: &mut NextFiveSession, predicate: impl Fn(&ActionSemanticV1) -> bool) {
    let current = owner.decision_v59().unwrap();
    let index = current
        .actions()
        .iter()
        .position(predicate)
        .unwrap_or_else(|| panic!("actual V59 action absent: {:?}", current.actions()));
    owner.validate_decision_v59(&current).unwrap();
    let mut reference = owner.inner.fixture_native_v59();
    let scores = NativeModel::deterministic_fixture()
        .unwrap()
        .forward(current.packet())
        .unwrap();
    assert_eq!(scores.len(), current.actions().len());
    assert!(scores.iter().all(|score| score.is_finite()));
    assert_eq!(current.packet().source(), Source::NextFiveV59);
    let expected = current.expected();
    let actual = owner
        .step_v59(&current, u32::try_from(index).unwrap())
        .unwrap();
    assert_eq!(
        actual,
        reference
            .step(
                expected.episode_id,
                expected.step,
                u32::try_from(index).unwrap()
            )
            .unwrap()
    );
    assert_eq!(state(owner), reference.next_five_fixture_state());
    assert_eq!(
        owner.fixture_counts_v59(),
        (
            reference.policy_step_count(),
            reference.physical_decision_count()
        )
    );
}
fn drain(owner: &mut NextFiveSession) {
    for _ in 0..80 {
        let s = state(owner);
        if s.stack.is_empty()
            && s.engine.pending_cast.is_none()
            && s.engine.pending_activation.is_none()
            && s.engine.pending_effect.is_none()
            && s.engine.pending_triggers.is_empty()
        {
            return;
        }
        act(owner, |a| matches!(a, ActionSemanticV1::Pass { .. }));
    }
    panic!("actual paid resolution did not drain");
}
fn tapped(s: &GameState, actor: PlayerId) -> usize {
    s.players[actor.index()]
        .battlefield
        .iter()
        .filter(|id| s.objects.get(**id).tapped)
        .count()
}
fn cast(owner: &mut NextFiveSession, spell: ObjectId, target: Option<ObjectId>, x: Option<u16>) {
    let actor = state(owner).objects.get(spell).owner;
    let before = tapped(state(owner), actor);
    act(
        owner,
        |a| matches!(a,ActionSemanticV1::CastSpell{source,..}if source.arena_id==spell.0),
    );
    if let Some(target) = target {
        let current = owner.decision_v59().unwrap();
        assert!(current.observation().next_five.goblin_quotes.is_empty());
        act(
            owner,
            |a| matches!(a,ActionSemanticV1::ChooseTarget{target:TargetRefV1::Object{object},..}if object.arena_id==target.0),
        );
    }
    if let Some(x) = x {
        let current = owner.decision_v59().unwrap();
        assert!(current.observation().next_five.goblin_quotes.is_empty());
        act(
            owner,
            |a| matches!(a,ActionSemanticV1::ChooseEffectOption{option_index,..}if *option_index==x),
        );
    }
    assert!(state(owner).engine.pending_cast.is_none());
    assert_eq!(state(owner).objects.get(spell).zone, Zone::Stack);
    let definition = &CARD_DEFS[usize::from(state(owner).objects.get(spell).card_def)];
    assert_eq!(
        tapped(state(owner), actor) - before,
        usize::from(definition.cost.generic)
            + definition.cost.pips.len()
            + usize::from(x.unwrap_or(0))
    );
}
fn check_artifact(owner: &NextFiveSession) {
    let current = owner.decision_v59().unwrap();
    let observation = current.observation();
    crate::next_five_observation_v59::validate_artifact(observation).unwrap();
    assert_eq!(
        observation.next_five.viewer,
        current.expected().acting_player
    );
    assert_eq!(observation.action_meanings.len(), current.actions().len());
    assert_ne!(
        observation.common.schema,
        crate::prepared_observation_v57::ELENDA_COMPAT_SCHEMA
    );
    assert_ne!(
        observation.common.common.schema,
        crate::prepared_observation_v57::COMMON_SCHEMA
    );
    assert!(crate::prepared_observation_v57::validate_artifact(
        &crate::prepared_observation_v57::PreparedObservationV57 {
            schema: observation.schema.clone(),
            producer_sha256: observation.producer_sha256.clone(),
            common: observation.common.clone(),
            drake: observation.drake.clone(),
            spinner: observation.spinner.clone(),
            quandary: observation.quandary.clone(),
            phoenix: observation.phoenix.clone(),
            action_meanings: vec![],
            projection_sha256: observation.projection_sha256.clone(),
        }
    )
    .is_err());
    let value = serde_json::to_value(observation).unwrap();
    let parsed: NextFiveObservationV59 = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(parsed, *observation);
    let mut extra = value;
    extra
        .as_object_mut()
        .unwrap()
        .insert("original_world".into(), serde_json::json!({}));
    assert!(serde_json::from_value::<NextFiveObservationV59>(extra).is_err());
}

#[test]
fn genuine_reference_inputs_stay_partial_and_full_only_reset_refuses_both_seats() {
    for text in [
        include_str!("../../../../data/limited/fdn_v1/FDN_reference_midnight_snack_partial.dck"),
        include_str!(
            "../../../../data/limited/fdn_v1/FDN_reference_extravagant_replication_partial.dck"
        ),
        include_str!("../../../../data/limited/fdn_v1/FDN_reference_infernal_vessel_partial.dck"),
        include_str!("../../../../data/limited/fdn_v1/FDN_reference_giada_partial.dck"),
        include_str!(
            "../../../../data/limited/fdn_v1/FDN_reference_goblin_negotiation_partial.dck"
        ),
    ] {
        let mut deck = vec![];
        for line in text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
        {
            let (count, name) = line.split_once(' ').unwrap();
            let name = if name.starts_with('[') {
                name.split_once(']').unwrap().1.trim()
            } else {
                name.trim()
            };
            let id = card_def::card_id_by_name(name).unwrap();
            deck.extend(std::iter::repeat_n(id, count.parse::<usize>().unwrap()));
        }
        assert_eq!(deck.len(), 40);
        card_def::preflight_fully_supported_deck(&deck).unwrap();
        for actor in [PlayerId::P0, PlayerId::P1] {
            let owner = NextFiveSessionV59::reset(
                59,
                123,
                (10_000, 10_000),
                [
                    "actual-partial-reference".into(),
                    "actual-partial-reference".into(),
                ],
                [deck.clone(), deck.clone()],
                actor,
            )
            .unwrap();
            assert!(matches!(
                owner.current_response(),
                FastActorResponseV1::Decision(_)
            ));
        }
    }
}

#[test]
fn all_five_genuine_paid_casts_use_sealed_native_order_and_distinct_artifacts_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for name in [
            "Midnight Snack",
            "Extravagant Replication",
            "Infernal Vessel",
            "Giada, Font of Hope",
            "Goblin Negotiation",
        ] {
            let mut raw = ready(actor);
            let target = put(&mut raw, actor.opponent(), "Drake Token", Zone::Battlefield);
            let spell = put(&mut raw, actor, name, Zone::Hand);
            let id = raw.objects.get(spell).card_def;
            assert!(card_def::preflight_fully_supported_deck(&[id]).is_ok());
            let mut owner = own(raw);
            check_artifact(&owner);
            let is_goblin = name == "Goblin Negotiation";
            cast(
                &mut owner,
                spell,
                is_goblin.then_some(target),
                is_goblin.then_some(3),
            );
            check_artifact(&owner);
            let snapshot = owner.snapshot_v59();
            let old = owner.decision_v59().unwrap();
            drain(&mut owner);
            let result = gameplay(&owner);
            assert_eq!(
                state(&owner).objects.get(spell).zone,
                if is_goblin {
                    Zone::Graveyard
                } else {
                    Zone::Battlefield
                }
            );
            if is_goblin {
                assert_eq!(
                    owner
                        .decision_v59()
                        .unwrap()
                        .observation()
                        .next_five
                        .goblin_completed[0]
                        .excess,
                    1
                );
            }
            owner.restore_v59(&snapshot).unwrap();
            assert!(
                owner
                    .decision_v59()
                    .unwrap()
                    .expected()
                    .environment_revision
                    > old.expected().environment_revision
            );
            assert!(owner.step_v59(&old, 0).is_err());
            drain(&mut owner);
            assert_eq!(gameplay(&owner), result);
        }
    }
}

#[test]
fn independent_hidden_worlds_exact_wide_roster_and_whole_binding_forgery_refuse_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut first = ready(actor);
        let hidden = put(
            &mut first,
            actor.opponent(),
            "Goblin Negotiation",
            Zone::Hand,
        );
        // These are independent initial fixture operands, before any owned operation.
        let wide = put(&mut first, actor, "Forest", Zone::Battlefield);
        first.objects.get_mut(wide).counters.plus1_plus1 = i32::MAX;
        first.objects.get_mut(wide).counters.soul = i32::MAX;
        first.objects.get_mut(wide).counters.incubation = i32::MAX;
        first.objects.get_mut(wide).damage = u32::MAX;
        let mut second = first.clone();
        second.objects.get_mut(hidden).card_def = card_def::card_id_by_name("Mountain").unwrap();
        second.objects.get_mut(hidden).name = "Mountain".into();
        let mut owner = own(first);
        let other = own(second);
        let current = owner.decision_v59().unwrap();
        assert_eq!(
            current.observation(),
            other.decision_v59().unwrap().observation()
        );
        assert_eq!(current.actions(), other.decision_v59().unwrap().actions());
        let row = current
            .observation()
            .drake
            .battlefield
            .iter()
            .flatten()
            .find(|r| r.reference.incarnation.object == wide.0)
            .unwrap();
        assert_eq!(
            (
                row.counters.plus_one,
                row.counters.soul,
                row.counters.incubation,
                row.marked_damage
            ),
            (i32::MAX, i32::MAX, i32::MAX, u32::MAX)
        );
        let original = gameplay(&owner);
        assert!(owner.restore_v59(&other.snapshot_v59()).is_err());
        assert!(owner.step_v59(&other.decision_v59().unwrap(), 0).is_err());
        assert_eq!(current.packet(), other.decision_v59().unwrap().packet());
        for changed in 0..4 {
            let mut forged = current.clone();
            match changed {
                0 => forged.packet.actions.reverse(),
                1 => {
                    forged.packet.state =
                        super::super::NumericTree::encode(&serde_json::json!({})).unwrap()
                }
                2 => forged.backend = other.decision_v59().unwrap().backend,
                _ => forged.packet.source = Source::PreparedV57,
            }
            assert!(owner.apply(&forged, 0).is_err());
            assert_eq!(gameplay(&owner), original);
        }
    }
}

#[test]
fn paid_snack_and_infernal_death_keep_original_owner_controller_and_restore_both_seats() {
    for owner in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(owner);
        native::cast(&mut raw, owner, "Midnight Snack", None, None);
        native::settle(&mut raw);
        let vessel = native::cast(&mut raw, owner, "Infernal Vessel", None, None);
        native::settle(&mut raw);
        let source = put(&mut raw, owner.opponent(), "Forest", Zone::Hand);
        // Existing control and death primitives supply this prebatch operand.
        let mut ctx = crate::effect::ExecCtx::no_targets(source, owner.opponent());
        ctx.ability_source_contract =
            Some(crate::state::AbilitySourceContractV4::capture(&raw, source));
        ctx.targets = vec![Target::Object(vessel)];
        ctx.target_contracts = vec![crate::state::StackTargetContractV4::capture(
            &raw,
            Target::Object(vessel),
        )];
        crate::effect::execute(
            &crate::effect::EffectOp::GainControlOfTargetCreatureUntilEndOfTurn { target_index: 0 },
            &ctx,
            &mut raw,
        );
        event::propose_and_commit(
            &mut raw,
            ProposedEvent::zone_change(vessel, Zone::Graveyard),
        );
        let mut session = own(raw);
        let current = session.decision_v59().unwrap();
        let death = &current.observation().next_five.infernal_deaths[0];
        assert_eq!(death.source.captured_controller, owner.opponent().into());
        assert_eq!(death.owner_on_return, owner.into());
        assert!(death.return_incarnation_available_now);
        let saved = session.snapshot_v59();
        drain(&mut session);
        let result = gameplay(&session);
        assert_eq!(state(&session).objects.get(vessel).controller, owner);
        assert_eq!(state(&session).objects.get(vessel).counters.plus1_plus1, 2);
        session.restore_v59(&saved).unwrap();
        drain(&mut session);
        assert_eq!(gameplay(&session), result);
    }
}

#[test]
fn paid_giada_entry_restricted_mana_and_original_source_callback_restore_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(actor);
        let giada = native::cast(&mut raw, actor, "Giada, Font of Hope", None, None);
        native::settle(&mut raw);
        let angel = native::cast(&mut raw, actor, "Serra Angel", None, None);
        native::settle(&mut raw);
        assert_eq!(raw.objects.get(angel).counters.plus1_plus1, 1);
        let turn = raw.turn_key_v1();
        for _ in 0..250 {
            let d = native::next(&mut raw);
            if raw.turn_key_v1() != turn
                && raw.active_player == actor
                && raw.step == crate::state::Step::Main1
            {
                assert!(matches!(d,Decision::CastSpellOrPass{player,..}if player==actor));
                break;
            }
            native::quiet(&mut raw, d);
        }
        assert!(raw.turn_key_v1() != turn && !raw.objects.get(giada).summoning_sick);
        let mut owner = own(raw);
        let saved = owner.snapshot_v59();
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateManaAbility{source,..}if source.arena_id==giada.0),
        );
        let facts = owner.decision_v59().unwrap();
        assert_eq!(
            facts.observation().next_five.angel_mana[actor.index()].len(),
            1
        );
        assert!(facts.observation().next_five.angel_mana[actor.index()][0].only_cast_angel_spell);
        let result = gameplay(&owner);
        owner.restore_v59(&saved).unwrap();
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateManaAbility{source,..}if source.arena_id==giada.0),
        );
        assert_eq!(gameplay(&owner), result);
    }
}

#[test]
fn paid_axgard_tap_haste_opposing_target_incarnation_and_numeric_restore_both_seats() {
    use crate::card_def::Keywords;
    for actor in [PlayerId::P0, PlayerId::P1] {
        for target_leaves in [false, true] {
            let mut raw = crate::extra_turn_v1::tests::ready(actor);
            let cavalry = put(&mut raw, actor, "Axgard Cavalry", Zone::Hand);
            // Declared mana and opposing vanilla creature are setup operands.
            for _ in 0..2 {
                put(&mut raw, actor, "Mountain", Zone::Battlefield);
            }
            let target = put(
                &mut raw,
                actor.opponent(),
                "Savannah Lions",
                Zone::Battlefield,
            );
            let mut owner = own(raw);
            cast(&mut owner, cavalry, None, None);
            drain(&mut owner);
            assert!(state(&owner).objects.get(cavalry).summoning_sick);
            assert!(!owner.decision_v59().unwrap().actions().iter().any(|a| {
                matches!(a,ActionSemanticV1::ActivateAbility{source,..}if source.arena_id==cavalry.0)
            }));
            // Advance the actually paid creature through a natural untap turn.
            let mut raw = state(&owner).clone();
            let turn = raw.turn_key_v1();
            for _ in 0..250 {
                let decision = native::next(&mut raw);
                if raw.turn_key_v1() != turn
                    && raw.active_player == actor
                    && raw.step == crate::state::Step::Main1
                {
                    assert!(
                        matches!(decision,Decision::CastSpellOrPass{player,..}if player==actor)
                    );
                    break;
                }
                native::quiet(&mut raw, decision);
            }
            assert!(raw.turn_key_v1() != turn && !raw.objects.get(cavalry).summoning_sick);
            let mut owner = own(raw);
            let pool = state(&owner).players[actor.index()].mana_pool;
            act(
                &mut owner,
                |a| matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==cavalry.0),
            );
            act(
                &mut owner,
                |a| matches!(a,ActionSemanticV1::ChooseTarget{target:TargetRefV1::Object{object},..}if object.arena_id==target.0),
            );
            assert!(state(&owner).objects.get(cavalry).tapped);
            assert_eq!(state(&owner).players[actor.index()].mana_pool, pool);
            assert!(state(&owner).stack.iter().any(|row| {
                row.source == cavalry
                    && row.kind == crate::state::StackItemKind::ActivatedAbility
                    && row.v4.activated_ability_index == Some(0)
            }));
            let saved = owner.snapshot_v59();
            let stale = owner.decision_v59().unwrap();
            let mut outcomes = Vec::new();
            let mut resolved_state = None;
            for replay in 0..2 {
                if replay != 0 {
                    owner.restore_v59(&saved).unwrap();
                    let before = gameplay(&owner);
                    assert!(owner.apply(&stale, 0).is_err());
                    assert_eq!(gameplay(&owner), before);
                }
                // Labelled native zone primitives on the genuine paid row test
                // source departure and the original target's legality. No paid
                // removal spell, model action or replacement target is invented.
                let mut raw = state(&owner).clone();
                event::propose_and_commit(
                    &mut raw,
                    ProposedEvent::zone_change(cavalry, Zone::Graveyard),
                );
                if target_leaves {
                    event::propose_and_commit(
                        &mut raw,
                        ProposedEvent::zone_change(target, Zone::Graveyard),
                    );
                    event::propose_and_commit(
                        &mut raw,
                        ProposedEvent::zone_change(target, Zone::Battlefield),
                    );
                }
                let mut resolved = own(raw);
                drain(&mut resolved);
                assert_eq!(state(&resolved).objects.get(cavalry).zone, Zone::Graveyard);
                assert_eq!(
                    state(&resolved).objects.get(target).controller,
                    actor.opponent()
                );
                assert_eq!(
                    crate::engine::has_effective_keyword(state(&resolved), target, Keywords::HASTE),
                    !target_leaves
                );
                outcomes.push(gameplay(&resolved));
                resolved_state = Some(state(&resolved).clone());
            }
            assert_eq!(outcomes[0], outcomes[1]);
            if !target_leaves {
                let mut raw = resolved_state.unwrap();
                let turn = raw.turn_key_v1();
                for _ in 0..250 {
                    let decision = native::next(&mut raw);
                    if raw.turn_key_v1() != turn {
                        break;
                    }
                    native::quiet(&mut raw, decision);
                }
                assert_ne!(raw.turn_key_v1(), turn);
                assert!(!crate::engine::has_effective_keyword(
                    &raw,
                    target,
                    Keywords::HASTE
                ));
            }
        }
    }
}

#[test]
fn paid_replication_season_aura_owner_menu_and_each_original_index_restore_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(actor);
        native::cast(&mut raw, actor, "Doubling Season", None, None);
        native::settle(&mut raw);
        let replica = native::cast(&mut raw, actor, "Extravagant Replication", None, None);
        native::settle(&mut raw);
        let elf = native::cast(&mut raw, actor, "Llanowar Elves", None, None);
        native::settle(&mut raw);
        let elf2 = native::cast(&mut raw, actor, "Llanowar Elves", None, None);
        native::settle(&mut raw);
        let aura = native::cast(&mut raw, actor, "Witness Protection", Some(elf), None);
        native::settle(&mut raw);
        let mut reached = false;
        for _ in 0..250 {
            let d = native::next(&mut raw);
            if matches!(&d,Decision::ChooseTargets{spell,..}if *spell==replica) {
                reached = true;
                break;
            }
            native::quiet(&mut raw, d);
        }
        assert!(reached);
        let mut owner = own(raw);
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ChooseTarget{source,target:TargetRefV1::Object{object},..}if source.arena_id==replica.0&&object.arena_id==aura.0),
        );
        for _ in 0..20 {
            if owner
                .decision_v59()
                .unwrap()
                .observation()
                .next_five
                .aura_copy
                .is_some()
            {
                break;
            }
            act(&mut owner, |a| matches!(a, ActionSemanticV1::Pass { .. }));
        }
        assert!(owner
            .decision_v59()
            .unwrap()
            .observation()
            .next_five
            .aura_copy
            .is_some());
        for chosen in 0..2 {
            let current = owner.decision_v59().unwrap();
            let copy = current.observation().next_five.aura_copy.as_ref().unwrap();
            assert_eq!((copy.expanded_count, copy.chosen_hosts.len()), (2, chosen));
            assert_eq!(copy.chooser, actor.into());
            assert!(copy.untargeted);
            let saved = owner.snapshot_v59();
            act(
                &mut owner,
                |a| matches!(a,ActionSemanticV1::ChooseEffectTarget{target:TargetRefV1::Object{object},..}if object.arena_id==elf2.0),
            );
            let result = gameplay(&owner);
            owner.restore_v59(&saved).unwrap();
            assert!(owner.step_v59(&current, 0).is_err());
            act(
                &mut owner,
                |a| matches!(a,ActionSemanticV1::ChooseEffectTarget{target:TargetRefV1::Object{object},..}if object.arena_id==elf2.0),
            );
            assert_eq!(gameplay(&owner), result);
        }
        drain(&mut owner);
        assert_eq!(
            state(&owner)
                .objects
                .iter()
                .filter(|(_, o)| o.zone == Zone::Battlefield
                    && o.v4.is_token
                    && o.card_def == card_def::card_id_by_name("Witness Protection").unwrap())
                .count(),
            2
        );
    }
}

#[test]
fn genuine_paid_goblin_prowess_combat_hatcher_remove_three_and_token_restore_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(actor);
        let hatcher = native::cast(&mut raw, actor, "Drake Hatcher", None, None);
        native::settle(&mut raw);
        let turn = raw.turn_key_v1();
        for _ in 0..250 {
            let d = native::next(&mut raw);
            if raw.turn_key_v1() != turn
                && raw.active_player == actor
                && raw.step == crate::state::Step::Main1
            {
                break;
            }
            native::quiet(&mut raw, d);
        }
        assert!(raw.turn_key_v1() != turn && !raw.objects.get(hatcher).summoning_sick);
        let printed_power = engine::checked_effective_pt(&raw, hatcher).unwrap().0;
        for _ in 0..2 {
            native::cast(
                &mut raw,
                actor,
                "Goblin Negotiation",
                Some(hatcher),
                Some(0),
            );
            native::settle(&mut raw);
        }
        assert_eq!(
            engine::checked_effective_pt(&raw, hatcher).unwrap().0,
            printed_power + 2
        );
        let mut attacked = false;
        for _ in 0..200 {
            let d = native::next(&mut raw);
            if raw.objects.get(hatcher).counters.incubation >= 3 {
                break;
            }
            if let Decision::DeclareAttackers {
                player,
                ref eligible,
            } = d
            {
                if player == actor && !attacked {
                    assert!(eligible.contains(&hatcher));
                    engine::issue_and_step_for_test(
                        &mut raw,
                        Action::DeclareAttackers(vec![hatcher]),
                    )
                    .unwrap();
                    attacked = true;
                    continue;
                }
            }
            native::quiet(&mut raw, d);
        }
        assert!(attacked && raw.objects.get(hatcher).counters.incubation >= 3);
        let mut owner = own(raw);
        for _ in 0..8 {
            if owner.decision_v59().unwrap().actions().iter().any(|a|matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==hatcher.0)){break;}
            act(&mut owner, |a| matches!(a, ActionSemanticV1::Pass { .. }));
        }
        let current = owner.decision_v59().unwrap();
        let index=current.actions().iter().position(|a|matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==hatcher.0)).unwrap();
        let annotation = current.observation().action_meanings[index]
            .as_ref()
            .unwrap();
        assert_eq!(annotation.count, 3);
        assert_eq!(annotation.after, annotation.before - 3);
        assert!(!annotation.countering_refunds_costs);
        let before = state(&owner).objects.get(hatcher).counters.incubation;
        let saved = owner.snapshot_v59();
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==hatcher.0),
        );
        assert_eq!(
            state(&owner).objects.get(hatcher).counters.incubation,
            before - 3
        );
        drain(&mut owner);
        let result = gameplay(&owner);
        let token = card_def::card_id_by_name("Drake Token").unwrap();
        assert_eq!(
            state(&owner)
                .objects
                .iter()
                .filter(|(_, o)| o.zone == Zone::Battlefield
                    && o.card_def == token
                    && o.owner == actor)
                .count(),
            1
        );
        owner.restore_v59(&saved).unwrap();
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==hatcher.0),
        );
        drain(&mut owner);
        assert_eq!(gameplay(&owner), result);
    }
}

#[test]
fn paid_goblin_affected_actor_ordering_native_indices_and_full_restore_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(actor);
        let tyrant = native::cast(&mut raw, actor, "Twinflame Tyrant", None, None);
        native::settle(&mut raw);
        let target = put(&mut raw, actor.opponent(), "Drake Token", Zone::Battlefield);
        // Existing numeric shield primitive, without a paid issuer claim.
        let id = raw.engine.next_replacement_id;
        raw.engine.next_replacement_id += 1;
        raw.engine
            .active_replacements
            .push(event::ActiveReplacement {
                id,
                source: tyrant,
                kind: event::ReplacementEffectKind::PreventNextDamage {
                    target: Target::Object(target),
                    remaining: 1,
                },
            });
        let spell = native::cast(&mut raw, actor, "Goblin Negotiation", Some(target), Some(3));
        let mut reached = false;
        for _ in 0..20 {
            let d = native::next(&mut raw);
            if matches!(d, Decision::ChooseEffectOption { .. }) {
                reached = true;
                break;
            }
            native::quiet(&mut raw, d);
        }
        assert!(reached);
        let mut owner = own(raw);
        let saved = owner.snapshot_v59();
        let original = owner.decision_v59().unwrap();
        assert_eq!(original.expected().acting_player, actor.opponent().into());
        let stage = original
            .observation()
            .next_five
            .goblin_ordering
            .as_ref()
            .unwrap();
        assert_eq!(stage.controller, actor.into());
        assert_eq!(stage.chooser, actor.opponent().into());
        assert_eq!(stage.source.arena_id, spell.0);
        let slot = original
            .observation()
            .next_five
            .goblin_ordering_options
            .iter()
            .position(|o| o.kind == "shield")
            .unwrap() as u16;
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ChooseEffectOption{option_index,..}if *option_index==slot),
        );
        if owner
            .decision_v59()
            .unwrap()
            .observation()
            .next_five
            .goblin_ordering
            .is_some()
        {
            act(&mut owner, |a| {
                matches!(
                    a,
                    ActionSemanticV1::ChooseEffectOption {
                        option_index: 0,
                        ..
                    }
                )
            });
        }
        drain(&mut owner);
        let result = gameplay(&owner);
        let complete = owner.decision_v59().unwrap();
        assert_eq!(
            (
                complete.observation().next_five.goblin_completed[0].actual_damage,
                complete.observation().next_five.goblin_completed[0].tokens_created
            ),
            (4, 2)
        );
        owner.restore_v59(&saved).unwrap();
        assert!(owner.step_v59(&original, 0).is_err());
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ChooseEffectOption{option_index,..}if *option_index==slot),
        );
        if owner
            .decision_v59()
            .unwrap()
            .observation()
            .next_five
            .goblin_ordering
            .is_some()
        {
            act(&mut owner, |a| {
                matches!(
                    a,
                    ActionSemanticV1::ChooseEffectOption {
                        option_index: 0,
                        ..
                    }
                )
            });
        }
        drain(&mut owner);
        assert_eq!(gameplay(&owner), result);
    }
}

#[test]
fn paid_snack_raid_food_response_final_turn_gain_and_restore_both_seats() {
    use crate::midnight_snack_v1::tests as snack_native;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut raw = ready(actor);
        let snack = native::cast(&mut raw, actor, "Midnight Snack", None, None);
        native::settle(&mut raw);
        // Support attacker fixture. Raid and lifelink use genuine declarations,
        // combat, end step and the exact printed Snack trigger to produce Food.
        let hawk = put(&mut raw, actor, "Healer's Hawk", Zone::Battlefield);
        raw.objects.get_mut(hawk).summoning_sick = false;
        snack_native::walk(&mut raw, actor, crate::state::Step::End, Some(hawk));
        snack_native::drain(&mut raw);
        let foods = snack_native::foods(&raw, actor);
        assert_eq!(foods.len(), 1);
        assert_eq!(
            crate::midnight_snack_v1::gained_this_turn(&raw, actor).unwrap(),
            1
        );
        let mut owner = own(raw);
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateAbility{source, ability_index:0,..}if source.arena_id==snack.0),
        );
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ChooseTarget{target:TargetRefV1::Player{player},..}if *player==actor.opponent().into()),
        );
        assert_eq!(state(&owner).objects.get(snack).zone, Zone::Graveyard);
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateAbility{source, ability_index:0,..}if source.arena_id==foods[0].0),
        );
        assert_ne!(state(&owner).objects.get(foods[0]).zone, Zone::Battlefield);
        let saved = owner.snapshot_v59();
        let old = owner.decision_v59().unwrap();
        drain(&mut owner);
        let result = gameplay(&owner);
        let decision = owner.decision_v59().unwrap();
        assert_eq!(
            decision.observation().next_five.snack.gained_this_turn[actor.index()],
            4
        );
        assert_eq!(state(&owner).players[actor.index()].life, 24);
        assert_eq!(state(&owner).players[actor.opponent().index()].life, 15);
        owner.restore_v59(&saved).unwrap();
        assert!(owner.apply(&old, 0).is_err());
        drain(&mut owner);
        assert_eq!(gameplay(&owner), result);
    }
}

#[test]
fn next_five_exact_full_width_public_operands_preserve_every_bit() {
    use serde_json::json;
    let make = |count| {
        json!({"tokens_created":count,"expanded_count":count,"remaining_count":count,
        "chosen_hosts":[],"lethal_damage":i64::MAX,"current_turn_gain":i32::MAX})
    };
    for count in [
        0u64,
        65535,
        65536,
        16777216,
        16777217,
        u64::from(u32::MAX),
        u64::from(u32::MAX) + 1,
        u64::MAX,
    ] {
        let value = make(count);
        let tree = super::super::NumericTree::encode(&value).unwrap();
        assert!(tree.tensors().iter().flatten().all(|v| v.is_finite()));
        if count > 0 {
            assert_ne!(
                tree,
                super::super::NumericTree::encode(&make(count - 1)).unwrap()
            );
        }
    }
    // Explicit representation primitives, not a claim that this fixture
    // allocated a greater-than-u64 native event history. Adjacent exact totals
    // must remain distinct through serde and integral numeric operands.
    for total in [
        u128::from(u64::MAX),
        u128::from(u64::MAX) + 1,
        (1_u128 << 94) - 1,
    ] {
        let exact = crate::midnight_snack_public_v58::GainTotalV58::from(total);
        let value = serde_json::to_value(exact).unwrap();
        assert_eq!(
            serde_json::from_value::<crate::midnight_snack_public_v58::GainTotalV58>(value.clone())
                .unwrap()
                .value(),
            total
        );
        let tree = super::super::NumericTree::encode(&value).unwrap();
        assert!(tree.tensors().iter().flatten().all(|v| v.is_finite()));
        let prior = serde_json::to_value(crate::midnight_snack_public_v58::GainTotalV58::from(
            total - 1,
        ))
        .unwrap();
        assert_ne!(tree, super::super::NumericTree::encode(&prior).unwrap());
    }
    // Closed root validation happens before conversion, never inferred from a
    // matching field count or schema/digest. Every new rule is mandatory.
    for family in crate::rules_meaning_next_five_v59::FamilyV59::ALL {
        let root = crate::rules_meaning_next_five_v59::printed_meaning(family).unwrap();
        let mut covered = BTreeSet::new();
        let mut value = serde_json::to_value(&root).unwrap();
        assert!(typed_meaning(value.as_object().unwrap(), &mut covered).unwrap());
        value["ordered_rules"] = json!([]);
        assert!(typed_meaning(value.as_object().unwrap(), &mut covered).is_err());
        assert!(printing(root.card_id).unwrap().is_some());
    }
}

#[test]
fn genuine_next_five_score_and_apply_uses_original_index_and_refuses_legacy_owners() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for family in crate::rules_meaning_next_five_v59::FamilyV59::ALL {
            let mut raw = ready(actor);
            put(&mut raw, actor, family.name(), Zone::Hand);
            let session = FastActorSessionV1::from_next_five_v59_fixture_state(raw);
            assert!(super::super::FakeSession::from_session(session.clone()).is_err());
            assert!(super::super::RavenousSession::from_session(session.clone()).is_err());
            assert!(super::super::ElendaSession::from_session(session.clone()).is_err());
            assert!(super::super::PreparedSession::from_session(session.clone()).is_err());
            let mut owner = NextFiveSession::from_session(session).unwrap();
            let decision = owner.decision_v59().unwrap();
            let original = gameplay(&owner);
            assert!(owner
                .apply(&decision, u32::try_from(decision.actions().len()).unwrap())
                .is_err());
            assert_eq!(gameplay(&owner), original);
            let mut reference = owner.inner.fixture_native_v59();
            let expected = decision.expected();
            let model = NativeModel::deterministic_fixture().unwrap();
            let (logits, selected, response) = owner.score_and_apply(&decision, &model).unwrap();
            assert_eq!(logits.len(), decision.actions().len());
            assert_eq!(
                response,
                reference
                    .step(expected.episode_id, expected.step, selected)
                    .unwrap()
            );
            assert_eq!(state(&owner), reference.next_five_fixture_state());
            assert_eq!(
                owner.fixture_counts(),
                (
                    reference.policy_step_count(),
                    reference.physical_decision_count()
                )
            );
            assert!(owner.apply(&decision, selected).is_err());
        }
    }
}

#[test]
fn paid_exact_wide_snack_conqueror_panda_numeric_full_native_pair_and_restore_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut raw, snack, panda) = crate::snack_wide_life_v59::tests::scene(actor, true);
        crate::snack_wide_life_v59::tests::gain_input(&mut raw, actor);
        for player in [actor, actor.opponent()] {
            put(&mut raw, player, "Forest", Zone::Hand);
        }
        let mut foreign = own(raw.clone());
        let mut owner = own(raw);
        let original = owner.decision_v59().unwrap();
        let untouched = gameplay(&foreign);
        assert!(foreign.apply(&original, 0).is_err());
        assert_eq!(gameplay(&foreign), untouched);
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ActivateAbility{source,ability_index:0,..}if source.arena_id==snack.0),
        );
        act(
            &mut owner,
            |a| matches!(a,ActionSemanticV1::ChooseTarget{target:TargetRefV1::Player{player},..}if *player==actor.opponent().into()),
        );
        assert_eq!(state(&owner).objects.get(snack).zone, Zone::Graveyard);
        let saved = owner.snapshot_v59();
        let stale = owner.decision_v59().unwrap();
        drain(&mut owner);
        let result = gameplay(&owner);
        let current = owner.decision_v59().unwrap();
        let wide = &current.observation().next_five.wide_life;
        assert_eq!(wide.conqueror[0].saved_actual_amount, 2_200_000_000);
        assert_eq!(wide.conqueror[0].actual_gain, Some(2_200_000_000));
        assert_eq!(wide.panda[0].life_gained, 2_200_000_000);
        assert_eq!(
            state(&owner)
                .objects
                .get(panda.unwrap())
                .counters
                .plus1_plus1,
            3
        );
        assert_eq!(state(&owner).players[actor.index()].life, 2_100_000_020);
        assert_eq!(
            current.observation().next_five.snack.gained_this_turn[actor.index()].value(),
            4_400_000_000
        );
        let scores = NativeModel::deterministic_fixture()
            .unwrap()
            .forward(current.packet())
            .unwrap();
        assert!(scores.iter().all(|x| x.is_finite()));
        owner.restore_v59(&saved).unwrap();
        let before = gameplay(&owner);
        assert!(owner.apply(&stale, 0).is_err());
        assert_eq!(gameplay(&owner), before);
        drain(&mut owner);
        assert_eq!(gameplay(&owner), result);
    }
}

#[test]
fn production_five_full_candidate_real_decks_numeric_paid_and_restore_both_seats() {
    use crate::next_five_public_v59::tests::production as p;
    use crate::rules_meaning_next_five_v59::FamilyV59;
    let model = crate::current_mixed_policy_v1::NativeModel::deterministic_fixture().unwrap();
    for family in FamilyV59::ALL {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut owner = NextFiveSession::from_next_five(p::owner(family, actor));
            let mut native = p::native(family, actor);
            let mut source = None;
            let mut before = 0;
            let mut saved = None;
            let mut replay_completed = false;
            let mut completed_once = None;
            let mut foreign = NextFiveSession::from_next_five(p::owner(family, actor));
            assert!(foreign.restore(&owner.snapshot()).is_err());
            for _ in 0..4096 {
                assert_eq!(owner.current_response(), native.current_response());
                assert_eq!(owner.fixture_state(), native.next_five_fixture_state());
                assert_eq!(
                    owner.fixture_counts(),
                    (native.policy_step_count(), native.physical_decision_count())
                );
                if let Some(id) = source {
                    if p::completed(owner.fixture_state(), family, id) {
                        p::assert_completed(owner.fixture_state(), family, id);
                        let bytes = serde_json::to_vec(owner.fixture_state()).unwrap();
                        if let Some(first) = &completed_once {
                            assert_eq!(&bytes, first);
                            replay_completed = true;
                            break;
                        }
                        completed_once = Some(bytes);
                        let (own, nat) = saved.as_ref().unwrap();
                        let stale = owner.decision_v59().unwrap();
                        owner.restore(own).unwrap();
                        native.restore_v1(nat);
                        let world = owner.fixture_state().clone();
                        let counts = owner.fixture_counts();
                        assert!(owner.apply(&stale, 0).is_err());
                        assert_eq!(owner.fixture_state(), &world);
                        assert_eq!(owner.fixture_counts(), counts);
                        continue;
                    }
                }
                let d = owner.decision_v59().unwrap();
                let logits = model.forward(d.packet()).unwrap();
                assert_eq!(logits.len(), d.actions().len());
                assert!(logits.iter().all(|x| x.is_finite()));
                let i = p::choose(owner.fixture_state(), actor, family, source, d.actions());
                if let Some(id) = p::selected_source(&d.actions()[i], family) {
                    source = Some(id);
                    before = p::tapped(owner.fixture_state(), actor);
                }
                let expected = d.expected();
                let response = owner.apply(&d, u32::try_from(i).unwrap()).unwrap();
                assert_eq!(
                    response,
                    native
                        .step(
                            expected.episode_id,
                            expected.step,
                            u32::try_from(i).unwrap()
                        )
                        .unwrap()
                );
                if saved.is_none()
                    && source
                        .is_some_and(|id| p::paid(owner.fixture_state(), actor, family, id, before))
                {
                    saved = Some((owner.snapshot(), native.snapshot_v1()));
                }
            }
            assert!(replay_completed);
        }
    }
}

#[test]
fn paid_goblin_x256_mixed_real_mana_numeric_binding_and_independent_native_restore_both_seats() {
    use crate::next_five_public_v59::tests::{wide_x_scene_v59, WideXSceneV59};
    fn paired(
        owner: &mut NextFiveSession,
        native: &mut FastActorSessionV1,
        choose: impl Fn(&ActionSemanticV1) -> bool,
    ) {
        let d = owner.decision_v59().unwrap();
        let i = d.actions().iter().position(choose).unwrap();
        let expected = d.expected();
        let reply = owner.apply(&d, u32::try_from(i).unwrap()).unwrap();
        assert_eq!(
            reply,
            native
                .step(
                    expected.episode_id,
                    expected.step,
                    u32::try_from(i).unwrap()
                )
                .unwrap()
        );
        assert_eq!(owner.fixture_state(), native.next_five_fixture_state());
        assert_eq!(
            owner.fixture_counts(),
            (native.policy_step_count(), native.physical_decision_count())
        );
    }
    fn finish(owner: &mut NextFiveSession, native: &mut FastActorSessionV1) {
        for _ in 0..32 {
            if owner.fixture_state().stack.is_empty() {
                return;
            }
            paired(owner, native, |a| {
                matches!(a, ActionSemanticV1::Pass { .. })
            });
        }
        panic!("wide paid source did not resolve");
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (initial, spell, target, x) = wide_x_scene_v59(actor, WideXSceneV59::MixedFloating);
        let mut owner = own(initial.clone());
        let mut reference = FastActorSessionV1::from_next_five_v59_fixture_state(initial);
        paired(
            &mut owner,
            &mut reference,
            |a| matches!(a, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == spell.0),
        );
        paired(
            &mut owner,
            &mut reference,
            |a| matches!(a, ActionSemanticV1::ChooseTarget { target: TargetRefV1::Object { object }, .. } if object.arena_id == target.0),
        );
        let stale = owner.decision_v59().unwrap();
        let scores = NativeModel::deterministic_fixture()
            .unwrap()
            .forward(stale.packet())
            .unwrap();
        assert_eq!(scores.len(), stale.actions().len());
        assert!(scores.iter().all(|n| n.is_finite()));
        assert!(stale.actions().iter().any(|a| matches!(
            a,
            ActionSemanticV1::ChooseEffectOption {
                option_index: 256,
                ..
            }
        )));
        let saved = owner.snapshot();
        let native_saved = reference.snapshot_v1();
        paired(
            &mut owner,
            &mut reference,
            |a| matches!(a, ActionSemanticV1::ChooseEffectOption { option_index, .. } if *option_index == x),
        );
        assert_eq!(
            owner.fixture_state().players[actor.index()].mana_pool,
            [0; 6]
        );
        let current = owner.decision_v59().unwrap();
        let cast = current
            .observation()
            .next_five
            .casts
            .iter()
            .find(|r| r.family == crate::rules_meaning_next_five_v59::FamilyV59::Goblin)
            .unwrap();
        assert_eq!(cast.x, Some(256));
        assert!(!cast.payment_pending);
        assert_eq!(owner.fixture_state().stack.last().unwrap().v4.x_value, 256);
        finish(&mut owner, &mut reference);
        assert_eq!(owner.fixture_state().objects.get(target).damage, 256);
        let completed = gameplay(&owner);
        owner.restore(&saved).unwrap();
        reference.restore_v1(&native_saved);
        let before = gameplay(&owner);
        assert!(owner.apply(&stale, 256).is_err());
        assert_eq!(gameplay(&owner), before);
        paired(&mut owner, &mut reference, |a| {
            matches!(
                a,
                ActionSemanticV1::ChooseEffectOption {
                    option_index: 256,
                    ..
                }
            )
        });
        finish(&mut owner, &mut reference);
        assert_eq!(gameplay(&owner), completed);
    }
}
