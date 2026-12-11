//! Spell programs for the December Standard sample.
use super::Special;

macro_rules! target {
    ($kind:ident) => {
        concat!(
            "TargetSpec::StandardV1(crate::standard_cards_v1::StandardTargetV1::",
            "PopularW06V1(crate::popular_w06_v1::TargetsV1::",
            stringify!($kind),
            "))"
        )
    };
}

pub(super) fn special_for(name: &str) -> Option<Special> {
    let (target_spec, program) = match name {
        "Day of Judgment" => ("TargetSpec::None", "crate::popular_w06_v1::day_of_judgment"),
        "Lightning Helix" => (
            "TargetSpec::AnyTarget",
            "crate::popular_w06_v1::lightning_helix",
        ),
        "Inevitable Defeat" => (
            "TargetSpec::NonlandPermanent",
            "crate::popular_w06_v1::inevitable_defeat",
        ),
        "Consult the Star Charts" => (
            "TargetSpec::None",
            "crate::popular_w06_v1::consult_the_star_charts",
        ),
        "Fire Magic" => ("TargetSpec::None", "crate::popular_w06_v1::fire"),
        "Flashfreeze" => (
            target!(RedOrGreenSpell),
            "crate::popular_w06_v1::counter_spell",
        ),
        "Disdainful Stroke" => (
            target!(SpellManaValueAtLeastFour),
            "crate::popular_w06_v1::counter_spell",
        ),
        "Jeskai Revelation" => (
            target!(SpellOrPermanentThenAny),
            "crate::popular_w06_v1::jeskai_revelation",
        ),
        "Together as One" => (
            target!(PlayerThenAny),
            "crate::popular_w06_v1::together_as_one",
        ),
        "Settle the Wreckage" => (
            "TargetSpec::AnyPlayer",
            "crate::popular_w06_v1::settle_the_wreckage",
        ),
        "Three Steps Ahead" => (
            "TargetSpec::AnySpellOnStack",
            "crate::popular_w06_v1::counter_spell",
        ),
        "Jace's Machinations" => (
            "TargetSpec::None",
            "crate::popular_w06_v1::jaces_machinations",
        ),
        "Countersculpt" => (
            "TargetSpec::AnySpellOnStack",
            "crate::popular_w06_v1::countersculpt",
        ),
        _ => return None,
    };
    Some(Special::StandardProgram {
        target_spec,
        program,
    })
}

pub(super) fn trigger_recipe_for(name: &str) -> &'static str {
    match name {
        "Day of Judgment" => "spell:destroy_all_creatures",
        "Lightning Helix" => "spell:damage_3_any_target:gain_3",
        "Inevitable Defeat" => "spell:inevitable_defeat",
        "Consult the Star Charts" => "spell:consult_the_star_charts",
        "Fire Magic" => "spell:tiered_0_2_5:damage_each_creature_1_2_3",
        "Flashfreeze" => "spell:counter_RedOrGreenSpell",
        "Disdainful Stroke" => "spell:counter_SpellManaValueAtLeastFour",
        "Jeskai Revelation" => "spell:jeskai_revelation",
        "Together as One" => "spell:together_as_one",
        "Settle the Wreckage" => "spell:settle_the_wreckage",
        "Three Steps Ahead" => "spell:spree_counter_1u_copy_3_loot_2",
        "Jace's Machinations" => "spell:jaces_machinations",
        "Countersculpt" => "spell:behold_jace_or_pay_1:counter_spell:empower_jace_1",
        _ => "",
    }
}

pub(super) fn kicker_cost_for(name: &str) -> Option<&'static str> {
    (name == "Consult the Star Charts").then_some("{1}{U}")
}
macro_rules! copy_spec {
    () => {
        "TargetSpec::StandardV1(crate::standard_cards_v1::StandardTargetV1::ControlledArtifactOrCreatureV1)"
    };
}
pub(super) fn mode2_for(name: &str) -> &'static str {
    match name {
        "Countersculpt" => concat!(
            "Some(ModeDef { target_spec: TargetSpec::AnySpellOnStack, ",
            "effect: crate::popular_w06_v1::countersculpt })"
        ),
        "Fire Magic" => {
            "Some(ModeDef {target_spec: TargetSpec::None, effect: crate::popular_w06_v1::fira})"
        }
        "Three Steps Ahead" => concat!(
            "Some(ModeDef { target_spec: ",
            copy_spec!(),
            ", effect: crate::popular_w06_v1::copy_only })"
        ),
        _ => "None",
    }
}
pub(super) fn mode3_for(name: &str) -> &'static str {
    match name {
        "Three Steps Ahead" => {
            "Some(ModeDef { target_spec: TargetSpec::None, effect: crate::popular_w06_v1::loot })"
        }
        "Fire Magic" => {
            "Some(ModeDef {target_spec: TargetSpec::None, effect: crate::popular_w06_v1::firaga})"
        }
        _ => "None",
    }
}

pub(super) fn additional_modes_for(name: &str) -> &'static str {
    match name {
        "Three Steps Ahead" => concat!(
            "&[ModeDef { target_spec: ",
            target!(SpellThenCopy),
            ", effect: crate::popular_w06_v1::counter_copy },",
            "ModeDef { target_spec: TargetSpec::AnySpellOnStack, ",
            "effect: crate::popular_w06_v1::counter_loot },",
            "ModeDef { target_spec: ",
            copy_spec!(),
            ", effect: crate::popular_w06_v1::copy_loot },",
            "ModeDef { target_spec: ",
            target!(SpellThenCopy),
            ", effect: crate::popular_w06_v1::all_steps }]",
        ),
        _ => "&[]",
    }
}
