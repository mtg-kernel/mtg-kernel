//! Describe the actual branches suspended by the effect interpreter. A
//! generated choice (for example, how much energy to spend) need not occur
//! literally in the printed ability. Never infer its contents from a slot.
use super::*;
use crate::card_def::CARD_DEFS;
use crate::effect::{
    EffectOp as Op, LibraryCardFilter as Filter, LibrarySearchDestinationV1 as Destination,
    PlayerRef,
};
use crate::eternal_cards_v1::EternalOpV1 as E;
use crate::eternal_cube_c1a_v1::C1aOpV1;
use crate::eternal_cube_c3a_v1::C3aOpV1;
use crate::eternal_cube_c3c_v1::C3cOpV1;
use crate::eternal_cube_c6c_v1::C6cOpV1;
use crate::eternal_cube_c7b_v1::C7bOpV1;
use crate::eternal_cube_c9c_v1::C9cOpV1;
use crate::eternal_e5a_v1::E5aOpV1;
use crate::eternal_e9b_v1::E9bOpV1;
use crate::eternal_legacy_e5b_v1::E5bOpV1;
use crate::eternal_legacy_e7a_v1::E7aOpV1;
use crate::eternal_legacy_e8a_v1::E8aOpV1;
use crate::eternal_legacy_e9a_v1::E9aOpV1;
use crate::eternal_pauper_e6a_v1::E6aOpV1;
use crate::eternal_vintage_e7b_v1::E7bOpV1;
use crate::standard_cards_v1::StandardOpV1::EternalV1;
use crate::state::ObjectLinkV4;

// Tamiyo chooses a public catalog name, not a card in either library.
// Resolution compares object_name, which can differ from the printing.
fn name(op: &Op) -> Option<&'static str> {
    let Op::StandardV1(EternalV1(E::C9cV1(C9cOpV1::TamiyoPlusOneNamedV1 { named }))) = op else {
        return None;
    };
    Some(CARD_DEFS.get(usize::from(*named))?.object_name)
}

fn letter(options: &[Op]) -> Option<char> {
    let initial = |op| Some(name(op)?.chars().next()?.to_ascii_uppercase());
    let first = initial(options.first()?)?;
    options
        .iter()
        .all(|op| initial(op) == Some(first))
        .then_some(first)
}

// Match an effect binding only against the current visible zone. Handles
// may also contain historical references and decision-local search results.
fn visible_object(
    obs: &v6::ObservationV6,
    handles: &Handles,
    zone: Zone,
    link: ObjectLinkV4,
) -> Option<String> {
    let matches = |card: &Card| {
        card.zone == zone
            && card.arena_id == link.object.0
            && card.zone_change_count == link.zone_change_count
    };
    let surface = &obs.projection.surface;
    let reference = match zone {
        Zone::Library => obs
            .known_library_cards
            .iter()
            .flatten()
            .map(|c| &c.card.stable)
            .find(|c| matches(c))?,
        Zone::Exile => surface
            .exile
            .iter()
            .map(|c| &c.stable)
            .find(|c| matches(c))?,
        Zone::Graveyard => surface
            .graveyards
            .iter()
            .flatten()
            .map(|c| &c.stable)
            .find(|c| matches(c))?,
        _ => return None,
    };
    handles.name(reference).ok()
}

pub(super) fn describe(
    options: &[Op],
    controller: crate::ids::PlayerId,
    obs: &v6::ObservationV6,
    handles: &Handles,
) -> Option<Vec<String>> {
    // The chooser can be the opponent of the resolving effect's controller.
    // Match the relative references used by searches and Karn's partition.
    let chooser = if PlayerSeatV1::from(controller) == obs.acting_player {
        PlayerRef::Controller
    } else {
        PlayerRef::Opponent
    };
    let decline = if let Some(own) = options.iter().find_map(|op| match op {
        Op::StandardV1(EternalV1(E::C6cV1(C6cOpV1::BottomLookedCardV1 { player, .. }))) => {
            Some(PlayerSeatV1::from(*player) == obs.acting_player)
        }
        _ => None,
    }) {
        if own {
            "Keep on top of your library"
        } else {
            "Keep on top of your opponent's library"
        }
    } else if options.iter().any(|op| {
        matches!(
            op,
            Op::StandardV1(EternalV1(E::E6aV1(
                E6aOpV1::TapTargetV1 | E6aOpV1::UntapTargetV1
            )))
        )
    }) {
        "Leave unchanged"
    } else {
        "Decline"
    };
    options
        .iter()
        .map(|op| branch(op, decline, chooser, obs, handles))
        .collect()
}

const BASIC: &str = "Search your library for a basic land to put onto the battlefield tapped";

fn branch(
    op: &Op,
    decline: &str,
    chooser: PlayerRef,
    obs: &v6::ObservationV6,
    handles: &Handles,
) -> Option<String> {
    let visible = |zone, link| visible_object(obs, handles, zone, link);
    let link = |object, zone_change_count| ObjectLinkV4 {
        object,
        zone_change_count,
    };
    let mana = |c| format!("{{{}}}", labels::color(c));
    let protection = |c| format!("Protection from {} until end of turn", color(c));
    let leaf = match op {
        Op::Sequence(ops) if ops.is_empty() => return Some(decline.into()),
        Op::Choice {
            controller: PlayerRef::Controller,
            options,
        } => return Some(format!("Choose letter {}", letter(options)?)),
        Op::AddMana {
            player: PlayerRef::Controller,
            colors,
        } if !colors.is_empty() => {
            let symbols: String = colors.iter().copied().map(mana).collect();
            return Some(format!("Add {symbols}"));
        }
        Op::CreateToken {
            controller: PlayerRef::Controller,
            token_def,
        } => {
            let token = CARD_DEFS
                .get(usize::from(*token_def))
                .filter(|d| d.is_token)?;
            return Some(format!("Create {}", token.object_name));
        }
        Op::SearchLibraryToHand {
            player,
            filter: Filter::InstantOrSorceryManaValueAtMostV1(limit),
        } if *player == chooser => {
            return Some(format!(
                "Search your library for an instant or sorcery with mana value at most {limit}"
            ))
        }
        Op::SearchLibraryToHandUpTo {
            player,
            filter: Filter::ArtifactCreatureOrEnchantmentManaValueAtMost(limit),
            max_targets,
        } if *player == chooser => {
            return Some(format!(
                "Search your library for up to {max_targets} artifacts, creatures or enchantments with mana value at most {limit}"
            ));
        }
        Op::SearchLibraryCardsToDestination {
            player,
            filter: Filter::LandWithBasicLandType,
            max_targets: 1,
            destination: Destination::Battlefield { tapped: false },
        } if *player == chooser => {
            return Some(
                "Search your library for a land with a basic land type to put onto the battlefield"
                    .into(),
            )
        }
        Op::SearchLibraryCardsToDestination {
            player,
            filter: Filter::BasicLand,
            max_targets: 1,
            destination: Destination::Battlefield { tapped: true },
        } if *player == chooser => return Some(BASIC.into()),
        Op::StandardV1(EternalV1(leaf)) => leaf,
        _ => return None,
    };
    Some(match leaf {
        E::C9cV1(C9cOpV1::TamiyoPlusOneNamedV1 { .. }) => format!("Name {}", name(op)?),
        E::E9aV1(E9aOpV1::ProtectionFromV1 { color }) => protection(*color),
        E::C3aV1(C3aOpV1::GiverColorlessV1) => protection(ManaColor::C),
        E::E7bV1(E7bOpV1::AddManaV1 { color }) => format!("Add {}", mana(*color)),
        E::E6aV1(E6aOpV1::TapTargetV1) => "Tap the target".into(),
        E::E6aV1(E6aOpV1::UntapTargetV1) => "Untap the target".into(),
        E::C1aV1(C1aOpV1::MysticPayV1 { .. }) => "Pay {3}".into(),
        E::C1aV1(C1aOpV1::MysticCounterV1 { .. }) => "Decline payment and counter the spell".into(),
        E::E5bV1(E5bOpV1::PayEnergyDamageTargetV1 { amount }) => {
            format!("Pay {amount} energy to deal {amount} damage")
        }
        E::E7bV1(E7bOpV1::SpellToLibraryV1 { bottom, .. }) => answer(
            *bottom,
            "Put the spell on the bottom of its owner's library",
            "Put the spell on top of its owner's library",
        ),
        E::E5aV1(E5aOpV1::FlashPayV1 { .. }) => {
            "Try to pay the creature's mana cost reduced by {2}, otherwise sacrifice it".into()
        }
        E::E5aV1(E5aOpV1::FlashSacrificeV1 { .. }) => "Sacrifice the creature".into(),
        E::C6cV1(C6cOpV1::BottomLookedCardV1 { player, .. }) => answer(
            PlayerSeatV1::from(*player) == obs.acting_player,
            "Put on the bottom of your library",
            "Put on the bottom of your opponent's library",
        ),
        E::E8aV1(E8aOpV1::BasicLandSearchTappedV1 { player })
            if PlayerSeatV1::from(*player) == obs.acting_player =>
        {
            BASIC.into()
        }
        E::E8aV1(E8aOpV1::StoneforgeSearchV1) if chooser == PlayerRef::Controller => {
            "Search your library for an Equipment card to put into your hand".into()
        }
        E::E7aV1(E7aOpV1::EngineerSearchV1) if chooser == PlayerRef::Controller => {
            "Search your library for an artifact to put into your graveyard".into()
        }
        E::E7aV1(E7aOpV1::DiscardHandThenDrawV1 { count }) => {
            format!("Discard your hand and draw {count} cards")
        }
        E::E9bV1(E9bOpV1::BarrowgoyfMillV1 { amount }) => {
            format!("Mill {amount} cards, then you may put a creature card milled this way into your hand")
        }
        E::C7bV1(C7bOpV1::BlackWidowCounterV1) => "Put a +1/+1 counter on this creature".into(),
        E::C7bV1(C7bOpV1::BlackWidowGrantCastV1 {
            card,
            zone_change_count,
        }) => format!(
            "Gain permission to cast {} this turn",
            visible(Zone::Exile, link(*card, *zone_change_count))?
        ),
        E::E9bV1(E9bOpV1::CascadeCastV1 { card }) => format!(
            "Cast {} without paying its mana cost",
            visible(Zone::Exile, *card)?
        ),
        E::C3cV1(C3cOpV1::ConverterExileV1 {
            card,
            zone_change_count,
        }) => format!(
            "Exile {}",
            visible(Zone::Graveyard, link(*card, *zone_change_count))?
        ),
        E::C3cV1(C3cOpV1::ConverterPutV1 {
            card,
            zone_change_count,
        }) => format!(
            "Put {} into its owner's graveyard",
            visible(Zone::Exile, link(*card, *zone_change_count))?
        ),
        E::C6cV1(C6cOpV1::KarnPartitionV1 {
            hand,
            exile: Some(exile),
        }) if chooser == PlayerRef::Opponent => format!(
            "Put {} into your opponent's hand and exile {}",
            visible(Zone::Library, *hand)?,
            visible(Zone::Library, *exile)?
        ),
        E::C6cV1(C6cOpV1::KarnRecoverCardV1 { card }) => {
            format!("Put {} into your hand", visible(Zone::Exile, *card)?)
        }
        _ => return None,
    })
}
