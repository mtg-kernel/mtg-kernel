//! Adapted from WillWroble/mtg-kernel at 440881b7cae58c325ade56a5b772ef0b5166ec34.
//! See LICENSE.txt and docs/licenses/magezero.txt (MIT). Opponent hand filtering
//! happens before interning nodes, including shared leaves, in this port.
//!
//! A port of MageZero's XMage graph state encoder (`StateEncoder.processState`,
//! `WillWroble/mage` branch `graph-encoder`) onto the kernel's `GameState`.
//!
//! [`encode_decision_v1`] builds, for the state in which one policy decision is
//! encoded, the arrays corresponding to one `LabeledStateWriter` state: node ids
//! (`indexFor(hash64(name))`), node values, child/parent edges in local indices
//! with hashed labels, and the candidate node of every legal action in the
//! order the policy scores them, plus the decision type (`ActionEncoder.
//! ActionType` ordinal). See docs/research/paper_ppo_trainer_v1.md.
//!
//! As in Java each UUID key identifies one node. Entities have a `name`
//! leaf. Leaves are shared by name and numeric leaves by `name@num`.
//! The last label on a (parent, child) pair wins. Local indices follow
//! visible insertion order so a private change of copy cannot be inferred
//! from the sort position of an arena-derived UUID.
//!
//! Where the kernel has XMage's concept the string is XMage's (types, step
//! names, counter names, mana symbols, keyword rule texts, card names,
//! `Cast X` / `Play X`). Where it has no text, a deterministic substitute keeps
//! XMage's sharing: an ability's name is `card#kind index` (spec §2), an effect
//! leaf is the `Debug` text of its `EffectOp` (one leaf per effect of a
//! sequence), a cost leaf the `Debug` text of its `CostComponent`, a static rule
//! its `CardDef` field name with a `field:value` leaf.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::card_def::{CardDef, CardType, CostComponent, Keywords, Subtype, TargetSpec, CARD_DEFS};
use crate::engine::{self, Action, Decision};
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::mana::{Cost, ManaColor, Pip};
use crate::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5, PolicySurfaceV5};
use crate::rl::{ActionSemanticV1, CorePolicyActionCandidateV1};
use crate::state::{GameState, StackItem, StackItemKind, Step, Target, Zone};
use crate::surface::{SurfaceAction, SurfaceDecision};

/// A literal feature string with its hash, computed once per call site.
macro_rules! lit {
    ($s:literal) => {{
        static FEAT: std::sync::LazyLock<Feat> = std::sync::LazyLock::new(|| Feat::of($s));
        (*FEAT, $s)
    }};
}

// ---------------------------------------------------------------- hashing ---

const GLOBAL_SEED: u64 = 0x9E37_79B1_85EB_CA87;
const TABLE_SIZE: i64 = i32::MAX as i64;

/// `StateEncoder.mix64`.
pub fn mix64(z: u64) -> u64 {
    let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// `StateEncoder.hash64`: the UTF-8 bytes, little-endian 8-byte words.
pub fn hash64(s: &str) -> u64 {
    let data = s.as_bytes();
    let mut h = mix64(GLOBAL_SEED ^ (data.len() as u64).wrapping_mul(GLOBAL_SEED));
    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        let k = u64::from_le_bytes(chunk.try_into().expect("eight bytes"));
        h ^= mix64(k);
        h = h
            .rotate_left(27)
            .wrapping_mul(GLOBAL_SEED)
            .wrapping_add(0x1656_67B1_9E37_79F9);
    }
    let mut k = 0u64;
    for (i, &b) in chunks.remainder().iter().enumerate() {
        k ^= u64::from(b) << (8 * i);
    }
    h ^= mix64(k);
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^ (h >> 33)
}

/// `StateEncoder.indexFor` (Java `long` arithmetic, so `Long.MIN_VALUE` keeps
/// its sign).
pub fn index_for(h: u64) -> i32 {
    let mut h = h as i64;
    if h < 0 {
        h = h.wrapping_neg();
    }
    (h % TABLE_SIZE) as i32
}

/// The id XMage stores for a leaf name or edge label (`vocab.feature_id`).
pub fn feature_id(s: &str) -> i32 {
    index_for(hash64(s))
}

/// Java `String.hashCode` (UTF-16 code units).
fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

/// A `java.util.UUID`; the derived order is `UUID.compareTo` (signed most-,
/// then least-significant bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JavaUuid {
    msb: i64,
    lsb: i64,
}

impl JavaUuid {
    /// `StateEncoder.stringToUUID`.
    pub fn of(s: &str) -> Self {
        let h = hash64(s);
        JavaUuid {
            msb: h as i64,
            lsb: mix64(h) as i64,
        }
    }

    /// `new UUID(0, text.hashCode())`.
    fn of_java_hash(s: &str) -> Self {
        JavaUuid {
            msb: 0,
            lsb: i64::from(java_string_hash(s)),
        }
    }

    /// `UUID.toString`.
    fn java_string(self) -> String {
        let (m, l) = (self.msb as u64, self.lsb as u64);
        format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            m >> 32,
            (m >> 16) & 0xffff,
            m & 0xffff,
            l >> 48,
            l & 0xffff_ffff_ffff
        )
    }
}

fn game_root_id() -> JavaUuid {
    JavaUuid::of("GameRootId")
}
fn stop_choosing_id() -> JavaUuid {
    JavaUuid::of_java_hash("stop choosing flag")
}
fn pass_ability_id() -> JavaUuid {
    JavaUuid::of_java_hash("Pass")
}

// ------------------------------------------------------------------ graph ---

/// `FeatureGraph.Node.Type`, with the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeType {
    Player,
    Zone,
    StackObject,
    Permanent,
    Card,
    Ability,
}

impl NodeType {
    fn name(self) -> &'static str {
        match self {
            NodeType::Player => "PLAYER",
            NodeType::Zone => "ZONE",
            NodeType::StackObject => "STACK_OBJECT",
            NodeType::Permanent => "PERMANENT",
            NodeType::Card => "CARD",
            NodeType::Ability => "ABILITY",
        }
    }

    fn feat(self) -> Feat {
        match self {
            NodeType::Player => lit!("PLAYER").0,
            NodeType::Zone => lit!("ZONE").0,
            NodeType::StackObject => lit!("STACK_OBJECT").0,
            NodeType::Permanent => lit!("PERMANENT").0,
            NodeType::Card => lit!("CARD").0,
            NodeType::Ability => lit!("ABILITY").0,
        }
    }
}

/// A feature string hashed once: its id and its leaf key (`stringToUUID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Feat {
    id: i32,
    key: JavaUuid,
}

impl Feat {
    fn of(s: &str) -> Self {
        let h = hash64(s);
        Feat {
            id: index_for(h),
            key: JavaUuid {
                msb: h as i64,
                lsb: mix64(h) as i64,
            },
        }
    }
}

/// `stringToUUID` of formatted text, through a reused buffer.
fn key_fmt(args: std::fmt::Arguments<'_>) -> JavaUuid {
    thread_local! {
        static SCRATCH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    SCRATCH.with(|scratch| {
        let mut s = scratch.borrow_mut();
        s.clear();
        let _ = s.write_fmt(args);
        JavaUuid::of(&s)
    })
}

/// The id of an edge label; the frequent ones are hashed once.
fn label_id(edge: &str) -> i32 {
    match edge {
        "NONE" => lit!("NONE").0.id,
        "name" => lit!("name").0.id,
        "static" => lit!("static").0.id,
        other => feature_id(other),
    }
}

/// A `HashMap` hasher for keys that are already uniform hashes.
#[derive(Default)]
struct UuidHasher(u64);

impl std::hash::Hasher for UuidHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    fn write_i64(&mut self, v: i64) {
        self.0 = (self.0.rotate_left(29) ^ v as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

type UuidMap<V> = HashMap<JavaUuid, V, std::hash::BuildHasherDefault<UuidHasher>>;

struct Node {
    id: i32,
    value: i32,
    /// `HashMap<UUID, String>` in Java: one label per child (node index,
    /// label id), later puts win.
    children: Vec<(u32, i32)>,
}

/// `FeatureGraph` plus `StateEncoder`'s `addNode` / `addFeature`.
struct Builder {
    index: UuidMap<u32>,
    nodes: Vec<Node>,
    /// Debug only: each node's Java `Node.name`, each label id's text.
    names: Option<(Vec<String>, HashMap<i32, String>)>,
    /// The last parent looked up (most edges share it with the one before).
    last_parent: Option<(JavaUuid, u32)>,
}

impl Builder {
    fn new(debug: bool) -> Self {
        let mut g = Builder {
            index: UuidMap::default(),
            nodes: Vec::with_capacity(1024),
            names: debug.then(|| (Vec::new(), HashMap::new())),
            last_parent: None,
        };
        // `new Node("root", 0, 0)`: id 0, which dataset.TYPE_IDS maps to ROOT.
        g.insert(game_root_id(), 0, 0, "root");
        g
    }

    fn contains(&self, key: JavaUuid) -> bool {
        self.index.contains_key(&key)
    }

    fn insert(&mut self, key: JavaUuid, id: i32, value: i32, name: &str) -> u32 {
        let i = self.nodes.len() as u32;
        self.index.insert(key, i);
        self.nodes.push(Node {
            id,
            value,
            children: Vec::new(),
        });
        if let Some((names, _)) = &mut self.names {
            names.push(name.to_string());
        }
        i
    }

    fn link(&mut self, parent: JavaUuid, child: u32, edge: &str) {
        let parent = match self.last_parent {
            Some((key, i)) if key == parent => i,
            _ => match self.index.get(&parent) {
                Some(&i) => {
                    self.last_parent = Some((parent, i));
                    i
                }
                // Java logs a missing parent and drops the edge.
                None => return,
            },
        };
        let label = label_id(edge);
        if let Some((_, labels)) = &mut self.names {
            labels.entry(label).or_insert_with(|| edge.to_string());
        }
        let children = &mut self.nodes[parent as usize].children;
        if let Some(slot) = children.iter_mut().find(|(c, _)| *c == child) {
            slot.1 = label;
        } else {
            children.push((child, label));
        }
    }

    /// `addFeature(name, id, parentId, edge)` with the name's id given:
    /// true iff the node is new.
    fn feature_id_key(
        &mut self,
        name: &str,
        id: i32,
        key: JavaUuid,
        parent: JavaUuid,
        edge: &str,
    ) -> bool {
        let (child, new) = match self.index.get(&key) {
            Some(&i) => (i, false),
            None => (self.insert(key, id, 0, name), true),
        };
        self.link(parent, child, edge);
        new
    }

    /// `addFeature(name, parentId, edge)` for a pre-hashed name.
    fn feat(&mut self, (f, name): (Feat, &str), parent: JavaUuid, edge: &str) {
        self.feature_id_key(name, f.id, f.key, parent, edge);
    }

    /// `addFeature(name, parentId)`.
    fn feature(&mut self, name: &str, parent: JavaUuid) {
        self.feat((Feat::of(name), name), parent, "NONE");
    }

    /// A pre-hashed leaf: `addFeature` or `addNumericFeature`.
    fn leaf(&mut self, leaf: &Leaf, parent: JavaUuid, edge: &str) {
        match leaf.numeric {
            Some(value) => self.numeric_key(&leaf.text, leaf.id, value, leaf.key, parent),
            None => {
                self.feature_id_key(&leaf.text, leaf.id, leaf.key, parent, edge);
            }
        }
    }

    /// `addNumericFeature(name, num, parentId)` with the leaf key given.
    fn numeric_key(&mut self, name: &str, id: i32, num: i32, key: JavaUuid, parent: JavaUuid) {
        let child = match self.index.get(&key) {
            Some(&i) => i,
            None => self.insert(key, id, num, name),
        };
        self.link(parent, child, "NONE");
    }

    /// `addNumericFeature(name, num, parentId)`.
    fn numeric(&mut self, name: &str, num: i32, parent: JavaUuid) {
        let key = key_fmt(format_args!("{name}@{num}"));
        let id = if self.contains(key) {
            0
        } else {
            feature_id(name)
        };
        self.numeric_key(name, id, num, key, parent);
    }

    /// `addNode(type, name, id, parentId, edge)`.
    fn node(
        &mut self,
        ty: NodeType,
        name: &str,
        key: JavaUuid,
        parent: JavaUuid,
        edge: &str,
    ) -> bool {
        if let Some(&i) = self.index.get(&key) {
            self.link(parent, i, edge);
            return false;
        }
        self.node_feat(ty, (Feat::of(name), name), key, parent, edge)
    }

    /// `addNode` with a pre-hashed name; the name is hashed only if new.
    fn node_feat(
        &mut self,
        ty: NodeType,
        name: (Feat, &str),
        key: JavaUuid,
        parent: JavaUuid,
        edge: &str,
    ) -> bool {
        if !self.feature_id_key(ty.name(), ty.feat().id, key, parent, edge) {
            return false;
        }
        self.feat(name, key, "name");
        true
    }
}

// ----------------------------------------------------------------- output ---

/// `ActionEncoder.ActionType`, in ordinal order (`/row` column 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionTypeV1 {
    Priority = 0,
    ChooseNum = 1,
    ChooseTarget = 3,
    MakeChoice = 4,
    ChooseUse = 5,
}

impl DecisionTypeV1 {
    pub fn name(self) -> &'static str {
        match self {
            DecisionTypeV1::Priority => "PRIORITY",
            DecisionTypeV1::ChooseNum => "CHOOSE_NUM",
            DecisionTypeV1::ChooseTarget => "CHOOSE_TARGET",
            DecisionTypeV1::MakeChoice => "MAKE_CHOICE",
            DecisionTypeV1::ChooseUse => "CHOOSE_USE",
        }
    }
}

/// What one legal action is scored on. XMage keeps CHOOSE_USE visits in the
/// row (`useFalseVisits`, `useTrueVisits`), not on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateV1 {
    Node(u32),
    UseFalse,
    UseTrue,
}

/// One state as `LabeledStateWriter` writes it, with the candidates of the
/// session's legal actions in their scoring order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmageGraphV1 {
    pub ids: Vec<i32>,
    pub values: Vec<i32>,
    pub edge_child: Vec<i32>,
    pub edge_parent: Vec<i32>,
    pub edge_label: Vec<i32>,
    pub decision_type: DecisionTypeV1,
    pub candidates: Vec<CandidateV1>,
    /// Only when asked: each node's Java `Node.name` and each edge's label.
    pub debug: Option<XmageGraphDebugV1>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmageGraphDebugV1 {
    pub node_names: Vec<String>,
    pub edge_labels: Vec<String>,
    pub actions: Vec<String>,
}

// ---------------------------------------------------------------- decision ---

/// The deciding player's choices in the action in progress
/// (`PlayerHistory`): XMage clears them at every priority.
#[derive(Default)]
struct Micro {
    targets: Vec<TargetKey>,
    choices: Vec<String>,
    uses: Vec<bool>,
    nums: Vec<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKey {
    Object(ObjectId),
    Player(PlayerId),
    Stack(StackItemId),
    Stop,
}

impl From<Target> for TargetKey {
    fn from(t: Target) -> Self {
        match t {
            Target::Object(o) => TargetKey::Object(o),
            Target::Player(p) => TargetKey::Player(p),
            Target::StackItem(s) => TargetKey::Stack(s),
        }
    }
}

/// Combat as XMage would show it mid-declaration: XMage declares each
/// attacker (blocker) as soon as it is decided. Replaceable by the combat
/// branch's per-creature decisions.
#[derive(Default)]
struct CombatOverlay {
    /// Attackers already declared in the scan, with their defender.
    attacking: Vec<(ObjectId, TargetKey)>,
    blocks: Vec<(ObjectId, ObjectId)>,
    passed: Vec<ObjectId>,
}

struct DecisionInfo {
    ty: DecisionTypeV1,
    text: String,
    source: Option<ObjectId>,
    /// Option kind for MAKE_CHOICE / CHOOSE_NUM option nodes.
    option_kind: &'static str,
}

/// Today's attacker/blocker inclusion scan as XMage's one-creature-at-a-time
/// target choice (`selectAttackersOneAtATime` / `selectBlockersOneAtATime`):
/// the decision, its micro history and the creatures already declared.
fn combat_inclusion_v1(
    state: &GameState,
    surface: &PolicySurfaceV5,
    decision: &PolicyDecisionV5,
    micro: &mut Micro,
    overlay: &mut CombatOverlay,
) -> Option<DecisionInfo> {
    let blocks = surface
        .harness_public_context()
        .blockers
        .map(|b| b.accumulated)
        .unwrap_or_default();
    overlay.blocks.extend(blocks);
    let (answered, selected) = surface.combat_scan_progress_v1().unwrap_or((&[], &[]));
    match decision {
        PolicyDecisionV5::AttackerInclusion {
            player, attacker, ..
        } => {
            for &id in answered {
                micro.targets.push(if selected.contains(&id) {
                    TargetKey::Player(player.opponent())
                } else {
                    TargetKey::Stop
                });
            }
            let defender = TargetKey::Player(player.opponent());
            overlay
                .attacking
                .extend(selected.iter().map(|&a| (a, defender)));
            overlay.passed.extend_from_slice(answered);
            Some(DecisionInfo {
                ty: DecisionTypeV1::ChooseTarget,
                text: "attack with: {this} ?:Choose a target:player, planeswalker, or battle to attack"
                    .into(),
                source: Some(*attacker),
                option_kind: "",
            })
        }
        PolicyDecisionV5::BlockerInclusion {
            attacker, blocker, ..
        } => {
            for &id in answered {
                micro.targets.push(if selected.contains(&id) {
                    TargetKey::Object(*attacker)
                } else {
                    TargetKey::Stop
                });
            }
            overlay
                .blocks
                .extend(selected.iter().map(|&b| (b, *attacker)));
            overlay.passed.extend_from_slice(answered);
            let _ = state;
            Some(DecisionInfo {
                ty: DecisionTypeV1::ChooseTarget,
                text:
                    "choose which creature to block for {this}:Choose a target:attacking creature"
                        .into(),
                source: Some(*blocker),
                option_kind: "",
            })
        }
        // XMage combat (`CombatDecisionsV1::Xmage`): the same one-creature-at-a-time
        // target choices, the answers so far read from the scan.
        PolicyDecisionV5::AttackerTarget { attacker, .. } => {
            let progress = surface.xmage_attack_progress_v1()?;
            for &(id, defender) in &progress.decided {
                micro
                    .targets
                    .push(defender.map_or(TargetKey::Stop, TargetKey::from));
                overlay.passed.push(id);
                if let Some(d) = defender {
                    overlay.attacking.push((id, d.into()));
                }
            }
            Some(DecisionInfo {
                ty: DecisionTypeV1::ChooseTarget,
                text: "attack with: {this} ?:Choose a target:player, planeswalker, or battle to attack"
                    .into(),
                source: Some(*attacker),
                option_kind: "",
            })
        }
        PolicyDecisionV5::BlockerTarget { blocker, .. } => {
            let progress = surface.xmage_block_progress_v1()?;
            for &(id, attacker) in &progress.decided {
                micro
                    .targets
                    .push(attacker.map_or(TargetKey::Stop, TargetKey::Object));
                overlay.passed.push(id);
                if let Some(a) = attacker {
                    overlay.blocks.push((id, a));
                }
            }
            Some(DecisionInfo {
                ty: DecisionTypeV1::ChooseTarget,
                text:
                    "choose which creature to block for {this}:Choose a target:attacking creature"
                        .into(),
                source: Some(*blocker),
                option_kind: "",
            })
        }
        PolicyDecisionV5::Surface(_) => None,
    }
}

fn card_name(state: &GameState, id: ObjectId) -> &str {
    state
        .objects
        .try_get(id)
        .map_or("Null", |o| match o.name.as_str() {
            // A face-up copy of a face-down creature has no name.
            crate::copy_entry_v1::FACE_DOWN_FORM => "",
            name => name,
        })
}

/// The name of a definition that a face-up object shows. The form of a
/// face-down creature is then a copy of one, and has no name.
fn shown_name(card_def: u16) -> &'static str {
    if crate::copy_entry_v1::is_face_down_form(card_def) {
        ""
    } else {
        CARD_DEFS[usize::from(card_def)].name
    }
}

/// The name of a face-down object if `viewer` may not look at its card
/// (406.3, 708.5; #1724), as the ordinary view names it. Otherwise `None`.
fn hidden_name(state: &GameState, viewer: PlayerId, id: ObjectId) -> Option<&'static str> {
    let face = state.objects.try_get(id)?.v4.face_down_v1?;
    (face.lookers & (1 << viewer.index()) == 0).then_some(if face.disguised {
        "Face-down creature"
    } else {
        "Face-down card"
    })
}

/// `hidden_name` for the object as it was in `zone` with
/// `zone_change_count`. A face-down spell that became a permanent is still
/// hidden. A face-down spell or permanent that went anywhere else was
/// revealed (708.9), so its name stays, whatever its card does later.
fn hidden_name_at(
    state: &GameState,
    viewer: PlayerId,
    id: ObjectId,
    zone: Zone,
    zone_change_count: u32,
) -> Option<&'static str> {
    let live = state.objects.try_get(id)?;
    let resolved = zone == Zone::Stack
        && live.zone == Zone::Battlefield
        && zone_change_count.checked_add(1) == Some(live.zone_change_count);
    if live.zone_change_count == zone_change_count || resolved {
        hidden_name(state, viewer, id)
    } else {
        None
    }
}

/// `hidden_name` for the source of a stack object.
fn hidden_source_name(
    state: &GameState,
    viewer: PlayerId,
    item: &StackItem,
) -> Option<&'static str> {
    let (zone, count) = match (&item.v4.ability_source_contract, &item.v4.source_contract) {
        (Some(ability), _) => (ability.zone, ability.zone_change_count),
        (None, Some(spell)) => (spell.zone, spell.zone_change_count),
        (None, None) => return hidden_name(state, viewer, item.source),
    };
    hidden_name_at(state, viewer, item.source, zone, count)
}

/// The name of an object for `viewer`.
fn seen_name(state: &GameState, viewer: PlayerId, id: ObjectId) -> &str {
    hidden_name(state, viewer, id).unwrap_or_else(|| card_name(state, id))
}

fn seen_source_name<'a>(state: &'a GameState, viewer: PlayerId, item: &StackItem) -> &'a str {
    if left_as_face_up_form(state, item) {
        return "";
    }
    hidden_source_name(state, viewer, item).unwrap_or_else(|| card_name(state, item.source))
}

/// Whether the source of an ability was a face-up copy of a face-down creature
/// and has left since. The ability keeps the nameless source that it had
/// (113.7a), but the card has its own name again. The saved source of a
/// permanent that was itself face down has its real definition.
fn left_as_face_up_form(state: &GameState, item: &StackItem) -> bool {
    item.v4.ability_source_contract.is_some_and(|source| {
        crate::copy_entry_v1::is_face_down_form(source.card_def)
            && state
                .objects
                .try_get(source.source)
                .is_some_and(|live| live.zone_change_count != source.zone_change_count)
    })
}

/// The name of an activated ability. A granted ability's index counts the
/// printed abilities before it, so a hidden card's index is left out.
fn activated_sub(name: &str, index: u8, hidden: bool) -> String {
    if hidden {
        format!("{name}#activated")
    } else {
        format!("{name}#activated{index}")
    }
}

/// The substitute for the rules text of the ability an object is using now
/// (XMage `source.getRule()`): `card#spell`, `card#activated i`,
/// `card#triggered`, by what the kernel has pending or on the stack.
fn rule_sub(state: &GameState, viewer: PlayerId, id: ObjectId) -> String {
    let name = seen_name(state, viewer, id);
    if let Some(a) = state
        .engine
        .pending_activation
        .as_ref()
        .filter(|a| a.source == id)
    {
        let hidden = hidden_name(state, viewer, id).is_some();
        return activated_sub(name, a.ability_index, hidden);
    }
    if state
        .engine
        .pending_cast
        .as_ref()
        .is_some_and(|c| c.spell == id)
    {
        return format!("{name}#spell");
    }
    let item = state
        .engine
        .pending_effect
        .as_ref()
        .map(|p| &p.resolving_item)
        .filter(|i| i.source == id)
        .or_else(|| state.stack.iter().rev().find(|i| i.source == id));
    match item {
        Some(item) => stack_rule_sub(state, viewer, item),
        None => name.to_string(),
    }
}

fn stack_rule_sub(state: &GameState, viewer: PlayerId, item: &StackItem) -> String {
    let name = seen_source_name(state, viewer, item);
    match item.kind {
        StackItemKind::Spell => format!("{name}#spell"),
        StackItemKind::ActivatedAbility => activated_sub(
            name,
            item.v4.activated_ability_index.unwrap_or(0),
            hidden_source_name(state, viewer, item).is_some(),
        ),
        StackItemKind::TriggeredAbility => format!("{name}#triggered"),
        StackItemKind::MadnessOffer => format!("{name}#madness"),
    }
}

/// The deciding player's partial progress through the cast, activation or
/// effect in progress (spec §2a).
fn pending_micro(state: &GameState, surface: &PolicySurfaceV5, actor: PlayerId, micro: &mut Micro) {
    if let Some(cast) = state
        .engine
        .pending_cast
        .as_ref()
        .filter(|c| c.controller == actor)
    {
        if let Some(mode) = cast.cast_mode {
            micro.choices.push(format!("{mode:?}"));
        }
        if let Some(kicked) = cast.kicked {
            micro.uses.push(kicked);
        }
        if let Some(mode) = cast.mode_chosen {
            micro.nums.push(i32::from(mode));
        }
        micro
            .targets
            .extend(cast.targets_chosen.iter().map(|&t| TargetKey::from(t)));
        micro
            .targets
            .extend(cast.sacrifice_chosen.iter().map(|&o| TargetKey::Object(o)));
        if let Some(discarded) = &cast.additional_cost_discarded {
            micro
                .targets
                .extend(discarded.iter().map(|&o| TargetKey::Object(o)));
        }
    }
    if let Some(act) = state
        .engine
        .pending_activation
        .as_ref()
        .filter(|a| a.controller == actor)
    {
        micro
            .targets
            .extend(act.targets_chosen.iter().map(|&t| TargetKey::from(t)));
        micro.targets.extend(
            act.object_cost_chosen
                .iter()
                .map(|b| TargetKey::Object(b.object)),
        );
        if let Some(discarded) = &act.cost_discard_paid {
            micro
                .targets
                .extend(discarded.iter().map(|&o| TargetKey::Object(o)));
        }
    }
    if let Some(crate::effect::PendingEffectChoice::SelectTargets {
        player, selected, ..
    }) = state
        .engine
        .pending_effect
        .as_ref()
        .and_then(|p| p.choice.as_ref())
    {
        if *player == actor {
            micro
                .targets
                .extend(selected.iter().map(|c| TargetKey::from(c.target)));
        }
    }
    let context = surface.harness_public_context();
    if let Some(discard) = context.discard.filter(|d| d.player == actor) {
        micro
            .targets
            .extend(discard.chosen.iter().map(|&o| TargetKey::Object(o)));
    }
    if context
        .optional_cost
        .is_some_and(|o| o.stage == crate::surface_v2::OptionalCostStagePublicV2::Which)
    {
        micro.uses.push(true);
    }
}

fn target_spec_text(state: &GameState, source: ObjectId) -> String {
    let spec = state
        .engine
        .pending_cast
        .as_ref()
        .filter(|c| c.spell == source)
        .map(|c| c.target_spec)
        .or_else(|| {
            state
                .engine
                .pending_activation
                .as_ref()
                .filter(|a| a.source == source)
                .map(|a| a.target_spec)
        });
    spec.map_or_else(|| "target".to_string(), |s| format!("{s:?}"))
}

fn classify(state: &GameState, viewer: PlayerId, decision: &Decision) -> DecisionInfo {
    use DecisionTypeV1 as T;
    let info = |ty, text: String, source: Option<ObjectId>, option_kind| DecisionInfo {
        ty,
        text,
        source,
        option_kind,
    };
    let target = |source: ObjectId, name: String| {
        info(
            T::ChooseTarget,
            format!("{}:Choose a target:{name}", rule_sub(state, viewer, source)),
            Some(source),
            "",
        )
    };
    let use_ = |kind: &str, source: ObjectId| {
        info(
            T::ChooseUse,
            format!("{kind}:{}", rule_sub(state, viewer, source)),
            Some(source),
            "",
        )
    };
    let choice = |kind: &'static str, source: Option<ObjectId>| {
        let text = source.map_or_else(
            || kind.to_string(),
            |s| format!("{kind}:{}", rule_sub(state, viewer, s)),
        );
        info(T::MakeChoice, text, None, kind)
    };
    match decision {
        Decision::CastSpellOrPass { .. } => info(T::Priority, "priority".into(), None, ""),
        Decision::ChooseTargets { spell, .. }
        | Decision::ChooseVariableCastTargets { spell, .. } => {
            target(*spell, target_spec_text(state, *spell))
        }
        Decision::ChooseCostTargets {
            source, cost_kind, ..
        } => target(*source, format!("{cost_kind:?}")),
        Decision::ChooseEffectTargets { source, .. } => {
            let purpose = match state
                .engine
                .pending_effect
                .as_ref()
                .and_then(|p| p.choice.as_ref())
            {
                Some(crate::effect::PendingEffectChoice::SelectTargets { purpose, .. }) => {
                    target_purpose_text(purpose)
                }
                _ => "target".into(),
            };
            target(*source, purpose)
        }
        Decision::ChooseAttackTarget { attacker, .. } => info(
            T::ChooseTarget,
            "attack with: {this} ?:Choose a target:player, planeswalker, or battle to attack"
                .into(),
            Some(*attacker),
            "",
        ),
        Decision::Discard { .. } => {
            let source = state
                .engine
                .pending_discard
                .as_ref()
                .and_then(|d| match &d.resume {
                    engine::DiscardResume::FinishCast {
                        source_contract, ..
                    } => Some(source_contract.source),
                    engine::DiscardResume::FinishActivation { source, .. } => Some(*source),
                    _ => None,
                });
            let rule = source.map_or_else(|| "Null".into(), |s| rule_sub(state, viewer, s));
            info(
                T::ChooseTarget,
                format!("{rule}:Choose a target:card to discard"),
                source,
                "",
            )
        }
        Decision::ChooseLegendPermanent { .. } => info(
            T::ChooseTarget,
            "Null:Choose a target:legend to keep".into(),
            None,
            "",
        ),
        Decision::ChooseLondonBottom { .. } => info(
            T::ChooseTarget,
            "Null:Choose a target:card to put on the bottom".into(),
            None,
            "",
        ),
        Decision::ChooseLondonMulligan { .. } => {
            info(T::ChooseUse, "Mulligan Hand?".into(), None, "")
        }
        Decision::ChooseKicker { spell, .. } | Decision::ChooseVariableCastKicker { spell, .. } => {
            use_("Kicker", *spell)
        }
        Decision::ChooseMadnessCast { card, .. } => use_("Madness", *card),
        Decision::ChooseSpellCopyRetarget { copy, .. } => use_("ChooseNewTargets", *copy),
        Decision::ChooseEffectBoolean {
            source, purpose, ..
        } => use_(&boolean_purpose_text(purpose), *source),
        Decision::ChooseOptionalCost { .. } => info(T::ChooseUse, "OptionalCost".into(), None, ""),
        Decision::ChooseCastMode { spell, .. } => choice("CastMode", Some(*spell)),
        Decision::ChooseSpellMode { spell, .. } => choice("SpellMode", Some(*spell)),
        Decision::ChooseTriggerMode { source, .. } => choice("TriggerMode", Some(*source)),
        Decision::ChooseEffectOption { source, .. } => choice("EffectOption", Some(*source)),
        Decision::ChooseSpellCopyPayment { spell, .. } => choice("SpellCopyPayment", Some(*spell)),
        Decision::ChooseCombatDamageRange { source, .. } => {
            choice("CombatDamageRange", Some(*source))
        }
        Decision::ChooseFullRangeCastXValueV59 { spell, .. } => info(
            T::ChooseNum,
            format!("choose num for {}", rule_sub(state, viewer, *spell)),
            None,
            "Number",
        ),
        Decision::ChooseEntryColorV36 { .. } => choice("Color", None),
        Decision::ChooseEntryCreatureTypeV1 { .. } => choice("CreatureType", None),
        Decision::ChooseMeddlingMageNameV1 { .. } => choice("CardName", None),
        Decision::OrderTriggers { .. } => choice("TriggerOrder", None),
        Decision::DeclareAttackers { .. } => choice("Attackers", None),
        Decision::DeclareBlockers { .. } => choice("Blockers", None),
        _ => choice("Choice", None),
    }
}

// ---------------------------------------------------------------- strings ---

fn step_name(step: Step) -> &'static str {
    match step {
        Step::Untap => "UNTAP",
        Step::Upkeep => "UPKEEP",
        Step::Draw => "DRAW",
        Step::Main1 => "PRECOMBAT_MAIN",
        Step::BeginCombat => "BEGIN_COMBAT",
        Step::DeclareAttackers => "DECLARE_ATTACKERS",
        Step::DeclareBlockers => "DECLARE_BLOCKERS",
        Step::CombatDamage => "COMBAT_DAMAGE",
        Step::EndCombat => "END_COMBAT",
        Step::Main2 => "POSTCOMBAT_MAIN",
        Step::End => "END_TURN",
        Step::Cleanup => "CLEANUP",
    }
}

const CARD_TYPES: [CardType; 8] = [
    CardType::Land,
    CardType::Creature,
    CardType::Instant,
    CardType::Sorcery,
    CardType::Artifact,
    CardType::Enchantment,
    CardType::Planeswalker,
    CardType::Kindred,
];

/// XMage's `CardType` constant names.
fn card_type_name(t: CardType) -> String {
    format!("{t:?}").to_uppercase()
}

fn is_permanent_type(t: CardType) -> bool {
    matches!(
        t,
        CardType::Land
            | CardType::Creature
            | CardType::Artifact
            | CardType::Enchantment
            | CardType::Planeswalker
    )
}

/// XMage's `SubType` constant name: the kernel's variant in SCREAMING_SNAKE
/// case, without the kernel's `AllCaps` spelling twin.
fn subtype_name(s: Subtype) -> String {
    let debug = format!("{s:?}");
    let debug = debug.strip_suffix("AllCaps").unwrap_or(&debug);
    let mut out = String::new();
    for (i, c) in debug.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_uppercase());
    }
    out
}

fn color_symbol(c: ManaColor) -> &'static str {
    match c {
        ManaColor::W => "W",
        ManaColor::U => "U",
        ManaColor::B => "B",
        ManaColor::R => "R",
        ManaColor::G => "G",
        ManaColor::C => "C",
    }
}

/// The `ManaCost.getText()` of each part of a cost, as XMage parses it.
fn mana_symbols(cost: &Cost, printed_card_cost: bool) -> Vec<String> {
    let mut out = Vec::new();
    if cost.generic > 0 || (printed_card_cost && cost.pips.is_empty() && cost.x_count == 0) {
        out.push(format!("{{{}}}", cost.generic));
    }
    if cost.x_count > 0 {
        out.push("{X}".repeat(usize::from(cost.x_count)));
    }
    for pip in cost.pips {
        out.push(match *pip {
            Pip::Colored(c) => format!("{{{}}}", color_symbol(c)),
            Pip::Hybrid(a, b) => format!("{{{}/{}}}", color_symbol(a), color_symbol(b)),
            Pip::Phyrexian(c) | Pip::PhyrexianAnyColor(c) => format!("{{{}/P}}", color_symbol(c)),
        });
    }
    out
}

fn mana_value(cost: &Cost) -> i32 {
    i32::from(cost.generic) + cost.pips.len() as i32
}

/// `Cost.getText()` where the kernel's component is XMage's, else its `Debug`.
fn cost_text(c: &CostComponent) -> String {
    match c {
        CostComponent::Tap => "{T}".into(),
        CostComponent::SacrificeSelf => "sacrifice {this}".into(),
        CostComponent::ExileSelf => "exile {this}".into(),
        CostComponent::PayLife(n) => format!("pay {n} life"),
        other => format!("{other:?}"),
    }
}

/// XMage's keyword abilities: (kernel bit, `getRule()` after `cleanString`,
/// one shared instance).
const KEYWORDS: [(Keywords, &str, bool); 21] = [
    (Keywords::FLYING, "flying", true),
    (Keywords::REACH, "reach", true),
    (Keywords::HASTE, "haste", true),
    (Keywords::VIGILANCE, "vigilance", true),
    (Keywords::TRAMPLE, "trample", true),
    (Keywords::FIRST_STRIKE, "first strike", true),
    (Keywords::DOUBLE_STRIKE, "double strike", true),
    (Keywords::DEATHTOUCH, "deathtouch", true),
    (
        Keywords::MENACE,
        "menace (This creature can't be blocked except by two or more creatures.)",
        false,
    ),
    (Keywords::DEFENDER, "defender", true),
    (Keywords::LIFELINK, "lifelink", true),
    (Keywords::HEXPROOF, "hexproof", true),
    (Keywords::INDESTRUCTIBLE, "indestructible", true),
    (Keywords::PROTECTION_FROM_MONOCOLORED, "protection from monocolored", false),
    (Keywords::ISLANDWALK, "islandwalk", false),
    (Keywords::FLASH, "Flash", true),
    (Keywords::CANT_BE_BLOCKED, "{this} can't be blocked.", false),
    (
        Keywords::TOXIC_1,
        "toxic 1 (Players dealt combat damage by this creature also get a poison counter.)",
        false,
    ),
    (Keywords::SHROUD, "shroud", true),
    (Keywords::PROTECTION_FROM_EVERYTHING, "protection from everything", false),
    (
        Keywords::INFECT,
        "infect (This creature deals damage to creatures in the form of -1/-1 counters and to players in the form of poison counters.)",
        true,
    ),
];

/// One leaf per effect: a sequence is its effects (XMage's `Mode.getEffects`).
fn effect_leaves(op: Option<crate::effect::EffectOp>, out: &mut Vec<String>) {
    match op {
        Some(crate::effect::EffectOp::Sequence(ops)) => {
            for op in ops {
                effect_leaves(Some(op), out);
            }
        }
        Some(op) => out.push(format!("{op:?}")),
        None => {}
    }
}

fn counters(c: &crate::state::Counters) -> [(&'static str, i32); 14] {
    [
        ("+1/+1", c.plus1_plus1),
        ("-1/-1", i32::from(c.minus1_minus1)),
        ("-0/-1", i32::from(c.minus0_minus1)),
        ("stun", i32::from(c.stun)),
        ("lore", i32::from(c.lore)),
        ("oil", i32::from(c.oil)),
        ("charge", c.charge),
        ("net", c.net),
        ("bait", c.bait),
        ("soul", c.soul),
        ("incubation", c.incubation),
        ("revival", c.revival),
        ("fellowship", c.fellowship),
        ("stash", c.stash),
    ]
}

// --------------------------------------------------------------- abilities ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AbKind {
    Static,
    Activated,
    Triggered,
}

/// The zone an ability works in (`Ability.getZone()`); `Any` is `Zone.ALL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AbZone {
    Any,
    In(Zone),
}

/// A leaf with its id and key hashed once: plain (`addFeature`) or numeric
/// (`addNumericFeature`, keyed `text@value`).
struct Leaf {
    text: Box<str>,
    id: i32,
    key: JavaUuid,
    numeric: Option<i32>,
}

impl Leaf {
    fn plain(text: &str) -> Self {
        let f = Feat::of(text);
        Leaf {
            text: text.into(),
            id: f.id,
            key: f.key,
            numeric: None,
        }
    }

    fn numeric(text: &str, value: i32) -> Self {
        Leaf {
            text: text.into(),
            id: feature_id(text),
            key: key_fmt(format_args!("{text}@{value}")),
            numeric: Some(value),
        }
    }
}

/// What decides an ability's `CanActivate` / `UsedAlready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    None,
    /// Cast from hand or exile.
    Spell,
    /// Flashback / escape, from the graveyard.
    GraveyardCast,
    Land,
    Plot,
    Mana,
    Activated(u8),
    Trigger(usize),
}

/// One XMage ability of a card definition, reduced to its hashed leaves in
/// `processAbility` order (mana value and symbols, costs, effects, others).
struct AbT {
    /// The object-specific key is `stringToUUID("ability:<object>:<tag>")`,
    /// or `singleton` for XMage's shared keyword instances.
    tag: Box<str>,
    singleton: Option<JavaUuid>,
    name: Leaf,
    kind: AbKind,
    zone: AbZone,
    /// Spell / play-land abilities (cast from graveyard or exile by permission).
    hand_cast: bool,
    leaves: Vec<Leaf>,
    mana_ability: bool,
    act: Act,
}

/// One ability of one object: its template, key and live flags.
struct AbI<'t> {
    key: JavaUuid,
    t: &'t AbT,
    can_activate: bool,
    used_already: bool,
}

/// A card definition's static encoding (per face and object name): the
/// `processCard` leaves and every ability but the keywords, built once.
struct CardT {
    /// The object name the ability names were built with.
    name: String,
    def_name: Leaf,
    /// `PermanentType` (if any), then the printed types.
    types: Vec<Leaf>,
    printed_mask: u8,
    subtypes: Vec<Leaf>,
    mana_value: Leaf,
    symbols: Vec<Leaf>,
    /// Changeling, static rules, casts.
    head: Vec<AbT>,
    /// The primary mana ability's colors.
    mana: Vec<AbT>,
    /// A chosen color's mana ability, for colors outside `mana`.
    chosen_mana: Vec<(ManaColor, AbT)>,
    /// Further mana abilities, activated and triggered abilities.
    tail: Vec<AbT>,
}

thread_local! {
    static TEMPLATES: std::cell::RefCell<HashMap<(u16, u8), std::rc::Rc<CardT>>> =
        std::cell::RefCell::new(HashMap::new());
    /// Off only in tests: every template is rebuilt from the card definition.
    static TEMPLATE_CACHE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

fn ab_key(id: ObjectId, tag: &str) -> JavaUuid {
    key_fmt(format_args!("ability:{}:{tag}", id.0))
}

/// The ability keys a priority action names.
fn spell_key(state: &GameState, id: ObjectId) -> JavaUuid {
    let o = state.objects.get(id);
    let def = &CARD_DEFS[o.card_def as usize];
    if def.is_land {
        return ab_key(id, "play");
    }
    if o.zone == Zone::Graveyard {
        if def.flashback.is_some() {
            return ab_key(id, "flashback");
        }
        if def.escape.is_some() {
            return ab_key(id, "escape");
        }
    }
    ab_key(id, "spell")
}

/// The colors of a definition's primary (tap-for-one) mana ability.
fn primary_mana_colors(def: &CardDef) -> Vec<ManaColor> {
    if !def.mana_ability_choices.is_empty() {
        return def.mana_ability_choices.to_vec();
    }
    if (def.mana_ability)().is_some() {
        return def.produces_mana.to_vec();
    }
    def.missing_mana_color_v1().into_iter().collect()
}

fn mana_key(id: ObjectId, color: ManaColor) -> JavaUuid {
    key_fmt(format_args!(
        "ability:{}:mana:{}",
        id.0,
        color_symbol(color)
    ))
}

/// An ability while its template is built: its leaves as text.
struct AbB {
    tag: String,
    name: String,
    kind: AbKind,
    zone: AbZone,
    hand_cast: bool,
    mana: Option<(Cost, bool)>,
    costs: Vec<String>,
    effects: Vec<String>,
    leaves: Vec<String>,
    mana_ability: bool,
    act: Act,
}

impl AbB {
    fn new(tag: impl Into<String>, name: String, kind: AbKind, zone: AbZone) -> Self {
        AbB {
            tag: tag.into(),
            name,
            kind,
            zone,
            hand_cast: false,
            mana: None,
            costs: Vec::new(),
            effects: Vec::new(),
            leaves: Vec::new(),
            mana_ability: false,
            act: Act::None,
        }
    }

    /// Hashes the leaves, in `processAbility` order.
    fn done(self) -> AbT {
        let mut leaves = Vec::new();
        if let Some((cost, printed)) = &self.mana {
            leaves.push(Leaf::numeric("ManaValue", mana_value(cost)));
            leaves.extend(mana_symbols(cost, *printed).iter().map(|s| Leaf::plain(s)));
        }
        for text in self.costs.iter().chain(&self.effects).chain(&self.leaves) {
            leaves.push(Leaf::plain(text));
        }
        AbT {
            tag: self.tag.into(),
            singleton: None,
            name: Leaf::plain(&self.name),
            kind: self.kind,
            zone: self.zone,
            hand_cast: self.hand_cast,
            leaves,
            mana_ability: self.mana_ability,
            act: self.act,
        }
    }
}

/// XMage's keyword abilities, in `KEYWORDS` order.
fn keyword_abilities() -> &'static [AbT] {
    static TABLE: std::sync::LazyLock<Vec<AbT>> = std::sync::LazyLock::new(|| {
        KEYWORDS
            .iter()
            .map(|&(_, text, singleton)| {
                let mut ab = AbB::new(text, text.to_string(), AbKind::Static, AbZone::Any).done();
                ab.singleton = singleton.then(|| JavaUuid::of(&format!("ability:keyword:{text}")));
                ab
            })
            .collect()
    });
    &TABLE
}

/// The current-type leaves, in `CARD_TYPES` order.
fn card_type_leaves() -> &'static [Leaf] {
    static TABLE: std::sync::LazyLock<Vec<Leaf>> = std::sync::LazyLock::new(|| {
        CARD_TYPES
            .iter()
            .map(|&t| Leaf::plain(&card_type_name(t)))
            .collect()
    });
    &TABLE
}

/// A subtype's leaf (XMage's `SubType` constant name).
fn subtype_leaf(s: Subtype) -> &'static Leaf {
    static TABLE: std::sync::LazyLock<Vec<Option<Leaf>>> = std::sync::LazyLock::new(|| {
        (0..=u16::from(u8::MAX) * 4)
            .map(|id| Subtype::from_stable_id(id).map(|s| Leaf::plain(&subtype_name(s))))
            .collect()
    });
    TABLE
        .get(usize::from(s.stable_id()))
        .and_then(Option::as_ref)
        .expect("subtype ids are below 1021")
}

/// The static encoding of a card definition shown with `face`, whose
/// ability names use the object name `name`.
fn card_template(card_def: u16, face: u8, name: &str) -> CardT {
    let def = &CARD_DEFS[card_def as usize];
    let types = def.types_for_face(face);
    let mut type_leaves = Vec::new();
    if types.iter().copied().any(is_permanent_type) {
        type_leaves.push(Leaf::plain("PermanentType"));
    }
    type_leaves.extend(types.iter().map(|&t| Leaf::plain(&card_type_name(t))));
    let mut head = Vec::new();
    if def.changeling {
        head.push(AbB::new(
            "changeling",
            "Changeling (This card is every creature type.)".into(),
            AbKind::Static,
            AbZone::Any,
        ));
    }
    for (field, value) in static_rules(def) {
        let mut ab = AbB::new(field, field.to_string(), AbKind::Static, AbZone::Any);
        ab.leaves.push(format!("{field}:{value}"));
        head.push(ab);
    }

    // spell / land / alternative casts
    if def.is_land {
        let mut ab = AbB::new(
            "play",
            format!("Play {}", def.name),
            AbKind::Activated,
            AbZone::In(Zone::Hand),
        );
        ab.hand_cast = true;
        ab.act = Act::Land;
        head.push(ab);
    } else if def.is_castable() {
        let mut spell = AbB::new(
            "spell",
            format!("Cast {}", def.name),
            AbKind::Activated,
            AbZone::In(Zone::Hand),
        );
        spell.hand_cast = true;
        spell.mana = Some((def.cost, true));
        if let Some(extra) = def.additional_cost {
            spell.costs.extend(extra.iter().map(cost_text));
        }
        if !def.types.iter().copied().any(is_permanent_type) || def.attachment.is_some() {
            let modes = 1
                + u8::from(def.mode2.is_some())
                + u8::from(def.mode3.is_some())
                + def.additional_modes.len() as u8;
            for mode in 0..modes {
                if let Some(spec) = def
                    .printed_mode_target(mode, false)
                    .filter(|t| *t != TargetSpec::None)
                {
                    spell.effects.push(format!("Target:{spec:?}"));
                }
                effect_leaves(def.printed_mode_effect(mode), &mut spell.effects);
            }
        }
        spell.act = Act::Spell;
        let effects = spell.effects.clone();
        head.push(spell);
        for (tag, label, costs) in [
            (
                "flashback",
                "Flashback",
                def.flashback.as_ref().map(|f| f.cost),
            ),
            ("escape", "Escape", def.escape.as_ref().map(|e| e.cost)),
        ] {
            let Some(costs) = costs else { continue };
            let mut ab = AbB::new(
                tag,
                format!(
                    "{label} {}",
                    costs
                        .iter()
                        .map(cost_text_or_mana)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                AbKind::Activated,
                AbZone::In(Zone::Graveyard),
            );
            for c in costs {
                match c {
                    CostComponent::Mana(cost) => ab.mana = Some((*cost, false)),
                    other => ab.costs.push(cost_text(other)),
                }
            }
            ab.effects = effects.clone();
            ab.act = Act::GraveyardCast;
            head.push(ab);
        }
        if let Some(plot) = def.plot_cost {
            let mut ab = AbB::new(
                "plot",
                format!("Plot {}", mana_symbols(&plot, false).concat()),
                AbKind::Activated,
                AbZone::In(Zone::Hand),
            );
            ab.mana = Some((plot, false));
            ab.act = Act::Plot;
            head.push(ab);
        }
    }

    // mana abilities
    let mana_ability = |color: ManaColor| {
        let basic = def.mana_ability_def.is_none();
        let text = if basic {
            format!("{{T}}: Add {{{}}}.", color_symbol(color))
        } else {
            format!("{name}#mana:{}", color_symbol(color))
        };
        let mut ab = AbB::new(
            format!("mana:{}", color_symbol(color)),
            text,
            AbKind::Activated,
            AbZone::In(Zone::Battlefield),
        );
        if basic {
            ab.costs.push("{T}".into());
        } else if let Some(m) = def.mana_ability_def {
            ab.leaves.push(format!("{m:?}"));
        }
        ab.mana_ability = true;
        ab.act = Act::Mana;
        ab.done()
    };
    let primary = primary_mana_colors(def);
    let mana = primary.iter().map(|&c| mana_ability(c)).collect();
    let chosen_mana = if def.mana_ability_includes_chosen_color {
        ManaColor::ALL
            .into_iter()
            .filter(|c| !primary.contains(c))
            .map(|c| (c, mana_ability(c)))
            .collect()
    } else {
        Vec::new()
    };
    let mut tail = Vec::new();
    for (n, extra) in def.additional_mana_abilities.iter().enumerate() {
        for &color in extra.colors {
            let mut ab = AbB::new(
                format!("mana:{}", color_symbol(color)),
                format!("{name}#mana{n}:{}", color_symbol(color)),
                AbKind::Activated,
                AbZone::In(Zone::Battlefield),
            );
            ab.mana = Some((extra.mana_cost, false));
            ab.leaves.push(format!("{:?}", extra.ability));
            ab.mana_ability = true;
            ab.act = Act::Mana;
            tail.push(ab);
        }
    }
    for extra in def.restricted_mana_abilities {
        for &color in extra.colors {
            let mut ab = AbB::new(
                format!("mana:{}", color_symbol(color)),
                format!("{name}#restrictedmana:{}", color_symbol(color)),
                AbKind::Activated,
                AbZone::In(Zone::Battlefield),
            );
            ab.leaves.push(format!("{:?}", extra.restriction));
            ab.mana_ability = true;
            ab.act = Act::Mana;
            tail.push(ab);
        }
    }

    // activated abilities
    for (i, a) in def.activated_abilities.iter().enumerate() {
        let mut ab = AbB::new(
            format!("act{i}"),
            format!("{name}#activated{i}"),
            AbKind::Activated,
            AbZone::In(a.activation_zone),
        );
        for c in a.cost {
            match c {
                CostComponent::Mana(cost) => ab.mana = Some((*cost, false)),
                other => ab.costs.push(cost_text(other)),
            }
        }
        if a.target_spec != TargetSpec::None {
            ab.effects.push(format!("Target:{:?}", a.target_spec));
        }
        effect_leaves(Some((a.effect)()), &mut ab.effects);
        if a.sorcery_speed_only {
            ab.leaves.push("ActivateAsSorcery".into());
        }
        ab.act = Act::Activated(i as u8);
        tail.push(ab);
    }

    // triggered abilities
    for (i, t) in crate::trigger::triggers_for(card_def).iter().enumerate() {
        let mut ab = AbB::new(
            format!("trig{i}"),
            format!("{name}#triggered{i}"),
            AbKind::Triggered,
            AbZone::In(t.home_zone),
        );
        ab.leaves.push(format!("{:?}", t.condition));
        effect_leaves(Some((t.effect)()), &mut ab.effects);
        ab.act = Act::Trigger(i);
        tail.push(ab);
    }

    let mana_value = Leaf::numeric("ManaValue", i32::from(def.mana_value));
    let symbols = if def.is_land {
        Vec::new()
    } else {
        mana_symbols(&def.cost, true)
            .iter()
            .map(|s| Leaf::plain(s))
            .collect()
    };
    CardT {
        name: name.to_string(),
        def_name: Leaf::plain(shown_name(card_def)),
        types: type_leaves,
        printed_mask: crate::card_def::mana_colors_mask(def.colors_for_face(face)),
        subtypes: def
            .subtypes_for_face(face)
            .iter()
            .map(|&s| Leaf::plain(&subtype_name(s)))
            .collect(),
        mana_value,
        symbols,
        head: head.into_iter().map(AbB::done).collect(),
        mana,
        chosen_mana,
        tail: tail.into_iter().map(AbB::done).collect(),
    }
}

/// The encoding of a face-down object that the deciding player may not look
/// at: no printed fact. A permanent is a creature (708.2a), and so is a spell
/// that is cast face down (708.2, 708.4). A card in exile has no
/// characteristics (406.3a).
fn hidden_template(name: &str, zone: Zone) -> CardT {
    let types: &[&str] = if matches!(zone, Zone::Stack | Zone::Battlefield) {
        &["PermanentType", "CREATURE"]
    } else {
        &[]
    };
    CardT {
        name: name.to_string(),
        def_name: Leaf::plain(name),
        types: types.iter().map(|text| Leaf::plain(text)).collect(),
        printed_mask: 0,
        subtypes: Vec::new(),
        mana_value: Leaf::numeric("ManaValue", 0),
        symbols: Vec::new(),
        head: Vec::new(),
        mana: Vec::new(),
        chosen_mana: Vec::new(),
        tail: Vec::new(),
    }
}

/// Activation flags come only from the acting player's issued menu.
/// A fresh affordability query could read private costs or repeat unmetered work.
#[derive(Default)]
struct Activations {
    castable: Vec<ObjectId>,
    lands: Vec<ObjectId>,
    plots: Vec<ObjectId>,
    mana: Vec<ObjectId>,
    activated: Vec<(ObjectId, u8)>,
}

impl Activations {
    fn of(candidates: &[CorePolicyActionCandidateV1]) -> Self {
        let mut menu = Self::default();
        for c in candidates {
            let PolicyActionV5::Surface(SurfaceAction::Action(action)) = &c.policy_action else {
                continue;
            };
            match action {
                Action::CastSpell(id) => menu.castable.push(*id),
                Action::PlayLand(id) => menu.lands.push(*id),
                Action::PlotSpell(id) => menu.plots.push(*id),
                Action::ActivateManaAbility(id)
                | Action::ActivateManaAbilityChoice(id, _)
                | Action::ActivateManaAbilityWithCostTarget(id, _, _)
                | Action::ActivateManaAbilityWithTwoCostTargetsV1(id, _, _) => menu.mana.push(*id),
                Action::ActivateAbility(id, i) => menu.activated.push((*id, *i)),
                _ => {}
            }
        }
        menu
    }
}

/// Static rule fields of a definition (spec §2 "Static"): one ABILITY per
/// field, named by the field, with a `field:value` leaf.
fn static_rules(def: &CardDef) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut push = |field: &'static str, value: Option<String>| {
        if let Some(value) = value {
            out.push((field, value));
        }
    };
    push("ward_cost", def.ward_cost.map(|w| format!("{w:?}")));
    push(
        "alt_cost",
        def.alt_cost.map(|a| {
            let costs: Vec<String> = a.components.iter().map(cost_text).collect();
            format!("{}|{:?}", costs.join(","), a.condition)
        }),
    );
    push(
        "as_enters_choose_color_other_than",
        def.as_enters_choose_color_other_than
            .map(|c| color_symbol(c).to_string()),
    );
    push(
        "bestow",
        def.bestow.as_ref().map(|b| {
            format!(
                "{}|{:?}",
                mana_symbols(&b.cost, false).concat(),
                b.target_spec
            )
        }),
    );
    push(
        "enters_battlefield_tapped",
        def.enters_battlefield_tapped.then(String::new),
    );
    push(
        "enters_battlefield_tapped_unless",
        def.enters_battlefield_tapped_unless
            .map(|e| format!("{e:?}")),
    );
    push("equipment", def.equipment.map(|e| format!("{e:?}")));
    push(
        "generic_cost_reduction",
        def.generic_cost_reduction.map(|g| format!("{g:?}")),
    );
    push(
        "kicker_cost",
        def.kicker_cost.map(|c| mana_symbols(&c, false).concat()),
    );
    push(
        "madness_cost",
        def.madness_cost.map(|c| mana_symbols(&c, false).concat()),
    );
    push(
        "omen",
        def.omen.as_ref().map(|o| {
            let mut effects = Vec::new();
            effect_leaves(Some((o.effect)()), &mut effects);
            format!(
                "{}|{:?}|{:?}|{}",
                mana_symbols(&o.cost, false).concat(),
                o.types,
                o.target_spec,
                effects.join(";")
            )
        }),
    );
    push(
        "saga",
        def.saga.as_ref().map(|s| {
            let mut effects = Vec::new();
            for chapter in s.chapter_effects {
                effect_leaves(Some(chapter()), &mut effects);
            }
            effects.join(";")
        }),
    );
    push(
        "transform_face",
        def.transform_face.as_ref().map(|f| f.name.to_string()),
    );
    push(
        "spell_cannot_be_countered",
        def.spell_cannot_be_countered.then(String::new),
    );
    push(
        "minimum_blockers",
        (def.minimum_blockers > 1).then(|| def.minimum_blockers.to_string()),
    );
    push(
        "combat_static_rules",
        (def.combat_static_rules != crate::card_def::CombatStaticRulesDef::NONE)
            .then(|| format!("{:?}", def.combat_static_rules)),
    );
    push("delve", def.delve.then(String::new));
    push(
        "static_self_boost",
        engine::static_self_boost_for(def.name).map(|b| {
            format!(
                "{}/{}{}",
                b.power,
                b.toughness,
                if b.grant_haste { "+haste" } else { "" }
            )
        }),
    );
    out
}

// ----------------------------------------------------------------- encoder ---

struct Enc<'a> {
    s: &'a GameState,
    g: Builder,
    decider: PlayerId,
    can: [Activations; 2],
    micro: Micro,
    overlay: CombatOverlay,
}

fn object_key(id: ObjectId) -> JavaUuid {
    key_fmt(format_args!("object:{}", id.0))
}
fn player_key(p: PlayerId) -> JavaUuid {
    key_fmt(format_args!("player:{}", p.0))
}
fn stack_key(id: StackItemId) -> JavaUuid {
    key_fmt(format_args!("stack:{}", id.0))
}
fn player_name(p: PlayerId) -> &'static str {
    if p == PlayerId::P0 {
        "PlayerA"
    } else {
        "PlayerB"
    }
}
fn zone_key(zone: &str, p: PlayerId) -> JavaUuid {
    // `stringToUUID(GRAVEYARD_ID + parentId.toString())`
    JavaUuid::of(&format!(
        "{}{}",
        JavaUuid::of(zone).java_string(),
        player_key(p).java_string()
    ))
}

impl<'a> Enc<'a> {
    fn def(&self, id: ObjectId) -> &'static CardDef {
        &CARD_DEFS[self.s.objects.get(id).card_def as usize]
    }

    /// `Some` if the deciding player may not look at this face-down object.
    fn hidden(&self, id: ObjectId) -> Option<&'static str> {
        hidden_name(self.s, self.decider, id)
    }

    /// The object's name for the deciding player.
    fn name(&self, id: ObjectId) -> &'a str {
        seen_name(self.s, self.decider, id)
    }

    /// The cached static encoding of an object's definition, face and name.
    fn template(&self, id: ObjectId) -> std::rc::Rc<CardT> {
        let o = self.s.objects.get(id);
        if let Some(name) = self.hidden(id) {
            return std::rc::Rc::new(hidden_template(name, o.zone));
        }
        let name = card_name(self.s, id);
        let key = (o.card_def, o.v4.face_index);
        let cached = TEMPLATE_CACHE.with(|on| on.get());
        if cached {
            let hit = TEMPLATES.with(|t| t.borrow().get(&key).cloned());
            if let Some(t) = hit.filter(|t| t.name == name) {
                return t;
            }
        }
        let t = std::rc::Rc::new(card_template(o.card_def, o.v4.face_index, name));
        if cached {
            TEMPLATES.with(|map| map.borrow_mut().insert(key, t.clone()));
        }
        t
    }

    /// Every XMage ability of an object, with its key and live flags.
    fn abilities<'t>(&self, id: ObjectId, t: &'t CardT) -> Vec<AbI<'t>> {
        let s = self.s;
        let o = s.objects.get(id);
        let def = self.def(id);
        let hidden = self.hidden(id).is_some();
        let controller = if o.zone == Zone::Battlefield || o.zone == Zone::Stack {
            o.controller
        } else {
            o.owner
        };
        let can = &self.can[controller.index()];
        let keywords = if o.zone == Zone::Battlefield {
            engine::effective_keywords(s, id, Keywords(KEYWORDS.iter().fold(0, |m, k| m | k.0 .0)))
        } else if hidden {
            Keywords::NONE
        } else {
            def.keywords_for_face(o.v4.face_index)
        };
        let turn = s.turn_key_v1();
        let instance = |ab: &'t AbT| AbI {
            key: ab.singleton.unwrap_or_else(|| ab_key(id, &ab.tag)),
            t: ab,
            can_activate: match ab.act {
                Act::Spell => o.zone != Zone::Graveyard && can.castable.contains(&id),
                Act::GraveyardCast => o.zone == Zone::Graveyard && can.castable.contains(&id),
                Act::Land => can.lands.contains(&id),
                Act::Plot => can.plots.contains(&id),
                Act::Mana => can.mana.contains(&id),
                Act::Activated(i) => can.activated.contains(&(id, i)),
                Act::None | Act::Trigger(_) => false,
            },
            used_already: match ab.act {
                Act::Trigger(i) => s.trigger_uses_v1.as_ref().is_some_and(|uses| {
                    uses.iter().any(|u| {
                        u.source.object == id
                            && u.source.zone_change_count == o.zone_change_count
                            && usize::from(u.ability_index) == i
                            && u.turn == turn
                            && u.uses > 0
                    })
                }),
                _ => false,
            },
        };
        let mut out: Vec<AbI<'t>> = keyword_abilities()
            .iter()
            .zip(KEYWORDS)
            .filter(|(_, (bit, _, _))| keywords.has(*bit))
            .map(|(ab, _)| instance(ab))
            .collect();
        out.extend(t.head.iter().map(instance));
        out.extend(t.mana.iter().map(instance));
        if def.mana_ability_includes_chosen_color && !hidden {
            if let Some(chosen) = o.v4.chosen_color {
                out.extend(
                    t.chosen_mana
                        .iter()
                        .filter(|(c, _)| *c == chosen)
                        .map(|(_, ab)| instance(ab)),
                );
            }
        }
        out.extend(t.tail.iter().map(instance));
        out
    }

    /// `processAbility` / `processActivatedAbility` / `processTriggeredAbility`.
    fn process_ability(&mut self, ab: &AbI<'_>) {
        let k = ab.key;
        for leaf in &ab.t.leaves {
            self.g.leaf(leaf, k, "NONE");
        }
        match ab.t.kind {
            AbKind::Activated => {
                if ab.t.mana_ability {
                    self.g.feat(lit!("ManaAbility"), k, "NONE");
                }
                if ab.can_activate {
                    self.g.feat(lit!("CanActivate"), k, "NONE");
                }
            }
            AbKind::Triggered => {
                if ab.used_already {
                    self.g.feat(lit!("UsedAlready"), k, "NONE");
                }
            }
            AbKind::Static => {}
        }
    }

    /// `addNode(ABILITY, …)`: true iff new.
    fn ability_node(&mut self, ab: &AbI<'_>, parent: JavaUuid) -> bool {
        let name = &ab.t.name;
        self.g.node_feat(
            NodeType::Ability,
            (
                Feat {
                    id: name.id,
                    key: name.key,
                },
                &name.text,
            ),
            ab.key,
            parent,
            "NONE",
        )
    }

    fn add_ability(&mut self, ab: &AbI<'_>, parent: JavaUuid) {
        self.ability_node(ab, parent);
        self.process_ability(ab);
    }

    /// `processCard`: the card's own (printed) characteristics.
    fn process_card(&mut self, id: ObjectId, parent: JavaUuid) {
        let t = self.template(id);
        let o = self.s.objects.get(id);
        for (counter, n) in counters(&o.counters) {
            if n != 0 {
                self.g.numeric(counter, n, parent);
            }
        }
        for leaf in &t.types {
            self.g.leaf(leaf, parent, "static");
        }
        let mask = if o.zone == Zone::Battlefield && self.hidden(id).is_some() {
            // The stored mask is the card's. This one respects "face down".
            engine::object_color_mask(self.s, id)
        } else if o.zone == Zone::Battlefield {
            o.v4.effective_color_mask
        } else {
            t.printed_mask
        };
        self.colors(mask, parent, "NONE");
        for leaf in &t.subtypes {
            self.g.leaf(leaf, parent, "static");
        }
        self.g.leaf(&t.mana_value, parent, "NONE");
        for leaf in &t.symbols {
            self.g.leaf(leaf, parent, "NONE");
        }
    }

    fn colors(&mut self, mask: u8, parent: JavaUuid, edge: &str) {
        let has = |c: ManaColor| mask & crate::card_def::mana_color_mask(c) != 0;
        let named = [
            (ManaColor::R, lit!("RedCard")),
            (ManaColor::W, lit!("WhiteCard")),
            (ManaColor::B, lit!("BlackCard")),
            (ManaColor::G, lit!("GreenCard")),
            (ManaColor::U, lit!("BlueCard")),
        ];
        let mut count = 0;
        for (c, leaf) in named {
            if has(c) {
                count += 1;
                self.g.feat(leaf, parent, edge);
            }
        }
        if count == 0 {
            self.g.feat(lit!("ColorlessCard"), parent, edge);
        }
        if count > 1 {
            self.g.feat(lit!("MultiColored"), parent, edge);
        }
    }

    /// `processCardInZone`.
    fn process_card_in_zone(&mut self, id: ObjectId, zone: Zone, parent: JavaUuid) {
        self.process_card(id, parent);
        let t = self.template(id);
        let abilities = self.abilities(id, &t);
        let here = |ab: &AbI<'_>| ab.t.zone == AbZone::Any || ab.t.zone == AbZone::In(zone);
        for kind in [AbKind::Static, AbKind::Activated, AbKind::Triggered] {
            for ab in abilities.iter().filter(|ab| ab.t.kind == kind && here(ab)) {
                self.add_ability(ab, parent);
            }
        }
        if matches!(zone, Zone::Graveyard | Zone::Exile) {
            for ab in abilities.iter().filter(|ab| ab.t.hand_cast) {
                self.add_ability(ab, parent);
            }
        }
    }

    /// A creature-type change keeps noncreature subtypes from the base
    /// object. On a hidden manifest that base may still say Island or
    /// Forest. Remove it before applying the public type changes and grants.
    fn subtypes_after_hidden_upgrade(&self, id: ObjectId) -> Vec<u16> {
        let mut visible = self.s.clone();
        visible.objects.get_mut(id).v4.effective_subtype_ids.clear();
        engine::effective_subtype_ids(&visible, id)
    }

    /// `processPermBattlefield`.
    fn process_permanent(&mut self, id: ObjectId, player: PlayerId, parent: JavaUuid) {
        let s = self.s;
        let o = s.objects.get(id);
        let def = self.def(id);
        let hidden = self.hidden(id);
        self.process_card_in_zone(id, Zone::Battlefield, parent);
        let t = self.template(id);
        self.g.leaf(&t.def_name, parent, "static");
        if o.tapped {
            self.g.feat(lit!("Tapped"), parent, "NONE");
        }
        for (i, card_type) in CARD_TYPES.into_iter().enumerate() {
            if engine::object_has_type(s, id, card_type) {
                self.g.leaf(&card_type_leaves()[i], parent, "NONE");
            }
        }
        if def.changeling && hidden.is_none() {
            for &st in def.subtypes_for_face(o.v4.face_index) {
                self.g.leaf(subtype_leaf(st), parent, "NONE");
            }
        } else {
            let subtypes = if hidden.is_some()
                && o.v4
                    .creature_upgrade
                    .as_ref()
                    .is_some_and(|u| u.creature_types.is_some())
                && !o.v4.effective_subtype_ids.is_empty()
            {
                self.subtypes_after_hidden_upgrade(id)
            } else {
                engine::effective_subtype_ids(s, id)
            };
            for st in subtypes.into_iter().filter_map(Subtype::from_stable_id) {
                self.g.leaf(subtype_leaf(st), parent, "NONE");
            }
        }
        let printed = if hidden.is_some() {
            0
        } else {
            crate::card_def::mana_colors_mask(def.colors)
        };
        self.colors(printed, parent, "static");
        // every ability of the permanent (the zone's ones are already there)
        for ab in self.abilities(id, &t) {
            if self.ability_node(&ab, parent) {
                self.process_ability(&ab);
            }
        }
        for &attached in &o.attachments {
            if s.objects
                .try_get(attached)
                .is_some_and(|a| a.zone == Zone::Battlefield)
            {
                let name = self.name(attached);
                self.g.node(
                    NodeType::Permanent,
                    name,
                    object_key(attached),
                    parent,
                    "attachment",
                );
            }
        }
        // linked exile ("exile until"): CardUtil.getExileZoneId(source, zcc)
        let linked: Vec<ObjectId> = s
            .engine
            .linked_exile_records
            .iter()
            .filter(|r| r.source.source == id && r.source.zone_change_count == o.zone_change_count)
            .map(|r| r.exiled)
            .collect();
        if !linked.is_empty() {
            let key = linked_zone_key(id, o.zone_change_count);
            let zone_name = format!("{} - Exile", hidden.unwrap_or(shown_name(o.card_def)));
            if self
                .g
                .node(NodeType::Zone, &zone_name, key, parent, "exiled")
            {
                self.process_exile_cards(&linked, key);
            }
        }
        if engine::object_has_type(s, id, CardType::Creature) {
            if o.summoning_sick {
                self.g.feat(lit!("SummoningSick"), parent, "NONE");
            }
            if engine::can_attack(s, id) {
                self.g.feat(lit!("CanAttack"), parent, "NONE");
            }
            if !o.tapped {
                self.g.feat(lit!("CanBlock"), parent, "NONE");
            }
            if self.overlay.passed.contains(&id) {
                self.g.feat(lit!("PassedInCombat"), parent, "NONE");
            }
            let declaring = self
                .overlay
                .attacking
                .iter()
                .find(|(a, _)| *a == id)
                .map(|&(_, d)| d);
            if s.engine.combat.attackers.contains(&id) || declaring.is_some() {
                self.g.feat(lit!("Attacking"), parent, "NONE");
                let defender = declaring.unwrap_or_else(|| {
                    crate::attack_target_v1::attacked_planeswalker(s, id)
                        .map_or(TargetKey::Player(o.controller.opponent()), |pw| {
                            TargetKey::Object(pw.object)
                        })
                });
                self.process_target(defender, player, parent, "defender");
                let mut blockers: Vec<ObjectId> = s
                    .engine
                    .combat
                    .blocked_by
                    .iter()
                    .filter(|(a, _)| *a == id)
                    .flat_map(|(_, b)| b.iter().copied())
                    .collect();
                blockers.extend(
                    self.overlay
                        .blocks
                        .iter()
                        .filter(|(_, a)| *a == id)
                        .map(|(b, _)| *b),
                );
                for blocker in blockers {
                    let name = self.name(blocker);
                    self.g.node(
                        NodeType::Permanent,
                        name,
                        object_key(blocker),
                        parent,
                        "blocker",
                    );
                }
            }
            self.g.numeric("Damage", o.damage as i32, parent);
            self.g
                .numeric("Power", engine::effective_power(s, id), parent);
            self.g
                .numeric("Toughness", engine::effective_toughness(s, id), parent);
        }
    }

    /// `processTarget`.
    fn process_target(
        &mut self,
        target: TargetKey,
        _player: PlayerId,
        parent: JavaUuid,
        edge: &str,
    ) {
        let s = self.s;
        match target {
            TargetKey::Object(o) => {
                let Some(obj) = s.objects.try_get(o) else {
                    return;
                };
                let ty = if obj.zone == Zone::Battlefield {
                    NodeType::Permanent
                } else {
                    NodeType::Card
                };
                let name = self.name(o);
                self.g.node(ty, name, object_key(o), parent, edge);
            }
            TargetKey::Player(p) => {
                self.g.node(
                    NodeType::Player,
                    player_name(p),
                    player_key(p),
                    parent,
                    edge,
                );
            }
            TargetKey::Stack(id) => {
                if let Some(item) = s.stack.iter().find(|i| i.v4.stack_item_id == id) {
                    let name = stack_object_name(s, self.decider, item);
                    self.g
                        .node(NodeType::StackObject, &name, stack_key(id), parent, edge);
                }
            }
            TargetKey::Stop => {}
        }
    }

    fn process_exile_cards(&mut self, cards: &[ObjectId], parent: JavaUuid) {
        for &c in cards {
            let name = self.name(c);
            self.g
                .node(NodeType::Card, name, object_key(c), parent, "NONE");
            self.process_card_in_zone(c, Zone::Exile, object_key(c));
        }
    }

    /// `processExile`: the main zone, then each linked zone.
    fn process_exile(&mut self, parent: JavaUuid) {
        let s = self.s;
        let linked: Vec<(ObjectId, u32, ObjectId)> = s
            .engine
            .linked_exile_records
            .iter()
            .filter(|r| {
                s.objects
                    .try_get(r.exiled)
                    .is_some_and(|o| o.zone == Zone::Exile)
            })
            .map(|r| (r.source.source, r.source.zone_change_count, r.exiled))
            .collect();
        let main: Vec<ObjectId> = s
            .exile
            .iter()
            .copied()
            .filter(|c| !linked.iter().any(|l| l.2 == *c))
            .collect();
        let main_key = JavaUuid::of("ExileZone:Permanent");
        self.g.node(
            NodeType::Zone,
            "Permanent - Exile",
            main_key,
            parent,
            "NONE",
        );
        self.process_exile_cards(&main, main_key);
        let mut sources: Vec<(ObjectId, u32)> = linked.iter().map(|l| (l.0, l.1)).collect();
        sources.dedup();
        for (source, zcc) in sources {
            let key = linked_zone_key(source, zcc);
            let hidden = hidden_name_at(s, self.decider, source, Zone::Battlefield, zcc);
            let name = format!(
                "{} - Exile",
                hidden.unwrap_or(shown_name(s.objects.get(source).card_def))
            );
            self.g.node(NodeType::Zone, &name, key, parent, "NONE");
            let cards: Vec<ObjectId> = linked
                .iter()
                .filter(|l| (l.0, l.1) == (source, zcc))
                .map(|l| l.2)
                .collect();
            self.process_exile_cards(&cards, key);
        }
    }

    /// `processMicroDecisions` (only the deciding player has a history).
    fn process_micro(&mut self, p: PlayerId, parent: JavaUuid) {
        if p != self.decider {
            return;
        }
        let micro = std::mem::take(&mut self.micro);
        let mut counts: Vec<(TargetKey, i32)> = Vec::new();
        for &t in &micro.targets {
            let count = match counts.iter_mut().find(|(k, _)| *k == t) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    counts.push((t, 1));
                    1
                }
            };
            if t == TargetKey::Stop {
                // processTarget adds nothing for STOP_CHOOSING
                continue;
            }
            self.process_target(t, p, parent, &format!("TARGET@{count}"));
        }
        for (i, choice) in micro.choices.iter().enumerate() {
            self.g.numeric(choice, i as i32, parent);
        }
        for (i, used) in micro.uses.iter().enumerate() {
            self.g
                .numeric(if *used { "true" } else { "false" }, i as i32, parent);
        }
        for (i, num) in micro.nums.iter().enumerate() {
            self.g.numeric(&num.to_string(), i as i32, parent);
        }
        self.micro = micro;
    }

    /// `processPlayer`.
    fn process_player(&mut self, p: PlayerId) {
        let s = self.s;
        let k = player_key(p);
        let ps = &s.players[p.index()];
        let activating = s
            .engine
            .pending_cast
            .as_ref()
            .is_some_and(|c| c.controller == p)
            || s.engine
                .pending_activation
                .as_ref()
                .is_some_and(|a| a.controller == p);
        if activating {
            self.g.feat(lit!("Activating"), k, "NONE");
        }
        self.process_micro(p, k);
        self.g.node(
            NodeType::Ability,
            "PassAbility",
            pass_ability_id(),
            k,
            "NONE",
        );
        if s.active_player == p {
            self.g.feat(lit!("IsActivePlayer"), k, "NONE");
        }
        if self.decider == p {
            self.g.feat(lit!("IsDecisionPlayer"), k, "NONE");
        }
        self.g.numeric("LifeTotal", ps.life, k);
        if s.active_player == p && ps.lands_played_this_turn == 0 {
            self.g.feat(lit!("CanPlayLand"), k, "NONE");
        }
        self.g.numeric("LibrarySize", ps.library.len() as i32, k);
        if ps.poison_counters.0 > 0 {
            self.g.numeric("poison", i32::from(ps.poison_counters.0), k);
        }
        self.process_mana_pool(p, k);

        let gy = zone_key("GraveyardId", p);
        self.g.node(NodeType::Zone, "Graveyard", gy, k, "NONE");
        self.g
            .numeric("GraveyardSize", ps.graveyard.len() as i32, gy);
        for &c in &ps.graveyard {
            self.g
                .node(NodeType::Card, card_name(s, c), object_key(c), gy, "NONE");
            self.process_card_in_zone(c, Zone::Graveyard, object_key(c));
        }

        let hand = zone_key("HandId", p);
        self.g.node(NodeType::Zone, "Hand", hand, k, "NONE");
        self.g.numeric("HandSize", ps.hand.len() as i32, k);
        // Never build a graph of the other player's private hand. An edge
        // removed later in Python could leave shared nodes, indices or counts.
        if p == self.decider {
            for &c in &ps.hand {
                self.g
                    .node(NodeType::Card, card_name(s, c), object_key(c), hand, "NONE");
                self.process_card_in_zone(c, Zone::Hand, object_key(c));
            }
        }
        // A previously revealed card is linked directly to its owner. The
        // actor must still know this particular zone occurrence.
        if p != self.decider {
            for entry in s.known_hand_cards(self.decider, p) {
                let c = entry.object;
                if ps.hand.contains(&c)
                    && s.objects.get(c).zone_change_count == entry.zone_change_count
                {
                    self.g.node(
                        NodeType::Card,
                        card_name(s, c),
                        object_key(c),
                        k,
                        "revealed",
                    );
                    self.process_card_in_zone(c, Zone::Hand, object_key(c));
                    self.g.feature("Revealed", object_key(c));
                }
            }
        }
        for entry in s.known_library_cards(self.decider, p) {
            let c = entry.object;
            if ps.library.get(entry.position as usize) == Some(&c)
                && s.objects.get(c).zone_change_count == entry.zone_change_count
            {
                self.g
                    .node(NodeType::Card, card_name(s, c), object_key(c), k, "library");
                self.process_card_in_zone(c, Zone::Library, object_key(c));
                self.g
                    .numeric("LibraryPosition", entry.position as i32, object_key(c));
            }
        }

        let cz = zone_key("CommandZoneId", p);
        self.g.node(NodeType::Zone, "CommandZone", cz, k, "NONE");

        // processWatchers
        self.g
            .numeric("SpellsCastThisTurn", i32::from(ps.spells_cast_this_turn), k);
        let t = ps.turn_tallies_v1;
        self.g
            .numeric("LifeGainedThisTurn", t.life_gained as i32, k);
        self.g.numeric("LifeLostThisTurn", t.life_lost as i32, k);
        self.g
            .numeric("TokensCreatedThisTurn", t.tokens_created as i32, k);

        let bf = zone_key("BattlefieldId", p);
        self.g.node(NodeType::Zone, "Battlefield", bf, k, "NONE");
        let permanents: Vec<ObjectId> = ps
            .battlefield
            .iter()
            .copied()
            .filter(|&id| s.objects.get(id).controller == p)
            .chain(
                s.players[p.opponent().index()]
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|&id| s.objects.get(id).controller == p),
            )
            .collect();
        self.g
            .numeric("BattlefieldSize", permanents.len() as i32, bf);
        for id in permanents {
            self.g.node(
                NodeType::Permanent,
                self.name(id),
                object_key(id),
                bf,
                "NONE",
            );
            self.process_permanent(id, p, object_key(id));
        }
    }

    /// `processManaPool`: the pool, then each conditional mana.
    fn process_mana_pool(&mut self, p: PlayerId, k: JavaUuid) {
        let ps = &self.s.players[p.index()];
        let pool = ps.mana_pool;
        self.process_mana(&pool, "", k);
        let mut conditional: Vec<(String, [u8; 6])> = Vec::new();
        for unit in &ps.restricted_mana_pool.0 {
            let condition = format!("_{:?}", unit.restriction);
            let i = match conditional.iter().position(|(c, _)| *c == condition) {
                Some(i) => i,
                None => {
                    conditional.push((condition, [0; 6]));
                    conditional.len() - 1
                }
            };
            conditional[i].1[unit.color.pool_index()] += 1;
        }
        for (condition, pool) in conditional {
            self.process_mana(&pool, &condition, k);
        }
    }

    /// `processMana` over a `[W, U, B, R, G, C]` pool.
    fn process_mana(&mut self, pool: &[u8; 6], condition: &str, k: JavaUuid) {
        for (name, index) in [
            ("GreenMana", 4),
            ("RedMana", 3),
            ("BlueMana", 1),
            ("WhiteMana", 0),
            ("BlackMana", 2),
            ("ColorlessMana", 5),
        ] {
            let value = i32::from(pool[index]);
            if condition.is_empty() {
                self.g.numeric(name, value, k);
            } else {
                self.g.numeric(&format!("{name}{condition}"), value, k);
            }
        }
    }

    /// `processStack` / `processStackObject`, top of the stack first.
    fn process_stack(&mut self) -> Option<()> {
        let s = self.s;
        let stack_zone = JavaUuid::of("StackId");
        self.g
            .numeric("StackSize", s.stack.len() as i32, stack_zone);
        for (depth, item) in s.stack.iter().rev().enumerate() {
            let k = stack_key(item.v4.stack_item_id);
            let name = stack_object_name(s, self.decider, item);
            self.g
                .node(NodeType::StackObject, &name, k, stack_zone, "NONE");
            self.g.numeric("Depth", depth as i32 + 1, k);
            if item.controller == self.decider {
                self.g.feat(lit!("isController"), k, "NONE");
            }
            let hidden = hidden_source_name(s, self.decider, item).is_some();
            if let Some(live) = s.objects.try_get(item.source) {
                let source_name = seen_source_name(s, self.decider, item);
                // An ability survives its source changing zones. Keep the public
                // identity on the stack, without linking to a later incarnation
                // or inspecting its current abilities (e.g. Snap + Brainstorm).
                let current = item.v4.ability_source_contract.is_some_and(|a| {
                    a.zone_change_count == live.zone_change_count && a.zone == live.zone
                }) || item.v4.source_contract.as_ref().is_some_and(|a| {
                    a.zone_change_count == live.zone_change_count && live.zone == Zone::Stack
                });
                if current && !matches!(live.zone, Zone::Hand | Zone::Library) {
                    let id = object_key(item.source);
                    if self.g.node(NodeType::Card, source_name, id, k, "NONE") {
                        self.process_card_in_zone(item.source, live.zone, id);
                    }
                } else {
                    let id = key_fmt(format_args!("stack-source:{}", item.v4.stack_item_id.0));
                    self.g.node(NodeType::Card, source_name, id, k, "NONE");
                }
            }
            self.g.feature(&stack_rule_sub(s, self.decider, item), k);
            // a spell being cast shows the targets chosen so far
            let pending = s.engine.pending_cast.as_ref().filter(|c| {
                c.spell == item.source
                    && item.kind == StackItemKind::Spell
                    && item.targets.is_empty()
            });
            let targets: Vec<Target> =
                pending.map_or_else(|| item.targets.clone(), |c| c.targets_chosen.clone());
            if pending.is_none() && targets.len() != item.v4.target_contracts.len() {
                return None;
            }
            for (i, &t) in targets.iter().enumerate() {
                if pending.is_none() {
                    let contract = item.v4.target_contracts[i];
                    if contract.target() != t {
                        return None;
                    }
                    if let crate::state::StackTargetContractV4::Object {
                        object,
                        card_def,
                        zone,
                        zone_change_count,
                        ..
                    } = contract
                    {
                        let current = s.objects.try_get(object).is_some_and(|o| {
                            o.zone == zone
                                && o.zone_change_count == zone_change_count
                                && o.card_def == card_def
                                && !matches!(zone, Zone::Hand | Zone::Library)
                        });
                        if !current {
                            // A second copy can be cast after a bounce. Neither
                            // the target edge nor its type may identify the copy.
                            let id = key_fmt(format_args!(
                                "stack-target:{}:{i}",
                                item.v4.stack_item_id.0
                            ));
                            CARD_DEFS.get(card_def as usize)?;
                            let hidden =
                                hidden_name_at(s, self.decider, object, zone, zone_change_count);
                            self.g.node(
                                NodeType::Card,
                                hidden.unwrap_or(shown_name(card_def)),
                                id,
                                k,
                                &format!("TARGET@{i}"),
                            );
                            continue;
                        }
                    }
                }
                self.process_target(TargetKey::from(t), self.decider, k, &format!("TARGET@{i}"));
            }
            self.g.numeric("Kicks", i32::from(item.kicked), k);
            if let Some(paid) = &item.v4.optional_additional_cost_paid {
                self.g.numeric(&format!("{paid:?}_CostTag"), 1, k);
            }
            let def = &CARD_DEFS[s.objects.get(item.source).card_def as usize];
            // Neither {X} nor modes of a card that may not be looked at.
            let printed_spell = item.kind == StackItemKind::Spell && !hidden;
            if printed_spell && def.cost.x_count > 0 {
                self.g.numeric("X_CostTag", i32::from(item.v4.x_value), k);
            }
            let modes = 1
                + usize::from(def.mode2.is_some())
                + usize::from(def.mode3.is_some())
                + def.additional_modes.len();
            if printed_spell && modes > 1 {
                let mut effects = Vec::new();
                effect_leaves(def.printed_mode_effect(item.mode_chosen), &mut effects);
                for e in effects {
                    self.g.feature(&e, k);
                }
            }
            let x = if printed_spell && def.cost.x_count > 0 {
                i32::from(item.v4.x_value)
            } else {
                0
            };
            self.g.numeric("XValue", x, k);
        }
        Some(())
    }
}

fn linked_zone_key(source: ObjectId, zcc: u32) -> JavaUuid {
    JavaUuid::of(&format!("ExileZone:{}:{zcc}", source.0))
}

fn cost_text_or_mana(c: &CostComponent) -> String {
    match c {
        CostComponent::Mana(cost) => mana_symbols(cost, false).concat(),
        other => cost_text(other),
    }
}

/// `StackObject.toString()`: a spell is its spell ability's `Cast X`.
fn stack_object_name(s: &GameState, viewer: PlayerId, item: &StackItem) -> String {
    match item.kind {
        StackItemKind::Spell => format!("Cast {}", seen_source_name(s, viewer, item)),
        _ => stack_rule_sub(s, viewer, item),
    }
}

/// The candidate a legal action is scored on, as a graph key, a use answer,
/// or an option node of a choice decision.
enum CandKey {
    Invalid,
    Key(JavaUuid),
    UseFalse,
    UseTrue,
    Option(Vec<OptionLeaf>),
}

enum CandidateKey {
    Node(JavaUuid),
    Use(CandidateV1),
}

enum OptionLeaf {
    Plain(String),
    Numeric(&'static str, i32),
    /// An edge from the option to an object's node (which trigger an order
    /// puts where: without it every order option looks alike).
    Points(ObjectId, String),
}

fn target_cand(t: Target) -> CandKey {
    CandKey::Key(match t {
        Target::Object(o) => object_key(o),
        Target::Player(p) => player_key(p),
        Target::StackItem(s) => stack_key(s),
    })
}

fn use_cand(value: bool) -> CandKey {
    if value {
        CandKey::UseTrue
    } else {
        CandKey::UseFalse
    }
}

fn candidate(state: &GameState, ty: DecisionTypeV1, c: &CorePolicyActionCandidateV1) -> CandKey {
    use ActionSemanticV1 as S;
    let action = match &c.policy_action {
        PolicyActionV5::Surface(SurfaceAction::Action(a)) => Some(a),
        _ => None,
    };
    match (&c.policy_action, &c.semantic) {
        (PolicyActionV5::ChooseAttackerInclusion { actor, include, .. }, _) => {
            return if *include {
                CandKey::Key(player_key(actor.opponent()))
            } else {
                CandKey::Key(stop_choosing_id())
            };
        }
        (
            PolicyActionV5::ChooseBlockerInclusion {
                attacker, include, ..
            },
            _,
        ) => {
            return CandKey::Key(if *include {
                object_key(*attacker)
            } else {
                stop_choosing_id()
            });
        }
        (PolicyActionV5::ChooseAttackerTarget { defender, .. }, _) => {
            return defender.map_or(CandKey::Key(stop_choosing_id()), target_cand);
        }
        (PolicyActionV5::ChooseBlockerTarget { attacker, .. }, _) => {
            return CandKey::Key(attacker.map_or_else(stop_choosing_id, object_key));
        }
        _ => {}
    }
    match (action, &c.semantic) {
        (Some(Action::Pass), _) => CandKey::Key(pass_ability_id()),
        (Some(Action::PlayLand(o)) | Some(Action::CastSpell(o)), _) => {
            CandKey::Key(spell_key(state, *o))
        }
        (Some(Action::PlotSpell(o)), _) => CandKey::Key(ab_key(*o, "plot")),
        (Some(Action::ActivateAbility(o, i)), _) => CandKey::Key(ab_key(*o, &format!("act{i}"))),
        // No independent ability node exists for this grant in the
        // frozen graph. Never fall back to a Debug option with an arena id.
        (
            Some(Action::ActivateLandTypeManaV1(..) | Action::ActivateReplacedManaAbilityV1(..)),
            _,
        ) => CandKey::Invalid,
        // Even when the viewer can see the printed card, a tap on its
        // public stand-in cannot refer to the printed mana ability.
        (
            Some(Action::ActivateManaAbility(o) | Action::ActivateManaAbilityChoice(o, _)),
            S::ActivateManaAbility { source, .. },
        ) if source.card_db_id != state.objects.get(*o).card_def => CandKey::Invalid,
        // The same goes for a granted tap beside a mana ability of the card's
        // own (#1651). Pointing to the card's ability would name the wrong one.
        (Some(Action::ActivateManaAbilityChoice(o, color)), _)
            if engine::granted_taps_beside_printed_v1(state, *o).contains(color) =>
        {
            CandKey::Invalid
        }
        (Some(Action::ActivateManaAbilityChoice(o, color)), _)
        | (Some(Action::ActivateManaAbilityWithCostTarget(o, color, _)), _)
        | (Some(Action::ActivateManaAbilityWithTwoCostTargetsV1(o, color, _)), _) => {
            CandKey::Key(mana_key(*o, *color))
        }
        // An action without a color can be either one. A replacement can change
        // the mana it makes, so the engine names the ability.
        (
            Some(Action::ActivateManaAbility(o)),
            S::ActivateManaAbility {
                mana_choice: Some(made),
                ..
            },
        ) if !engine::granted_taps_beside_printed_v1(state, *o).is_empty() => {
            match engine::mana_action_ability_v1(state, *o, *made) {
                Some((ability, false)) => CandKey::Key(mana_key(*o, ability)),
                _ => CandKey::Invalid,
            }
        }
        (Some(Action::ActivateManaAbility(o)), _) => {
            let def = &CARD_DEFS[state.objects.get(*o).card_def as usize];
            let color = primary_mana_colors(def).first().copied().or_else(|| {
                state
                    .objects
                    .get(*o)
                    .v4
                    .chosen_color
                    .filter(|_| def.mana_ability_includes_chosen_color)
            });
            CandKey::Key(mana_key(*o, color.unwrap_or(ManaColor::C)))
        }
        (
            Some(
                Action::ChooseTarget(t)
                | Action::ChooseEffectTarget(t)
                | Action::ChooseAttackTarget(t),
            ),
            _,
        ) => target_cand(*t),
        (
            Some(
                Action::ChooseCostTarget(o)
                | Action::ChooseLondonBottom(o)
                | Action::ChooseLegendPermanent(o),
            ),
            _,
        ) => CandKey::Key(object_key(*o)),
        (Some(Action::FinishEffectSelection), _) => CandKey::Key(stop_choosing_id()),
        (Some(Action::Discard(cards)), _) => CandKey::Key(
            cards
                .first()
                .map_or_else(stop_choosing_id, |&o| object_key(o)),
        ),
        (_, S::ChooseDivineTargetV44 { target, .. }) => {
            CandKey::Key(object_key(ObjectId(target.arena_id)))
        }
        (_, S::FinishDivineTargetsV44 { .. }) => CandKey::Key(stop_choosing_id()),
        _ if ty == DecisionTypeV1::ChooseUse => match &c.semantic {
            S::ChooseKicker { pay: v, .. }
            | S::ChooseDivineKickerV44 { pay: v, .. }
            | S::ChooseEffectBoolean { value: v, .. }
            | S::ChooseOptionalCostUse { use_cost: v, .. }
            | S::ChooseSpellCopyRetarget {
                change_target: v, ..
            }
            | S::ChooseMadnessCast { cast_it: v, .. }
            | S::ChooseLondonMulligan { mulligan: v, .. } => use_cand(*v),
            _ => match action {
                Some(Action::ChooseOptionalCostStage(v)) => use_cand(*v),
                Some(Action::ChooseOptionalCost(choice)) => {
                    use_cand(*choice != engine::OptionalCostChoice::Decline)
                }
                _ => CandKey::Invalid,
            },
        },
        _ => CandKey::Option(option_leaves(state, &c.semantic)),
    }
}

/// A value's `Debug` variant name: the text before its fields, so a leaf
/// built from it is the same in every game (the fields hold object ids, zone
/// change counts, fingerprints and paths, which would make every leaf new).
fn variant_name(value: &impl std::fmt::Debug) -> String {
    let debug = format!("{value:?}");
    let end = debug.find([' ', '{', '(']).unwrap_or(debug.len());
    debug[..end].to_string()
}

/// What an effect's target choice is for: its kind, plus the stable fields
/// that say which step of it this is.
fn target_purpose_text(purpose: &crate::effect::EffectTargetSelectionPurpose) -> String {
    use crate::effect::EffectTargetSelectionPurpose as P;
    match purpose {
        P::ScryLibrary { stage, .. } => format!("ScryLibrary:{}", variant_name(stage)),
        P::PutHandCardOnLibraryTop { remaining, .. } => {
            format!("PutHandCardOnLibraryTop:{remaining}")
        }
        other => variant_name(other),
    }
}

/// What an effect's yes/no choice is for: its kind, plus the amount to pay
/// when it is a counter-unless-paid.
fn boolean_purpose_text(purpose: &crate::effect::EffectBooleanChoicePurpose) -> String {
    use crate::effect::EffectBooleanChoicePurpose as P;
    match purpose {
        P::CounterUnlessPaysGeneric { generic, .. }
        | P::CounterTargetUnlessPaysGeneric { generic, .. } => {
            format!("{}:{generic}", variant_name(purpose))
        }
        other => variant_name(other),
    }
}

/// An option of a choice with no XMage head (spec §7.2): its kind and value.
fn option_leaves(state: &GameState, semantic: &ActionSemanticV1) -> Vec<OptionLeaf> {
    use ActionSemanticV1 as S;
    use OptionLeaf::{Numeric, Plain};
    let color_name = |c: ManaColor| {
        match c {
            ManaColor::W => "White",
            ManaColor::U => "Blue",
            ManaColor::B => "Black",
            ManaColor::R => "Red",
            ManaColor::G => "Green",
            ManaColor::C => "Colorless",
        }
        .to_string()
    };
    match semantic {
        S::ChooseCastMode { mode, .. } => {
            vec![Plain("CastMode".into()), Plain(format!("{mode:?}"))]
        }
        S::ChooseSpellMode {
            source, mode_index, ..
        } => {
            let mut out = vec![
                Plain("Mode".into()),
                Numeric("Mode", i32::from(*mode_index)),
            ];
            if let Some(o) = state.objects.try_get(ObjectId(source.arena_id)) {
                let mut effects = Vec::new();
                effect_leaves(
                    CARD_DEFS[o.card_def as usize].printed_mode_effect(*mode_index),
                    &mut effects,
                );
                out.extend(effects.into_iter().map(Plain));
            }
            out
        }
        S::ChooseEffectOption { option_index, .. } => {
            let mut out = vec![
                Plain("EffectOption".into()),
                Numeric("Option", i32::from(*option_index)),
            ];
            if let Some(crate::effect::PendingEffectChoice::ChooseOption { options, .. }) = state
                .engine
                .pending_effect
                .as_ref()
                .and_then(|p| p.choice.as_ref())
            {
                if let Some(op) = options.get(usize::from(*option_index)) {
                    let mut effects = Vec::new();
                    effect_leaves(Some(op.clone()), &mut effects);
                    out.extend(effects.into_iter().map(Plain));
                }
            }
            out
        }
        S::ChooseEffectColor { color, .. }
        | S::ChooseEntryColorV36 { color, .. }
        | S::ChooseTextColorWordV1 { color, .. } => {
            vec![Plain("Color".into()), Plain(color_name(*color))]
        }
        S::ChooseEffectNumber { number, .. } => {
            vec![Plain("Number".into()), Numeric("Number", *number)]
        }
        S::ChooseFullRangeCastXValueV59 { x_value, .. } => {
            vec![
                Plain("Number".into()),
                Numeric("Number", i32::from(*x_value)),
            ]
        }
        S::ChooseOptionalCostWhich { choice, .. } => {
            vec![Plain("OptionalCost".into()), Plain(format!("{choice:?}"))]
        }
        S::ChooseSpellCopyPayment { pay, .. } => {
            vec![Plain("SpellCopyPayment".into()), Plain(pay.to_string())]
        }
        S::ChooseCombatDamageRange { upper_half, .. } => {
            vec![
                Plain("CombatDamageRange".into()),
                Plain(format!("upper_half:{upper_half}")),
            ]
        }
        S::ChooseEntryCreatureTypeV60 { creature_type, .. } => {
            vec![
                Plain("CreatureType".into()),
                Plain(format!("{creature_type:?}")),
            ]
        }
        S::ChooseMeddlingMageNameV1 { option_text, .. } => {
            vec![Plain("CardName".into()), Plain(option_text.clone())]
        }
        S::OrderTriggers {
            order,
            pending_sources,
            ..
        } => {
            let mut leaves = vec![Plain("TriggerOrder".into()), Plain(format!("{order:?}"))];
            leaves.extend(order.iter().enumerate().filter_map(|(position, &k)| {
                let source = pending_sources.get(k)?;
                Some(OptionLeaf::Points(
                    ObjectId(source.arena_id),
                    format!("TriggerOrder@{position}"),
                ))
            }));
            leaves
        }
        S::DeclareAttackers { attackers, .. } => vec![
            Plain("Attackers".into()),
            Plain(format!(
                "{:?}",
                attackers.iter().map(|a| a.arena_id).collect::<Vec<_>>()
            )),
        ],
        S::DeclareBlockersForAttacker { blockers, .. } => vec![
            Plain("Blockers".into()),
            Plain(format!(
                "{:?}",
                blockers.iter().map(|a| a.arena_id).collect::<Vec<_>>()
            )),
        ],
        other => vec![Plain("Choice".into()), Plain(format!("{other:?}"))],
    }
}

/// Encodes the state in which `actor` makes `decision`, with `candidates`
/// (the session's legal actions, in scoring order). `debug` keeps node names.
pub(crate) fn encode_decision_v1(
    state: &GameState,
    surface: &PolicySurfaceV5,
    actor: PlayerId,
    decision: &PolicyDecisionV5,
    candidates: &[CorePolicyActionCandidateV1],
    debug: bool,
) -> Option<XmageGraphV1> {
    let mut micro = Micro::default();
    let mut overlay = CombatOverlay::default();
    pending_micro(state, surface, actor, &mut micro);
    let mut info = combat_inclusion_v1(state, surface, decision, &mut micro, &mut overlay)
        .unwrap_or_else(|| match decision {
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(d)) => classify(state, actor, d),
            _ => DecisionInfo {
                ty: DecisionTypeV1::MakeChoice,
                text: "Blockers".into(),
                source: None,
                option_kind: "Blockers",
            },
        });
    // the optional-cost reshape's second stage picks which cost (spec §3)
    if candidates
        .iter()
        .any(|c| matches!(c.semantic, ActionSemanticV1::ChooseOptionalCostWhich { .. }))
    {
        info.ty = DecisionTypeV1::MakeChoice;
        info.option_kind = "OptionalCost";
    }
    let mut enc = Enc {
        s: state,
        g: Builder::new(debug),
        decider: actor,
        // Opponent affordability can depend on unobserved cards.
        can: std::array::from_fn(|i| {
            if i == actor.index() {
                Activations::of(candidates)
            } else {
                Activations::default()
            }
        }),
        micro,
        overlay,
    };
    let root = game_root_id();

    // processState
    enc.g.feature(step_name(state.step), root);
    let turn = 2 * (state.turn.max(1) - 1)
        + if state.active_player == state.starting_player {
            1
        } else {
            2
        };
    enc.g.numeric("TurnNumber", turn as i32, root);
    enc.g.feature(info.ty.name(), root);
    enc.g.feature(&info.text, root);
    enc.g.node(
        NodeType::Card,
        "StopChoosing",
        stop_choosing_id(),
        root,
        "NONE",
    );
    let exile = JavaUuid::of("ExileId");
    enc.g.node(NodeType::Zone, "Exile", exile, root, "NONE");
    enc.process_exile(exile);
    for p in [actor, actor.opponent()] {
        enc.g.node(
            NodeType::Player,
            player_name(p),
            player_key(p),
            root,
            "NONE",
        );
        enc.process_player(p);
    }
    enc.g.node(
        NodeType::Zone,
        "Stack",
        JavaUuid::of("StackId"),
        root,
        "NONE",
    );
    enc.process_stack()?;

    // candidates; library cards offered by a choice are XMage's option pile
    let keys: Vec<CandKey> = candidates
        .iter()
        .map(|c| candidate(state, info.ty, c))
        .collect();
    for key in &keys {
        if let CandKey::Key(k) = key {
            if !enc.g.contains(*k) {
                if let Some(id) = (0..state.objects.len() as u32)
                    .map(ObjectId)
                    .find(|&o| object_key(o) == *k)
                {
                    let name = enc.name(id);
                    if enc.g.node(NodeType::Card, name, *k, root, "OptionPile") {
                        enc.process_card(id, *k);
                    }
                }
            }
        }
    }
    if let Some(source) = info.source.filter(|&s| state.objects.try_get(s).is_some()) {
        enc.g.node(
            NodeType::Card,
            enc.name(source),
            object_key(source),
            root,
            "DecisionSource",
        );
    }

    // option nodes of a choice decision, under its source (else the player)
    let option_parent = |g: &Builder| {
        let source = match decision {
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(d)) => decision_source(d),
            _ => None,
        };
        source
            .map(object_key)
            .or_else(|| {
                state
                    .stack
                    .iter()
                    .find(|i| source.is_some_and(|s| i.source == s))
                    .map(|i| stack_key(i.v4.stack_item_id))
            })
            .filter(|k| g.contains(*k))
            .unwrap_or_else(|| player_key(actor))
    };
    let parent = option_parent(&enc.g);
    let mut resolved = Vec::with_capacity(keys.len());
    for (i, key) in keys.into_iter().enumerate() {
        resolved.push(match key {
            CandKey::Invalid => return None,
            CandKey::Key(k) => CandidateKey::Node(k),
            CandKey::UseFalse => CandidateKey::Use(CandidateV1::UseFalse),
            CandKey::UseTrue => CandidateKey::Use(CandidateV1::UseTrue),
            CandKey::Option(leaves) => {
                let k = JavaUuid::of(&format!("option:{i}"));
                let kind = match leaves.first() {
                    Some(OptionLeaf::Plain(kind)) => kind.clone(),
                    _ => info.option_kind.to_string(),
                };
                enc.g.node(NodeType::Ability, &kind, k, parent, "NONE");
                for leaf in leaves.iter().skip(1) {
                    match leaf {
                        OptionLeaf::Plain(s) => enc.g.feature(s, k),
                        OptionLeaf::Numeric(n, v) => enc.g.numeric(n, *v, k),
                        OptionLeaf::Points(o, edge) => {
                            enc.process_target(TargetKey::Object(*o), actor, k, edge)
                        }
                    }
                }
                CandidateKey::Node(k)
            }
        });
    }

    // Preserve visible traversal order. UUIDs are lookup keys only.
    let g = &enc.g;
    let edges: usize = g.nodes.iter().map(|n| n.children.len()).sum();
    let mut out = XmageGraphV1 {
        ids: Vec::with_capacity(g.nodes.len()),
        values: Vec::with_capacity(g.nodes.len()),
        edge_child: Vec::with_capacity(edges),
        edge_parent: Vec::with_capacity(edges),
        edge_label: Vec::with_capacity(edges),
        decision_type: info.ty,
        candidates: Vec::with_capacity(candidates.len()),
        debug: None,
    };
    let mut names = Vec::new();
    let mut labels = Vec::new();
    for (position, node) in g.nodes.iter().enumerate() {
        out.ids.push(node.id);
        out.values.push(node.value);
        if let Some((node_names, label_text)) = &g.names {
            names.push(node_names[position].clone());
            labels.extend(node.children.iter().map(|(_, l)| label_text[l].clone()));
        }
        for &(child, label) in &node.children {
            out.edge_child.push(child as i32);
            out.edge_parent.push(position as i32);
            out.edge_label.push(label);
        }
    }
    for key in &resolved {
        out.candidates.push(match key {
            CandidateKey::Use(answer) => *answer,
            CandidateKey::Node(k) => CandidateV1::Node(*g.index.get(k)?),
        });
    }
    if debug {
        out.debug = Some(XmageGraphDebugV1 {
            node_names: names,
            edge_labels: labels,
            actions: candidates
                .iter()
                .map(|c| format!("{:?}", c.semantic))
                .collect(),
        });
    }
    Some(out)
}

fn decision_source(d: &Decision) -> Option<ObjectId> {
    match d {
        Decision::ChooseTargets { spell, .. }
        | Decision::ChooseCastMode { spell, .. }
        | Decision::ChooseKicker { spell, .. }
        | Decision::ChooseSpellMode { spell, .. }
        | Decision::ChooseSpellCopyPayment { spell, .. }
        | Decision::ChooseFullRangeCastXValueV59 { spell, .. }
        | Decision::ChooseVariableCastTargets { spell, .. }
        | Decision::ChooseVariableCastKicker { spell, .. } => Some(*spell),
        Decision::ChooseCostTargets { source, .. }
        | Decision::ChooseTriggerMode { source, .. }
        | Decision::ChooseEffectOption { source, .. }
        | Decision::ChooseEffectTargets { source, .. }
        | Decision::ChooseEffectBoolean { source, .. }
        | Decision::ChooseCombatDamageRange { source, .. } => Some(*source),
        Decision::ChooseSpellCopyRetarget { copy, .. } => Some(*copy),
        Decision::ChooseMadnessCast { card, .. } => Some(*card),
        Decision::ChooseAttackTarget { attacker, .. } => Some(*attacker),
        _ => None,
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod face_down_tests;

#[cfg(all(test, not(feature = "limited-fdn-fixtures")))]
mod ordinary_graph_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An effect purpose's leaf is its kind plus stable fields: the same for
    /// two scries that differ only in the objects and fingerprints involved.
    #[test]
    fn purpose_leaves_leave_out_object_ids_and_fingerprints() {
        use crate::effect::{
            EffectBooleanChoicePurpose as B, EffectTargetSelectionPurpose as P, ScrySelectionStage,
        };
        let scry = |fingerprint: u64, len: u32| P::ScryLibrary {
            player: PlayerId::P0,
            requested_count: 2,
            original_library_len: len,
            original_prefix: Vec::new(),
            stage: ScrySelectionStage::ChooseBottomSubset,
            stage_fingerprint: fingerprint,
            canonical_path: vec![len as u16],
        };
        assert_eq!(
            target_purpose_text(&scry(1, 40)),
            "ScryLibrary:ChooseBottomSubset"
        );
        assert_eq!(
            target_purpose_text(&scry(1, 40)),
            target_purpose_text(&scry(99, 33))
        );
        assert_eq!(
            variant_name(&B::ShuffleLibrary {
                player: PlayerId::P1
            }),
            "ShuffleLibrary"
        );
        assert_eq!(
            variant_name(&ScrySelectionStage::ChooseBottomSubset),
            "ChooseBottomSubset"
        );
    }

    /// `vocab.feature_id` (magezero `graph-encoder-test` at `ee6876b`) on
    /// these strings: empty, under, exactly and over eight bytes, multi-byte.
    const FEATURE_IDS: [(&str, i32); 26] = [
        ("", 1614623469),
        ("a", 517053214),
        ("name", 1391785934),
        ("NONE", 1899612498),
        ("Tapped", 1358050940),
        ("Power", 1478604633),
        ("PERMANENT", 11906542),
        ("ABILITY", 1229966541),
        ("PlayerA", 1041462975),
        ("PlayerB", 1404957988),
        ("PRECOMBAT_MAIN", 148331029),
        ("{T}: Add {G}.", 1006815371),
        ("Cast Lightning Bolt", 489918496),
        ("LifeTotal", 142245513),
        ("+1/+1", 521059290),
        ("{R}", 1127171266),
        ("IsDecisionPlayer", 1947300738),
        ("exactly8", 2010832905),
        ("nine char", 1547536494),
        ("TARGET@1", 240751648),
        ("Lórien Revealed", 1452262886),
        ("Élan—vital ✓", 1543972834),
        ("日本語のカード名", 1177390744),
        (
            "menace (This creature can't be blocked except by two or more creatures.)",
            531148739,
        ),
        ("StopChoosing", 2144963772),
        ("Black Mage's Rod", 1992435194),
    ];

    #[test]
    fn xmage_graph_hash_matches_magezero_feature_id() {
        for (s, id) in FEATURE_IDS {
            assert_eq!(feature_id(s), id, "{s}");
        }
    }

    #[test]
    fn xmage_graph_java_uuid_helpers() {
        assert_eq!(java_string_hash("Pass"), 2480177);
        assert_eq!(java_string_hash("stop choosing flag"), -1358093478);
        assert_eq!(java_string_hash("日本"), 835047);
        let pass = pass_ability_id();
        assert_eq!(pass.java_string(), "00000000-0000-0000-0000-00000025d831");
        assert_eq!(
            stop_choosing_id().java_string(),
            "00000000-0000-0000-ffff-ffffaf0d235a"
        );
        // UUID.compareTo is signed: a negative most-significant long sorts first.
        let neg = JavaUuid { msb: -1, lsb: 0 };
        assert!(
            neg < pass
                && pass
                    < JavaUuid {
                        msb: 1,
                        lsb: i64::MIN
                    }
        );
    }

    /// Earlier snapshots keep their bytes until the paper collector opts in.
    #[test]
    fn xmage_graph_turn_tallies_absent_unless_enabled() {
        let session = crate::rl_session::FastActorSessionV1::reset(1, 2, 8);
        let mut player = session.game_state().players[0].clone();
        assert!(!serde_json::to_string(&player)
            .unwrap()
            .contains("turn_tallies_v1"));
        player.turn_tallies_v1.note_life(2, 1);
        assert_eq!(player.turn_tallies_v1, Default::default());
        player.turn_tallies_v1.enabled = true;
        player.turn_tallies_v1.note_life(2, -1);
        assert_eq!(player.turn_tallies_v1.life_gained, 2);
        assert_eq!(player.turn_tallies_v1.life_lost, 0);
        assert!(serde_json::to_string(&player)
            .unwrap()
            .contains("turn_tallies_v1"));
    }

    /// Warping Wail makes a Scion. Its mana action has to name the Scion's
    /// own ability in the graph, or there is no graph at all (#1651). The
    /// Eldrazi Spawn token does the same.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_a_scions_mana_action_names_its_ability_node() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        const SCION: &str = "Eldrazi Scion Token";
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(actor);
            let spawn = put(&mut state, actor, "Eldrazi Spawn Token", Zone::Battlefield);
            let wail = put(&mut state, actor, "Warping Wail", Zone::Hand);
            let colorless = ManaColor::C.pool_index();
            state.players[actor.index()].mana_pool[colorless] = 2;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(wail)).unwrap();
            // Resolving the spell makes the token and asks for priority again,
            // so look for the token only at that decision.
            loop {
                let action = match engine::advance_until_decision(&mut state) {
                    Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(2),
                    Decision::CastSpellOrPass { player, .. } if state.stack.is_empty() => {
                        assert_eq!(player, actor);
                        break;
                    }
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    other => panic!("{actor:?}: {other:?}"),
                };
                engine::issue_and_step_for_test(&mut state, action).unwrap();
            }
            let battlefield = &state.players[actor.index()].battlefield;
            let scions: Vec<ObjectId> = battlefield
                .iter()
                .copied()
                .filter(|&id| CARD_DEFS[usize::from(state.objects.get(id).card_def)].name == SCION)
                .collect();
            let [scion] = scions[..] else {
                panic!("{actor:?}: {scions:?}");
            };

            for (made, token) in (1..).zip([scion, spawn]) {
                let name = CARD_DEFS[usize::from(state.objects.get(token).card_def)].name;
                let ability = format!("{name}#mana:C");
                let encode = |state: &mut GameState| {
                    let decision = PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                        engine::advance_until_decision(state),
                    ));
                    let candidates =
                        crate::rl::core_policy_action_candidates_v5(&decision, state).unwrap();
                    let row = candidates.iter().position(|candidate| {
                        matches!(
                            &candidate.semantic,
                            ActionSemanticV1::ActivateManaAbility { source, .. }
                                if source.arena_id == token.0
                        )
                    });
                    let surface = PolicySurfaceV5::new();
                    let graph =
                        encode_decision_v1(state, &surface, actor, &decision, &candidates, true)
                            .unwrap_or_else(|| panic!("{actor:?}, {name}: no graph"));
                    assert_eq!(graph.candidates.len(), candidates.len());
                    (row, graph)
                };
                let (row, graph) = encode(&mut state);
                let row = row.unwrap_or_else(|| panic!("{actor:?}, {name}: not offered"));
                let CandidateV1::Node(node) = graph.candidates[row] else {
                    panic!("{actor:?}, {name}: {:?}", graph.candidates[row]);
                };
                let names = &graph.debug.as_ref().unwrap().node_names;
                assert_eq!(names[node as usize], "ABILITY");
                let edges = graph.edge_parent.iter().zip(&graph.edge_child);
                assert!(
                    edges
                        .filter(|(&parent, _)| parent == node as i32)
                        .any(|(_, &child)| names[child as usize] == ability),
                    "{actor:?}, {name}"
                );

                engine::issue_and_step_for_test(&mut state, Action::ActivateManaAbility(token))
                    .unwrap();
                assert_eq!(state.players[actor.index()].mana_pool[colorless], made);
                let (row, graph) = encode(&mut state);
                assert_eq!(row, None, "{actor:?}, {name}: paid once");
                assert!(!graph.debug.unwrap().node_names.contains(&ability));
            }
        }
    }

    /// Urza's Saga after its first chapter, as a copy of `original` until the
    /// end of the turn. It can still use the chapter's "{T}: Add {C}" (#1651).
    #[cfg(feature = "eternal-fixtures")]
    pub(crate) fn saga_as_copy_of(
        state: &mut GameState,
        actor: PlayerId,
        original: ObjectId,
    ) -> ObjectId {
        land_as_copy_of(state, actor, "Urza's Saga", original)
    }

    /// Takes `action` with `targets` and lets it resolve.
    #[cfg(feature = "eternal-fixtures")]
    fn play_out(state: &mut GameState, action: Action, targets: &[ObjectId]) {
        use crate::state::Target;
        let mut targets = targets.iter().copied().map(Target::Object);
        engine::issue_and_step_for_test(state, action).unwrap();
        loop {
            let next = match engine::advance_until_decision(state) {
                Decision::ChooseTargets { .. } => Action::ChooseTarget(targets.next().unwrap()),
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(targets.next().unwrap())
                }
                // Multiversal Passage's basic land type, then its two life.
                // The last options are Forest and to pay.
                Decision::ChooseEffectOption { option_count, .. } => {
                    Action::ChooseEffectOption(option_count - 1)
                }
                Decision::CastSpellOrPass { .. }
                    if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
                {
                    break;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("{other:?}"),
            };
            engine::issue_and_step_for_test(state, next).unwrap();
        }
        assert_eq!(targets.next(), None);
    }

    /// `land`, played this turn, as a copy of `original` until the end of the
    /// turn: Liquimetal Coating makes it an artifact, Saheeli makes the copy,
    /// and Tuktuk Rubblefort gives it haste. Multiversal Passage enters
    /// untapped as a Forest.
    #[cfg(feature = "eternal-fixtures")]
    fn land_as_copy_of(
        state: &mut GameState,
        actor: PlayerId,
        land: &str,
        original: ObjectId,
    ) -> ObjectId {
        use crate::policy_observation_v6::tests::put;
        let land = put(state, actor, land, Zone::Hand);
        let coating = put(state, actor, "Liquimetal Coating", Zone::Battlefield);
        put(state, actor, "Tuktuk Rubblefort", Zone::Battlefield);
        let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        for color in [ManaColor::C, ManaColor::U, ManaColor::R] {
            state.players[actor.index()].mana_pool[color.pool_index()] = 1;
        }
        play_out(state, Action::PlayLand(land), &[]);
        play_out(state, Action::ActivateAbility(coating, 0), &[land]);
        play_out(state, Action::CastSpell(saheeli), &[]);
        play_out(
            state,
            Action::ActivateAbility(saheeli, 0),
            &[land, original],
        );
        let live = state.objects.get(land);
        assert_eq!(live.card_def, state.objects.get(original).card_def);
        assert!(!live.tapped);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        land
    }

    /// The graphs of `state`, live and reloaded, and where each one points for
    /// the `color` action of `source`. `implicit` is the action without a color.
    #[cfg(feature = "eternal-fixtures")]
    fn mana_row_graphs(
        state: &GameState,
        actor: PlayerId,
        source: ObjectId,
        color: ManaColor,
        implicit: bool,
    ) -> [Option<(CandidateV1, XmageGraphV1)>; 2] {
        let saved = serde_json::to_vec(state).unwrap();
        [state.clone(), serde_json::from_slice(&saved).unwrap()].map(|mut state| {
            let decision = PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                engine::advance_until_decision(&mut state),
            ));
            let candidates =
                crate::rl::core_policy_action_candidates_v5(&decision, &state).unwrap();
            let expected = if implicit {
                Action::ActivateManaAbility(source)
            } else {
                Action::ActivateManaAbilityChoice(source, color)
            };
            let row = candidates
                .iter()
                .position(|candidate| {
                    matches!(
                        (&candidate.policy_action, &candidate.semantic),
                        (
                            PolicyActionV5::Surface(SurfaceAction::Action(action)),
                            ActionSemanticV1::ActivateManaAbility {
                                mana_choice: Some(made),
                                ..
                            },
                        ) if *action == expected && *made == color
                    )
                })
                .unwrap_or_else(|| panic!("{actor:?}: no {color:?}"));
            let surface = PolicySurfaceV5::new();
            let [quiet, named] = [false, true].map(|debug| {
                encode_decision_v1(&state, &surface, actor, &decision, &candidates, debug)
            });
            assert_eq!(quiet.is_some(), named.is_some(), "{actor:?}");
            named.map(|graph| (graph.candidates[row], graph))
        })
    }

    /// Each graph from `mana_row_graphs` exists and points to an ability with
    /// this leaf.
    #[cfg(feature = "eternal-fixtures")]
    #[track_caller]
    fn check_row_ability(
        graphs: [Option<(CandidateV1, XmageGraphV1)>; 2],
        leaf: &str,
        label: &str,
    ) {
        for graph in graphs {
            let (candidate, graph) = graph.unwrap_or_else(|| panic!("{label}: no graph"));
            let CandidateV1::Node(node) = candidate else {
                panic!("{label}: {candidate:?}");
            };
            let names = &graph.debug.as_ref().unwrap().node_names;
            let mut edges = graph.edge_parent.iter().zip(&graph.edge_child);
            assert!(
                edges.any(|(&parent, &child)| parent == node as i32
                    && names[child as usize] == leaf),
                "{label}"
            );
        }
    }

    /// Urza's Saga keeps its first chapter's tap as a copy of a Scion or
    /// Spawn. The graph has no node for that tap, so there is no graph while
    /// the mana action uses it. Afterwards the action is the copied sacrifice.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_a_kept_tap_gives_no_graph_until_it_is_used() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for name in ["Eldrazi Scion Token", "Eldrazi Spawn Token"] {
                let mut state = ready_state_for(actor);
                let token = put(&mut state, actor, name, Zone::Battlefield);
                let saga = saga_as_copy_of(&mut state, actor, token);
                let label = format!("{actor:?}, {name}");
                for source in [saga, token] {
                    let graphs = mana_row_graphs(&state, actor, source, ManaColor::C, true);
                    assert!(graphs.iter().all(Option::is_none), "{label}");
                }
                engine::issue_and_step_for_test(&mut state, Action::ActivateManaAbility(saga))
                    .unwrap();
                assert!(state.objects.get(saga).tapped, "{label}");
                for source in [saga, token] {
                    let graphs = mana_row_graphs(&state, actor, source, ManaColor::C, true);
                    check_row_ability(graphs, &format!("{name}#mana:C"), &label);
                }
            }
        }
    }

    /// Yavimaya lets Ancient Tomb be tapped for {G}. The graph has no node for
    /// that tap and must not name the Tomb's own ability instead. With 254
    /// colorless mana only {G} fits, so the action names no color.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_a_granted_tap_gives_no_graph() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for (colorless, implicit) in [(0, false), (254, true)] {
                let mut state = ready_state_for(actor);
                let tomb = put(&mut state, actor, "Ancient Tomb", Zone::Battlefield);
                put(
                    &mut state,
                    actor.opponent(),
                    "Yavimaya, Cradle of Growth",
                    Zone::Battlefield,
                );
                state.players[actor.index()].mana_pool[ManaColor::C.pool_index()] = colorless;
                let graphs = mana_row_graphs(&state, actor, tomb, ManaColor::G, implicit);
                assert!(graphs.iter().all(Option::is_none), "{actor:?}, {colorless}");
            }
        }
    }

    /// Abundant Growth gives Ancient Tomb five taps, so this decision has no
    /// graph. With one, the action of the Mountain under Spreading Seas would
    /// point to its {R}, although it makes {U}.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_granted_taps_bring_no_graph_for_another_land() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(actor);
            let tomb = put(&mut state, actor, "Ancient Tomb", Zone::Battlefield);
            let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
            let growth = put(&mut state, actor, "Abundant Growth", Zone::Hand);
            let seas = put(&mut state, actor, "Spreading Seas", Zone::Hand);
            // Each Aura draws a card.
            for _ in 0..2 {
                put(&mut state, actor, "Lightning Bolt", Zone::Library);
            }
            for color in [ManaColor::G, ManaColor::U, ManaColor::C] {
                state.players[actor.index()].mana_pool[color.pool_index()] = 1;
            }
            play_out(&mut state, Action::CastSpell(growth), &[tomb]);
            play_out(&mut state, Action::CastSpell(seas), &[mountain]);
            assert!(!state.objects.get(tomb).tapped, "{actor:?}");
            for (source, color, implicit) in
                [(tomb, ManaColor::R, false), (mountain, ManaColor::U, true)]
            {
                let graphs = mana_row_graphs(&state, actor, source, color, implicit);
                assert!(graphs.iter().all(Option::is_none), "{actor:?}, {color:?}");
            }
        }
    }

    /// Multiversal Passage stays a Forest as a copy of a Scion or Spawn. It has
    /// lost the copied sacrifice, so its only mana is the Forest's {G}, and no
    /// graph may name the sacrifice for it.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_a_copy_with_only_a_granted_tap_gives_no_graph() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for name in ["Eldrazi Scion Token", "Eldrazi Spawn Token"] {
                let mut state = ready_state_for(actor);
                let token = put(&mut state, actor, name, Zone::Battlefield);
                let passage = land_as_copy_of(&mut state, actor, "Multiversal Passage", token);
                let graphs = mana_row_graphs(&state, actor, passage, ManaColor::G, true);
                assert!(graphs.iter().all(Option::is_none), "{actor:?}, {name}");
            }
        }
    }

    /// A replacement changes the mana that a row records, but not the ability
    /// that it uses. With 255 green mana Azorius Chancery can't be tapped for
    /// Yavimaya's {G}, and Damping Sphere turns its own {W}{U} into {C}. With
    /// an empty pool and Contamination, its row is the granted tap, for {B},
    /// so there is no graph.
    ///
    /// The pool is set by hand. In play, 31 Elves on both battlefields give it:
    /// seven Forests, then four Priests of Titania for 31 each, tapped twice
    /// with the help of four Quirion Rangers. 7 + 8 * 31 = 255.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1651_a_replaced_tap_names_only_the_cards_own_ability() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        for actor in [PlayerId::P0, PlayerId::P1] {
            for (replacement, green, made) in [
                ("Damping Sphere", 255, ManaColor::C),
                ("Contamination", 0, ManaColor::B),
            ] {
                let mut state = ready_state_for(actor);
                let land = put(&mut state, actor, "Azorius Chancery", Zone::Battlefield);
                for name in ["Yavimaya, Cradle of Growth", replacement] {
                    put(&mut state, actor.opponent(), name, Zone::Battlefield);
                }
                state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = green;
                let label = format!("{actor:?}, {replacement}");
                let graphs = mana_row_graphs(&state, actor, land, made, true);
                if replacement == "Damping Sphere" {
                    check_row_ability(graphs, "Azorius Chancery#mana:W", &label);
                } else {
                    assert!(graphs.iter().all(Option::is_none), "{label}");
                }

                // The same row adds that one mana.
                let mut pool = state.players[actor.index()].mana_pool;
                pool[made.pool_index()] += 1;
                engine::issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land))
                    .unwrap();
                assert_eq!(state.players[actor.index()].mana_pool, pool, "{label}");
            }
        }
    }

    #[test]
    fn historical_targets_do_not_identify_which_copy_came_back() {
        use crate::policy_observation_v6::tests::{put, ward_multi_targeter_state};
        let (mut state, _, first) = ward_multi_targeter_state();
        let second = put(&mut state, PlayerId::P1, "Tolarian Terror", Zone::Hand);
        let d = PolicyDecisionV5::Surface(SurfaceDecision::Decision(
            engine::advance_until_decision(&mut state),
        ));
        let encode = |s: &GameState| {
            encode_decision_v1(s, &PolicySurfaceV5::new(), PlayerId::P0, &d, &[], true)
        };
        let original = encode(&state).unwrap();
        // The spells targeted the original battlefield incarnation. In
        // either private world the owner now has one copy in each zone.
        state.objects.get_mut(first).zone_change_count += 2;
        let recast = encode(&state).unwrap();
        assert_ne!(original.edge_child, recast.edge_child);
        state.players[1].battlefield[0] = second;
        state.players[1].hand[0] = first;
        state.objects.get_mut(first).zone = Zone::Hand;
        state.objects.get_mut(first).zone_change_count -= 1;
        state.objects.get_mut(second).zone = Zone::Battlefield;
        state.objects.get_mut(second).zone_change_count += 1;
        assert_eq!(encode(&state).unwrap(), recast);
        state
            .stack
            .iter_mut()
            .find(|item| !item.targets.is_empty())
            .unwrap()
            .v4
            .target_contracts
            .clear();
        assert!(encode(&state).is_none());
    }

    #[test]
    fn historical_trigger_does_not_follow_a_private_brainstorm_choice() {
        use crate::policy_observation_v6::tests::{
            put, ready_state_for, ward_same_source_abilities_state,
        };
        use crate::state::AbilitySourceContractV4;
        let (template, _) = ward_same_source_abilities_state();
        for actor in [PlayerId::P0, PlayerId::P1] {
            // Isolate the stack projection after a Hawk was returned by Snap.
            // Both private worlds have identical public counts and trigger.
            let owner = actor.opponent();
            let mut state = ready_state_for(actor);
            put(&mut state, actor, "Forest", Zone::Hand);
            let d = PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                engine::advance_until_decision(&mut state),
            ));
            let hawk = put(&mut state, owner, "Squadron Hawk", Zone::Hand);
            let other = put(&mut state, owner, "Island", Zone::Library);
            let mut item = template.stack[0].clone();
            item.controller = owner;
            item.kind = StackItemKind::TriggeredAbility;
            item.source = hawk;
            item.targets.clear();
            item.v4.target_contracts.clear();
            item.v4.source_contract = None;
            item.v4.ability_source_contract = Some(AbilitySourceContractV4 {
                zone: Zone::Battlefield,
                ..AbilitySourceContractV4::capture(&state, hawk)
            });
            state.objects.get_mut(hawk).zone_change_count += 1;
            state.stack.push(item);
            let encode = |s: &GameState| {
                encode_decision_v1(s, &PolicySurfaceV5::new(), actor, &d, &[], true).unwrap()
            };
            let mut back = state.clone();
            back.players[owner.index()].hand[0] = other;
            back.players[owner.index()].library[0] = hawk;
            back.objects.get_mut(hawk).zone = Zone::Library;
            back.objects.get_mut(hawk).zone_change_count += 1;
            back.objects.get_mut(other).zone = Zone::Hand;
            back.objects.get_mut(other).zone_change_count += 1;
            assert_eq!(encode(&state), encode(&back));
            back.reveal_library_top(actor, owner, 1);
            assert_ne!(encode(&state).ids, encode(&back).ids);
            let visible = encode(&state);
            state.stack.clear();
            assert_ne!(encode(&state).ids, visible.ids);
        }
    }

    #[test]
    fn only_actor_knowledge_adds_opponent_hand_and_library_nodes() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::rl_session::FastActorSessionV1;
        for actor in [PlayerId::P0, PlayerId::P1] {
            let owner = actor.opponent();
            let world = |name: &str| {
                let mut state = ready_state_for(actor);
                put(&mut state, actor, "Forest", Zone::Hand);
                put(&mut state, owner, name, Zone::Hand);
                put(&mut state, owner, name, Zone::Library);
                state
            };
            let graph = |s: &GameState| {
                let session = FastActorSessionV1::from_v3_fixture_state(s.clone());
                let g = session.xmage_graph_v1(true).unwrap();
                assert!(g.candidates.len() > 1);
                g
            };
            let mut a = world("Island");
            let mut b = world("Mountain");
            let hidden = graph(&a);
            assert_eq!(hidden, graph(&b));
            for state in [&mut a, &mut b] {
                state.reveal_library_top(owner, owner, 1);
                assert_eq!(graph(state), hidden);
                let card = state.players[owner.index()].hand[0];
                state.reveal_hand_card(actor, owner, card).unwrap();
            }
            assert_ne!(graph(&a).ids, graph(&b).ids);
            let before = graph(&a);
            a.reveal_library_top(actor, owner, 1);
            assert_ne!(before.ids, graph(&a).ids);
            a.shuffle_library(owner).unwrap();
            assert_eq!(graph(&a), before);
        }
    }
}
