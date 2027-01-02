//! Optional details derived from the same immutable session as the menu.
//! A lookup failure loses only the detail, never the executable row.
use super::modes::summary;
use super::*;
use crate::card_def::{
    self, CardDef, CostComponent as Cost, PermanentFilter as Filter, PermanentFilterDef as Return,
    Subtype,
};
use crate::engine;
use crate::ids::ObjectId;
use crate::state::GameState;
use labels::mana;

#[derive(Default)]
pub(super) struct Facts {
    pub(super) mana_bonus: BTreeMap<usize, String>,
    pub(super) granted_taps: BTreeMap<usize, String>,
    pub(super) activations: Vec<Option<String>>,
    pub(super) triggers: Vec<Option<String>>,
    pub(super) mightstone: bool,
    options: Option<(Card, Vec<String>)>,
}

impl Facts {
    pub(super) fn option(&self, source: &Card, index: u16) -> Option<&str> {
        let (issuer, words) = self.options.as_ref()?;
        (issuer == source).then_some(())?;
        words.get(usize::from(index)).map(String::as_str)
    }

    pub(super) fn read(menu: &CubeMenu<'_>, handles: &Handles) -> Self {
        let state = menu.session.game_state();
        let mut facts = Self::default();
        let Some(first) = menu.actions.first() else {
            return facts;
        };
        if let A::ChooseEffectOption { source, .. } = first {
            facts.options = options(menu, first, handles).map(|words| (source.clone(), words));
        }
        if matches!(
            first,
            A::OrderTriggers { .. } | A::ChooseTriggerOrderNext { .. } | A::ChooseSpellMode { .. }
        ) {
            for (i, pending) in state.engine.pending_triggers.iter().enumerate() {
                let visible = menu
                    .observation
                    .projection
                    .surface
                    .engine_context
                    .pending_triggers
                    .get(i)
                    .filter(|t| t.controller == menu.observation.acting_player)
                    .and_then(|t| t.source.as_ref())
                    .filter(|s| {
                        s.zone != Zone::Hand && s.zone != Zone::Library && handles.get(s).is_ok()
                    });
                let def = visible.filter(|s| {
                    pending.source_contract.is_some_and(|saved| {
                        saved.source.0 == s.arena_id && saved.card_def == s.card_db_id
                    })
                });
                if i == 0
                    && matches!(first, A::ChooseSpellMode { .. })
                    && engine::pending_trigger_choose_mode_active_v1(state)
                {
                    facts.mightstone = def
                        .and_then(|s| {
                            crate::eternal_cube_c3c_v1::trigger_modes(
                                card_def::CARD_DEFS.get(usize::from(s.card_db_id))?.name,
                                &pending.effect,
                            )
                        })
                        .is_some();
                }
                facts
                    .triggers
                    .push(def.and_then(|s| summary(s.card_db_id, &pending.effect)));
            }
        }
        // A granted or copied ability without a proven printed slot gets
        // an ordinal among this permanent's live activations.
        for (index, action) in menu.actions.iter().enumerate() {
            if let Some(extra) = bonus(state, handles, action) {
                facts.mana_bonus.insert(index, extra);
            }
            if let Some(text) = labels::granted_tap(state, action, handles) {
                facts.granted_taps.insert(index, text);
            }
            if let A::ActivateAbility {
                source,
                ability_index,
                granted_ability,
                ..
            } = action
            {
                facts.activations.resize(index + 1, None);
                let ordinal = menu.actions[..=index]
                    .iter()
                    .filter(|a| matches!(a, A::ActivateAbility { source: s, .. } if s == source))
                    .count();
                let detail = activation(
                    menu,
                    handles,
                    source,
                    *ability_index,
                    granted_ability,
                    ordinal,
                );
                facts.activations[index] =
                    Some(detail.unwrap_or_else(|| format!("available ability {ordinal}")));
            }
        }
        facts
    }
}

// Only quote bonuses for a productive tap with no object payment that
// could remove the source or an observer. Keep restricted mana separate.
fn bonus(state: &GameState, handles: &Handles, action: &A) -> Option<String> {
    use card_def::{ManaAbilityAmountDef as Amount, ManaAbilityCostDef as Payment};
    let (source, choice, land_type) = match action {
        A::ActivateManaAbility {
            source,
            mana_choice,
            cost_target: None,
            ..
        } => (source, *mana_choice, false),
        A::ActivateLandTypeManaV1 {
            source,
            mana_choice,
            ..
        } => (source, Some(*mana_choice), true),
        _ => return None,
    };
    let id = ObjectId(source.arena_id);
    if source.zone != Zone::Battlefield
        || handles.get(source).is_err()
        || crate::rl::card_ref(state, id).ok()? != *source
    {
        return None;
    }
    let nissa = crate::eternal_cube_c9c_v1::nissa_mana(state, id);
    let cubs = crate::eternal_cube_c9a_v1::badgermole_mana(state, id);
    if nissa + cubs == 0 {
        return None;
    }
    let live = state.objects.try_get(id)?;
    let def = card_def::CARD_DEFS.get(usize::from(source.card_db_id))?;
    let choice = choice.or(match def.mana_ability_choices {
        [c] => Some(*c),
        _ => None,
    })?;
    let printed = !land_type
        && !crate::continuous_characteristics_v1::land_grants_colorless_mana(state, id)
        && !engine::granted_tap_mana_choices(state, id).contains(&choice);
    if printed {
        if crate::full_text_v1::mana_text(state, id).is_some()
            || crate::eternal_premodern_p1a_v1::statics::leaves_when_tapped_for_mana(state, id)
            || crate::eternal_pauper_e8b_v1::depleted_by_tap(state, id)
        {
            return None;
        }
        let positive =
            |value| crate::mana::conditional_tap_yield(value, live.controller, state) > 0;
        if def
            .primary_mana_ability_choices(live.mana_choice_color())
            .contains(&choice)
        {
            if let Some(ability) = def.mana_ability_def {
                if !matches!(ability.cost, Payment::TapSelf | Payment::TapSelfPayLife(_)) {
                    return None;
                }
                match ability.amount {
                    Amount::Fixed(1..) => {}
                    Amount::Dynamic(value) if positive(value) => {}
                    Amount::ChargeCountersOnSourceV1 if live.counters.charge > 0 => {}
                    _ => return None,
                }
            } else if !def.conditional_tap_yield.is_none_or(positive) {
                return None;
            }
        } else if def
            .additional_mana_abilities
            .iter()
            .any(|a| a.colors.contains(&choice))
            || !def
                .restricted_mana_abilities
                .iter()
                .any(|a| a.colors.contains(&choice))
        {
            return None;
        }
    }
    if crate::eternal_pauper_e6b_v1::tap_bonus(state, id, printed)[ManaColor::G.pool_index()]
        < nissa + cubs
    {
        return None;
    }
    let mut text = String::new();
    for (amount, name) in [(nissa, "Nissa"), (cubs, "Badgermole Cub")] {
        if amount > 0 {
            text.push_str(&format!(" plus {} from {name}", "{G}".repeat(amount)));
        }
    }
    Some(text)
}

fn activation(
    menu: &CubeMenu<'_>,
    handles: &Handles,
    source: &Card,
    index: u8,
    grant: &GrantedAbilityPublicV1,
    ordinal: usize,
) -> Option<String> {
    let state = menu.session.game_state();
    let id = ObjectId(source.arena_id);
    let live = state.objects.try_get(id)?;
    if live.v4.face_down_v1.is_some()
        || &crate::rl::card_ref(state, id).ok()? != source
        || handles.get(source).is_err()
        || !matches!(
            source.zone,
            Zone::Battlefield | Zone::Graveyard | Zone::Hand
        )
        || (source.zone == Zone::Hand && source.owner != menu.observation.acting_player)
    {
        return None;
    }
    let def = card_def::CARD_DEFS.get(usize::from(source.card_db_id))?;
    let ability = engine::resolved_activated_ability(source.card_db_id, index, state, id)?;
    if ability.activation_zone != source.zone
        || !engine::activated_ability_face_active(state, id, &ability)
    {
        return None;
    }
    let printed = usize::from(index) < def.activated_abilities.len();
    let slot = if let Some((donor, local)) = grant.as_ref() {
        if donor.zone != Zone::Exile {
            return None;
        }
        let donor_name = handles.name(donor).ok()?;
        let granted = crate::standard_cards_v1::cauldron_ability_of(donor.card_db_id, *local)?;
        if granted.cost != ability.cost || (granted.effect)() != (ability.effect)() {
            return None;
        }
        format!("ability {} from {donor_name}", u32::from(*local) + 1)
    } else if printed {
        let slots: Vec<_> = def
            .activated_abilities
            .iter()
            .enumerate()
            .filter(|(_, a)| engine::activated_ability_face_active(state, id, a))
            .map(|(i, _)| i)
            .collect();
        let pos = slots.iter().position(|&i| i == usize::from(index))? + 1;
        format!("ability {pos} of {}", slots.len())
    } else if usize::from(index) == def.activated_abilities.len()
        && crate::eternal_legacy_e7a_v1::retained_stage_ability(state, id).is_some()
        && modes::copies_land(&ability)
    {
        "retained Thespian's Stage ability".into()
    } else {
        match index {
            crate::eternal_vintage_v1::SAGA_MANA_INDEX => {
                let crate::effect::EffectOp::AddMana {
                    player: crate::effect::PlayerRef::Controller,
                    colors,
                } = (ability.effect)()
                else {
                    return None;
                };
                if ability.cost != [Cost::Tap] || colors != [ManaColor::C] {
                    return None;
                }
                return Some("tap to add {C} (Urza's Saga chapter I)".into());
            }
            crate::eternal_vintage_v1::SAGA_CONSTRUCT_INDEX => {
                let crate::effect::EffectOp::CreateToken {
                    token_def,
                    controller: crate::effect::PlayerRef::Controller,
                } = (ability.effect)()
                else {
                    return None;
                };
                let token = card_def::CARD_DEFS.get(usize::from(token_def))?;
                format!("create {} (Urza's Saga chapter II)", token.name)
            }
            _ => format!("available ability {ordinal}"),
        }
    };
    let mut pieces = vec![slot];
    let costs = ability.cost;
    let variable = costs
        .iter()
        .any(|c| matches!(c, Cost::Mana(m) if m.x_count > 0))
        || crate::waterbend_v1::printed_cost(state, id, costs).is_some();
    if !variable {
        if let Some(total) = engine::activation_mana_payment(costs, live.controller, id, state) {
            pieces.push(format!("pay {}", mana(total)));
        }
    }
    for cost in costs {
        if matches!(cost, Cost::Mana(_)) && !variable {
            continue;
        }
        if let Some(text) = component(*cost, def) {
            pieces.push(text);
        }
    }
    if let Some(search) = labels::cube_fetchland(def, source, index, &ability, menu.observation) {
        pieces.push(search);
    } else if modes::copies_land(&ability) {
        pieces.push("copy target land".into());
    } else if printed
        && grant.is_none()
        // Avoid constructing unrelated programs, including Tamiyo's whole catalog.
        && matches!(
            def.name,
            "Umezawa's Jitte" | "Retrofitter Foundry" | "Walking Ballista"
                | "Jace, the Mind Sculptor" | "Deathrite Shaman"
        )
    {
        if let Some(summary) = modes::ability(&ability) {
            pieces.push(summary);
        }
    }
    if ability.sorcery_speed_only {
        pieces.push("sorcery speed".into());
    }
    Some(pieces.join(", "))
}

fn component(cost: Cost, def: &CardDef) -> Option<String> {
    Some(match cost {
        Cost::Mana(c) => format!("base {}", mana(c)),
        Cost::Loyalty(0) => "loyalty 0".into(),
        Cost::Loyalty(n) => format!("loyalty {n:+}"),
        Cost::LoyaltyX => "loyalty -X".into(),
        Cost::Tap => "tap".into(),
        Cost::SacrificeSelf => "sacrifice this".into(),
        Cost::ExileSelf => "exile this".into(),
        Cost::DiscardSelf => "discard this".into(),
        Cost::ReturnSelfToOwnersHandV1 => "return this to hand".into(),
        Cost::Crew(n) => format!("crew {n}"),
        Cost::RemoveChargeCounterFromSelf => "remove a charge counter".into(),
        Cost::RemoveNetCounterFromSelf => "remove a net counter".into(),
        Cost::RemovePlusOneCounterFromSelfV1 => "remove a +1/+1 counter".into(),
        Cost::PayLife(n) => format!("pay {n} life"),
        Cost::PayEnergyV1(n) => format!("pay {n} energy"),
        Cost::DiscardCards(n) => format!("discard {n}"),
        Cost::ExileCardFromHandWithColorV1(c) => format!("exile a {} card from hand", color(c)),
        Cost::ExileOtherGraveyardCardsWithCardTypesV1(n) => {
            format!("exile other graveyard cards covering at least {n} card types")
        }
        Cost::ExileOtherCardsFromOwnGraveyard(n) => {
            format!("exile {n} other cards from your graveyard")
        }
        Cost::ReturnControlledPermanentToOwnersHand(Return::LandWithSubtype(Subtype::Island)) => {
            "return an Island to hand".into()
        }
        Cost::ReturnControlledPermanentsToOwnersHandV1 {
            count,
            filter: Return::LandWithSubtype(Subtype::Island),
        } => format!("return {count} Islands to hand"),
        Cost::ConvokeMana(m) => format!(
            "{} {}",
            if def.name == "Kappa Cannoneer" {
                "improvise"
            } else {
                "convoke"
            },
            mana(m)
        ),
        Cost::SacrificeOtherControlledCreatures(n) => format!("sacrifice {n} other creature(s)"),
        Cost::SacrificeLands(n) => format!("sacrifice {n} land(s)"),
        Cost::SacrificeControlled { count, filter } => {
            let object = match filter {
                Filter::Artifact => "artifact",
                Filter::Creature => "creature",
                Filter::Land => "land",
                Filter::AnotherArtifact => "other artifact",
                Filter::AnotherArtifactOrCreatureV1 => "other artifact or creature",
                Filter::ArtifactOrCreature => "artifact or creature",
                Filter::Token => "token",
                Filter::NonlandV1 => "nonland permanent",
                Filter::ForestOrPlainsV1 => "Forest or Plains",
                Filter::GreenCreatureV1 => "green creature",
                Filter::NontokenArtifactV1 => "nontoken artifact",
                Filter::WithSubtypeV1(Subtype::Mountain) => "Mountain",
                Filter::WithSubtypeV1(Subtype::Goblin) => "Goblin",
                _ => "permanent",
            };
            format!(
                "sacrifice {count} {object}{}",
                if count == 1 { "" } else { "s" }
            )
        }
        Cost::TapOtherUntappedControlledCreatureV1 => "tap another creature".into(),
        Cost::ExileTopCardOfLibraryV1 => "exile the top card of your library".into(),
        Cost::ReturnControlledUnblockedAttackerToOwnersHand => {
            "return an unblocked attacker to hand".into()
        }
        _ => return None,
    })
}

fn components(cost: &[Cost], def: &CardDef) -> Option<String> {
    let parts = cost
        .iter()
        .map(|c| component(*c, def))
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join(", "))
}

pub(super) fn cast_cost(def: &CardDef, mode: CastMode) -> Option<String> {
    match mode {
        CastMode::Normal => Some(format!("base {}", mana(def.cost))),
        CastMode::Alternative => components(def.alt_cost.as_ref()?.components, def),
    }
}

// The splice menu uses packed codes, skipping unaffordable combinations.
// Validate each candidate with the engine's detached cast quote, in issuer
// order (breaches outside rituals). Never use the menu index as the code.
fn splice(
    menu: &CubeMenu<'_>,
    handles: &Handles,
    pending: &engine::PendingCast,
    count: u16,
) -> Option<Vec<String>> {
    use crate::eternal_pauper_e8b_v1 as arcane;
    let state = menu.session.game_state();
    let def = card_def::CARD_DEFS.get(usize::from(pending.source_contract.card_def))?;
    if !arcane::is_spliceable_arcane(def)
        || pending.selected_x_v59().is_some()
        || pending.cast_mode.is_none()
        || pending.mode_chosen.is_none()
        || pending.kicked.is_none()
        || pending.optional_additional_cost_paid.is_none()
        || pending.hand_free_cast_v1 == Some(engine::HandFreeCastV1::Undecided)
        || pending.omniscience_v1.is_some_and(|c| c.free.is_none())
        || pending.greatwurm_v1.is_some()
        || pending.mandatory_additional_cost.is_some()
    {
        return None;
    }
    let (max_r, max_b) = arcane::splice_hand_counts(state, pending.controller, pending.spell);
    let mut result = Vec::new();
    let mut candidate = pending.clone();
    for breaches in 0..=max_b {
        for rituals in 0..=max_r {
            let code = arcane::encode_splice(rituals, breaches);
            candidate.x_value = Some(code);
            if engine::validate_pending_cast(state, &candidate).is_err() {
                continue;
            }
            let mut parts = Vec::new();
            let costs = arcane::splice_costs_for_code(u16::from(code));
            for (n, name, cost) in [
                (rituals, "Desperate Ritual", costs.first()),
                (breaches, "Through the Breach", costs.last()),
            ] {
                if n == 0 {
                    continue;
                }
                let seen = menu
                    .observation
                    .own_hand
                    .iter()
                    .filter_map(|c| handles.get(&c.stable).ok())
                    .filter(|c| c.name == name)
                    .count();
                if seen < usize::from(n) {
                    return None;
                }
                let cost = mana(*cost?);
                parts.push(if n == 1 {
                    format!("{name} ({cost})")
                } else {
                    format!("{n} copies of {name} ({cost} each)")
                });
            }
            result.push(if parts.is_empty() {
                "Do not splice".into()
            } else {
                format!("Splice {}", parts.join(" and "))
            });
        }
    }
    (result.len() == usize::from(count)).then_some(result)
}

fn options(menu: &CubeMenu<'_>, action: &A, handles: &Handles) -> Option<Vec<String>> {
    use crate::eternal_cards_v1::e3::{entry_choice_issuer_v1, EntryChoiceIssuerV1 as I};
    let state = menu.session.game_state();
    let A::ChooseEffectOption {
        source,
        option_count,
        actor,
        ..
    } = action
    else {
        return None;
    };
    // Tinker has selected this card from the library. The chooser already
    // knows it, but it has no battlefield handle until the discard is paid.
    let selected_mox = source.zone == Zone::Library
        && source.owner == *actor
        && crate::copy_entry_v1::printed_mox_menu(state).is_some_and(|menu| {
            menu.physical.source.0 == source.arena_id && PlayerSeatV1::from(menu.player) == *actor
        });
    if handles.get(source).is_err() || (source.zone == Zone::Library && !selected_mox) {
        return None;
    }
    // V4 binds a pending effect to its public source at activation or
    // trigger time. A sacrifice or discard can have moved the card since.
    let historical = menu
        .observation
        .extensions
        .historical_public_sources
        .iter()
        .find(|row| {
            row.context == v6::HistoricalSourceContextV6::PendingEffect && row.source == *source
        })
        .map(|row| row.stack_item_kind);
    // Channel exposes the activated ability's historical source to the
    // opponent, never a reference to a card currently in the caster's hand.
    if source.zone == Zone::Hand
        && source.owner != *actor
        && historical != Some(StackItemKindV2::ActivatedAbility)
    {
        return None;
    }
    // The first route can be a legacy fixed cost or printed flashback.
    // Read the bound menu here, independently of its provisional payment.
    if let Some(choice) = state
        .engine
        .pending_cast
        .as_ref()
        .and_then(|p| p.sphinx_lore_v1)
        .filter(|c| c.selected.is_none())
    {
        use engine::sphinx_lore_cast_v1::{options_record, RouteV1 as R};
        let menu = options_record(state, choice.options_history_index).ok()?;
        if menu.routes.len() != usize::from(*option_count)
            || PlayerSeatV1::from(menu.controller) != *actor
            || crate::rl::card_ref(state, menu.spell).ok()? != *source
        {
            return None;
        }
        let def = card_def::CARD_DEFS.get(usize::from(menu.card_def))?;
        let printed = |cost: &[Cost]| components(cost, def);
        let base = if crate::eternal_lurrus_v1::granted_escape_cost_form1(def).is_some() {
            "the chosen spell's mana cost".into()
        } else {
            format!("base {}", mana(def.cost))
        };
        return menu
            .routes
            .iter()
            .map(|r| {
                Some(match r {
                    R::PrintedFlashback => format!(
                        "Printed flashback ({})",
                        printed(def.flashback.as_ref()?.cost)?
                    ),
                    R::Escape => {
                        format!("Printed escape ({})", printed(def.escape.as_ref()?.cost)?)
                    }
                    R::Breach => {
                        format!("Underworld Breach escape ({base}, exile 3 other graveyard cards)")
                    }
                    R::Normal => format!("Cast with graveyard permission ({base})"),
                    R::Retrace => format!("Retrace ({base}, discard a land)"),
                    R::Snapcaster => format!("Granted flashback (base {})", mana(def.cost)),
                    R::Granted { .. } | R::BeamMeUp => return None,
                })
            })
            .collect();
    }
    if let Some((
        issuer,
        engine::Decision::ChooseEffectOption {
            player,
            source: id,
            option_count: count,
        },
    )) = entry_choice_issuer_v1(state)
    {
        if count != *option_count
            || PlayerSeatV1::from(player) != *actor
            || &crate::rl::card_ref(state, id).ok()? != source
        {
            return None;
        }
        let mut result = Vec::new();
        let targets = match issuer {
            I::EntryLifePayment { fee } => {
                return Some(vec!["Enter tapped".into(), format!("Pay {fee} life")])
            }
            I::MultiversalPassageType => {
                return Some(
                    ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                        .map(|ty| format!("Choose {ty}"))
                        .into(),
                )
            }
            I::ViviOrnitier => {
                let combo = crate::eternal_cube_c7b_v1::pending_combo_mana_v1(state)?;
                return Some(
                    (combo.min_second..=combo.max_second)
                        .map(|second| {
                            format!(
                                "Add {} {{{}}} and {second} {{{}}}",
                                combo.amount - second,
                                labels::color(combo.first),
                                labels::color(combo.second)
                            )
                        })
                        .collect(),
                );
            }
            I::MoxDiamond => {
                result.push("Put Mox Diamond into the graveyard".into());
                crate::eternal_legacy_e7a_v1::hand_land_cards(state, player)
            }
            I::PhantasmalImageCopy | I::SuperiorSpiderManCopy => {
                result.push("Do not copy".into());
                crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?.1
            }
            I::Painter => {
                return Some(
                    crate::eternal_legacy_e9a_v1::statics::COLORS
                        .iter()
                        .map(|&c| format!("Choose {}", color(c)))
                        .collect(),
                )
            }
            _ => return None,
        };
        for target in targets {
            let card = crate::rl::card_ref(state, target).ok()?;
            let verb = if matches!(issuer, I::MoxDiamond) {
                if card.zone != Zone::Hand || card.owner != *actor {
                    return None;
                }
                "Discard"
            } else {
                if !matches!(card.zone, Zone::Battlefield | Zone::Graveyard) {
                    return None;
                }
                "Copy"
            };
            result.push(format!("{verb} {}", handles.name(&card).ok()?));
        }
        return (result.len() == usize::from(count)).then_some(result);
    }
    if let Some(copy) = &state.engine.pending_spell_copy {
        if copy.stage == engine::SpellCopyStage::Copy && copy.resolving_source.0 == source.arena_id
        {
            return Some(vec!["Decline to copy".into(), "Copy the spell".into()]);
        }
    }
    if let Some(p) = &state.engine.pending_cast {
        if PlayerSeatV1::from(p.controller) != *actor
            || crate::rl::card_ref(state, p.spell).ok()? != *source
        {
            return None;
        }
        return splice(menu, handles, p, *option_count);
    }
    if state.engine.pending_activation.is_some() {
        return None;
    }
    if let Some(pending) = &state.engine.pending_effect {
        if pending.resolving_item.source.0 != source.arena_id
            || historical != Some(pending.resolving_item.kind.into())
        {
            return None;
        }
        if let Some(crate::effect::PendingEffectChoice::ChooseOption {
            purpose,
            player,
            options,
            ..
        }) = &pending.choice
        {
            use crate::effect::EffectOptionChoicePurpose as P;
            if PlayerSeatV1::from(*player) != *actor
                || *actor != menu.observation.acting_player
                || options.len() != usize::from(*option_count)
            {
                return None;
            }
            match purpose {
                P::Generic | P::StandardManaCombinationV1 { .. } => {
                    return choices::describe(
                        options,
                        pending.ctx.controller,
                        menu.observation,
                        handles,
                    )
                }
                P::SurveilTopCard { .. } | P::ExploreNonlandTop { .. } => {
                    return Some(vec!["Keep on top".into(), "Put into the graveyard".into()])
                }
                P::OwnerLibrarySecondOrBottom { .. } => {
                    return Some(vec![
                        "Put second from the top".into(),
                        "Put on the bottom".into(),
                    ])
                }
                P::OwnerLibraryTopOrBottom { .. } => {
                    return Some(vec!["Put on top".into(), "Put on the bottom".into()])
                }
                _ => {}
            }
        }
    }
    None
}
