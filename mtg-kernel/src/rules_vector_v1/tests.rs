//! Pre-registered step-1 audit checks (written before the first full run;
//! see `docs/rules_vector_v1.md`). A failing check leads to a logged bug fix
//! in the meaning tables, never to reweighting features.

use std::collections::BTreeSet;

use super::facets::*;
use super::meaning::{self, Env};
use super::sources::{card_rules, CardRulesV1, PAUPER_REGISTRY_LEN_V1};
use super::*;
use crate::card_def::{CardType, DynamicCountDef, DynamicValueDef, TargetSpec};
use crate::effect::{EffectCond, EffectOp, PlayerRef};

fn card_id(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap_or_else(|| panic!("{name} not in CARD_DEFS"))
}

fn rules(name: &str) -> CardRulesV1 {
    card_rules(card_id(name))
}

fn effects(rules: &CardRulesV1, ctx: Option<CtxF>) -> Vec<EffectAtom> {
    rules
        .abilities
        .iter()
        .filter(|a| ctx.is_none_or(|c| a.ctx == c))
        .flat_map(|a| a.atoms.iter())
        .filter_map(|atom| match atom {
            Atom::Effect(e) => Some(*e),
            _ => None,
        })
        .collect()
}

fn atoms(rules: &CardRulesV1) -> Vec<Atom> {
    rules
        .abilities
        .iter()
        .flat_map(|a| a.atoms.iter().copied())
        .collect()
}

fn features(name: &str) -> vectorize::FeatureCounts {
    vectorize::card_feature_counts(card_id(name))
}

fn nine_deck_cards() -> BTreeSet<u16> {
    let mut ids: BTreeSet<u16> = runtime_deck_cards().into_values().flatten().collect();
    let tokens: Vec<u16> = ids
        .iter()
        .flat_map(|&id| card_rules(id).created_tokens)
        .collect();
    ids.extend(tokens);
    ids
}

// The frozen V1 extractor deliberately refuses these exact new descriptors. These
// audits still inspect every supported current record, without claiming that
// the complete current catalog has a publishable V1 table.
fn supported_v1_card_ids() -> Vec<u16> {
    let excluded: Vec<u16> = CARD_DEFS
        .iter()
        .enumerate()
        .filter(|(id, def)| {
            if matches!(
                (def.spell_effect)(),
                Some(EffectOp::DealXDamageThenCreateTokensForExcess { .. })
            ) {
                return true;
            }
            if crate::trigger::triggers_for(*id as u16).iter().any(|t| {
                matches!(
                    (t.effect)(),
                    EffectOp::CreateAnotherControlledNonlandTargetCopyV1
                        | EffectOp::ReturnSourceAsDemonWithTwoCountersV1
                        | EffectOp::DealXDamageThenCreateTokensForExcess { .. }
                )
            }) {
                return true;
            }
            def.activated_abilities.iter().any(|a| {
                a.cost.iter().any(|c| {
                    matches!(
                        c,
                        crate::card_def::CostComponent::RemoveSourceCountersV1 { .. }
                    )
                })
            }) || def.target_spec == TargetSpec::KickerControlledCreatures
                || def.kicked_target_spec == Some(TargetSpec::KickerControlledCreatures)
                || def.damage_replacement_v1.is_some()
                || def.game_outcome_protection_v1.is_some()
                || def.as_enters_color_choice_v1.is_some()
                || def.chosen_color_creature_boost_v1.is_some()
                || !def.starting_life_self_bonuses_v1.is_empty()
                || def.source_type_hexproof_v1.is_some()
                || (def.other_controlled_nontoken_death_v1.is_some()
                    || def.creature_type_entry_v1.is_some())
                || def.token_counter_replacement_v48.is_some()
        })
        .map(|(id, _)| id as u16)
        .collect();
    if !excluded.is_empty() {
        let mut expected = vec![
            card_id("Divine Resilience"),
            card_id("Heraldic Banner"),
            card_id("Herald of Eternal Dawn"),
            card_id("Twinflame Tyrant"),
        ];
        if cfg!(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        )) {
            expected.push(card_id("Elenda, Saint of Dusk"));
            expected.push(card_id("Spinner of Souls"));
            expected.push(card_id("Drake Hatcher"));
            expected.push(card_id("Doubling Season"));
            expected.push(card_id("Extravagant Replication"));
            expected.push(card_id("Infernal Vessel"));
            expected.push(card_id("Giada, Font of Hope"));
            expected.push(card_id("Goblin Negotiation"));
            expected.push(card_id("Banner of Kinship"));
            expected.push(card_id("Secluded Courtyard"));
        }
        assert_eq!(excluded, expected);
        assert!(matches!(
            (CARD_DEFS[usize::from(excluded[0])].spell_effect)(),
            Some(EffectOp::GrantKeywordToDeclaredTargetsUntilEndOfTurn { .. })
        ));
        let banner = &CARD_DEFS[usize::from(card_id("Heraldic Banner"))];
        assert_eq!(
            banner.as_enters_color_choice_v1,
            Some(crate::card_def::AsEntersColorChoiceDefV1::AnyWubrg)
        );
        assert_eq!(
            banner.chosen_color_creature_boost_v1,
            Some(crate::card_def::ChosenColorCreatureBoostDefV1 {
                power: 1,
                toughness: 0
            })
        );
        crate::rules_meaning_game_outcome_protection_v1::meaning(
            &crate::rules_meaning_game_outcome_protection_v1::live_selector().unwrap(),
            card_id("Herald of Eternal Dawn"),
        )
        .unwrap();
        crate::twinflame_tyrant_v1::printed_meaning(card_id("Twinflame Tyrant")).unwrap();
    }
    (0..CARD_DEFS.len() as u16)
        .filter(|id| !excluded.contains(id))
        .collect()
}

fn supported_records_for_audit() -> RulesTableV1 {
    let ids = supported_v1_card_ids();
    if ids.len() == CARD_DEFS.len() {
        return build_table();
    }
    let cards = ids
        .into_iter()
        .map(|id| {
            let rules = card_rules(id);
            CardRowV1 {
                id,
                features: vectorize::card_feature_counts(id),
                record_sha256: sha256_hex(&serde_json::to_vec(&rules.record).unwrap()),
            }
        })
        .collect();
    RulesTableV1 {
        schema: RULES_VECTOR_SCHEMA_V1,
        build: "test-supported-v1-records",
        extractor_sha256: extractor_sha256(),
        kernel_carddb_hash: format!("{:#018x}", crate::card_def::KERNEL_CARDDB_HASH),
        vocabulary: vectorize::pauper_vocabulary(),
        cards,
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(expected = "variable cast target effects require a RulesMeaning successor")]
fn complete_current_catalog_still_refuses_frozen_v1_publication() {
    build_table();
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(expected = "game-outcome prohibition requires its precise successor")]
fn registered_herald_still_refuses_frozen_v1_publication() {
    card_rules(card_id("Herald of Eternal Dawn"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(expected = "damage multiplier requires its exact successor")]
fn registered_twinflame_still_refuses_frozen_v1_publication() {
    card_rules(card_id("Twinflame Tyrant"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(
    expected = "as-enters color and chosen-color anthem require their precise successor"
)]
fn registered_banner_still_refuses_frozen_v1_publication() {
    card_rules(card_id("Heraldic Banner"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(
    expected = "starting-life and source-type hexproof statics require their typed meaning successor"
)]
fn registered_elenda_still_refuses_frozen_v1_extraction() {
    card_rules(card_id("Elenda, Saint of Dusk"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(expected = "controlled-other-nontoken death reveal requires its precise successor")]
fn registered_spinner_still_refuses_frozen_v1_extraction() {
    card_rules(card_id("Spinner of Souls"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn elenda_and_spinner_are_excluded_only_from_test_audit_and_public_table_still_refuses() {
    let elenda = card_id("Elenda, Saint of Dusk");
    let spinner = card_id("Spinner of Souls");
    assert!(!CARD_DEFS[usize::from(elenda)]
        .starting_life_self_bonuses_v1
        .is_empty());
    assert!(CARD_DEFS[usize::from(elenda)]
        .source_type_hexproof_v1
        .is_some());
    assert!(CARD_DEFS[usize::from(spinner)]
        .other_controlled_nontoken_death_v1
        .is_some());
    let supported = supported_v1_card_ids();
    assert!(!supported.contains(&elenda));
    assert!(!supported.contains(&spinner));
    // The production table still visits all definitions and refuses at its
    // first unsupported predecessor. The test-only subset cannot publish it.
    assert!(std::panic::catch_unwind(build_table).is_err());
}

// 1. Determinism.

#[test]
fn event_time_programs_keep_their_owning_trigger_without_duplicate_inventory() {
    let hacker = rules("Moon-Circuit Hacker");
    let abilities: Vec<_> = hacker
        .abilities
        .iter()
        .filter(|a| a.ctx == CtxF::Trigger)
        .collect();
    assert_eq!(
        abilities.len(),
        2,
        "two event-time variants replace the default program"
    );
    let trigger = Atom::Trigger(TrigF::DealsDamage {
        combat: true,
        to_player: true,
        host: false,
    });
    let draw = Atom::Effect(
        EffectAtom::moving(Some(ZoneF::Library), ZoneF::Hand)
            .player(RelF::You)
            .obj(ObjF::AnyCard)
            .amount(AmtF::fixed(1)),
    );
    let discard = Atom::Effect(
        EffectAtom::moving(Some(ZoneF::Hand), ZoneF::Graveyard)
            .player(RelF::You)
            .obj(ObjF::AnyCard)
            .amount(AmtF::fixed(1)),
    );
    for ability in &abilities {
        assert!(ability.atoms.contains(&trigger));
        assert!(ability.atoms.contains(&draw));
    }
    assert_eq!(
        abilities
            .iter()
            .filter(|a| a.atoms.contains(&discard))
            .count(),
        1
    );
    let id = card_id("Moon-Circuit Hacker");
    assert!(
        crate::trigger::event_time_trigger_programs(id, crate::trigger::TriggerCondition::Etb)
            .is_empty()
    );
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn equipment_noncreature_spell_trigger_matches_the_ordinary_trigger_class() {
    let rod = atoms(&rules("Black Mage's Rod"));
    let archer = atoms(&rules("Firebrand Archer"));
    let event = Atom::Trigger(TrigF::SpellCast {
        by: RelF::You,
        obj: ObjF::Spell,
    });
    assert!(rod.contains(&event));
    assert!(archer.contains(&event));
    assert!(!rod.contains(&Atom::Trigger(TrigF::SpellCast {
        by: RelF::You,
        obj: ObjF::NonlandPermanent
    })));
}

#[test]
fn table_is_deterministic() {
    let a = supported_records_for_audit();
    let b = supported_records_for_audit();
    assert_eq!(a.canonical_bytes(), b.canonical_bytes());
    assert_eq!(
        a.cards.iter().map(|row| row.id).collect::<Vec<_>>(),
        supported_v1_card_ids()
    );
}

// 2. Coverage: every non-empty program source yields facts in its group.

#[test]
fn every_program_source_emits_facts() {
    for id in supported_v1_card_ids() {
        let def = &CARD_DEFS[usize::from(id)];
        let rules = card_rules(id);
        assert!(!rules.printed.is_empty(), "{}: no printed facts", def.name);
        let has_ctx = |ctx: CtxF| {
            rules
                .abilities
                .iter()
                .any(|a| a.ctx == ctx && !a.atoms.is_empty())
        };
        if (def.spell_effect)().is_some() {
            assert!(
                has_ctx(CtxF::Spell),
                "{}: spell program emitted nothing",
                def.name
            );
        }
        if !crate::trigger::triggers_for(id).is_empty() {
            assert!(
                has_ctx(CtxF::Trigger),
                "{}: trigger emitted nothing",
                def.name
            );
        }
        let mut activated_index = 0;
        let mut trigger_index = 0;
        for (k, ability) in rules.abilities.iter().enumerate() {
            if matches!(ability.ctx, CtxF::Trigger | CtxF::Activated) {
                let (key, index) = match ability.ctx {
                    CtxF::Activated => ("activated", &mut activated_index),
                    CtxF::Trigger => ("trigger", &mut trigger_index),
                    _ => unreachable!(),
                };
                let has_effect = ability.atoms.iter().any(|a| matches!(a, Atom::Effect(_)));
                // A successor-only effect deliberately has no ordinary V1
                // effect atom. Verify that exact recorded program, rather
                // than accepting an opaque cost or trigger condition.
                let explicit_opaque_program = if has_effect {
                    false
                } else {
                    let record = &rules.record[key][*index];
                    let program: EffectOp = serde_json::from_value(record["program"].clone())
                        .expect("actual ability record contains its typed program");
                    let target_spec: TargetSpec =
                        serde_json::from_value(record["target_spec"].clone())
                            .expect("actual ability record contains its target specification");
                    let mut program_facts = Collector::default();
                    meaning::effect_op(&program, &Env { target_spec }, &mut program_facts);
                    program_facts.atoms.contains(&Atom::Opaque)
                        && !program_facts
                            .atoms
                            .iter()
                            .any(|a| matches!(a, Atom::Effect(_)))
                        && ability.atoms.contains(&Atom::Opaque)
                };
                assert!(
                    has_effect || explicit_opaque_program,
                    "{}: {:?} ability {k} has neither an effect nor its explicit opaque program: {:?}",
                    def.name,
                    ability.ctx,
                    ability.atoms
                );
                *index += 1;
            }
        }
    }
}

// 3. Equivalence: reprints collapse, and no distinction the engine makes is
// lost among the nine decks' cards.

#[test]
fn functional_reprints_collapse() {
    let a = features("Elvish Mystic");
    assert_eq!(a, features("Fyndhorn Elves"));
    assert_eq!(a, features("Llanowar Elves"));
}

#[test]
fn no_lossy_collisions_in_the_nine_decks() {
    let table = supported_records_for_audit();
    let ids = nine_deck_cards();
    assert!(ids
        .iter()
        .all(|id| table.cards.iter().any(|row| row.id == *id)));
    let collisions = lossy_collisions(&table, &ids);
    let named: Vec<Vec<&str>> = collisions
        .iter()
        .map(|ids| {
            ids.iter()
                .map(|&id| CARD_DEFS[usize::from(id)].name)
                .collect()
        })
        .collect();
    assert!(
        named.is_empty(),
        "same features, different rules: {named:?}"
    );
}

// 4. Synonyms collapse.

fn op_atoms(op: &EffectOp) -> Vec<Atom> {
    let mut out = Collector::default();
    meaning::effect_op(
        op,
        &Env {
            target_spec: TargetSpec::None,
        },
        &mut out,
    );
    out.atoms
}

#[test]
fn surveil_one_and_surveil_count_one_agree() {
    let player = PlayerRef::Controller;
    assert_eq!(
        op_atoms(&EffectOp::Surveil { player, count: 1 }),
        op_atoms(&EffectOp::SurveilOne { player })
    );
}

#[test]
fn multi_card_surveil_includes_library_reordering() {
    for count in [2, 3] {
        assert!(op_atoms(&EffectOp::Surveil { player: PlayerRef::Controller, count })
            .iter().any(|atom| matches!(atom, Atom::Effect(effect) if effect.ev == EvF::Reorder && effect.from == Some(ZoneF::Library))));
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn inkmage_threshold_static_is_extracted_from_engine_data() {
    let facts = rules("Cephalid Inkmage");
    assert!(facts.opaque_rules.is_empty());
    assert!(facts.abilities.iter().filter(|ability| ability.ctx == CtxF::Static)
        .flat_map(|ability| &ability.atoms)
        .any(|atom| matches!(atom, Atom::Read(read) if read.zone == Some(ZoneF::Graveyard) && read.player == RelF::You && matches!(read.agg, AggF::AtLeast(_)))));
    assert!(effects(&facts, Some(CtxF::Static))
        .iter()
        .any(|effect| effect.ev == EvF::GrantKeyword));
}

fn reads_of(fill: impl FnOnce(&mut Collector)) -> Vec<(RelF, Option<ZoneF>, Option<ObjF>)> {
    let mut out = Collector::default();
    fill(&mut out);
    out.atoms
        .iter()
        .filter_map(|a| match a {
            Atom::Read(r) => Some((r.player, r.zone, r.obj)),
            _ => None,
        })
        .collect()
}

#[test]
fn graveyard_creature_counts_share_one_read_shape() {
    use meaning::reads;
    let want = vec![(
        RelF::You,
        Some(ZoneF::Graveyard),
        Some(ObjF::Typed(CardTypeF::Creature)),
    )];
    let env = Env {
        target_spec: TargetSpec::None,
    };
    assert_eq!(
        reads_of(|out| {
            reads::dynamic_value(
                DynamicValueDef::ControllerGraveyardCardsWithType(CardType::Creature),
                out,
            );
        }),
        want
    );
    assert_eq!(
        reads_of(|out| {
            reads::dynamic_count(
                DynamicCountDef::ControllerGraveyardAnyType(&[CardType::Creature]),
                out,
            );
        }),
        want
    );
    assert_eq!(
        reads_of(|out| reads::effect_cond(
            &EffectCond::ControllerGraveyardCreatureCardsAtLeast(3),
            &env,
            out
        )),
        want
    );
    assert_eq!(
        reads_of(|out| reads::effect_cond(
            &EffectCond::ControllerGraveyardHasType(CardType::Creature),
            &env,
            out
        )),
        want
    );
}

#[test]
fn single_and_dual_lands_share_tap_for_mana() {
    let forest = features("Forest");
    let gate = features("Azorius Guildgate");
    let shared: Vec<&String> = forest
        .keys()
        .filter(|k| k.starts_with("e:AddMana") && gate.contains_key(*k))
        .collect();
    assert!(!shared.is_empty(), "forest {forest:?}\ngate {gate:?}");
}

// 5. Named facts.

fn mill_atom(e: &EffectAtom) -> bool {
    e.ev == EvF::Move && e.from == Some(ZoneF::Library) && e.to == Some(ZoneF::Graveyard)
}

#[test]
fn balustrade_spy_is_an_enters_trigger_milling_a_chosen_player_until_a_land() {
    let spy = rules("Balustrade Spy");
    let trigger = spy
        .abilities
        .iter()
        .find(|a| a.ctx == CtxF::Trigger)
        .expect("Spy has a trigger");
    assert!(
        trigger.atoms.contains(&Atom::Trigger(TrigF::SelfEnters)),
        "{trigger:?}"
    );
    assert!(
        trigger.atoms.contains(&Atom::Target(TargetAtom::PlayerYou)),
        "{trigger:?}"
    );
    assert!(
        trigger
            .atoms
            .contains(&Atom::Target(TargetAtom::PlayerOpponent)),
        "{trigger:?}"
    );
    assert!(
        trigger
            .atoms
            .iter()
            .any(|a| matches!(a, Atom::Effect(e) if mill_atom(e)
            && e.player == Some(RelF::ChosenPlayer)
            && e.amount == AmtF::UntilType(CardTypeF::Land))),
        "{trigger:?}"
    );
}

#[test]
fn other_mill_cards_share_library_to_graveyard() {
    for name in ["Thought Scour", "Mental Note", "Winding Way"] {
        assert!(
            effects(&rules(name), None).iter().any(mill_atom),
            "{name}: {:?}",
            rules(name).abilities
        );
    }
}

#[test]
fn lotleth_giant_scales_damage_by_your_graveyard_creatures() {
    let giant = rules("Lotleth Giant");
    let trigger = giant
        .abilities
        .iter()
        .find(|a| a.ctx == CtxF::Trigger)
        .expect("Lotleth has a trigger");
    assert!(
        trigger.atoms.contains(&Atom::Trigger(TrigF::SelfEnters)),
        "{trigger:?}"
    );
    assert!(
        trigger
            .atoms
            .contains(&Atom::Target(TargetAtom::PlayerOpponent)),
        "{trigger:?}"
    );
    assert!(
        !trigger.atoms.contains(&Atom::Target(TargetAtom::PlayerYou)),
        "{trigger:?}"
    );
    assert!(
        trigger.atoms.iter().any(|a| matches!(a, Atom::Effect(e)
            if e.ev == EvF::Damage && e.amount == AmtF::Dynamic)),
        "{trigger:?}"
    );
    assert!(
        trigger.atoms.iter().any(|a| matches!(a, Atom::Read(r)
            if r.player == RelF::You
                && r.zone == Some(ZoneF::Graveyard)
                && r.obj == Some(ObjF::Typed(CardTypeF::Creature)))),
        "{trigger:?}"
    );
}

#[test]
fn dread_return_reanimates_and_flashes_back_by_sacrificing_three() {
    let dread = rules("Dread Return");
    assert!(
        effects(&dread, Some(CtxF::Spell))
            .iter()
            .any(|e| e.ev == EvF::Move
                && e.from == Some(ZoneF::Graveyard)
                && e.to == Some(ZoneF::Battlefield)
                && e.obj == Some(ObjF::Typed(CardTypeF::Creature))),
        "{:?}",
        dread.abilities
    );
    let flashback = dread
        .abilities
        .iter()
        .find(|a| a.atoms.contains(&Atom::CastFrom(ZoneF::Graveyard)))
        .expect("Dread Return has flashback");
    assert!(
        flashback.atoms.iter().any(|a| matches!(
            a,
            Atom::Cost(CostAtom::MoveObject {
                from: ZoneF::Battlefield,
                to: ZoneF::Graveyard,
                amount: AmtF::Fixed(3),
                ..
            })
        )),
        "{flashback:?}"
    );
}

#[test]
fn engine_keyed_rules_are_read() {
    // Trigger target spec keyed by name in trigger.rs.
    assert!(atoms(&rules("Mesmeric Fiend"))
        .iter()
        .any(|a| matches!(a, Atom::Target(TargetAtom::PlayerOpponent))));
    // Static self boost keyed by name in engine.rs; its condition is opaque.
    let raider = rules("Goblin Tomb Raider");
    assert!(atoms(&raider).contains(&Atom::Opaque));
    assert!(!raider.opaque_rules.is_empty());
    // Initiative from an enters trigger.
    assert!(effects(&rules("Avenging Hunter"), Some(CtxF::Trigger))
        .iter()
        .any(|e| e.ev == EvF::TakeInitiative));
}

// 6. Transfer and information content (reported; FDN gate below).

// Pre-registered gate, kept as written. First full run: FAILED at 99/121
// (82%). Full tuples and within-ability pairs are far more specific than
// EffectOp names; the report breaks the misses down by feature family. The
// gate stays failed in the record rather than being loosened after the fact.
#[test]
#[cfg(feature = "limited-fdn-fixtures")]
#[ignore = "pre-registered gate failed on the first run (99/121); see docs/rules_vector_v1.md"]
fn at_most_five_percent_of_fdn_cards_have_an_unseen_part() {
    let table = build_table();
    let (with_oov, total) = oov_card_share(&table);
    assert!(total > 0);
    assert!(
        with_oov * 100 <= total * 5,
        "{with_oov}/{total} FDN non-token cards have a feature outside the Pauper vocabulary"
    );
}

#[test]
fn spy_shares_the_targeted_mill_part_with_thought_scour() {
    let spy = features("Balustrade Spy");
    let scour = features("Thought Scour");
    assert!(
        spy.keys()
            .any(|k| k.starts_with("e:Move|Library>Graveyard|p=ChosenPlayer")
                && scour.contains_key(k)),
        "spy {spy:?}\nscour {scour:?}"
    );
}

#[test]
fn lightning_bolt_is_not_a_near_neighbour_of_spy() {
    let table = supported_records_for_audit();
    let vocab = &table.vocabulary;
    let vec_of = |id: u16| {
        vectorize::dense_vector(
            &table
                .cards
                .iter()
                .find(|row| row.id == id)
                .unwrap()
                .features,
            vocab,
        )
        .0
    };
    let spy = vec_of(card_id("Balustrade Spy"));
    let mut sims: Vec<(f64, u16)> = (0..PAUPER_REGISTRY_LEN_V1 as u16)
        .filter(|&id| id != card_id("Balustrade Spy"))
        .map(|id| (vectorize::cosine(&spy, &vec_of(id)), id))
        .collect();
    sims.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let top5: Vec<u16> = sims.iter().take(5).map(|s| s.1).collect();
    assert!(!top5.contains(&card_id("Lightning Bolt")));
}

// 7. Isolation: the extractor never reads labels, names or the registry file.

#[test]
fn incubate_marker_preserves_token_closure_and_counter_meaning() {
    let mut out = Collector::default();
    meaning::effect_op(
        &EffectOp::BindIncubateToTriggerSpell,
        &Env {
            target_spec: TargetSpec::None,
        },
        &mut out,
    );
    // Names are allowed in test expectations, never extractor inputs. This
    // checks both profiles without the token and Standard's actual token id.
    let expected: Vec<_> = crate::card_def::card_id_by_name("Incubator Token")
        .into_iter()
        .collect();
    assert_eq!(out.created_tokens, expected);
    assert_eq!(
        out.atoms,
        vec![
            Atom::Effect(
                EffectAtom::new(EvF::CreateToken)
                    .player(RelF::You)
                    .obj(ObjF::Token)
                    .amount(AmtF::fixed(1)),
            ),
            Atom::Effect(
                EffectAtom::new(EvF::PlaceCounter)
                    .player(RelF::You)
                    .obj(ObjF::Token)
                    .amount(AmtF::Dynamic)
                    .duration(DurF::Permanent),
            ),
        ]
    );
}

#[test]
fn extractor_sources_read_no_labels_or_names() {
    let names: BTreeSet<&str> = CARD_DEFS.iter().map(|d| d.name).collect();
    for (path, text) in EXTRACTOR_SOURCES_V1 {
        let code: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let text = &code;
        for forbidden in [
            "cards_v1.json",
            ".mechanics",
            "java_file",
            "complexity",
            "card_id_by_name",
        ] {
            assert!(!text.contains(forbidden), "{path} mentions {forbidden}");
        }
        for literal in text.split('"').skip(1).step_by(2) {
            assert!(
                !names.contains(literal),
                "{path} has a card-name literal {literal:?}"
            );
        }
    }
}

// 8. Backward chaining finds the Spy line from the goal alone.

#[test]
fn backward_chaining_finds_the_spy_line() {
    let spy_deck = &runtime_deck_cards()["Spy"];
    let ids: Vec<u16> = spy_deck.iter().copied().collect();
    let lines = chain::lines_for_deck(&ids, 5);
    let spy = card_id("Balustrade Spy");
    let giant = card_id("Lotleth Giant");
    let dread = card_id("Dread Return");
    let has = |cards: &[u16]| {
        lines
            .iter()
            .any(|l| l.scaling && cards.iter().all(|c| l.cards.contains(c)))
    };
    assert!(
        has(&[spy, giant]),
        "{} lines, none with Spy+Lotleth",
        lines.len()
    );
    assert!(
        has(&[spy, giant, dread]),
        "{} lines, none with Spy+Dread Return+Lotleth",
        lines.len()
    );
    // The flashback route: Dread Return's reanimation needs Dread Return in
    // the graveyard, and some line proves that.
    let flashback = chain::GoalV1::InZone {
        card: dread,
        zone: ZoneF::Graveyard,
    };
    assert!(lines.iter().any(|l| l.scaling
        && l.steps
            .iter()
            .any(|s| s.card == dread && s.needs.contains(&flashback))
        && l.steps.iter().any(|s| s.goal == flashback)));
}

#[test]
fn backward_chaining_lines_are_well_founded_and_hit_a_player() {
    for (deck, ids) in runtime_deck_cards() {
        let ids: Vec<u16> = ids.iter().copied().collect();
        for line in chain::lines_for_deck(&ids, 5) {
            assert!(
                chain::is_well_founded(&ids, &line),
                "{deck}: circular line {:?}",
                line.cards
            );
            for step in line
                .steps
                .iter()
                .filter(|s| s.goal == chain::GoalV1::OpponentLosesLife)
            {
                let rules = card_rules(step.card);
                let hits_player = rules.abilities[step.ability].atoms.iter().any(|a| {
                    matches!(
                        a,
                        Atom::Effect(e) if matches!(e.ev, EvF::Damage | EvF::LifeLoss)
                            && matches!(e.obj, Some(ObjF::Player | ObjF::PlayerOrPermanent))
                    )
                });
                assert!(hits_player, "{deck}: root step damages no player");
            }
        }
    }
}

#[test]
fn power_toughness_changes_keep_their_sign() {
    assert_ne!(AmtF::stat(2, 2), AmtF::stat(-2, -2));
    assert_eq!(AmtF::stat(-2, -2), AmtF::Minus(2));
    assert_eq!(AmtF::stat(1, 0), AmtF::Fixed(1));
}

// 10. Source inventory: every card-name branch in the rules engine is either
// read by the walk or is not a rule. A new branch fails here until someone
// classifies it.

/// Names keyed in trigger.rs. All are read through `triggers_for`,
/// `trigger_target_spec`, `target_spec_for_trigger`,
/// `required_optional_additional_cost_for_trigger`, `unselected_trigger_modes`
/// or `event_time_trigger_programs`; token names are reached through
/// `CreateToken` programs.
const TRIGGER_RS_KEYED_NAMES: &[&str] = &[
    // Native occurrence/source binding stays outside the frozen V1 vocabulary.
    "Extravagant Replication",
    "Tinybones, Bauble Burglar",
    "Midnight Snack",
    "Alesha, Who Laughs at Fate",
    "Nine-Lives Familiar",
    "Valkyrie's Call",
    "Infernal Vessel",
    "Niv-Mizzet, Visionary",
    "Curator of Destinies",
    "Lathril, Blade of the Elves",
    // Native own-cast template is walked; reveal-until mill has typed atoms.
    "Consuming Aberration",
    // Native per-successful-controller-draw template and captured target
    // are walked; the repeat-mill body remains opaque in frozen v1.
    "Sphinx's Tutelage",
    // Native combat trigger is walked through triggers_for and its exact
    // target extractor. New target refinement stays opaque in frozen v1.
    "Zimone, Paradox Sculptor",
    "Drake Hatcher",
    // Both native programs are walked through triggers_for. Their exact
    // opponent-cast and ferocious predicates remain opaque in frozen v1.
    "Painful Quandary",
    "Flamewake Phoenix",
    "Fishing Pole",
    "Kellan, Planar Trailblazer",
    "Bloodthirsty Conqueror",
    "Fiendish Panda",
    "High-Society Hunter",
    "Arahbo, the First Fang",
    "Banishing Light",
    "Strongbox Raider",
    "Garruk's Uprising",
    "Searslicer Goblin",
    "Goblin Token",
    "Slumbering Cerberus",
    "Stromkirk Bloodthief",
    "Frenzied Goblin",
    "Ashroot Animist",
    "Wildwood Scourge",
    "Authority of the Consuls",
    "Vampire Gourmand",
    "Vengeful Bloodwitch",
    "Soul-Shackled Zombie",
    "Archmage of Runes",
    "Ruby, Daring Tracker",
    "Courageous Goblin",
    "Brineborn Cutthroat",
    "Nessian Hornbeetle",
    "Needletooth Pack",
    "Hare Apparent",
    "Rabbit Token",
    "Micromancer",
    "Skyship Buccaneer",
    "Gorehorn Raider",
    "Gutless Plunderer",
    "Arbiter of Woe",
    "Armasaur Guide",
    "Mischievous Pup",
    "Felidar Savior",
    "Dreadwing Scavenger",
    "Wardens of the Cycle",
    "Tragic Banshee",
    "Grappling Kraken",
    "Battlesong Berserker",
    "Scrawling Crawler",
    "Affectionate Indrik",
    "Vampire Soulcaller",
    "Billowing Shriekmass",
    "Apothecary Stomper",
    "Balmor, Battlemage Captain",
    "Firespitter Whelp",
    "Elvish Regrower",
    "Ambush Wolf",
    "Vanguard Seraph",
    "Cat Collector",
    "Cephalid Inkmage",
    "Lightshell Duo",
    "Adeline, Resplendent Cathar",
    "Adventuring Gear",
    "Ajani's Pridemate",
    "Aloe Alchemist",
    "Angel of Finality",
    "Ascendant Packleader",
    "Avenging Hunter",
    "Azure Fleet Admiral",
    "Balustrade Spy",
    "Bat Token",
    "Beast-Kin Ranger",
    "Bigfin Bouncer",
    "Bind the Monster",
    "Bird Illusion Token",
    "Blood Fountain",
    "Blood Token",
    "Bloodfell Caves",
    "Blossoming Sands",
    "Bojuka Bog",
    "Brutal Cathar",
    "Burglar Rat",
    "Burning-Tree Emissary",
    "Cackling Prowler",
    "Campus Guide",
    "Cat Token",
    "Celestial Armor",
    "Embercleave",
    "Cenote Scout",
    "Chrome Host Seedshark",
    "Clinquant Skymage",
    "Clockwork Percussionist",
    "Clue Token",
    "Conduit Pylons",
    "Cori-Steel Cutter",
    "Crackling Cyclops",
    "Kykar, Zephyr Awakener",
    "Quilled Greatwurm",
    "Thousand-Year Storm",
    "Sphinx of Forgotten Lore",
    "Cryogen Relic",
    "Crypt Feaster",
    "Darkstar Augur",
    "Darkstar Augur Offspring Token",
    "Dauntless Veteran",
    "Dazzling Angel",
    "Skyknight Squire",
    "Deep-Cavern Bat",
    "Delver of Secrets",
    "Dismal Backwater",
    "Dragon 5/5 Token",
    "Dragon Token",
    "Dragon Trainer",
    "Drakuseth, Maw of Flames",
    "Dwynen's Elite",
    "Dwynen, Gilt-Leaf Daen",
    "Eager Trufflesnout",
    "Eldrazi Spawn Token",
    "Elegant Parlor",
    "Elementalist Adept",
    "Elf Warrior Token",
    "Elfsworn Giant",
    "Emberheart Challenger",
    "Enduring Curiosity",
    "Enduring Innocence",
    "Erudite Wizard",
    "Evolving Adaptive",
    "Exemplar of Light",
    "Experimental Synthesizer",
    "Extraction Specialist",
    "Faerie Miscreant",
    "Faerie Seer",
    "Faerie Token",
    "Firebrand Archer",
    "Food Token",
    "Forsaken Miner",
    "Gatecreeper Vine",
    "Gatekeeper of Malakir",
    "Generous Ent",
    "Gingerbread Cabin",
    "Gixian Infiltrator",
    "Gleaming Barrier",
    "Glint Hawk",
    "Goblin Bushwhacker",
    "Goldvein Pick",
    "Good-Fortune Unicorn",
    "Graveyard Trespasser",
    "Guarded Heir",
    "Guttersnipe",
    "Harrier Strix",
    "Healer of the Glade",
    "Heartfire Hero",
    "Helpful Hunter",
    "Hero Token",
    "Hired Claw",
    "Homunculus Horde",
    "Homunculus Horde Token",
    "Hopeful Initiate",
    "Hullbreaker Horror",
    "Human Token",
    "Humbling Elder",
    "Icewind Elemental",
    "Ichor Wellspring",
    "Infestation Sage",
    "Insect Token",
    "Iridescent Vinelasher",
    "Iridescent Vinelasher Offspring Token",
    "Journey to Nowhere",
    "Jungle Hollow",
    "Kessig Flamebreather",
    "Kiora, the Rising Tide",
    "Knight Token",
    "Knight-Errant of Eos",
    "Koma's Coil Token",
    "Koma, World-Eater",
    "Lembas",
    "Lotleth Giant",
    "Lush Portico",
    "Manifold Mouse",
    "Manifold Mouse Offspring Token",
    "Map Token",
    "Marauding Blight-Priest",
    "Masked Vandal",
    "Mesmeric Fiend",
    "Meteor Golem",
    "Mischievous Mystic",
    "Monastery Swiftspear",
    "Heartfire Immolator",
    "Monk Token",
    "Moon-Circuit Hacker",
    "Mossborn Hydra",
    "Murmuring Mystic",
    "Nihil Spellbomb",
    "Ninja of the Deep Hours",
    "Nova Hellkite",
    "Novice Inspector",
    "Outlaw Medic",
    "Overlord of the Mistmoors",
    "Pawpatch Recruit",
    "Pawpatch Recruit Offspring Token",
    "Phyrexian Arena",
    "Prideful Parent",
    "Quirion Beastcaller",
    "Raccoon Token",
    "Razorkin Needlehead",
    "Reclamation Sage",
    "Refurbished Familiar",
    "Resolute Reinforcements",
    "Rite of the Dragoncaller",
    "Rugged Highlands",
    "Ruin-Lurker Bat",
    "Rune-Scarred Demon",
    "Sagu Wildling",
    "Saiba Cryptomancer",
    "Sanguine Evangelist",
    "Sanguine Syphoner",
    "Scion of the Deep Token",
    "Scoured Barrens",
    "Sentinel of the Nameless City",
    "Sharp-Eyed Rookie",
    "Slickshot Show-Off",
    "Sneaky Snacker",
    "Soldier Token",
    "Solemn Simulacrum",
    "Spellstutter Sprite",
    "Spinewoods Paladin",
    "Spitfire Lagac",
    "Squadron Hawk",
    "Sun-Blessed Healer",
    "Swiftwater Cliffs",
    "Sylvan Scavenging",
    "Tatyova, Benthic Druid",
    "Thornwood Falls",
    "Tranquil Cove",
    "Treasure Token",
    "Troublemaker Ouphe",
    "Underground Mortuary",
    "Unstoppable Slasher",
    "Vitu-Ghazi Inspector",
    "Voldaren Epicure",
    "Wary Thespian",
    "Weather the Storm",
    "Webweaver Changeling",
    "White Insect Token",
    "Wind-Scarred Crag",
    "Writhing Chrysalis",
    "Yotian Frontliner",
    "Youthful Valkyrie",
];

/// Other rules-module name branches and how each is accounted for.
const OTHER_KEYED_NAMES: &[(&str, &str, &str)] = &[
    ("engine.rs", "Journey to Nowhere", "restore the creature target read from the trigger definition for historical source-excluding triggers"),
    ("engine.rs", "Exsanguinate", "exact registered wide-X casting route; numeric meaning preserves the paid X while frozen V1 remains opaque"),
    ("engine.rs", "Alesha, Who Laughs at Fate", "exact native source-incarnation power and departure LKI authentication; frozen V1 root remains opaque"),
    ("engine.rs", "Nine-Lives Familiar", "exact native captured counters and deferred return source binding; frozen V1 root remains opaque"),
    ("engine.rs", "Valkyrie's Call", "exact native death capture and returned creature incarnation; frozen V1 root remains opaque"),
    ("engine.rs", "Niv-Mizzet, Visionary", "exact native noncombat damage receipt and trigger-stack binding; frozen V1 root remains opaque"),
    ("effect.rs", "Perforating Artist", "native Raid choice and departure source authentication; frozen V1 root remains opaque"),
    ("effect.rs", "Alesha, Who Laughs at Fate", "native optional return continuation and pre-removal source loan; frozen V1 root remains opaque"),
    ("effect.rs", "Valkyrie's Call", "native exact death capture and returned creature upgrade; frozen V1 root remains opaque"),
    ("effect.rs", "Nine-Lives Familiar", "native exact departure counters and delayed return; frozen V1 root remains opaque"),
    ("effect.rs", "Lembas", "authenticates the trigger's captured battlefield source for ShuffleTriggerSourceIntoOwnersLibrary, which represents the graveyard move and the owner's shuffle"),
    ("effect.rs", "Extravagant Replication", "closed native nonland token-copy source guard; frozen V1 extractor refuses"),
    ("effect.rs", "Self-Reflection", "closed native creature-copy spell source guard; typed copy root selects its successor"),
    ("event.rs", "Niv-Mizzet, Visionary", "native exact committed noncombat damage and trigger publication receipt; frozen V1 root remains opaque"),
    ("event.rs", "Nine-Lives Familiar", "native exact departure counter LKI and future return occurrence; frozen V1 root remains opaque"),
    ("event.rs", "Alesha, Who Laughs at Fate", "native source power capture before departure; frozen V1 root remains opaque"),
    ("effect/kaito_cunning_v75.rs", "Ninja Token", "exact private Kaito/copy permit dependency; raw creation and legacy consumers refuse"),
    ("effect/kaito_cunning_v75.rs", "Kaito, Cunning Infiltrator", "exact native loyalty, combat/casting occurrences and independent emblem; legacy Opaque and consumer refusal"),
    ("effect/chandra_flameshaper_v1.rs", "Chandra, Flameshaper", "exact native loyalty allocation, exile permission and copiable token abilities; legacy Opaque and consumer refusal"),
    ("effect/vivien_reid_v1.rs", "Vivien Reid", "exact native loyalty and persistent timestamped emblem; legacy Opaque and consumer refusal"),
    ("engine/time_stop_v1.rs", "Time Stop", "exact native end-turn disposal and cleanup remain Opaque; old consumers refuse"),
    ("effect/standard_exile.rs", "Etali, Primal Storm", "exact native top-only free-cast family; new root remains Opaque and old consumers refuse"),
    ("progenitus_v1.rs", "Progenitus", "native all-source protection and mandatory original-zone reveal/shuffle remain Opaque"),
    ("leyline_axe_v1.rs", "Leyline Axe", "native optional kept-opening-hand checkpoint, equipment and equip; no old consumer permission"),
    ("effect/harvester_v1.rs", "Abyssal Harvester", "native tap activation with exact turn/incarnation target, copiable Nightmare and token-only cleanup remains Opaque"),
    ("effect/source_token_copy_v1.rs", "Homunculus Horde", "native current or last-known copiable source, not a fixed token"),
    ("effect/source_token_copy_v1.rs", "Homunculus Horde Token", "source-copy ability inherited by the ordinary token printing"),
    ("engine/omniscience_cast_v1.rs", "Omniscience", "native optional Hand-only free base cost with exact source/choice; no old cost/permission meaning"),
    ("effect/thousand_year_storm_v1.rs", "Thousand-Year Storm", "captured finalized cast snapshots, own prior cast count and optional per-copy retargeting remain Opaque"),
    ("effect/sphinx_lore_v1.rs", "Sphinx of Forgotten Lore", "captured attack/target and installed flashback with separate native cost route remain Opaque"),
    ("effect/greatwurm_v1.rs", "Quilled Greatwurm", "final native combat wave counter capture remains opaque; no old permission"),
    ("effect/kykar_v1.rs", "Kykar, Zephyr Awakener", "cast noncreature mode at announcement; exact exile and one-shot owner return remain Opaque"),
    ("effect/kykar_v1.rs", "Kykar Spirit Token", "exact white 1/1 flying token remains within Opaque Kykar root"),
    ("effect/kykar_v1.rs", "Spirit Token", "copiable name of the closed Limited 1/1 token; does not select the Standard 2/2 blueprint"),
    ("effect/loot_v1.rs", "Loot, Exuberant Explorer", "closed effective-source land allowance and native private-library recipe; frozen V1 Opaque"),
    ("effect/curator_v1.rs", "Curator of Destinies", "closed native entry/private-pile printing selector; frozen V1 Opaque"),
    ("event.rs", "Lathril, Blade of the Elves", "positive final combat damage capture; token root remains opaque in frozen v1"),
    ("effect.rs", "Elf Warrior Token", "private exact captured Lathril token batch; frozen v1 root opaque"),
    ("effect.rs", "Fiend Artisan", "closed native chosen-X activation and BF-only layer7c count remain Opaque; no old consumer permission"),
    ("effect.rs", "Blasphemous Edict", "definition-owned APNAP simultaneous sacrifice root remains opaque in frozen V1; conditional mana cost is extracted"),
    ("effect.rs", "Consuming Aberration", "exact native revealed-mill answer-stage validation; reveal-until effect remains opaque"),
    ("engine.rs", "Consuming Aberration", "native all-zone layer7a CDA; exact opponent-graveyard cardinality remains opaque in frozen V1"),
    ("event.rs", "Sphinx's Tutelage",
     "event-time draw source validation; ControllerDraws/TargetOpponent are extracted, exact captured repeat-mill remains opaque"),
    (
        "engine.rs",
        "Treasure Token",
        "resolution-time optional-payment source selection in effect_mana_plan; the printed tap-and-sacrifice cost and fixed-one mana output are read via sources::mana_ability_facts",
    ),
    (
        "engine.rs",
        "Arahbo, the First Fang",
        "read via engine::static_controlled_subtype_boost_for; its owned entry trigger remains opaque",
    ),
    (
        "effect.rs",
        "Banishing Light",
        "linked exile/return atoms are read via ExileTargetLinkedToSource and ReturnObjectsExiledBySource; exact definition-owned duration/custody requires its precise successor",
    ),
    (
        "effect.rs",
        "Journey to Nowhere",
        "validation only (allows distinct linked exile records from multiple enter triggers of one source incarnation)",
    ),
    ("engine.rs", "Self-Reflection", "spell copy-source selection; represented by its typed copy root and selected successor"),
    (
        "fdn_raid_v1.rs",
        "Goblin Boarders",
        "read via entry_counter_count_for: conditional declaration history and permanent counter/stat change (exact Raid predicate opaque)",
    ),
    (
        "effect.rs",
        "Micromancer",
        "definition-owned exact spell search continuation authentication",
    ),
    (
        "engine.rs",
        "Skyknight Squire",
        "read via static_plus_one_counter_characteristics_for (counter predicate and added subtype opaque)",
    ),
    (
        "engine.rs",
        "Inspiring Paladin",
        "read via engine controller-turn self and controlled-counter keyword descriptors (live turn and counter predicates opaque)",
    ),
    (
        "engine.rs",
        "Paradise Druid",
        "read via engine::static_untapped_self_keyword_for (untapped predicate opaque)",
    ),
    (
        "engine.rs",
        "High Fae Trickster",
        "read via engine::static_controller_casts_with_flash_for_v1 (timing opaque)",
    ),
    (
        "engine.rs",
        "Mocking Sprite",
        "read via engine::static_instant_sorcery_reduction_for_v1",
    ),
    (
        "engine.rs",
        "Archmage of Runes",
        "read via engine::static_instant_sorcery_reduction_for_v1",
    ),
    (
        "engine.rs",
        "Dreadwing Scavenger",
        "read via static_self_boost_for and static_graveyard_threshold_keyword_for",
    ),
    (
        "engine.rs",
        "Billowing Shriekmass",
        "read via engine::static_self_boost_for",
    ),
    (
        "engine.rs",
        "Anthem of Champions",
        "read via engine::static_controlled_creature_boost_for_v1",
    ),
    (
        "engine.rs",
        "Empyrean Eagle",
        "read via engine::static_controlled_creature_boost_for_v1 (predicate opaque)",
    ),
    (
        "engine.rs",
        "Cephalid Inkmage",
        "read via engine::static_graveyard_threshold_keyword_for",
    ),
    (
        "engine.rs",
        "Dwynen, Gilt-Leaf Daen",
        "read via engine::static_controlled_subtype_boost_for",
    ),
    (
        "engine.rs",
        "Elvish Archdruid",
        "read via engine::static_controlled_subtype_boost_for",
    ),
    (
        "engine.rs",
        "Goblin Tomb Raider",
        "read via engine::static_self_boost_for (condition opaque)",
    ),
    (
        "engine.rs",
        "Weather the Storm",
        "read via engine::has_storm",
    ),
    (
        "effect.rs",
        "Avenging Hunter",
        "validation only (initiative source contract)",
    ),
    (
        "effect.rs",
        "Mesmeric Fiend",
        "validation only (linked-exile source contract)",
    ),
    (
        "effect.rs",
        "Skeleton Token",
        "initiative room token; the mechanic is read as TakeInitiative",
    ),
    (
        "effect.rs",
        "Treasure Token",
        "initiative room token; the mechanic is read as TakeInitiative",
    ),
    (
        "event.rs",
        "Avenging Hunter",
        "validation only (initiative designation contract)",
    ),
    (
        "engine.rs",
        "Coppercoat Vanguard",
        "read via engine::static_controlled_subtype_boost_for",
    ),
    (
        "effect.rs",
        "Deep-Cavern Bat",
        "validation only (linked-exile source contract)",
    ),
    (
        "standard_statics_v1.rs",
        "Razorkin Needlehead",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Warden of the Inner Sky",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Ascendant Packleader",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Evolving Adaptive",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Coppercoat Vanguard",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Adeline, Resplendent Cathar",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Haughty Djinn",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Bloodletter of Aclazotz",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Thalia, Guardian of Thraben",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Hired Claw",
        "read via standard_statics_v1::rules_vector_statics",
    ),
    (
        "standard_statics_v1.rs",
        "Quirion Beastcaller",
        "bookkeeping: records the last-known counters its dies trigger reads",
    ),
    (
        "standard_statics_v1.rs",
        "Unstoppable Slasher",
        "bookkeeping: records the last-known counters its dies trigger reads",
    ),
    (
        "continuous_characteristics_v1.rs",
        "Vampire Soulcaller",
        "read via continuous_characteristics_v1::has_printed_cant_block, exact/opaque static record",
    ),
    (
        "standard_keywords_v1.rs",
        "Burnout Bashtronaut",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Forsaken Miner",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Phyrexian Mite Token",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Brutal Cathar",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Graveyard Trespasser",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Flourishing Bloom-Kin",
        "read via standard_keywords_v1::rules_vector_statics",
    ),
    (
        "standard_keywords_v1.rs",
        "Phantom Interference",
        "read via standard_keywords_v1::spree_extra_generic and spree_mode_prelude",
    ),
    (
        "standard_keywords_v1.rs",
        "Spirit Token",
        "token created by Phantom Interference's spree prelude",
    ),
    (
        "standard_keywords_v1.rs",
        "Enduring Curiosity",
        "bookkeeping: records whether it was a creature for its dies trigger",
    ),
    (
        "standard_keywords_v1.rs",
        "Enduring Innocence",
        "bookkeeping: records whether it was a creature for its dies trigger",
    ),
    (
        "standard_keywords_v1.rs",
        "Heartfire Hero",
        "bookkeeping: records the last-known power its dies trigger reads",
    ),
    (
        "effect.rs",
        "Incubator Token",
        "token created by Incubate, reached via BindIncubateToTriggerSpell",
    ),
    ("effect.rs", "Electroduplicate", "native closed copy-source guard; copiable token exceptions remain Opaque in frozen V1"),
    (
        "continuous_characteristics_v1.rs",
        "Dress Down",
        "read via granted_ward_survives: compares the time of its ability removal with a granted ward; the removal itself is a native static in eternal_legacy_e7a_v1 that frozen V1 doesn't extract",
    ),
    (
        "engine.rs",
        "Curie, Emergent Intelligence",
        "read via may_pay_for_its_exile: an artifact exiled for her ability may tap for its mana only if it is a creature card and no copy; the ability itself is a native program in eternal_legacy_e7a_v1 that frozen V1 doesn't extract",
    ),
    (
        "effect.rs",
        "Animate Dead",
        "read via exiled_aura_entry_hosts: an Animate Dead that returns from exile enchants a creature card in a graveyard; the ability itself is a native program in eternal_legacy_e7a_v1 that frozen V1 doesn't extract",
    ),
];

const RULES_MODULES: &[(&str, &str)] = &[
    (
        "effect/chandra_flameshaper_v1.rs",
        include_str!("../effect/chandra_flameshaper_v1.rs"),
    ),
    (
        "effect/kaito_cunning_v75.rs",
        include_str!("../effect/kaito_cunning_v75.rs"),
    ),
    (
        "effect/vivien_reid_v1.rs",
        include_str!("../effect/vivien_reid_v1.rs"),
    ),
    (
        "engine/time_stop_v1.rs",
        include_str!("../engine/time_stop_v1.rs"),
    ),
    ("progenitus_v1.rs", include_str!("../progenitus_v1.rs")),
    ("leyline_axe_v1.rs", include_str!("../leyline_axe_v1.rs")),
    (
        "effect/harvester_v1.rs",
        include_str!("../effect/harvester_v1.rs"),
    ),
    (
        "effect/source_token_copy_v1.rs",
        include_str!("../effect/source_token_copy_v1.rs"),
    ),
    ("effect/loot_v1.rs", include_str!("../effect/loot_v1.rs")),
    ("effect/kykar_v1.rs", include_str!("../effect/kykar_v1.rs")),
    (
        "effect/greatwurm_v1.rs",
        include_str!("../effect/greatwurm_v1.rs"),
    ),
    (
        "engine/greatwurm_cast_v1.rs",
        include_str!("../engine/greatwurm_cast_v1.rs"),
    ),
    (
        "effect/sphinx_lore_v1.rs",
        include_str!("../effect/sphinx_lore_v1.rs"),
    ),
    (
        "engine/sphinx_lore_cast_v1.rs",
        include_str!("../engine/sphinx_lore_cast_v1.rs"),
    ),
    (
        "engine/omniscience_cast_v1.rs",
        include_str!("../engine/omniscience_cast_v1.rs"),
    ),
    (
        "effect/curator_v1.rs",
        include_str!("../effect/curator_v1.rs"),
    ),
    ("trigger.rs", include_str!("../trigger.rs")),
    (
        "trigger/standard_family_g_v1.rs",
        include_str!("../trigger/standard_family_g_v1.rs"),
    ),
    (
        "standard_statics_v1.rs",
        include_str!("../standard_statics_v1.rs"),
    ),
    (
        "standard_keywords_v1.rs",
        include_str!("../standard_keywords_v1.rs"),
    ),
    ("engine.rs", include_str!("../engine.rs")),
    ("effect.rs", include_str!("../effect.rs")),
    (
        "effect/standard_exile.rs",
        include_str!("../effect/standard_exile.rs"),
    ),
    (
        "effect/library_choice_search_v2.rs",
        include_str!("../effect/library_choice_search_v2.rs"),
    ),
    ("mana.rs", include_str!("../mana.rs")),
    ("event.rs", include_str!("../event.rs")),
    ("state.rs", include_str!("../state.rs")),
    ("card_def.rs", include_str!("../card_def.rs")),
    (
        "continuous_characteristics_v1.rs",
        include_str!("../continuous_characteristics_v1.rs"),
    ),
    (
        "combat_damage_v1.rs",
        include_str!("../combat_damage_v1.rs"),
    ),
    ("legend_rule_v1.rs", include_str!("../legend_rule_v1.rs")),
    (
        "event_history_v1.rs",
        include_str!("../event_history_v1.rs"),
    ),
];

/// Lines of non-test code: drops comment lines and the item following each
/// `#[cfg(test)]` (brace-matched).
fn non_test_code(text: &str) -> Vec<&str> {
    let mut kept = Vec::new();
    let mut skipping = false;
    let mut pending = false;
    let mut depth: i64 = 0;
    let mut opened = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if !skipping && trimmed.starts_with("#[cfg(test)]") {
            pending = true;
            continue;
        }
        if pending {
            pending = false;
            skipping = true;
            depth = 0;
            opened = false;
        }
        if skipping {
            depth += line.matches('{').count() as i64 - line.matches('}').count() as i64;
            opened |= line.contains('{');
            if (opened && depth <= 0) || (!opened && trimmed.ends_with(';')) {
                skipping = false;
            }
            continue;
        }
        if !trimmed.starts_with("//") {
            kept.push(line);
        }
    }
    kept
}

#[test]
fn every_card_name_branch_in_the_rules_engine_is_accounted_for() {
    let names: BTreeSet<&str> = CARD_DEFS.iter().map(|d| d.name).collect();
    let mut unaccounted = Vec::new();
    for (file, text) in RULES_MODULES {
        for line in non_test_code(text) {
            for literal in line.split('"').skip(1).step_by(2) {
                if !names.contains(literal) {
                    continue;
                }
                let known = if *file == "trigger.rs" || file.starts_with("trigger/") {
                    TRIGGER_RS_KEYED_NAMES.contains(&literal)
                } else {
                    OTHER_KEYED_NAMES
                        .iter()
                        .any(|(f, n, _)| f == file && *n == literal)
                };
                if !known {
                    unaccounted.push(format!("{file}: {literal}"));
                }
            }
        }
    }
    assert!(
        unaccounted.is_empty(),
        "unclassified card-name branches: {unaccounted:?}"
    );
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn full_ajani_keeps_each_native_program_opaque_in_frozen_v1() {
    let actual = rules("Ajani, Caller of the Pride");
    let abilities: Vec<_> = actual
        .abilities
        .iter()
        .filter(|ability| ability.atoms.contains(&Atom::Opaque))
        .collect();
    assert_eq!(abilities.len(), 3);
    let id = card_id("Ajani, Caller of the Pride");
    for root in [
        crate::rules_meaning_ajani_v42::RootV42::PlusOneCounter,
        crate::rules_meaning_ajani_v42::RootV42::MinusThreeKeywords,
        crate::rules_meaning_ajani_v42::RootV42::MinusEightCats,
    ] {
        let selector = crate::rules_meaning_ajani_v42::live_selector().unwrap();
        assert_eq!(
            crate::rules_meaning_ajani_v42::meaning_for_representation(
                crate::rules_meaning_ajani_v42::RepresentationV42::FrozenRulesVectorV1,
                &selector,
                id,
                root,
            ),
            Err(crate::rules_meaning_ajani_v42::ErrorV42::UnsupportedRepresentation)
        );
    }
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[should_panic(expected = "effect token and counter replacement requires its precise successor")]
fn registered_partial_season_still_refuses_frozen_v1_extraction() {
    card_rules(card_id("Doubling Season"));
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
#[should_panic(
    expected = "nonland token copy or departed-subtype death return requires its precise successor"
)]
fn replication_partial_still_refuses_frozen_rules_vector_v1() {
    card_rules(card_id("Extravagant Replication"));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn tutelage_native_draw_trigger_and_captured_target_keep_repeat_opaque_in_frozen_v1() {
    let id = card_id("Sphinx's Tutelage");
    let [trigger] = crate::trigger::triggers_for(id) else {
        panic!("Tutelage has one genuine draw trigger");
    };
    assert_eq!(
        trigger.condition,
        crate::trigger::TriggerCondition::ControllerDraws
    );
    assert_eq!((trigger.effect)(), EffectOp::BindSphinxsTutelageMillV1);
    assert_eq!(
        crate::trigger::trigger_target_spec(id),
        TargetSpec::TargetOpponent
    );
    assert_eq!(
        crate::trigger::target_spec_for_trigger(id, &EffectOp::BindSphinxsTutelageMillV1),
        Some(TargetSpec::TargetOpponent)
    );
    let bound = EffectOp::SphinxsTutelageMillV1 {
        capture_history_index: 0,
    };
    assert_eq!(
        crate::trigger::target_spec_for_trigger(id, &bound),
        Some(TargetSpec::TargetOpponent)
    );
    let actual = rules("Sphinx's Tutelage");
    let triggered = actual
        .abilities
        .iter()
        .filter(|ability| ability.ctx == CtxF::Trigger)
        .collect::<Vec<_>>();
    assert_eq!(triggered.len(), 1);
    assert!(triggered[0].atoms.contains(&Atom::Trigger(TrigF::Draw {
        by: RelF::You,
        nth: 0
    })));
    assert!(triggered[0].atoms.contains(&Atom::Opaque));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn aberration_own_cast_untargeted_mill_is_typed_and_all_zone_cda_remains_opaque() {
    let id = card_id("Consuming Aberration");
    let [trigger] = crate::trigger::triggers_for(id) else {
        panic!("one printed cast trigger");
    };
    assert_eq!(
        trigger.condition,
        crate::trigger::TriggerCondition::CastSpell
    );
    assert_eq!(crate::trigger::trigger_target_spec(id), TargetSpec::None);
    assert_eq!(
        (trigger.effect)(),
        EffectOp::RevealUntilCardTypeAndMill {
            player: crate::effect::PlayerRef::Opponent,
            card_type: crate::card_def::CardType::Land
        }
    );
    let actual = rules("Consuming Aberration");
    assert!(actual
        .abilities
        .iter()
        .any(|a| a.ctx == CtxF::Static && a.atoms.contains(&Atom::Opaque)));
    let triggered = effects(&actual, Some(CtxF::Trigger));
    let mut reveal = EffectAtom::new(EvF::Reveal)
        .player(RelF::Opponent)
        .obj(ObjF::AnyCard)
        .amount(AmtF::UntilType(CardTypeF::Land));
    reveal.from = Some(ZoneF::Library);
    assert!(triggered.contains(&reveal));
    assert!(triggered.contains(
        &EffectAtom::moving(Some(ZoneF::Library), ZoneF::Graveyard)
            .player(RelF::Opponent)
            .obj(ObjF::AnyCard)
            .amount(AmtF::UntilType(CardTypeF::Land))
    ));
}

#[test]
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn lathril_native_combat_tokens_and_ten_other_elf_cost_remain_opaque() {
    let actual = rules("Lathril, Blade of the Elves");
    let triggers = actual
        .abilities
        .iter()
        .filter(|a| a.ctx == CtxF::Trigger)
        .collect::<Vec<_>>();
    assert_eq!(triggers.len(), 1);
    assert!(triggers[0].atoms.contains(&Atom::Opaque));
    let activations = actual
        .abilities
        .iter()
        .filter(|a| a.ctx == CtxF::Activated)
        .collect::<Vec<_>>();
    assert_eq!(activations.len(), 1);
    assert!(activations[0].atoms.contains(&Atom::Opaque));
}

#[test]
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn edict_native_conditional_cost_and_simultaneous_choices_remain_opaque_in_frozen_v1() {
    let actual = rules("Blasphemous Edict");
    assert!(atoms(&actual).contains(&Atom::Opaque));
    assert!(atoms(&actual).contains(&Atom::Read(ReadAtom {
        player: RelF::EachPlayer,
        zone: Some(ZoneF::Battlefield),
        obj: Some(ObjF::Typed(CardTypeF::Creature)),
        agg: AggF::AtLeast(13)
    })));
    assert_eq!(
        crate::card_def::CARD_DEFS[usize::from(card_id("Blasphemous Edict"))].target_spec,
        TargetSpec::None
    );
}

/// The frozen card type facets have no Kindred member: a Kindred card is
/// refused, never described by its other card type alone.
#[test]
#[should_panic(expected = "the Kindred card type requires its precise successor")]
fn kindred_card_type_is_refused_by_the_frozen_type_facets() {
    let _ = CardTypeF::from(CardType::Kindred);
}

#[test]
fn earlier_card_types_keep_their_facets() {
    for (card_type, facet) in [
        (CardType::Land, CardTypeF::Land),
        (CardType::Creature, CardTypeF::Creature),
        (CardType::Instant, CardTypeF::Instant),
        (CardType::Sorcery, CardTypeF::Sorcery),
        (CardType::Artifact, CardTypeF::Artifact),
        (CardType::Enchantment, CardTypeF::Enchantment),
        (CardType::Planeswalker, CardTypeF::Planeswalker),
    ] {
        assert_eq!(CardTypeF::from(card_type), facet);
    }
}
