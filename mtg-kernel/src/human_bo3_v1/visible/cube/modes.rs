use super::*;
use crate::card_def::{CardDef, CardType};
use crate::effect::{CreatureSacrificeFilter as Sac, EffectOp as Op, PlayerRef};
use crate::{
    eternal_cube_c1b_v1 as black, eternal_cube_c1c_v1 as command, eternal_lurrus_v1 as flame,
};

pub(super) fn spell(def: &CardDef, index: u8, count: u8) -> Option<String> {
    if index >= count {
        return None;
    }
    if count == 2 {
        if let Some(form) = &def.adventure {
            let (name, cost) = if index == 0 {
                (def.object_name, def.cost)
            } else {
                (form.name, form.cost)
            };
            return Some(format!("Cast {name} (base {})", labels::mana(cost)));
        }
        if let Some(form) = &def.bestow {
            return Some(if index == 0 {
                format!("Cast as a creature (base {})", labels::mana(def.cost))
            } else {
                format!("Bestow (base {})", labels::mana(form.cost))
            });
        }
    }
    let op = def.printed_mode_effect(index)?;
    let i = usize::from(index);
    let (expected, words) = match def.name {
        "Suplex" if count == 2 => {
            if i == 0 {
                (
                    crate::eternal_e5a_v1::suplex_damage(),
                    "Deal 3 to a creature, exile it if it dies this turn",
                )
            } else {
                (crate::eternal_e5a_v1::suplex_exile(), "Exile an artifact")
            }
        }
        "Vraska's Final Mercy" if count == 2 => {
            if i == 0 {
                (
                    crate::eternal_e9b_v1::vraskas_final_mercy_destroy(),
                    "Lose 2 life and destroy a creature or planeswalker",
                )
            } else {
                (
                    crate::eternal_e9b_v1::vraskas_final_mercy_empower(),
                    "Lose 2 life and empower Jace 6",
                )
            }
        }
        "Sheoldred's Edict" if count == 3 => {
            let Op::SacrificeCreature {
                player: PlayerRef::Opponent,
                filter,
            } = op
            else {
                return None;
            };
            let object = match filter {
                Sac::Nontoken => "a nontoken creature",
                Sac::Token => "a creature token",
                Sac::PermanentType(CardType::Planeswalker) => "a planeswalker",
                _ => return None,
            };
            return Some(format!("Opponent sacrifices {object}"));
        }
        "Collective Brutality" if count == 7 => {
            let mask = index + 1;
            if op != black::brutality(mask) {
                return None;
            }
            let mut parts = Vec::new();
            if mask & 1 != 0 {
                parts.push("discard an instant or sorcery from opponent's hand".into());
            }
            if mask & 2 != 0 {
                parts.push("-2/-2 to a creature".into());
            }
            if mask & 4 != 0 {
                parts.push("drain 2 life".into());
            }
            if let Some(n) = black::additional_discard_count(def, Some(index))? {
                parts.push(format!("discard {n} to escalate"));
            }
            return Some(parts.join(", "));
        }
        "Mystic Confluence" | "Fiery Confluence" if count == 10 => {
            let modes = crate::eternal_legacy_e5b_v1::CONFLUENCE_MODES[i];
            let (expected, parts) = if def.name == "Mystic Confluence" {
                (
                    crate::eternal_cube_c1a_v1::mystic(modes),
                    [
                        "counter unless {3} is paid",
                        "return a creature to hand",
                        "draw one",
                    ],
                )
            } else {
                (
                    crate::eternal_sideboard_s1m_v1::fiery_confluence(i),
                    [
                        "1 damage to each creature",
                        "2 damage to opponent",
                        "destroy an artifact",
                    ],
                )
            };
            return (op == expected).then(|| modes.map(|m| parts[usize::from(m)]).join(", "));
        }
        "Flame of Anor" if count == 6 => match index {
            0 => (flame::flame_of_anor_draw(), "Player draws two"),
            1 => (flame::flame_of_anor_artifact(), "Destroy an artifact"),
            2 => (flame::flame_of_anor_creature(), "Deal 5 to a creature"),
            3 => (
                flame::flame_of_anor_draw_artifact(),
                "Player draws two and destroy an artifact",
            ),
            4 => (
                flame::flame_of_anor_draw_creature(),
                "Player draws two and deal 5 to a creature",
            ),
            _ => (
                flame::flame_of_anor_artifact_creature(),
                "Destroy an artifact and deal 5 to a creature",
            ),
        },
        "Kolaghan's Command" if count == 6 => match index {
            0 => (
                command::kolaghans_command_return_discard(),
                "Return a creature card to hand and a player discards",
            ),
            1 => (
                command::kolaghans_command_return_destroy(),
                "Return a creature card to hand and destroy an artifact",
            ),
            2 => (
                command::kolaghans_command_return_damage(),
                "Return a creature card to hand and deal 2",
            ),
            3 => (
                command::kolaghans_command_discard_destroy(),
                "Player discards and destroy an artifact",
            ),
            4 => (
                command::kolaghans_command_discard_damage(),
                "Player discards and deal 2",
            ),
            _ => (
                command::kolaghans_command_destroy_damage(),
                "Destroy an artifact and deal 2",
            ),
        },
        _ => return None,
    };
    (op == expected).then(|| words.into())
}

// Match the pending program against its public source's trigger definitions.
// The occurrence in the pending group and the printed slot are independent.
pub(super) fn summary(id: u16, effect: &Op) -> Option<String> {
    let name = crate::card_def::CARD_DEFS.get(usize::from(id))?.name;
    if name == "Inti, Seneschal of the Sun"
        && crate::eternal_cube_c7a_v1::delayed_effect_matches(name, effect)
    {
        return Some(
            match effect {
                Op::ImpulseDraw { .. } => "exile the top card",
                _ => "counter and trample",
            }
            .into(),
        );
    }
    let slot = crate::trigger::triggers_for(id)
        .iter()
        .position(|t| (t.effect)() == *effect)?;
    let words = match (name, slot) {
        ("Uro, Titan of Nature's Wrath" | "Phlage, Titan of Fire's Fury", 0) => {
            "sacrifice unless escaped"
        }
        ("Uro, Titan of Nature's Wrath", 1) => "gain 3 life, draw and may put a land into play",
        ("Phlage, Titan of Fire's Fury", 1) => "deal 3 and gain 3 life",
        ("Palace Jailer", 0) => "become the monarch",
        ("Palace Jailer", 1) => "exile an opposing creature",
        ("Thundertrap Trainer", 0) => "create offspring",
        ("Thundertrap Trainer", 1) => "look at the top four",
        ("Sowing Mycospawn", 0) => "search for a land",
        ("Sowing Mycospawn", 1) => "exile a land",
        ("Grief", 0) => "opponent discards",
        ("Fury", 0) => "divide 4 damage",
        ("Solitude", 0) => "exile another creature",
        ("Subtlety", 0) => "put a spell on top or bottom",
        ("Endurance", 0) => "put a graveyard on the bottom",
        ("Vibrance", 0) => "deal 3 damage",
        ("Vibrance", 1) => "search for a land",
        ("Wistfulness", 0) => "exile an artifact or enchantment",
        ("Wistfulness", 1) => "draw two and discard one",
        ("Grief" | "Fury" | "Subtlety" | "Solitude" | "Endurance", 1)
        | ("Vibrance" | "Wistfulness", 2) => "sacrifice for evoke",
        _ => return Some(format!("triggered ability {}", slot + 1)),
    };
    Some(words.into())
}
