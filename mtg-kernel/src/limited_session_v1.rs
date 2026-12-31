//! Custom mainboards through a separate JSONL reset/step interface.
//!
//! Card names resolve inside the running binary. Schema 1 retains H2 priority
//! suppression. Schema 2 explicitly opts into engine priority windows.
//! Schema 3 adds Foundations damage assignment and trample. These modes
//! retain the unconditional opening hand and policy V5 action representation.
//! Schema 4 adds London mulligans before normal turn progression.
//! Schema 5 adds the public shroud contract to schema 4: policy observations
//! report shroud on permanents and players instead of refusing such games.
//! This plumbing does not claim complete Limited rules or FDN support.

use crate::card_def::{card_id_by_name, imported_deck_card_id, CARD_DEFS, KERNEL_CARDDB_HASH};
use crate::rl::parse_strict_json_value;
#[cfg(feature = "eternal-fixtures")]
use crate::rl_session::CubeDealtResetV2;
use crate::rl_session::{
    RlEpisodeSessionV1, RlSessionDecisionV1, RlSessionError, RlSessionResponseV1,
    RlSessionTerminalV1,
};
use crate::surface_v2::PriorityModeV1;
use crate::KERNEL_VERSION;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const LIMITED_PROTOCOL_V1: &str = "kernel_limited_jsonl";
pub const LIMITED_SCHEMA_V1: u32 = 1;
pub const LIMITED_ENGINE_PRIORITY_SCHEMA_V1: u32 = 2;
pub const LIMITED_FOUNDATIONS_COMBAT_SCHEMA_V1: u32 = 3;
pub const LIMITED_LONDON_MULLIGANS_SCHEMA_V1: u32 = 4;
pub const LIMITED_PUBLIC_SHROUD_SCHEMA_V1: u32 = 5;
/// Schema 5 with effect rows in the fast session's canonical form
/// (`effect_rows: canonical_v1`, `rl::canonical_effect_rows_v1`).
pub const LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1: u32 = 6;
/// Schema 6 with the fast session's reset of pregame draws after London.
pub const LIMITED_LONDON_HANDOFF_SCHEMA_V1: u32 = 7;
/// A process input bound, not a Magic format rule.
pub const MAX_CUSTOM_DECK_CARDS_V1: usize = 10_000;
pub const MAX_LIMITED_LINE_BYTES_V1: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomCardCountV1 {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomDeckV1 {
    pub cards: Vec<CustomCardCountV1>,
    /// The deck's companion (702.139), outside the mainboard. Absent from
    /// the wire, the deck identity and every hash when the deck has none.
    /// Only this JSONL session's reset accepts one; every other consumer of
    /// a custom deck rejects a companion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion: Option<String>,
}

impl CustomDeckV1 {
    /// The mainboard, for a deck without a companion.
    pub fn resolve(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::ExistingV40)
    }
    pub(crate) fn resolve_next_five_v59(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::NextFiveV59)
    }
    pub(crate) fn resolve_graveyard_return_v61(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::GraveyardReturnV61)
    }
    pub(crate) fn resolve_call_v62(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::CallV62)
    }
    pub(crate) fn resolve_end_turn_v68(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::EndTurnV68)
    }
    pub(crate) fn resolve_genesis_wave_v69(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::GenesisWaveV69)
    }
    pub(crate) fn resolve_vivien_v70(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::VivienV70)
    }
    pub(crate) fn resolve_muldrotha_v71(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::MuldrothaV71)
    }
    pub(crate) fn resolve_tinybones_v72(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::TinybonesV72)
    }
    pub(crate) fn resolve_liliana_v73(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::LilianaV73)
    }
    pub(crate) fn resolve_chandra_v74(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::ChandraV74)
    }

    pub(crate) fn resolve_kaito_v75(&self) -> Result<Vec<u16>, String> {
        self.resolve_for_scope(crate::rl::CommonProjectionScopeV42::KaitoV75)
    }

    fn resolve_for_scope(
        &self,
        scope: crate::rl::CommonProjectionScopeV42,
    ) -> Result<Vec<u16>, String> {
        if let Some(companion) = &self.companion {
            return Err(format!(
                "companion {companion:?} is supported only by the Limited JSONL reset"
            ));
        }
        self.resolve_mainboard(scope)
    }

    /// The mainboard and the companion's definition id, if any. A companion
    /// must be a fully supported companion card whose deck condition the
    /// mainboard meets.
    pub fn resolve_with_companion(&self) -> Result<(Vec<u16>, Option<u16>), String> {
        let ids = self.resolve_mainboard(crate::rl::CommonProjectionScopeV42::ExistingV40)?;
        let Some(name) = &self.companion else {
            return Ok((ids, None));
        };
        let id = card_id_by_name(name).ok_or_else(|| format!("unknown companion {name:?}"))?;
        match crate::eternal_lurrus_v1::companion_condition_met(id, &ids) {
            Some(true) => Ok((ids, Some(id))),
            Some(false) => Err(format!(
                "the mainboard does not meet companion {name:?}'s deck condition"
            )),
            None => Err(format!("card {name:?} is not a supported companion")),
        }
    }

    fn resolve_mainboard(
        &self,
        scope: crate::rl::CommonProjectionScopeV42,
    ) -> Result<Vec<u16>, String> {
        let cards = self.resolve_full()?;
        crate::rl::require_declared_cards_for_scope(scope, &cards)?;
        Ok(cards)
    }
    fn resolve_full(&self) -> Result<Vec<u16>, String> {
        let mut total = 0usize;
        let mut rows = Vec::new();
        for row in &self.cards {
            if row.count == 0 {
                return Err(format!("zero copies of {:?}", row.name));
            }
            total = total
                .checked_add(row.count as usize)
                .ok_or("deck size overflow")?;
            if total > MAX_CUSTOM_DECK_CARDS_V1 {
                return Err(format!(
                    "deck exceeds the {MAX_CUSTOM_DECK_CARDS_V1}-card input limit"
                ));
            }
            let id = imported_deck_card_id(&row.name)
                .ok_or_else(|| format!("unknown card {:?}", row.name))?;
            let card = &CARD_DEFS[id as usize];
            if card.is_token || !card.has_full_support() {
                return Err(format!(
                    "card {:?} is a token or lacks full engine support",
                    row.name
                ));
            }
            rows.push((id, row.count));
        }
        if total < 40 {
            return Err("Limited mainboard must contain at least 40 cards".to_string());
        }
        let mut ids = Vec::with_capacity(total);
        for (id, count) in rows {
            ids.resize(ids.len() + count as usize, id);
        }
        Ok(ids)
    }
}

/// Row order is significant, matching the imported deck's row/copy order.
/// The registry hash makes identities unambiguous across engine registries.
fn content_identity(ids: &[u16]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"kernel_custom_deck/v1\0");
    hash.update(KERNEL_CARDDB_HASH.to_le_bytes());
    hash.update((ids.len() as u64).to_le_bytes());
    for id in ids {
        hash.update(id.to_le_bytes());
    }
    format!("custom-v1:{:x}", hash.finalize())
}

/// A deck's identity, with its companion's id after the mainboard when it
/// has one. A deck without a companion keeps `content_identity`.
fn content_identity_with_companion(ids: &[u16], companion: Option<u16>) -> String {
    let Some(companion) = companion else {
        return content_identity(ids);
    };
    let mut hash = Sha256::new();
    hash.update(b"kernel_custom_deck/v1\0");
    hash.update(KERNEL_CARDDB_HASH.to_le_bytes());
    hash.update((ids.len() as u64).to_le_bytes());
    for id in ids {
        hash.update(id.to_le_bytes());
    }
    hash.update(b"companion/v1\0");
    hash.update(companion.to_le_bytes());
    format!("custom-v1:{:x}", hash.finalize())
}

/// One seat's cards outside the game, sorted by id: fully supported,
/// nontoken cards within the custom-deck input bound.
pub fn resolve_outside_the_game(rows: &[CustomCardCountV1]) -> Result<Vec<u16>, String> {
    if !cfg!(feature = "eternal-fixtures") && !rows.is_empty() {
        return Err("cards outside the game need the eternal-fixtures build".to_string());
    }
    let mut ids = Vec::new();
    for row in rows {
        if row.count == 0 {
            return Err(format!("zero copies of {:?} outside the game", row.name));
        }
        let id = imported_deck_card_id(&row.name)
            .ok_or_else(|| format!("unknown card {:?} outside the game", row.name))?;
        let card = &CARD_DEFS[id as usize];
        if card.is_token || !card.has_full_support() {
            return Err(format!(
                "card {:?} outside the game is a token or lacks full engine support",
                row.name
            ));
        }
        if ids.len().saturating_add(row.count as usize) > MAX_CUSTOM_DECK_CARDS_V1 {
            return Err(format!(
                "cards outside the game exceed the {MAX_CUSTOM_DECK_CARDS_V1}-card input limit"
            ));
        }
        ids.extend(std::iter::repeat_n(id, row.count as usize));
    }
    ids.sort_unstable();
    Ok(ids)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request_type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LimitedRequestV1 {
    Reset {
        schema_version: u32,
        request_id: String,
        decks: [CustomDeckV1; 2],
        episode_id: u64,
        env_seed: u64,
        max_physical_decisions: u64,
        max_policy_steps: u64,
        /// Optional cap on the number of items on the stack when a decision is
        /// exposed. Absent means no cap.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_stack_objects: Option<u32>,
        /// Each seat's cards outside the game (a best-of-three game's
        /// sideboard without a companion in use), which wish and learn
        /// effects read. They are absent from the public deck identity and
        /// require the London mulligan schema, as companions do.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outside_the_game: Option<[Vec<CustomCardCountV1>; 2]>,
        /// Explicit starting seat for the public-shroud surface. Absent
        /// preserves the original seat-zero start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        starting_player: Option<crate::rl::PlayerSeatV1>,
    },
    Step {
        schema_version: u32,
        request_id: String,
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
        selected_action_id: String,
    },
}

impl LimitedRequestV1 {
    fn request_id(&self) -> &str {
        match self {
            Self::Reset { request_id, .. } | Self::Step { request_id, .. } => request_id,
        }
    }

    fn schema_version(&self) -> u32 {
        match self {
            Self::Reset { schema_version, .. } | Self::Step { schema_version, .. } => {
                *schema_version
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitedErrorV1 {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "response_type", rename_all = "snake_case")]
pub enum LimitedReplyBodyV1 {
    Decision { decision: Box<RlSessionDecisionV1> },
    Terminal { terminal: RlSessionTerminalV1 },
    Error { error: LimitedErrorV1 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitedReplyV1 {
    pub protocol: String,
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combat_rules: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mulligan_rules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_rules: Option<String>,
    /// `canonical_v1` from schema 6: a pending effect's rows name the source the
    /// resolving stack record captured, and library-search rows follow the
    /// positionless visible card order. Absent in every older schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_rows: Option<String>,
    /// Public capability, never an identity or count from either private list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_game_rules: Option<String>,
    /// The current chooser's outside-game choices in effect-option order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_game_options: Option<Vec<crate::eternal_outside_game_v1::OutsideGameOptionV1>>,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_up_search_look_v1: Option<crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1>,
    /// Present only in the caster's actual Surgical Extraction search decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surgical_search_look_v1: Option<crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1>,
    /// Present only in the caster's actual Extirpate search decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extirpate_search_look_v1: Option<crate::eternal_sideboard_s1b_v1::ExtirpateSearchLookV1>,
    pub request_id: Option<String>,
    pub kernel_version: String,
    pub card_db_hash: u64,
    #[serde(flatten)]
    pub body: LimitedReplyBodyV1,
}

impl LimitedReplyV1 {
    fn new(request_id: Option<String>, body: LimitedReplyBodyV1) -> Self {
        Self {
            protocol: LIMITED_PROTOCOL_V1.to_string(),
            schema_version: LIMITED_SCHEMA_V1,
            priority_mode: None,
            combat_rules: None,
            mulligan_rules: None,
            observation_rules: None,
            effect_rows: None,
            outside_game_rules: None,
            outside_game_options: None,
            #[cfg(feature = "popular-202612-fixtures")]
            cover_up_search_look_v1: None,
            surgical_search_look_v1: None,
            extirpate_search_look_v1: None,
            request_id,
            kernel_version: KERNEL_VERSION.to_string(),
            card_db_hash: KERNEL_CARDDB_HASH,
            body,
        }
    }

    fn state(
        request_id: String,
        response: RlSessionResponseV1,
        session: &RlEpisodeSessionV1,
    ) -> Self {
        let mut outside_game_options = None;
        #[cfg(feature = "popular-202612-fixtures")]
        let mut cover_up_search_look_v1 = None;
        let mut surgical_search_look_v1 = None;
        let mut extirpate_search_look_v1 = None;
        let body = match response {
            RlSessionResponseV1::Decision(decision) => {
                outside_game_options = session.outside_game_options(decision.acting_player);
                let viewer = match decision.acting_player {
                    crate::rl::PlayerSeatV1::P0 => crate::ids::PlayerId::P0,
                    crate::rl::PlayerSeatV1::P1 => crate::ids::PlayerId::P1,
                };
                #[cfg(feature = "popular-202612-fixtures")]
                {
                    cover_up_search_look_v1 =
                        crate::popular_w07_v1::cover_look(session.game_state(), viewer);
                }
                match crate::eternal_sideboard_s1a_v1::surgical_search_look_v1(
                    session.game_state(),
                    viewer,
                ) {
                    Ok(look) => surgical_search_look_v1 = look,
                    Err(_) => {
                        return Self::error(
                            Some(request_id),
                            "invalid_surgical_search",
                            "The active Surgical Extraction search is invalid.",
                        )
                    }
                }
                match crate::eternal_sideboard_s1b_v1::extirpate_search_look_v1(
                    session.game_state(),
                    viewer,
                ) {
                    Ok(look) => extirpate_search_look_v1 = look,
                    Err(_) => {
                        return Self::error(
                            Some(request_id),
                            "invalid_extirpate_search",
                            "The active Extirpate search is invalid.",
                        )
                    }
                }
                LimitedReplyBodyV1::Decision {
                    decision: Box::new(decision),
                }
            }
            RlSessionResponseV1::Terminal(terminal) => LimitedReplyBodyV1::Terminal { terminal },
        };
        let mut reply = Self::new(Some(request_id), body);
        reply.outside_game_options = outside_game_options;
        #[cfg(feature = "popular-202612-fixtures")]
        {
            reply.cover_up_search_look_v1 = cover_up_search_look_v1;
        }
        reply.surgical_search_look_v1 = surgical_search_look_v1;
        reply.extirpate_search_look_v1 = extirpate_search_look_v1;
        reply.outside_game_rules =
            crate::eternal_outside_game_v1::outside_game_profile(session.game_state())
                .map(str::to_string);
        reply
    }

    fn error(request_id: Option<String>, code: &str, message: &str) -> Self {
        Self::new(
            request_id,
            LimitedReplyBodyV1::Error {
                error: LimitedErrorV1 {
                    code: code.to_string(),
                    message: message.to_string(),
                },
            },
        )
    }

    fn session_error(request_id: String, error: RlSessionError) -> Self {
        let code = serde_json::to_value(error.code).expect("session error codes serialize");
        Self::error(
            Some(request_id),
            code.as_str().expect("error code is a string"),
            &error.message,
        )
    }
}

#[derive(Default)]
pub struct LimitedJsonlServerV1 {
    priority_mode: PriorityModeV1,
    foundations_combat: bool,
    london_mulligans: bool,
    public_shroud: bool,
    canonical_effect_rows: bool,
    london_handoff: bool,
    // Some only for the in-process Cube census. Its value describes one
    // exchange, independent of any active session left by a previous reset.
    #[cfg(feature = "eternal-fixtures")]
    cube_dealt_reset: Option<CubeDealtResetV2>,
    active: Option<RlEpisodeSessionV1>,
    /// The immediate exchange only, matching the existing JSONL retry model.
    last_exchange: Option<(LimitedRequestV1, String)>,
}

impl LimitedJsonlServerV1 {
    pub fn new() -> Self {
        Self::default()
    }

    /// Immutable process mode; schema-1 requests are refused in this mode.
    pub fn new_with_engine_priority_v1() -> Self {
        Self {
            priority_mode: PriorityModeV1::EngineWindowsV1,
            ..Self::default()
        }
    }

    /// Foundations assignment and trample, with full engine priority windows.
    pub fn new_with_foundations_combat_v1() -> Self {
        Self {
            priority_mode: PriorityModeV1::EngineWindowsV1,
            foundations_combat: true,
            ..Self::default()
        }
    }

    /// Full engine priority, Foundations combat and two-player London mulligans.
    pub fn new_with_london_mulligans_v1() -> Self {
        Self {
            priority_mode: PriorityModeV1::EngineWindowsV1,
            foundations_combat: true,
            london_mulligans: true,
            ..Self::default()
        }
    }

    /// Schema 4 under the public shroud contract: policy observations report
    /// shroud on permanents and players (`rl::enable_public_shroud_v1`).
    pub fn new_with_public_shroud_v1() -> Self {
        Self {
            public_shroud: true,
            ..Self::new_with_london_mulligans_v1()
        }
    }

    /// A private server mode. The reset and step wire contract stays at 5.
    #[cfg(feature = "eternal-fixtures")]
    pub(crate) fn new_for_cube_dealt_v2() -> Self {
        Self {
            cube_dealt_reset: Some(CubeDealtResetV2::Unconfirmed),
            ..Self::new_with_public_shroud_v1()
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    pub(crate) fn cube_dealt_reset_v2(&self) -> CubeDealtResetV2 {
        self.cube_dealt_reset.unwrap_or_default()
    }

    #[cfg(feature = "eternal-fixtures")]
    fn clear_cube_dealt_reset(&mut self) {
        if let Some(reset) = &mut self.cube_dealt_reset {
            *reset = CubeDealtResetV2::Unconfirmed;
        }
    }

    /// Schema 6: schema 5 with effect rows in the canonical form the fast
    /// session offers (`rl::canonical_effect_rows_v1`). Schema 5 is unchanged.
    pub fn new_with_canonical_effect_rows_v1() -> Self {
        Self {
            canonical_effect_rows: true,
            ..Self::new_with_public_shroud_v1()
        }
    }

    /// Schema 7 keeps canonical effect rows and starts play with a fresh draw count.
    pub fn new_with_london_handoff_v1() -> Self {
        Self {
            london_handoff: true,
            ..Self::new_with_canonical_effect_rows_v1()
        }
    }

    fn schema_version(&self) -> u32 {
        if self.london_handoff {
            return LIMITED_LONDON_HANDOFF_SCHEMA_V1;
        }
        if self.canonical_effect_rows {
            return LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1;
        }
        if self.public_shroud {
            return LIMITED_PUBLIC_SHROUD_SCHEMA_V1;
        }
        if self.london_mulligans {
            return LIMITED_LONDON_MULLIGANS_SCHEMA_V1;
        }
        if self.foundations_combat {
            return LIMITED_FOUNDATIONS_COMBAT_SCHEMA_V1;
        }
        match self.priority_mode {
            PriorityModeV1::HarnessV2 => LIMITED_SCHEMA_V1,
            PriorityModeV1::EngineWindowsV1 => LIMITED_ENGINE_PRIORITY_SCHEMA_V1,
        }
    }

    fn serialize_reply(&self, mut reply: LimitedReplyV1) -> String {
        reply.schema_version = self.schema_version();
        if self.london_mulligans {
            reply.mulligan_rules = Some("london_v1".to_string());
        }
        if self.public_shroud {
            reply.observation_rules = Some("public_shroud_v1".to_string());
        }
        if self.canonical_effect_rows {
            reply.effect_rows = Some("canonical_v1".to_string());
        }
        if self.foundations_combat {
            reply.combat_rules = Some("foundations_v1".to_string());
        }
        if self.priority_mode == PriorityModeV1::EngineWindowsV1 {
            reply.priority_mode = Some("engine_windows_v1".to_string());
        }
        serde_json::to_string(&reply).expect("reply serializes")
    }

    pub fn handle_line(&mut self, line: &str) -> String {
        // Rejected input and cached replies never ran a new reset.
        #[cfg(feature = "eternal-fixtures")]
        self.clear_cube_dealt_reset();
        let request = if line.len() <= MAX_LIMITED_LINE_BYTES_V1 {
            parse_strict_json_value(line)
                .and_then(serde_json::from_value::<LimitedRequestV1>)
                .ok()
        } else {
            None
        };
        let Some(request) = request else {
            return self.serialize_reply(LimitedReplyV1::error(
                None,
                "malformed_request",
                if self.priority_mode == PriorityModeV1::HarnessV2 {
                    "request does not match the Limited v1 schema"
                } else {
                    "request does not match the Limited schema 2 request"
                },
            ));
        };
        if request.request_id().is_empty() {
            return self.serialize_reply(LimitedReplyV1::error(
                None,
                "malformed_request",
                "request_id must be nonempty",
            ));
        }
        if request.schema_version() != self.schema_version() {
            return self.serialize_reply(LimitedReplyV1::error(
                Some(request.request_id().to_string()),
                "schema_version_mismatch",
                "unsupported Limited schema_version",
            ));
        }
        if let Some((previous, response)) = &self.last_exchange {
            if previous.request_id() == request.request_id() {
                if *previous == request {
                    return response.clone();
                }
                return self.serialize_reply(LimitedReplyV1::error(
                    Some(request.request_id().to_string()),
                    "request_id_reuse_mismatch",
                    "request_id was reused for a different immediate payload",
                ));
            }
        }
        let reply = self.handle_request(&request);
        let response = self.serialize_reply(reply);
        self.last_exchange = Some((request, response.clone()));
        response
    }

    /// Process a trusted, fresh request constructed by an in-process client.
    ///
    /// The caller supplies a new request ID and the server's schema version
    /// for every call. JSONL input validation and retry caching stay in
    /// `handle_line`. Do not mix the two transports within one session.
    pub(crate) fn handle_request(&mut self, request: &LimitedRequestV1) -> LimitedReplyV1 {
        #[cfg(feature = "eternal-fixtures")]
        self.clear_cube_dealt_reset();
        let request_id = request.request_id().to_string();
        match request {
            LimitedRequestV1::Reset {
                decks,
                episode_id,
                env_seed,
                max_physical_decisions,
                max_policy_steps,
                max_stack_objects,
                outside_the_game,
                starting_player,
                ..
            } => {
                if starting_player.is_some() && !self.public_shroud {
                    return LimitedReplyV1::error(
                        Some(request_id),
                        "unsupported_starting_player",
                        "starting_player requires the public-shroud schema",
                    );
                }
                let starting_player = match starting_player {
                    None | Some(crate::rl::PlayerSeatV1::P0) => crate::ids::PlayerId::P0,
                    Some(crate::rl::PlayerSeatV1::P1) => crate::ids::PlayerId::P1,
                };
                let mut ids = [Vec::new(), Vec::new()];
                let mut companions = [None, None];
                let mut outside = [Vec::new(), Vec::new()];
                for (seat, deck) in decks.iter().enumerate() {
                    let resolved = deck.resolve_with_companion().and_then(|resolved| {
                        let cards = match outside_the_game {
                            Some(rows) => resolve_outside_the_game(&rows[seat])?,
                            None => Vec::new(),
                        };
                        Ok((resolved, cards))
                    });
                    match resolved {
                        Ok(((resolved, companion), cards)) => {
                            ids[seat] = resolved;
                            companions[seat] = companion;
                            outside[seat] = cards;
                        }
                        Err(error) => {
                            return LimitedReplyV1::error(
                                Some(request_id),
                                "unsupported_deck",
                                &format!("seat {seat}: {error}"),
                            )
                        }
                    }
                }
                let deck_ids = [0, 1]
                    .map(|seat| content_identity_with_companion(&ids[seat], companions[seat]));
                #[cfg(feature = "eternal-fixtures")]
                let mut observed = self.cube_dealt_reset;
                let session = if self.london_mulligans {
                    RlEpisodeSessionV1::reset_with_limited_rules_v1(
                        *episode_id,
                        *env_seed,
                        *max_physical_decisions,
                        *max_policy_steps,
                        *max_stack_objects,
                        starting_player,
                        deck_ids,
                        [&ids[0], &ids[1]],
                        companions,
                        outside_the_game.as_ref().map(|_| outside),
                        self.priority_mode,
                        self.foundations_combat,
                        true,
                        self.public_shroud,
                        self.canonical_effect_rows,
                        self.london_handoff,
                        #[cfg(feature = "eternal-fixtures")]
                        observed.as_mut(),
                    )
                } else if companions.iter().any(Option::is_some) {
                    return LimitedReplyV1::error(
                        Some(request_id),
                        "unsupported_deck",
                        "companions need the London mulligan schema",
                    );
                } else if outside_the_game.is_some() {
                    return LimitedReplyV1::error(
                        Some(request_id),
                        "unsupported_deck",
                        "cards outside the game need the London mulligan schema",
                    );
                } else {
                    RlEpisodeSessionV1::reset_with_custom_decks_companions_london_shroud_stack_cap_and_effect_rows_v1(
                        *episode_id,
                        *env_seed,
                        *max_physical_decisions,
                        *max_policy_steps,
                        *max_stack_objects,
                        starting_player,
                        deck_ids,
                        [&ids[0], &ids[1]],
                        [None, None],
                        None,
                        self.priority_mode,
                        self.foundations_combat,
                        false,
                        false,
                        false,
                    )
                };
                match session {
                    Ok(session) => {
                        let reply =
                            LimitedReplyV1::state(request_id, session.current_response(), &session);
                        self.active = Some(session);
                        #[cfg(feature = "eternal-fixtures")]
                        if !matches!(reply.body, LimitedReplyBodyV1::Error { .. }) {
                            self.cube_dealt_reset = observed;
                        }
                        reply
                    }
                    Err(error) => LimitedReplyV1::session_error(request_id, error),
                }
            }
            LimitedRequestV1::Step {
                episode_id,
                expected_step,
                selected_index,
                selected_action_id,
                ..
            } => {
                let Some(session) = self.active.as_mut() else {
                    return LimitedReplyV1::error(
                        Some(request_id),
                        "step_before_reset",
                        "reset before stepping",
                    );
                };
                match session.step(
                    *episode_id,
                    *expected_step,
                    *selected_index,
                    selected_action_id,
                ) {
                    Ok(response) => LimitedReplyV1::state(request_id, response, session),
                    Err(error) => LimitedReplyV1::session_error(request_id, error),
                }
            }
        }
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod cube_dealt_tests;

#[cfg(test)]
mod london_handoff_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[test]
    fn declared_scope_classification_never_overrides_original_full_preflight() {
        use crate::rl::CommonProjectionScopeV42 as Scope;
        for (name, next_five) in [
            ("Midnight Snack", true),
            ("Extravagant Replication", true),
            ("Infernal Vessel", true),
            ("Giada, Font of Hope", true),
            ("Goblin Negotiation", true),
            ("Alesha, Who Laughs at Fate", false),
            ("Nine-Lives Familiar", false),
        ] {
            let id = card_id_by_name(name).unwrap();
            assert_eq!(CARD_DEFS[usize::from(id)].has_full_support(), next_five);
            assert!(
                crate::rl::require_declared_cards_for_scope(Scope::ExistingV40, &[id]).is_err()
            );
            assert_eq!(
                crate::rl::require_declared_cards_for_scope(Scope::NextFiveV59, &[id]).is_ok(),
                next_five
            );
            assert!(
                crate::rl::require_declared_cards_for_scope(Scope::GraveyardReturnV61, &[id])
                    .is_ok()
            );
            let deck = CustomDeckV1 {
                cards: vec![CustomCardCountV1 {
                    name: name.into(),
                    count: 40,
                }],
                companion: None,
            };
            if next_five {
                let resolved = deck.resolve_full().unwrap();
                assert_eq!(resolved, vec![id; 40]);
                assert!(
                    deck.resolve().is_err(),
                    "old consumer still refuses complete new rules"
                );
                assert_eq!(deck.resolve_next_five_v59().unwrap(), resolved);
                assert_eq!(deck.resolve_graveyard_return_v61().unwrap(), resolved);
            } else {
                let original = deck.resolve_full().unwrap_err();
                assert!(original.contains("lacks full engine support"));
                assert_eq!(deck.resolve().unwrap_err(), original);
                assert_eq!(deck.resolve_next_five_v59().unwrap_err(), original);
                assert_eq!(deck.resolve_graveyard_return_v61().unwrap_err(), original);
            }
        }
        let basics = CustomDeckV1 {
            cards: vec![CustomCardCountV1 {
                name: "Forest".into(),
                count: 40,
            }],
            companion: None,
        };
        assert_eq!(
            basics.resolve().unwrap(),
            basics.resolve_next_five_v59().unwrap()
        );
        assert_eq!(
            basics.resolve().unwrap(),
            basics.resolve_graveyard_return_v61().unwrap()
        );
        let zero = CustomDeckV1 {
            cards: vec![CustomCardCountV1 {
                name: "Alesha, Who Laughs at Fate".into(),
                count: 0,
            }],
            companion: None,
        };
        assert_eq!(
            zero.resolve().unwrap_err(),
            zero.resolve_graveyard_return_v61().unwrap_err()
        );
        assert!(zero.resolve().unwrap_err().starts_with("zero copies"));
    }

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[test]
    fn complete_wire_failed_partial_resets_retain_current_prompt_both_seats() {
        use serde_json::{json, Value};
        fn check(
            mut handle: impl FnMut(&str) -> String,
            schema: u32,
            actor: crate::rl::PlayerSeatV1,
        ) {
            let reset = json!({"request_type":"reset", "schema_version":schema, "request_id":"initial",
                "expected_card_db_hash":KERNEL_CARDDB_HASH, "episode_id":7, "env_seed":123,
                "starting_player":actor, "max_physical_decisions":4096, "max_policy_steps":4096,
                "decks":[{"cards":[{"name":"Forest","count":40}]},{"cards":[{"name":"Island","count":40}]}]});
            let initial: Value = serde_json::from_str(&handle(&reset.to_string())).unwrap();
            assert_ne!(initial["response_type"], "error");
            let current = json!({"request_type":"current", "schema_version":schema,"request_id":"same-current"});
            let before = handle(&current.to_string());
            for name in [
                "Alesha, Who Laughs at Fate",
                "Nine-Lives Familiar",
                "Valkyrie's Call",
            ] {
                let mut bad = reset.clone();
                bad["request_id"] = json!(name);
                bad["episode_id"] = json!(999);
                bad["decks"][0]["cards"] =
                    json!([{"name":"Forest","count":39},{"name":name,"count":1}]);
                let rejected: Value = serde_json::from_str(&handle(&bad.to_string())).unwrap();
                assert_eq!(rejected["code"], "unsupported_deck");
                assert_eq!(handle(&current.to_string()), before);
            }
        }
        for actor in [crate::rl::PlayerSeatV1::P0, crate::rl::PlayerSeatV1::P1] {
            let mut v1 = crate::limited_common_session_v1::LimitedCommonJsonlServerV1::new();
            check(|line| v1.handle_line(line), 1, actor);
            let mut v2 = crate::limited_common_session_v2::LimitedCommonJsonlServerV2::new();
            check(|line| v2.handle_line(line), 2, actor);
            let mut v3 = crate::limited_common_session_v3::LimitedCommonJsonlServerV3::new();
            check(|line| v3.handle_line(line), 3, actor);
            let mut v4 = crate::limited_elenda_session_v4::LimitedElendaJsonlServerV4::new();
            check(|line| v4.handle_line(line), 4, actor);
            let mut v5 = crate::limited_prepared_session_v5::LimitedPreparedJsonlServerV5::new();
            check(|line| v5.handle_line(line), 5, actor);
            let mut v6 = crate::limited_next_five_session_v6::LimitedNextFiveJsonlServerV6::new();
            check(|line| v6.handle_line(line), 6, actor);
            let mut v7 = crate::limited_graveyard_return_session_v7::LimitedGraveyardReturnJsonlServerV7::new();
            check(|line| v7.handle_line(line), 7, actor);
        }
    }

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    #[test]
    fn legacy_wire_failed_partial_resets_keep_active_world_and_prompt_for_each_mode() {
        use serde_json::json;
        for mut server in [
            LimitedJsonlServerV1::new(),
            LimitedJsonlServerV1::new_with_engine_priority_v1(),
            LimitedJsonlServerV1::new_with_foundations_combat_v1(),
            LimitedJsonlServerV1::new_with_london_mulligans_v1(),
            LimitedJsonlServerV1::new_with_public_shroud_v1(),
        ] {
            let reset = json!({"request_type":"reset", "schema_version":server.schema_version(),
                "request_id":"initial", "episode_id":7, "env_seed":123,
                "max_physical_decisions":4096, "max_policy_steps":4096,
                "decks":[{"cards":[{"name":"Forest","count":40}]},{"cards":[{"name":"Island","count":40}]}]});
            let initial: LimitedReplyV1 =
                serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
            assert!(!matches!(initial.body, LimitedReplyBodyV1::Error { .. }));
            let active = server.active.as_ref().unwrap();
            let before = (
                active.privileged_environment_hash(),
                active.current_response(),
            );
            for name in [
                "Midnight Snack",
                "Alesha, Who Laughs at Fate",
                "Nine-Lives Familiar",
            ] {
                let mut bad = reset.clone();
                bad["request_id"] = json!(name);
                bad["episode_id"] = json!(999);
                bad["decks"][0]["cards"] =
                    json!([{"name":"Forest","count":39},{"name":name,"count":1}]);
                let rejected: LimitedReplyV1 =
                    serde_json::from_str(&server.handle_line(&bad.to_string())).unwrap();
                let LimitedReplyBodyV1::Error { error } = rejected.body else {
                    panic!("Partial was admitted")
                };
                assert_eq!(error.code, "unsupported_deck");
                let active = server.active.as_ref().unwrap();
                assert_eq!(
                    (
                        active.privileged_environment_hash(),
                        active.current_response()
                    ),
                    before
                );
            }
        }
    }

    #[test]
    fn london_session_snapshot_restores_pending_bottom_menu_binding_and_transition() {
        let cards = [card_id_by_name("Forest").unwrap(); 40];
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_and_london_v1(
            7,
            123,
            8192,
            16384,
            [content_identity(&cards), content_identity(&cards)],
            [&cards, &cards],
            PriorityModeV1::EngineWindowsV1,
            true,
            true,
        )
        .unwrap();
        for action_index in [1, 0] {
            let RlSessionResponseV1::Decision(decision) = session.current_response() else {
                panic!("opening decision")
            };
            let action = &decision.legal_actions[action_index];
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
        }
        let before = session.current_response();
        let RlSessionResponseV1::Decision(decision) = &before else {
            panic!("bottom decision")
        };
        assert_eq!(decision.legal_actions.len(), 7);
        assert!(matches!(
            decision.legal_actions[0].semantic,
            crate::rl::ActionSemanticV1::ChooseLondonBottom { remaining: 1, .. }
        ));
        let snapshot = session.snapshot_v5();
        let before_hash = session.privileged_environment_hash();
        let action = &decision.legal_actions[0];
        assert!(session
            .step(
                decision.episode_id,
                decision.step,
                action.selected_index,
                "stale"
            )
            .is_err());
        assert_eq!(session.current_response(), before);
        assert_eq!(session.privileged_environment_hash(), before_hash);
        let after = session
            .step(
                decision.episode_id,
                decision.step,
                action.selected_index,
                &action.stable_id,
            )
            .unwrap();
        let after_hash = session.privileged_environment_hash();
        session.restore_v5(&snapshot);
        assert_eq!(session.current_response(), before);
        assert_eq!(session.privileged_environment_hash(), before_hash);
        assert_eq!(
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id
                )
                .unwrap(),
            after
        );
        assert_eq!(session.privileged_environment_hash(), after_hash);
    }

    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn foundations_session_snapshot_restores_second_power_spell_target_and_binding() {
        use crate::rl::ActionSemanticV1;
        let forest = card_id_by_name("Forest").unwrap();
        let elves = card_id_by_name("Llanowar Elves").unwrap();
        for name in ["Bite Down", "Felling Blow"] {
            let spell = card_id_by_name(name).unwrap();
            let cards = [vec![forest; 20], vec![elves; 12], vec![spell; 8]].concat();
            let identity = content_identity(&cards);
            let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
                7,
                123,
                8192,
                16384,
                [identity.clone(), identity],
                [&cards, &cards],
                PriorityModeV1::EngineWindowsV1,
                true,
            )
            .unwrap();
            let mut verified = false;
            for _ in 0..4096 {
                let before = session.current_response();
                let RlSessionResponseV1::Decision(decision) = &before else {
                    panic!("{name} game ended before the second target choice");
                };
                if matches!(&decision.legal_actions[0].semantic,
                    ActionSemanticV1::ChooseTarget { source, remaining: 1, .. } if source.card_db_id == spell)
                {
                    let snapshot = session.snapshot_v5();
                    let before_hash = session.privileged_environment_hash();
                    let action = &decision.legal_actions[0];
                    let after = session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id,
                        )
                        .unwrap();
                    let after_hash = session.privileged_environment_hash();
                    session.restore_v5(&snapshot);
                    assert_eq!(session.current_response(), before);
                    assert_eq!(session.privileged_environment_hash(), before_hash);
                    assert_eq!(
                        session
                            .step(
                                decision.episode_id,
                                decision.step,
                                action.selected_index,
                                &action.stable_id
                            )
                            .unwrap(),
                        after
                    );
                    assert_eq!(session.privileged_environment_hash(), after_hash);
                    verified = true;
                    break;
                }
                let rank = |semantic: &ActionSemanticV1| match semantic {
                    ActionSemanticV1::PlayLand { .. } => 0,
                    ActionSemanticV1::CastSpell { .. } => 1,
                    ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
                    | ActionSemanticV1::ChooseBlockerInclusion { include: true, .. } => 2,
                    ActionSemanticV1::Pass { .. } => 10,
                    ActionSemanticV1::ActivateManaAbility { .. } => 11,
                    _ => 5,
                };
                let action = decision
                    .legal_actions
                    .iter()
                    .min_by_key(|action| rank(&action.semantic))
                    .unwrap();
                session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
            }
            assert!(verified, "{name} second target choice was not reached");
        }
    }
    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn foundations_session_snapshot_restores_lookout_discard_choice_and_binding() {
        use crate::rl::ActionSemanticV1;
        let island = card_id_by_name("Island").unwrap();
        let lookout = card_id_by_name("Strix Lookout").unwrap();
        let cards = [vec![island; 30], vec![lookout; 10]].concat();
        let identity = content_identity(&cards);
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
            7,
            123,
            8192,
            16384,
            [identity.clone(), identity],
            [&cards, &cards],
            PriorityModeV1::EngineWindowsV1,
            true,
        )
        .unwrap();
        for _ in 0..4096 {
            let before = session.current_response();
            let RlSessionResponseV1::Decision(decision) = &before else {
                panic!("Lookout game ended before a discard choice");
            };
            if matches!(
                decision.legal_actions[0].semantic,
                ActionSemanticV1::Discard { .. }
            ) {
                let snapshot = session.snapshot_v5();
                let before_hash = session.privileged_environment_hash();
                let action = &decision.legal_actions[0];
                let after = session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
                let after_hash = session.privileged_environment_hash();
                session.restore_v5(&snapshot);
                assert_eq!(session.current_response(), before);
                assert_eq!(session.privileged_environment_hash(), before_hash);
                assert_eq!(
                    session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id
                        )
                        .unwrap(),
                    after
                );
                assert_eq!(session.privileged_environment_hash(), after_hash);
                return;
            }
            let action = decision
                .legal_actions
                .iter()
                .min_by_key(|action| match &action.semantic {
                    ActionSemanticV1::PlayLand { .. } => 0,
                    ActionSemanticV1::CastSpell { .. } => 1,
                    ActionSemanticV1::ActivateAbility { source, .. }
                        if source.card_db_id == lookout =>
                    {
                        2
                    }
                    ActionSemanticV1::ChooseAttackerInclusion { include: false, .. }
                    | ActionSemanticV1::ChooseBlockerInclusion { include: false, .. } => 3,
                    ActionSemanticV1::Pass { .. } => 10,
                    ActionSemanticV1::ActivateManaAbility { .. } => 11,
                    _ => 5,
                })
                .unwrap();
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
        }
        panic!("Lookout discard choice was not reached");
    }

    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn foundations_session_snapshot_restores_kicker_choice_and_binding() {
        use crate::rl::ActionSemanticV1;
        let forest = card_id_by_name("Forest").unwrap();
        for name in ["Gnarlid Colony"] {
            let spell = card_id_by_name(name).unwrap();
            let cards = [vec![forest; 30], vec![spell; 10]].concat();
            let identity = content_identity(&cards);
            let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
                7,
                123,
                8192,
                16384,
                [identity.clone(), identity],
                [&cards, &cards],
                PriorityModeV1::EngineWindowsV1,
                true,
            )
            .unwrap();
            let mut verified = false;
            for _ in 0..4096 {
                let before = session.current_response();
                let RlSessionResponseV1::Decision(decision) = &before else {
                    panic!("{name} game ended before the kicker choice");
                };
                if matches!(&decision.legal_actions[0].semantic,
                    ActionSemanticV1::ChooseKicker { source, .. } if source.card_db_id == spell)
                {
                    let snapshot = session.snapshot_v5();
                    let before_hash = session.privileged_environment_hash();
                    let action = &decision.legal_actions[1];
                    let after = session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id,
                        )
                        .unwrap();
                    let after_hash = session.privileged_environment_hash();
                    session.restore_v5(&snapshot);
                    assert_eq!(session.current_response(), before);
                    assert_eq!(session.privileged_environment_hash(), before_hash);
                    assert_eq!(
                        session
                            .step(
                                decision.episode_id,
                                decision.step,
                                action.selected_index,
                                &action.stable_id
                            )
                            .unwrap(),
                        after
                    );
                    assert_eq!(session.privileged_environment_hash(), after_hash);
                    verified = true;
                    break;
                }
                let rank = |semantic: &ActionSemanticV1| match semantic {
                    ActionSemanticV1::PlayLand { .. } => 0,
                    ActionSemanticV1::CastSpell { .. } => 1,
                    ActionSemanticV1::ChooseAttackerInclusion { include: false, .. }
                    | ActionSemanticV1::ChooseBlockerInclusion { include: false, .. } => 2,
                    ActionSemanticV1::Pass { .. } => 10,
                    ActionSemanticV1::ActivateManaAbility { .. } => 11,
                    _ => 5,
                };
                let action = decision
                    .legal_actions
                    .iter()
                    .min_by_key(|action| rank(&action.semantic))
                    .unwrap();
                session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
            }
            assert!(verified, "{name} kicker choice was not reached");
        }
    }

    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn foundations_session_snapshot_restores_returning_aura_choice_and_binding() {
        use crate::rl::{ActionSemanticV1, PlayerSeatV1};
        let plains = card_id_by_name("Plains").unwrap();
        let healer = card_id_by_name("Sun-Blessed Healer").unwrap();
        let aura = card_id_by_name("Bind the Monster").unwrap();
        let cards = [vec![plains; 20], vec![healer; 10], vec![aura; 10]].concat();
        let identity = content_identity(&cards);
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
            7,
            123,
            8192,
            16384,
            [identity.clone(), identity],
            [&cards, &cards],
            PriorityModeV1::EngineWindowsV1,
            true,
        )
        .unwrap();
        for _ in 0..4096 {
            let before = session.current_response();
            let RlSessionResponseV1::Decision(decision) = &before else {
                panic!("game ended before the returning Aura choice: {before:?}");
            };
            if matches!(&decision.legal_actions[0].semantic,
                ActionSemanticV1::ChooseEffectTarget { source, .. } if source.card_db_id == healer)
            {
                let snapshot = session.snapshot_v5();
                let before_hash = session.privileged_environment_hash();
                let action = decision.legal_actions.last().unwrap();
                let after = session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
                let after_hash = session.privileged_environment_hash();
                session.restore_v5(&snapshot);
                assert_eq!(session.current_response(), before);
                assert_eq!(session.privileged_environment_hash(), before_hash);
                assert_eq!(
                    session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id
                        )
                        .unwrap(),
                    after
                );
                assert_eq!(session.privileged_environment_hash(), after_hash);
                return;
            }
            let seat = if decision.acting_player == PlayerSeatV1::P0 {
                0
            } else {
                1
            };
            let public = &decision.observation.projection.surface;
            let has_healer = public.battlefield[seat]
                .iter()
                .any(|card| card.stable.card_db_id == healer);
            let has_grave_aura = public.graveyards[seat]
                .iter()
                .any(|card| card.stable.card_db_id == aura);
            let rank = |semantic: &ActionSemanticV1| match semantic {
                ActionSemanticV1::PlayLand { .. } => 0,
                ActionSemanticV1::CastSpell { source, .. }
                    if source.card_db_id == healer && (!has_healer || has_grave_aura) =>
                {
                    1
                }
                ActionSemanticV1::ChooseKicker { pay, .. } if *pay == has_grave_aura => 0,
                ActionSemanticV1::ChooseKicker { .. } => 9,
                ActionSemanticV1::Discard { cards, .. }
                    if cards.iter().any(|card| card.card_db_id == aura) =>
                {
                    0
                }
                ActionSemanticV1::ChooseAttackerInclusion { include: false, .. }
                | ActionSemanticV1::ChooseBlockerInclusion { include: false, .. } => 2,
                ActionSemanticV1::CastSpell { .. } => 12,
                ActionSemanticV1::Pass { .. } => 10,
                ActionSemanticV1::ActivateManaAbility { .. } => 11,
                _ => 5,
            };
            let action = decision
                .legal_actions
                .iter()
                .min_by_key(|action| rank(&action.semantic))
                .unwrap();
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
        }
        panic!("returning Aura choice was not reached");
    }

    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn foundations_session_snapshot_restores_pending_legend_choice_and_binding() {
        use crate::rl::ActionSemanticV1;
        let forest = card_id_by_name("Forest").unwrap();
        let elves = card_id_by_name("Llanowar Elves").unwrap();
        let dwynen = card_id_by_name("Dwynen, Gilt-Leaf Daen").unwrap();
        let cards = [vec![forest; 20], vec![elves; 8], vec![dwynen; 12]].concat();
        let identity = content_identity(&cards);
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
            7,
            123,
            8192,
            16384,
            [identity.clone(), identity],
            [&cards, &cards],
            PriorityModeV1::EngineWindowsV1,
            true,
        )
        .unwrap();
        for _ in 0..4096 {
            let before = session.current_response();
            let RlSessionResponseV1::Decision(decision) = &before else {
                panic!("game ended before a legend choice");
            };
            if matches!(
                &decision.legal_actions[0].semantic,
                ActionSemanticV1::ChooseLegendPermanent { .. }
            ) {
                let snapshot = session.snapshot_v5();
                let before_hash = session.privileged_environment_hash();
                let action = &decision.legal_actions[1];
                let after = session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
                let after_hash = session.privileged_environment_hash();
                session.restore_v5(&snapshot);
                assert_eq!(session.current_response(), before);
                assert_eq!(session.privileged_environment_hash(), before_hash);
                assert_eq!(
                    session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id
                        )
                        .unwrap(),
                    after
                );
                assert_eq!(session.privileged_environment_hash(), after_hash);
                return;
            }
            let rank = |semantic: &ActionSemanticV1| match semantic {
                ActionSemanticV1::PlayLand { .. } => 0,
                ActionSemanticV1::CastSpell { .. } => 1,
                ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
                | ActionSemanticV1::ChooseBlockerInclusion { include: true, .. } => 2,
                ActionSemanticV1::Pass { .. } => 10,
                ActionSemanticV1::ActivateManaAbility { .. } => 11,
                _ => 5,
            };
            let action = decision
                .legal_actions
                .iter()
                .min_by_key(|action| rank(&action.semantic))
                .unwrap();
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
        }
        panic!("legend choice was not reached within the bound");
    }

    #[test]
    fn foundations_session_snapshot_restores_pending_damage_action_and_binding() {
        use crate::rl::ActionSemanticV1;
        let forest = card_id_by_name("Forest").unwrap();
        let elves = card_id_by_name("Llanowar Elves").unwrap();
        let paladin = card_id_by_name("Spinewoods Paladin").unwrap();
        let cards = [vec![forest; 20], vec![elves; 12], vec![paladin; 8]].concat();
        let identity = content_identity(&cards);
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
            7,
            123,
            8192,
            16384,
            [identity.clone(), identity],
            [&cards, &cards],
            PriorityModeV1::EngineWindowsV1,
            true,
        )
        .unwrap();
        for _ in 0..4096 {
            let before = session.current_response();
            let RlSessionResponseV1::Decision(decision) = &before else {
                panic!("game ended before a damage choice");
            };
            if matches!(
                &decision.legal_actions[0].semantic,
                ActionSemanticV1::ChooseCombatDamageRange { .. }
            ) {
                let snapshot = session.snapshot_v5();
                let before_hash = session.privileged_environment_hash();
                let action = &decision.legal_actions[0];
                let after = session
                    .step(
                        decision.episode_id,
                        decision.step,
                        action.selected_index,
                        &action.stable_id,
                    )
                    .unwrap();
                let after_hash = session.privileged_environment_hash();
                session.restore_v5(&snapshot);
                assert_eq!(session.current_response(), before);
                assert_eq!(session.privileged_environment_hash(), before_hash);
                assert_eq!(
                    session
                        .step(
                            decision.episode_id,
                            decision.step,
                            action.selected_index,
                            &action.stable_id
                        )
                        .unwrap(),
                    after
                );
                assert_eq!(session.privileged_environment_hash(), after_hash);
                return;
            }
            let rank = |semantic: &ActionSemanticV1| match semantic {
                ActionSemanticV1::PlayLand { .. } => 0,
                ActionSemanticV1::CastSpell { .. } => 1,
                ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
                | ActionSemanticV1::ChooseBlockerInclusion { include: true, .. } => 2,
                ActionSemanticV1::Pass { .. } => 10,
                ActionSemanticV1::ActivateManaAbility { .. } => 11,
                _ => 5,
            };
            let action = decision
                .legal_actions
                .iter()
                .min_by_key(|action| rank(&action.semantic))
                .unwrap();
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
        }
        panic!("damage choice was not reached within the bound");
    }

    #[test]
    fn engine_priority_session_snapshot_restores_response_binding_and_next_transition() {
        let forest = card_id_by_name("Forest").unwrap();
        let island = card_id_by_name("Island").unwrap();
        let cards = [vec![forest; 40], vec![island; 40]];
        let identities = [&cards[0][..], &cards[1][..]].map(content_identity);
        let mut session = RlEpisodeSessionV1::reset_with_custom_decks_v1(
            7,
            123,
            4096,
            8192,
            identities,
            [&cards[0], &cards[1]],
            PriorityModeV1::EngineWindowsV1,
            false,
        )
        .unwrap();
        let original = session.current_response();
        let RlSessionResponseV1::Decision(decision) = &original else {
            panic!("expected priority");
        };
        assert_eq!(
            decision
                .observation
                .projection
                .surface
                .surface_context
                .engine_priority_version,
            Some(1)
        );
        let snapshot = session.snapshot_v5();
        let hash = session.privileged_environment_hash();
        let action = &decision.legal_actions[0];
        let first = session
            .step(
                decision.episode_id,
                decision.step,
                action.selected_index,
                &action.stable_id,
            )
            .unwrap();
        let after_hash = session.privileged_environment_hash();
        session.restore_v5(&snapshot);
        assert_eq!(session.current_response(), original);
        assert_eq!(session.privileged_environment_hash(), hash);
        assert_eq!(
            session
                .step(
                    decision.episode_id,
                    decision.step,
                    action.selected_index,
                    &action.stable_id
                )
                .unwrap(),
            first
        );
        assert_eq!(session.privileged_environment_hash(), after_hash);
    }

    #[test]
    fn limited_reset_max_stack_objects_preserves_legacy_bytes_and_round_trips() {
        let plain_deck = r#"{"cards":[{"name":"Plains","count":40}]}"#;
        let companion_deck =
            r#"{"cards":[{"name":"Plains","count":40}],"companion":"Kaheera, the Orphanguard"}"#;
        let sideboard = r#","outside_the_game":[[{"name":"Forest","count":1}],[]]"#;

        for schema in [
            LIMITED_SCHEMA_V1,
            LIMITED_ENGINE_PRIORITY_SCHEMA_V1,
            LIMITED_FOUNDATIONS_COMBAT_SCHEMA_V1,
            LIMITED_LONDON_MULLIGANS_SCHEMA_V1,
            LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
        ] {
            let forms = if schema >= LIMITED_LONDON_MULLIGANS_SCHEMA_V1 {
                &[
                    (plain_deck, ""),
                    (plain_deck, sideboard),
                    (companion_deck, ""),
                    (companion_deck, sideboard),
                ][..]
            } else {
                &[(plain_deck, "")][..]
            };

            for &(deck, outside_the_game) in forms {
                let prefix = format!(
                    concat!(
                        r#"{{"request_type":"reset","schema_version":{schema},"request_id":"reset","#,
                        r#""decks":[{deck},{plain_deck}],"episode_id":7,"env_seed":123,"#,
                        r#""max_physical_decisions":4096,"max_policy_steps":4096"#
                    ),
                    schema = schema,
                    deck = deck,
                    plain_deck = plain_deck,
                );
                let legacy = format!("{prefix}{outside_the_game}}}");
                let request: LimitedRequestV1 = serde_json::from_str(&legacy).unwrap();
                assert!(matches!(
                    request,
                    LimitedRequestV1::Reset {
                        max_stack_objects: None,
                        ..
                    }
                ));
                assert_eq!(serde_json::to_vec(&request).unwrap(), legacy.as_bytes());

                let capped = format!(r#"{prefix},"max_stack_objects":16{outside_the_game}}}"#);
                let request: LimitedRequestV1 = serde_json::from_str(&capped).unwrap();
                assert!(matches!(
                    request,
                    LimitedRequestV1::Reset {
                        max_stack_objects: Some(16),
                        ..
                    }
                ));
                assert_eq!(serde_json::to_vec(&request).unwrap(), capped.as_bytes());
            }
        }
    }

    #[test]
    fn cube_engine_windows_match_the_limited_opening_prompt() {
        use crate::ids::PlayerId;
        use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
        use crate::rl::PlayerSeatV1;
        use crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned;
        use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
        use crate::sideboard::DeckFormatV1::Limited40V1;

        for (starting_player, starter) in [
            (PlayerId::P0, PlayerSeatV1::P0),
            (PlayerId::P1, PlayerSeatV1::P1),
        ] {
            let request = serde_json::json!({
                "request_type": "reset",
                "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                "request_id": "reset",
                "episode_id": 7,
                "env_seed": 123,
                "starting_player": starter,
                "max_physical_decisions": 128,
                "max_policy_steps": 128,
                "decks": [
                    {"cards":[{"name":"Forest","count":40}]},
                    {"cards":[{"name":"Island","count":40}]}
                ]
            });
            let mut json = LimitedJsonlServerV1::new_with_public_shroud_v1();
            let mut reply: LimitedReplyV1 =
                serde_json::from_str(&json.handle_line(&request.to_string())).unwrap();
            let mainboards =
                ["Forest", "Island"].map(|name| vec![card_id_by_name(name).unwrap(); 40]);
            let mut fast = FastActorSessionV1::reset_pauper_london_windows_deck_format_v1(
                7,
                123,
                128,
                128,
                ["Forest".into(), "Island".into()],
                mainboards,
                starting_player,
                [Learned; 2],
                [EngineWindowsV1; 2],
                Some(Limited40V1),
            )
            .unwrap();
            for expected_step in 0..2 {
                let LimitedReplyBodyV1::Decision { decision } = reply.body else {
                    panic!("expected a Limited London decision");
                };
                let FastActorResponseV1::Decision(current) = fast.current_response() else {
                    panic!("expected a fast London decision");
                };
                assert_eq!(decision.step, expected_step);
                assert_eq!(decision.step, current.step);
                assert_eq!(decision.acting_player, current.acting_player);
                assert_eq!(decision.physical_decision_id, current.physical_decision_id);
                assert_eq!(
                    decision
                        .legal_actions
                        .iter()
                        .map(|action| action.semantic.clone())
                        .collect::<Vec<_>>(),
                    fast.diagnostic_current_action_semantics().unwrap(),
                );
                let action = &decision.legal_actions[0];
                let step = serde_json::json!({
                    "request_type": "step",
                    "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                    "request_id": format!("step-{expected_step}"),
                    "episode_id": 7,
                    "expected_step": expected_step,
                    "selected_index": 0,
                    "selected_action_id": action.stable_id,
                });
                reply = serde_json::from_str(&json.handle_line(&step.to_string())).unwrap();
                fast.step(7, expected_step, 0).unwrap();
            }
        }
    }

    #[test]
    fn canonical_effect_rows_schema_is_schema_5_plus_its_effect_row_marker() {
        let request = |schema: u32| {
            serde_json::json!({
                "request_type": "reset",
                "schema_version": schema,
                "request_id": "reset",
                "episode_id": 7,
                "env_seed": 123,
                "max_physical_decisions": 128,
                "max_policy_steps": 128,
                "decks": [
                    {"cards":[{"name":"Forest","count":40}]},
                    {"cards":[{"name":"Island","count":40}]}
                ]
            })
            .to_string()
        };
        let schema_5 = LimitedJsonlServerV1::new_with_public_shroud_v1()
            .handle_line(&request(LIMITED_PUBLIC_SHROUD_SCHEMA_V1));
        let schema_6 = LimitedJsonlServerV1::new_with_canonical_effect_rows_v1()
            .handle_line(&request(LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1));
        let schema_5: serde_json::Value = serde_json::from_str(&schema_5).unwrap();
        let mut schema_6: serde_json::Value = serde_json::from_str(&schema_6).unwrap();
        assert!(schema_5.get("effect_rows").is_none());
        assert_eq!(
            schema_6["schema_version"],
            LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1
        );
        assert_eq!(schema_6["effect_rows"], "canonical_v1");
        assert_eq!(schema_6["observation_rules"], "public_shroud_v1");
        // An opening London prompt has no effect rows, so apart from the
        // schema number and marker the replies are the same bytes.
        schema_6["schema_version"] = schema_5["schema_version"].clone();
        schema_6.as_object_mut().unwrap().remove("effect_rows");
        assert_eq!(schema_6, schema_5);
        // Each server accepts only its own schema.
        for (mut server, schema) in [
            (
                LimitedJsonlServerV1::new_with_public_shroud_v1(),
                LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1,
            ),
            (
                LimitedJsonlServerV1::new_with_canonical_effect_rows_v1(),
                LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            ),
        ] {
            let reply: serde_json::Value =
                serde_json::from_str(&server.handle_line(&request(schema))).unwrap();
            assert_eq!(reply["error"]["code"], "schema_version_mismatch");
        }
    }

    #[test]
    fn public_shroud_reset_uses_the_declared_starting_player() {
        use crate::rl::PlayerSeatV1;

        let mut request = serde_json::json!({
            "request_type": "reset",
            "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            "request_id": "reset",
            "episode_id": 7,
            "env_seed": 123,
            "max_physical_decisions": 128,
            "max_policy_steps": 128,
            "decks": [
                {"cards":[{"name":"Forest","count":40}]},
                {"cards":[{"name":"Island","count":40}]}
            ]
        });
        for (selection, expected) in [
            (None, PlayerSeatV1::P0),
            (Some(PlayerSeatV1::P0), PlayerSeatV1::P0),
            (Some(PlayerSeatV1::P1), PlayerSeatV1::P1),
        ] {
            if let Some(selection) = selection {
                request["starting_player"] = serde_json::json!(selection);
            }
            let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
            let reply: LimitedReplyV1 =
                serde_json::from_str(&server.handle_line(&request.to_string())).unwrap();
            let LimitedReplyBodyV1::Decision { decision } = reply.body else {
                panic!("expected opening decision, got {reply:?}");
            };
            assert_eq!(decision.acting_player, expected);
        }

        request["schema_version"] = serde_json::json!(LIMITED_LONDON_MULLIGANS_SCHEMA_V1);
        let mut server = LimitedJsonlServerV1::new_with_london_mulligans_v1();
        let reply: LimitedReplyV1 =
            serde_json::from_str(&server.handle_line(&request.to_string())).unwrap();
        let LimitedReplyBodyV1::Error { error } = reply.body else {
            panic!("older schema should refuse a declared starting player");
        };
        assert_eq!(error.code, "unsupported_starting_player");
    }

    #[cfg(feature = "eternal-fixtures")]
    fn zirda_monolith_stack_for_limited_jsonl(
        items: usize,
    ) -> (crate::state::GameState, crate::ids::ObjectId) {
        use crate::engine::{Action, Decision};
        use crate::ids::PlayerId;
        use crate::mana::ManaColor;
        use crate::state::{GameObject, GameState, ObjectStateV4, Step, Zone};

        let plains = card_id_by_name("Plains").unwrap();
        let mut state = GameState::new_from_libraries(
            &[plains; 20],
            &[plains; 20],
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x5354_4143_4b01,
        );
        state.active_player = PlayerId::P0;
        state.priority_player = PlayerId::P0;
        state.step = Step::Main1;
        let put = |state: &mut GameState, name: &str| {
            let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
            let object = state.objects.push(GameObject {
                card_def,
                name: CARD_DEFS[card_def as usize].object_name.into(),
                owner: PlayerId::P0,
                controller: PlayerId::P0,
                zone: Zone::Battlefield,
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
            state.players[0].battlefield.push(object);
            object
        };
        put(&mut state, "Zirda, the Dawnwaker");
        let monolith = put(&mut state, "Basalt Monolith");
        for _ in 0..items {
            state.players[0].mana_pool[ManaColor::C.pool_index()] += 1;
            match crate::engine::advance_until_decision(&mut state) {
                Decision::CastSpellOrPass {
                    activatable_abilities,
                    ..
                } => assert!(activatable_abilities.contains(&(monolith, 0))),
                other => panic!("expected priority, got {other:?}"),
            }
            crate::engine::issue_and_step_for_test(
                &mut state,
                Action::ActivateAbility(monolith, 0),
            )
            .unwrap();
        }
        (state, monolith)
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn popular_exile_order_public_session_bolt_answers_and_snapshot_replay() {
        use crate::event::popular_exile_v1::PublicOutcomeV1;
        use crate::ids::PlayerId;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::rl::{ActionSemanticV1, PlayerSeatV1, TargetRefV1};
        use crate::state::Zone;

        fn submit(
            server: &mut LimitedJsonlServerV1,
            matches: impl Fn(&ActionSemanticV1) -> bool,
        ) -> Box<RlSessionDecisionV1> {
            let RlSessionResponseV1::Decision(before) =
                server.active.as_ref().unwrap().current_response()
            else {
                panic!("missing public decision")
            };
            let action = before
                .legal_actions
                .iter()
                .find(|a| matches(&a.semantic))
                .unwrap_or_else(|| panic!("unexpected actions {:?}", before.legal_actions));
            let request = LimitedRequestV1::Step {
                schema_version: LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                request_id: format!("exile-{}", before.step),
                episode_id: before.episode_id,
                expected_step: before.step,
                selected_index: action.selected_index,
                selected_action_id: action.stable_id.clone(),
            };
            let reply: LimitedReplyV1 = serde_json::from_str(
                &server.handle_line(&serde_json::to_string(&request).unwrap()),
            )
            .unwrap();
            match reply.body {
                LimitedReplyBodyV1::Decision { decision } => decision,
                other => panic!("expected public decision, got {other:?}"),
            }
        }
        let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let reset = serde_json::json!({
            "request_type": "reset",
            "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            "request_id": "reset",
            "episode_id": 1178,
            "env_seed": 603,
            "max_physical_decisions": 4096,
            "max_policy_steps": 4096,
            "decks": [
                {"cards": [{"name": "Forest", "count": 40}]},
                {"cards": [{"name": "Forest", "count": 40}]}
            ]
        });
        let reply: LimitedReplyV1 =
            serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
        assert!(matches!(reply.body, LimitedReplyBodyV1::Decision { .. }));
        let mut state = ready_state_for(PlayerId::P1);
        crate::rl::enable_public_shroud_v1(&mut state);
        put(
            &mut state,
            PlayerId::P0,
            "Sanctifier en-Vec",
            Zone::Battlefield,
        );
        put(
            &mut state,
            PlayerId::P0,
            "Dauthi Voidwalker",
            Zone::Battlefield,
        );
        let bolt = put(&mut state, PlayerId::P1, "Lightning Bolt", Zone::Hand);
        state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
        server
            .active
            .as_mut()
            .unwrap()
            .install_fixture_state_preserving_limits_for_test(
                state,
                PriorityModeV1::EngineWindowsV1,
            );
        submit(
            &mut server,
            |a| matches!(a, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == bolt.0),
        );
        submit(&mut server, |a| {
            matches!(
                a,
                ActionSemanticV1::ChooseTarget {
                    target: TargetRefV1::Player {
                        player: PlayerSeatV1::P0
                    },
                    ..
                }
            )
        });
        submit(&mut server, |a| matches!(a, ActionSemanticV1::Pass { .. }));
        let at_menu = submit(&mut server, |a| matches!(a, ActionSemanticV1::Pass { .. }));
        assert_eq!(at_menu.acting_player, PlayerSeatV1::P1);
        let menu = at_menu.observation.projection.exile_order.as_ref().unwrap();
        assert_eq!((menu.player, menu.source), (PlayerId::P1, bolt));
        assert_eq!(
            menu.outcomes,
            [
                PublicOutcomeV1::Exile,
                PublicOutcomeV1::ExileWithVoidCounter
            ]
        );
        assert!(at_menu.observation.projection.copy_entry.is_none());
        assert_eq!(at_menu.legal_actions.len(), 2);
        let checkpoint = server.active.as_ref().unwrap().snapshot_v5();
        for index in [0u16, 1] {
            let mut prior = None;
            for _ in 0..2 {
                server.active.as_mut().unwrap().restore_v5(&checkpoint);
                server.last_exchange = None;
                let decision = submit(&mut server, |a| {
                    matches!(a, ActionSemanticV1::ChooseEffectOption {
                    source, option_index, option_count: 2, ..
                } if *option_index == index && source.arena_id == bolt.0)
                });
                let session = server.active.as_ref().unwrap();
                let state = session.game_state();
                assert_eq!(state.players[0].life, 17);
                assert_eq!(state.objects.get(bolt).zone, Zone::Exile);
                assert_eq!(
                    crate::eternal_e9b_v1::has_void_counter(state, bolt),
                    index == 1
                );
                assert!(decision.observation.projection.exile_order.is_none());
                let result = (decision, session.privileged_environment_hash());
                if let Some(expected) = prior.replace(result.clone()) {
                    assert_eq!(expected, result);
                }
            }
        }
    }

    /// Reckoner's Bargain sacrifices Gurmag Angler, or Grab the Prize discards
    /// Lightning Bolt. Sanctifier en-Vec and Dauthi Voidwalker both want to exile
    /// that card. The public session asks for the order in the middle of the
    /// payment, when the spell has no receipt yet. Both players can see that
    /// position, in the running game and in the loaded one, and each answer goes on
    /// to the end of the spell.
    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn issue1837_popular_session_asks_in_the_middle_of_a_payment() {
        use crate::engine::{advance_until_decision, step, Action};
        use crate::event::popular_exile_v1::PublicOutcomeV1;
        use crate::ids::{ObjectId, PlayerId};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::policy_surface_v5::PolicySurfaceV5;
        use crate::rl::{ActionSemanticV1, ObservationV5, PlayerSeatV1};
        use crate::state::{GameState, Zone};

        const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

        fn reload(state: &GameState) -> GameState {
            let mut loaded: GameState =
                serde_json::from_str(&serde_json::to_string(state).unwrap()).unwrap();
            // The saved game leaves these two out.
            loaded.observation_journal = state.observation_journal.clone();
            loaded.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
            loaded
        }

        /// What each player sees at the open question.
        fn views(state: &GameState) -> [ObservationV5; 2] {
            let mut state = state.clone();
            let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
            surface.next_decision(&mut state).unwrap();
            SEATS.map(|viewer| {
                crate::rl::observe_policy_v5(&state, &surface, viewer, 0, 0, 0, 1)
                    .unwrap_or_else(|error| panic!("{viewer:?}: {}", error.0))
            })
        }

        fn install(server: &mut LimitedJsonlServerV1, state: GameState) {
            server
                .active
                .as_mut()
                .unwrap()
                .install_fixture_state_preserving_limits_for_test(
                    state,
                    PriorityModeV1::EngineWindowsV1,
                );
        }

        fn current(server: &LimitedJsonlServerV1) -> RlSessionDecisionV1 {
            match server.active.as_ref().unwrap().current_response() {
                RlSessionResponseV1::Decision(decision) => decision,
                other => panic!("expected a public decision, got {other:?}"),
            }
        }

        fn submit(
            server: &mut LimitedJsonlServerV1,
            matches: impl Fn(&ActionSemanticV1) -> bool,
        ) -> RlSessionDecisionV1 {
            let before = current(server);
            let action = before
                .legal_actions
                .iter()
                .find(|action| matches(&action.semantic))
                .unwrap_or_else(|| panic!("unexpected actions {:?}", before.legal_actions));
            let request = LimitedRequestV1::Step {
                schema_version: LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                request_id: format!("payment-{}", before.step),
                episode_id: before.episode_id,
                expected_step: before.step,
                selected_index: action.selected_index,
                selected_action_id: action.stable_id.clone(),
            };
            // A loaded game counts its steps from zero again.
            server.last_exchange = None;
            let reply: LimitedReplyV1 = serde_json::from_str(
                &server.handle_line(&serde_json::to_string(&request).unwrap()),
            )
            .unwrap();
            match reply.body {
                LimitedReplyBodyV1::Decision { decision } => *decision,
                other => panic!("expected a public decision, got {other:?}"),
            }
        }

        fn answer(
            server: &mut LimitedJsonlServerV1,
            index: u16,
            object: ObjectId,
        ) -> RlSessionDecisionV1 {
            submit(server, |action| {
                matches!(action, ActionSemanticV1::ChooseEffectOption {
                    source, option_index, option_count: 2, ..
                } if *option_index == index && source.arena_id == object.0)
            })
        }

        for (player, discards) in SEATS
            .into_iter()
            .flat_map(|seat| [(seat, false), (seat, true)])
        {
            let opponent = player.opponent();
            let mut ready = ready_state_for(player);
            crate::rl::enable_public_shroud_v1(&mut ready);
            for _ in 0..3 {
                put(&mut ready, player, "Island", Zone::Library);
            }
            // The card that pays, and another one, so the player has to choose.
            let (spell, color, from, cards) = if discards {
                let cards = ["Lightning Bolt", "Island"];
                ("Grab the Prize", ManaColor::R, Zone::Hand, cards)
            } else {
                let cards = ["Gurmag Angler", "Llanowar Elves"];
                ("Reckoner's Bargain", ManaColor::B, Zone::Battlefield, cards)
            };
            let [victim, _] = cards.map(|name| put(&mut ready, player, name, from));
            put(&mut ready, opponent, "Sanctifier en-Vec", Zone::Battlefield);
            let voidwalker = put(&mut ready, opponent, "Dauthi Voidwalker", Zone::Battlefield);
            let spell = put(&mut ready, player, spell, Zone::Hand);
            let pool = &mut ready.players[player.index()].mana_pool;
            pool[color.pool_index()] = 1;
            pool[ManaColor::C.pool_index()] = 1;
            let pay = if discards {
                Action::Discard(vec![victim])
            } else {
                Action::ChooseCostTarget(victim)
            };
            // The question never names a card from the hand.
            let asking = if discards { voidwalker } else { victim };

            // The views first: without the repair they name the missing receipt.
            let mut asked = ready.clone();
            for action in [Action::CastSpell(spell), pay] {
                advance_until_decision(&mut asked);
                step(&mut asked, action).unwrap();
            }
            advance_until_decision(&mut asked);
            let seen = views(&asked);
            assert_eq!(views(&reload(&asked)), seen, "{player:?} {discards}");
            for (viewer, view) in SEATS.into_iter().zip(&seen) {
                let what = format!("{player:?} {discards} seen by {viewer:?}");
                let menu = view.projection.exile_order.as_ref();
                assert_eq!(menu.is_some(), viewer == player, "{what}");
                let [row] = view.projection.surface.stack.as_slice() else {
                    panic!("{what}: {:?}", view.projection.surface.stack);
                };
                assert_eq!(row.source.arena_id, spell.0, "{what}");
                assert_eq!(row.controller, PlayerSeatV1::from(player), "{what}");
                assert!(row.targets.is_empty(), "{what}");
                assert!(row.paid_cost_refs.is_empty(), "{what}");
            }

            for index in [0u16, 1] {
                let mut ends = Vec::new();
                for loaded in [false, true] {
                    let what = format!("{player:?} {discards} option {index}, loaded: {loaded}");
                    let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
                    let reset = serde_json::json!({
                        "request_type": "reset",
                        "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                        "request_id": "reset",
                        "episode_id": 1837,
                        "env_seed": 603,
                        "max_physical_decisions": 4096,
                        "max_policy_steps": 4096,
                        "decks": [
                            {"cards": [{"name": "Forest", "count": 40}]},
                            {"cards": [{"name": "Forest", "count": 40}]}
                        ]
                    });
                    let reply: LimitedReplyV1 =
                        serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
                    assert!(matches!(reply.body, LimitedReplyBodyV1::Decision { .. }));

                    install(&mut server, ready.clone());
                    submit(
                        &mut server,
                        |action| matches!(action, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == spell.0),
                    );
                    let mut question = submit(&mut server, |action| match action {
                        ActionSemanticV1::ChooseCostTarget { candidate, .. } => {
                            candidate.arena_id == victim.0
                        }
                        ActionSemanticV1::Discard { cards, .. } => {
                            matches!(cards.as_slice(), [card] if card.arena_id == victim.0)
                        }
                        _ => false,
                    });
                    if loaded {
                        let saved = reload(server.active.as_ref().unwrap().game_state());
                        install(&mut server, saved);
                        question = current(&server);
                    }

                    assert_eq!(question.acting_player, PlayerSeatV1::from(player), "{what}");
                    let projection = &question.observation.projection;
                    assert_eq!(
                        projection.surface.stack,
                        seen[player.index()].projection.surface.stack,
                        "{what}"
                    );
                    let menu = projection.exile_order.as_ref().unwrap();
                    assert_eq!((menu.player, menu.source), (player, asking), "{what}");
                    assert_eq!(
                        menu.outcomes,
                        [
                            PublicOutcomeV1::Exile,
                            PublicOutcomeV1::ExileWithVoidCounter
                        ],
                        "{what}"
                    );
                    let options = question
                        .legal_actions
                        .iter()
                        .map(|action| match &action.semantic {
                            ActionSemanticV1::ChooseEffectOption {
                                source,
                                option_index,
                                option_count: 2,
                                ..
                            } if source.arena_id == asking.0 => *option_index,
                            other => panic!("{what}: {other:?}"),
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(options, [0, 1], "{what}");

                    let paid = answer(&mut server, index, asking);
                    assert_eq!(paid.acting_player, PlayerSeatV1::from(player), "{what}");
                    assert!(paid.observation.projection.exile_order.is_none(), "{what}");
                    let game = server.active.as_ref().unwrap().game_state();
                    assert_eq!(game.objects.get(victim).zone, Zone::Exile, "{what}");
                    assert_eq!(
                        crate::eternal_e9b_v1::has_void_counter(game, victim),
                        index == 1,
                        "{what}"
                    );

                    // The spell is black or red too, so it asks again as it leaves
                    // the stack.
                    for _ in 0..2 {
                        submit(&mut server, |action| {
                            matches!(action, ActionSemanticV1::Pass { .. })
                        });
                    }
                    answer(&mut server, 0, spell);
                    let game = server.active.as_ref().unwrap().game_state();
                    assert!(game.stack.is_empty(), "{what}");
                    // Two cards, and life equal to the Angler's mana value. Or two
                    // cards beside the Island, and 2 damage.
                    let [own, other] = [player, opponent].map(|seat| &game.players[seat.index()]);
                    let expected = if discards { (3, 20, 18) } else { (2, 27, 20) };
                    assert_eq!((own.hand.len(), own.life, other.life), expected, "{what}");
                    ends.push(serde_json::to_string(game).unwrap());
                }
                assert_eq!(ends[0], ends[1], "{player:?} {discards} option {index}");
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn tear_asunder_with_only_enchantment_land_skips_kicker_in_limited_session() {
        use crate::ids::PlayerId;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::rl::ActionSemanticV1;
        use crate::state::{Target, Zone};
        use serde_json::json;

        fn submit(server: &mut LimitedJsonlServerV1, select: impl Fn(&ActionSemanticV1) -> bool) {
            let RlSessionResponseV1::Decision(decision) =
                server.active.as_ref().unwrap().current_response()
            else {
                panic!("expected an active Limited decision");
            };
            let action = decision
                .legal_actions
                .iter()
                .find(|action| select(&action.semantic))
                .unwrap_or_else(|| panic!("unexpected menu: {:?}", decision.legal_actions));
            let step = LimitedRequestV1::Step {
                schema_version: LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                request_id: format!("step-{}", decision.step),
                episode_id: decision.episode_id,
                expected_step: decision.step,
                selected_index: action.selected_index,
                selected_action_id: action.stable_id.clone(),
            };
            let reply: LimitedReplyV1 =
                serde_json::from_str(&server.handle_line(&serde_json::to_string(&step).unwrap()))
                    .unwrap();
            assert!(
                matches!(reply.body, LimitedReplyBodyV1::Decision { .. }),
                "{:?}",
                reply.body
            );
        }

        let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let reset = json!({
            "request_type": "reset",
            "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            "request_id": "reset",
            "episode_id": 7,
            "env_seed": 123,
            "max_physical_decisions": 4096,
            "max_policy_steps": 4096,
            "decks": [
                {"cards": [{"name": "Forest", "count": 40}]},
                {"cards": [{"name": "Forest", "count": 40}]}
            ]
        });
        let initial: LimitedReplyV1 =
            serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
        assert!(matches!(initial.body, LimitedReplyBodyV1::Decision { .. }));

        let mut state = ready_state();
        let spell = put(&mut state, PlayerId::P0, "Tear Asunder", Zone::Hand);
        let saga = put(&mut state, PlayerId::P1, "Urza's Saga", Zone::Battlefield);
        state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
        server
            .active
            .as_mut()
            .unwrap()
            .install_fixture_state_preserving_limits_for_test(
                state,
                PriorityModeV1::EngineWindowsV1,
            );

        submit(&mut server, |action| {
            matches!(action,
                ActionSemanticV1::CastSpell { source, .. } if source.arena_id == spell.0
            )
        });
        let session = server.active.as_ref().unwrap();
        let before = session.current_response();
        let snapshot = session.snapshot_v5();
        let pick_target = |action: &ActionSemanticV1| {
            matches!(action,
                ActionSemanticV1::ChooseTarget { source, .. } if source.arena_id == spell.0
            )
        };
        submit(&mut server, pick_target);
        let session = server.active.as_mut().unwrap();
        let after = session.current_response();
        let after_hash = session.privileged_environment_hash();
        let item = session.game_state().stack.last().unwrap();
        assert!(!item.kicked);
        assert_eq!(item.targets, vec![Target::Object(saga)]);
        session.restore_v5(&snapshot);
        assert_eq!(session.current_response(), before);
        server.last_exchange = None;
        submit(&mut server, pick_target);
        let session = server.active.as_ref().unwrap();
        assert_eq!(session.current_response(), after);
        assert_eq!(session.privileged_environment_hash(), after_hash);
        for _ in 0..2 {
            submit(&mut server, |action| {
                matches!(action, ActionSemanticV1::Pass { .. })
            });
        }
        assert_eq!(
            server
                .active
                .as_ref()
                .unwrap()
                .game_state()
                .objects
                .get(saga)
                .zone,
            Zone::Exile
        );
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn limited_jsonl_server_omitted_max_stack_objects_never_halts_past_600_items() {
        use crate::mana::ManaColor;
        use crate::rl::ActionSemanticV1;
        use serde_json::json;

        let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
        let reset = json!({
            "request_type": "reset",
            "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            "request_id": "reset",
            "episode_id": 7,
            "env_seed": 123,
            "max_physical_decisions": 4096,
            "max_policy_steps": 4096,
            "decks": [
                {"cards": [{"name": "Plains", "count": 40}]},
                {"cards": [{"name": "Plains", "count": 40}]}
            ]
        });
        let initial: LimitedReplyV1 =
            serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
        assert!(matches!(initial.body, LimitedReplyBodyV1::Decision { .. }));

        let (mut state, monolith) = zirda_monolith_stack_for_limited_jsonl(640);
        state.players[0].mana_pool[ManaColor::C.pool_index()] += 1;
        let session = server.active.as_mut().unwrap();
        assert_eq!(session.max_stack_objects(), None);
        session.install_fixture_state_preserving_limits_for_test(
            state,
            PriorityModeV1::EngineWindowsV1,
        );
        let RlSessionResponseV1::Decision(decision) = session.current_response() else {
            panic!("expected uncapped decision at 640 stack items");
        };
        let action = decision
            .legal_actions
            .iter()
            .find(|action| {
                matches!(
                    &action.semantic,
                    ActionSemanticV1::ActivateAbility {
                        source,
                        ability_index: 0,
                        ..
                    } if source.arena_id == monolith.0
                )
            })
            .expect("Basalt Monolith untap ability offered");
        let step = json!({
            "request_type": "step",
            "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
            "request_id": "step-1",
            "episode_id": decision.episode_id,
            "expected_step": decision.step,
            "selected_index": action.selected_index,
            "selected_action_id": action.stable_id,
        });
        let reply: LimitedReplyV1 =
            serde_json::from_str(&server.handle_line(&step.to_string())).unwrap();
        assert!(matches!(reply.body, LimitedReplyBodyV1::Decision { .. }));
        let active = server.active.as_ref().unwrap();
        assert_eq!(active.game_state().stack.len(), 641);
        assert_eq!(active.game_state().engine.halted, None);
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn limited_jsonl_server_enforces_max_stack_objects_16_and_128() {
        use crate::engine::UnsupportedMechanic;
        use crate::mana::ManaColor;
        use crate::rl::{ActionSemanticV1, TerminalClassificationV1, TerminalOutcomeV1};
        use serde_json::json;

        for cap in [16u32, 128u32] {
            let mut server = LimitedJsonlServerV1::new_with_public_shroud_v1();
            let reset = json!({
                "request_type": "reset",
                "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                "request_id": "reset",
                "episode_id": 7,
                "env_seed": 123,
                "max_physical_decisions": 4096,
                "max_policy_steps": 4096,
                "max_stack_objects": cap,
                "decks": [
                    {"cards": [{"name": "Plains", "count": 40}]},
                    {"cards": [{"name": "Plains", "count": 40}]}
                ]
            });
            let initial: LimitedReplyV1 =
                serde_json::from_str(&server.handle_line(&reset.to_string())).unwrap();
            assert!(matches!(initial.body, LimitedReplyBodyV1::Decision { .. }));

            let (mut state, monolith) = zirda_monolith_stack_for_limited_jsonl(cap as usize);
            state.players[0].mana_pool[ManaColor::C.pool_index()] += 1;
            let session = server.active.as_mut().unwrap();
            assert_eq!(session.max_stack_objects(), Some(cap));
            session.install_fixture_state_preserving_limits_for_test(
                state,
                PriorityModeV1::EngineWindowsV1,
            );
            let RlSessionResponseV1::Decision(decision) = session.current_response() else {
                panic!("expected decision at exact cap {cap}");
            };
            assert_eq!(session.game_state().stack.len(), cap as usize);
            let action = decision
                .legal_actions
                .iter()
                .find(|action| {
                    matches!(
                        &action.semantic,
                        ActionSemanticV1::ActivateAbility {
                            source,
                            ability_index: 0,
                            ..
                        } if source.arena_id == monolith.0
                    )
                })
                .expect("Basalt Monolith untap ability offered");
            let step = json!({
                "request_type": "step",
                "schema_version": LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
                "request_id": "step-1",
                "episode_id": decision.episode_id,
                "expected_step": decision.step,
                "selected_index": action.selected_index,
                "selected_action_id": action.stable_id,
            });
            let reply: LimitedReplyV1 =
                serde_json::from_str(&server.handle_line(&step.to_string())).unwrap();
            match reply.body {
                LimitedReplyBodyV1::Terminal { terminal } => {
                    assert_eq!(terminal.terminal_outcome, TerminalOutcomeV1::Halted);
                    assert_eq!(
                        terminal.terminal_classification,
                        TerminalClassificationV1::Halted
                    );
                    assert_eq!(
                        terminal.terminal_reason,
                        format!("engine_halted:StackSizeCapExceeded:source:{}", monolith.0)
                    );
                }
                other => panic!("expected terminal halt over cap {cap}, got {other:?}"),
            }
            let active = server.active.as_ref().unwrap();
            assert_eq!(active.game_state().stack.len(), cap as usize + 1);
            assert_eq!(
                active.game_state().engine.halted,
                Some((UnsupportedMechanic::StackSizeCapExceeded, monolith))
            );
        }
    }

    /// c4 rows 25 and 26 (round 12): an opening deal that crosses the work
    /// bound ends the reset there. The halted world gets none of the reset's
    /// setup (Foundations combat first), and the session's first response is
    /// the terminal. Below that point the reset sets combat up as before.
    #[test]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn a_crossing_in_the_opening_deal_writes_no_reset_setup() {
        use crate::ids::PlayerId;
        let forest = card_id_by_name("Forest").unwrap();
        let elves = card_id_by_name("Llanowar Elves").unwrap();
        let cards = [vec![forest; 20], vec![elves; 20]].concat();
        let identity = content_identity(&cards);
        let reset = || {
            RlEpisodeSessionV1::reset_with_custom_decks_companions_london_shroud_stack_cap_and_effect_rows_v1(
                7,
                123,
                8192,
                16384,
                None,
                PlayerId::P0,
                [identity.clone(), identity.clone()],
                [&cards, &cards],
                [None, None],
                None,
                PriorityModeV1::EngineWindowsV1,
                true,
                true,
                true,
                false,
            )
        };
        let fit = reset().unwrap();
        assert!(fit.game_state().engine.combat.foundations_v1.is_some());
        // Each bound below the deal's own charges makes one of them the
        // crossing (the deal of 2 x 7 cards charges more than 13 steps).
        for bound in [0, 1, 6, 13] {
            let crossed = crate::step_bound_v1::with_bound_v1(bound, || reset().unwrap());
            let state = crossed.game_state();
            assert!(
                state.engine.combat.foundations_v1.is_none(),
                "bound {bound}: combat set up after the crossing"
            );
            assert!(
                matches!(crossed.current_response(), RlSessionResponseV1::Terminal(_)),
                "bound {bound}: the first response is not the terminal"
            );
        }
    }
}
