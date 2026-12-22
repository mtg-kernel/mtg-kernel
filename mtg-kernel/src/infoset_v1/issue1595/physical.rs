//! Keep the physical observation contract in the default Pauper build too.
use super::{copy_game_starting, hand_card, PlayerId};
use crate::{
    card_def::card_id_by_name,
    engine::{advance_until_decision as next, step, Action, Decision, OptionalCostChoice},
    event::{propose_and_commit, ProposedEvent},
    mana::ManaColor::{C, R},
    rl::{
        card_ref, observe_v2, PendingOptionalCostSacrificeSemanticV2, PendingOptionalCostSemanticV2,
    },
    state::Zone,
    surface_v2::HarnessSurfaceV2,
};

#[test]
fn physical_robbery_keeps_its_public_offer_and_sacrifice_bytes() {
    let id = |name| card_id_by_name(name).unwrap();
    let seats = [PlayerId::P0, PlayerId::P1];
    for p in seats {
        let deck = [
            "Highway Robbery",
            "Mountain",
            "Island",
            "Plains",
            "Forest",
            "Forest",
        ]
        .map(id)
        .to_vec();
        let mut s = copy_game_starting(&[deck.clone(), deck], &[p; 4], p);
        for basic in ["Mountain", "Island"] {
            let land = hand_card(&s, p, id(basic));
            propose_and_commit(
                &mut s,
                ProposedEvent::zone_change_to_battlefield_tapped(land),
            );
        }
        let spell = hand_card(&s, p, id("Highway Robbery"));
        s.players[p.index()].mana_pool[R.pool_index()] = 1;
        s.players[p.index()].mana_pool[C.pool_index()] = 1;
        for action in [Action::CastSpell(spell), Action::Pass, Action::Pass] {
            assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
            step(&mut s, action).unwrap();
        }
        assert!(matches!(next(&mut s), Decision::ChooseOptionalCost { .. }));
        let source = Some(card_ref(&s, spell).unwrap());
        let offer = PendingOptionalCostSemanticV2 {
            player: p.into(),
            source: source.clone(),
            discard_cards: 1,
            sacrifice_lands: 1,
            discard_payable: true,
            sacrifice_payable: true,
            spell_resume_source: source.clone(),
            spell_resume_zone: Some(Zone::Graveyard),
        };
        let sacrifice = PendingOptionalCostSacrificeSemanticV2 {
            player: p.into(),
            source: source.clone(),
            remaining: 1,
            chosen: Vec::new(),
            spell_resume_source: source,
            spell_resume_zone: Some(Zone::Graveyard),
        };
        for viewer in seats {
            let view = observe_v2(&s, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
            let row = view
                .projection
                .engine_context
                .pending_optional_cost
                .unwrap();
            assert_eq!(
                serde_json::to_vec(&row).unwrap(),
                serde_json::to_vec(&offer).unwrap()
            );
        }
        step(
            &mut s,
            Action::ChooseOptionalCost(OptionalCostChoice::SacrificeLand),
        )
        .unwrap();
        let Decision::ChooseCostTargets { candidates, .. } = next(&mut s) else {
            panic!("expected the physical spell's land choice");
        };
        for viewer in seats {
            let view = observe_v2(&s, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
            let row = view
                .projection
                .engine_context
                .pending_optional_cost_sacrifice
                .unwrap();
            assert_eq!(
                serde_json::to_vec(&row).unwrap(),
                serde_json::to_vec(&sacrifice).unwrap()
            );
        }
        step(&mut s, Action::ChooseCostTarget(candidates[0])).unwrap();
        assert!(matches!(next(&mut s), Decision::CastSpellOrPass { .. }));
        assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
        assert!(s.stack.is_empty());
    }
}
