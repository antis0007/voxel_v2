//! Access rules for keypads, readers and alarms: a pure check of a role and an
//! optional key item against a rule, a rule table and a bounded access log.
//! The table is loaded from `assets/security.ron` by the game; the first caller
//! is the solo `/access` chat command. Frame sealing (`SecurityMode::Sealed`) is
//! declared here but not implemented: it needs a key-exchange and cipher
//! dependency decision.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Guest,
    Member,
    Admin,
    Owner,
}

impl Role {
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Guest, Self::Member, Self::Admin, Self::Owner]
            .into_iter()
            .find(|r| r.label().eq_ignore_ascii_case(text))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Guest => "Guest",
            Self::Member => "Member",
            Self::Admin => "Admin",
            Self::Owner => "Owner",
        }
    }
}

/// Whether relay frames are sealed. Only `Off` is implemented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SecurityMode {
    #[default]
    Off,
    Sealed,
}

#[derive(Clone, Debug)]
pub struct AccessRule {
    pub id: String,
    /// Name shown to players.
    pub label: String,
    pub min_role: Role,
    pub needs_key_item: Option<String>,
    pub log: bool,
    /// Keypad code that must be entered with the request; `None` for rules without a keypad.
    pub code: Option<String>,
    /// Refused checks in a row after which the rule stays locked for roles below
    /// Admin; 0 means the rule never locks.
    pub lockout: u32,
    /// Refused checks in a row at which the rule's alarm is raised; 0 means no alarm.
    pub alarm: u32,
}

/// True when the rule has an alarm and its newest checks in `log` are at least
/// `alarm` refusals in a row. An admitted check of the rule, or clearing the log,
/// ends the alarm.
pub fn alarm_raised(rule: &AccessRule, log: &AccessLog) -> bool {
    rule.alarm > 0 && log.refused_streak(&rule.label) >= rule.alarm as usize
}

/// True when the rule locks and its newest checks in `log` are at least `lockout`
/// refusals in a row. Admin and Owner are never locked out, so their admitted check
/// (or clearing the log) releases the rule.
pub fn locked_out(rule: &AccessRule, role: Role, log: &AccessLog) -> bool {
    rule.lockout > 0 && role < Role::Admin && log.refused_streak(&rule.label) >= rule.lockout as usize
}

/// What a rule's reader shows between checks, worst first: a raised alarm, then a
/// lockout, else ready. A placed reader or alarm reads this instead of the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleState {
    Ready,
    Locked,
    Alarm,
}

impl RuleState {
    /// Level a signal output carries for this state: 0 ready, 1 locked, 2 alarm.
    pub fn signal(self) -> u8 {
        match self {
            Self::Ready => 0,
            Self::Locked => 1,
            Self::Alarm => 2,
        }
    }
}

/// State of `rule` from its newest logged checks. The lockout is judged for a Guest,
/// the role it holds out; Admin and Owner still pass a locked rule.
pub fn rule_state(rule: &AccessRule, log: &AccessLog) -> RuleState {
    if alarm_raised(rule, log) {
        RuleState::Alarm
    } else if locked_out(rule, Role::Guest, log) {
        RuleState::Locked
    } else {
        RuleState::Ready
    }
}

/// True when the role is high enough and, if the rule needs a key item, it is held.
pub fn admits(rule: &AccessRule, role: Role, held_items: &[&str]) -> bool {
    decide(rule, role, held_items) == Decision::Admitted
}

/// Why a request passed or failed; the role is checked before the key item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Admitted,
    RoleTooLow { needs: Role },
    MissingKey { item: String },
    /// The rule has a keypad and the entered code was absent or wrong.
    WrongCode,
}

/// A check with no code entered; a keypad rule is refused with `WrongCode`.
pub fn decide(rule: &AccessRule, role: Role, held_items: &[&str]) -> Decision {
    decide_with_code(rule, role, held_items, None)
}

/// Role first, then the key item, then the keypad code. A rule without a keypad
/// ignores `entered`.
pub fn decide_with_code(rule: &AccessRule, role: Role, held_items: &[&str], entered: Option<&str>) -> Decision {
    if role < rule.min_role {
        return Decision::RoleTooLow { needs: rule.min_role };
    }
    if let Some(k) = &rule.needs_key_item
        && !held_items.contains(&k.as_str())
    {
        return Decision::MissingKey { item: k.clone() };
    }
    match &rule.code {
        Some(code) if entered != Some(code.as_str()) => Decision::WrongCode,
        _ => Decision::Admitted,
    }
}

/// Rules plus the session figures of `assets/security.ron`.
#[derive(Clone, Debug, Default)]
pub struct SecurityTable {
    pub rules: Vec<AccessRule>,
    /// Fixed ticks before an unfinished handshake is abandoned.
    pub handshake_ticks: u32,
    /// Width of the accepted frame-counter window.
    pub replay_window: u32,
    /// Id of the rule that lets a player walk through up forcefields; `None` (the
    /// default) leaves every field holding every player.
    pub field_pass: Option<String>,
    /// Id of the rule a player's role must pass to place machines; `None` (the default)
    /// lets every role place them.
    pub machine_place: Option<String>,
    /// Id of the rule a player's role must pass to dismantle machines; `None` (the
    /// default) lets every role dismantle them.
    pub machine_dismantle: Option<String>,
    /// Id of the rule a player's role must pass to operate machine panels; `None` (the
    /// default) lets every role operate them.
    pub machine_use: Option<String>,
}

impl SecurityTable {
    /// The rule named by `machine_use`, when it is set and exists.
    pub fn use_rule(&self) -> Option<&AccessRule> {
        self.machine_use.as_deref().and_then(|id| self.rules.iter().find(|r| r.id == id))
    }

    /// Whether `role` may operate machine panels: no operating rule is set, or the rule
    /// admits the role (a rule needing a key item or a code never does here) and is not
    /// locked against it.
    pub fn may_use(&self, role: Role, log: &AccessLog) -> bool {
        self.use_rule().is_none_or(|rule| {
            rule.code.is_none() && admits(rule, role, &[]) && !locked_out(rule, role, log)
        })
    }

    /// The rule named by `machine_dismantle`, when it is set and exists.
    pub fn dismantle_rule(&self) -> Option<&AccessRule> {
        self.machine_dismantle.as_deref().and_then(|id| self.rules.iter().find(|r| r.id == id))
    }

    /// Whether `role` may dismantle machines: no dismantling rule is set, or the rule
    /// admits the role (a rule needing a key item or a code never does here) and is not
    /// locked against it.
    pub fn may_dismantle(&self, role: Role, log: &AccessLog) -> bool {
        self.dismantle_rule().is_none_or(|rule| {
            rule.code.is_none() && admits(rule, role, &[]) && !locked_out(rule, role, log)
        })
    }

    /// The rule named by `machine_place`, when it is set and exists.
    pub fn place_rule(&self) -> Option<&AccessRule> {
        self.machine_place.as_deref().and_then(|id| self.rules.iter().find(|r| r.id == id))
    }

    /// Whether `role` may place machines: no placing rule is set, or the rule admits the
    /// role (a rule needing a key item or a code never does here) and is not locked
    /// against it.
    pub fn may_place(&self, role: Role, log: &AccessLog) -> bool {
        self.place_rule().is_none_or(|rule| {
            rule.code.is_none() && admits(rule, role, &[]) && !locked_out(rule, role, log)
        })
    }

    /// The rule named by `field_pass`, when it is set and exists.
    pub fn field_rule(&self) -> Option<&AccessRule> {
        self.field_pass.as_deref().and_then(|id| self.rules.iter().find(|r| r.id == id))
    }

    /// Whether `role` walks through up forcefields: a field rule is set, admits the role
    /// (a rule needing a key item or a code never does here) and is not locked against it.
    pub fn passes_field(&self, role: Role, log: &AccessLog) -> bool {
        self.field_rule().is_some_and(|rule| {
            rule.code.is_none() && admits(rule, role, &[]) && !locked_out(rule, role, log)
        })
    }

    /// Rule by id or shown name, ignoring ASCII case.
    pub fn find(&self, name: &str) -> Option<&AccessRule> {
        self.rules
            .iter()
            .find(|r| r.id.eq_ignore_ascii_case(name) || r.label.eq_ignore_ascii_case(name))
    }
}

/// Reinforcement: one added level of toughness on a block, capped by the material limit.
/// Returns the new level, or None when the block is already at its limit.
pub fn reinforce(level: u8, material_limit: u8) -> Option<u8> {
    if level >= material_limit { None } else { Some(level + 1) }
}

/// Repair: restores one reinforcement level lost to damage, never above `material_limit`.
pub fn repair(level: u8, material_limit: u8) -> u8 {
    level.saturating_add(1).min(material_limit)
}

/// Whether `actor` may set or remove another player's role. An Owner may always;
/// an Admin may only hand out roles below Admin and only to players who are below
/// Admin now (`current` is their granted role, if any); lower roles may not.
pub fn may_grant(actor: Role, current: Option<Role>, new_role: Role) -> bool {
    match actor {
        Role::Owner => true,
        Role::Admin => new_role < actor && current.is_none_or(|held| held < actor),
        Role::Member | Role::Guest => false,
    }
}

/// A player's public identity key. A lone player uses `LOCAL_PEER`.
pub type PeerId = [u8; 32];

/// The player on this machine until identity keys exist.
pub const LOCAL_PEER: PeerId = [0; 32];

/// Reads a public key written as 64 hex digits. `LOCAL_PEER` is not a key and is refused.
pub fn parse_peer(text: &str) -> Option<PeerId> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut peer = LOCAL_PEER;
    for (slot, pair) in peer.iter_mut().zip(bytes.chunks_exact(2)) {
        let high = char::from(*pair.first()?).to_digit(16)?;
        let low = char::from(*pair.get(1)?).to_digit(16)?;
        *slot = u8::try_from(high * 16 + low).ok()?;
    }
    (peer != LOCAL_PEER).then_some(peer)
}

/// The first eight hex digits of a public key, for lists.
pub fn peer_short(peer: &PeerId) -> String {
    peer.iter().take(4).map(|byte| format!("{byte:02x}")).collect()
}

/// Roles granted to players for this session. A player with no entry holds
/// `fallback`. The game keeps one per world and saves its entries with the world.
#[derive(Clone, Debug)]
pub struct Roster {
    entries: Vec<(PeerId, Role)>,
    fallback: Role,
}

impl Roster {
    pub const CAPACITY: usize = 256;

    pub const fn new(fallback: Role) -> Self {
        Self { entries: Vec::new(), fallback }
    }

    pub fn role_of(&self, peer: &PeerId) -> Role {
        self.entries.iter().find(|(p, _)| p == peer).map_or(self.fallback, |(_, role)| *role)
    }

    /// Role of the player on this machine: the entry for their identity key when
    /// one is granted, else the `LOCAL_PEER` entry older saves hold, else `fallback`.
    pub fn role_of_local(&self, identity: &PeerId) -> Role {
        match self.entries.iter().find(|(p, _)| p == identity) {
            Some((_, role)) => *role,
            None => self.role_of(&LOCAL_PEER),
        }
    }

    /// Role of a key shown to a reader: the role granted to it, else `Guest`. A key
    /// with no grant never inherits `fallback`, which belongs to the local player.
    pub fn role_of_presented(&self, peer: &PeerId) -> Role {
        self.granted(peer).unwrap_or(Role::Guest)
    }

    /// Sets a player's role; false when the roster is full and the player is new.
    pub fn set(&mut self, peer: PeerId, role: Role) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|(p, _)| *p == peer) {
            entry.1 = role;
            return true;
        }
        if self.entries.len() >= Self::CAPACITY {
            return false;
        }
        self.entries.push((peer, role));
        true
    }

    /// The role a player was given, or `None` when they only hold the fallback.
    pub fn granted(&self, peer: &PeerId) -> Option<Role> {
        self.entries.iter().find(|(p, _)| p == peer).map(|(_, role)| *role)
    }

    /// Drops a player's entry so they hold the fallback again; false when there was none.
    pub fn remove(&mut self, peer: &PeerId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(p, _)| p != peer);
        self.entries.len() != before
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Granted roles in the order they were first set, as a world save stores them.
    pub fn entries(&self) -> &[(PeerId, Role)] {
        &self.entries
    }
}

impl Role {
    /// Stable number written to world saves; never renumber.
    pub fn code(self) -> u32 {
        match self {
            Self::Guest => 0,
            Self::Member => 1,
            Self::Admin => 2,
            Self::Owner => 3,
        }
    }

    pub fn from_code(code: u32) -> Option<Self> {
        [Self::Guest, Self::Member, Self::Admin, Self::Owner].into_iter().find(|r| r.code() == code)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessEvent {
    /// Position in the log since it was created, starting at 1.
    pub sequence: u64,
    pub rule: String,
    pub role: Role,
    pub admitted: bool,
}

/// Most recent access events, oldest dropped first. The game keeps one per world and
/// saves its held events with the world.
#[derive(Clone, Debug)]
pub struct AccessLog {
    events: VecDeque<AccessEvent>,
    total: u64,
}

impl AccessLog {
    pub const CAPACITY: usize = 64;

    pub const fn new() -> Self {
        Self { events: VecDeque::new(), total: 0 }
    }

    pub fn record(&mut self, rule: &str, role: Role, admitted: bool) {
        self.total = self.total.saturating_add(1);
        if self.events.len() >= Self::CAPACITY {
            self.events.pop_front();
        }
        self.events.push_back(AccessEvent { sequence: self.total, rule: rule.to_owned(), role, admitted });
    }

    /// Events recorded since creation, including those already dropped.
    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn last(&self) -> Option<&AccessEvent> {
        self.events.back()
    }

    pub fn events(&self) -> impl Iterator<Item = &AccessEvent> {
        self.events.iter()
    }

    /// Up to `count` held events, newest first.
    pub fn recent(&self, count: usize) -> impl Iterator<Item = &AccessEvent> {
        self.events.iter().rev().take(count)
    }

    /// Up to `count` held refused events, newest first.
    pub fn refused(&self, count: usize) -> impl Iterator<Item = &AccessEvent> {
        self.events.iter().rev().filter(|e| !e.admitted).take(count)
    }

    /// Held events that were refused.
    pub fn refused_count(&self) -> usize {
        self.events.iter().filter(|e| !e.admitted).count()
    }

    /// Refused events in a row at the newest end of this rule's held events.
    pub fn refused_streak(&self, rule: &str) -> usize {
        self.events.iter().rev().filter(|e| e.rule == rule).take_while(|e| !e.admitted).count()
    }

    /// Held events for the rule with this label, as `(admitted, refused)`.
    pub fn rule_counts(&self, rule: &str) -> (usize, usize) {
        self.events.iter().filter(|e| e.rule == rule).fold((0, 0), |(yes, no), e| {
            if e.admitted { (yes + 1, no) } else { (yes, no + 1) }
        })
    }

    /// Rebuilds a log from saved rows `(rule, role, admitted)`, oldest first. Only the
    /// newest `CAPACITY` rows are kept; `total` is raised to at least the rows held, and
    /// sequence numbers are reassigned so the newest row holds `total`.
    pub fn restore(total: u64, rows: Vec<(String, Role, bool)>) -> Self {
        let skip = rows.len().saturating_sub(Self::CAPACITY);
        let held = (rows.len() - skip) as u64;
        let total = total.max(held);
        let first = total - held + 1;
        let events = rows.into_iter().skip(skip).zip(first..)
            .map(|((rule, role, admitted), sequence)| AccessEvent { sequence, rule, role, admitted })
            .collect();
        Self { events, total }
    }

    /// Drops every held event and restarts the count.
    pub fn clear(&mut self) {
        self.events.clear();
        self.total = 0;
    }
}

impl Default for AccessLog {
    fn default() -> Self {
        Self::new()
    }
}

/// Where an unfinished session handshake stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandshakeState {
    /// Still waiting for the other side.
    Waiting,
    /// Finished before the limit; later steps change nothing.
    Complete,
    /// The limit passed first; the handshake is given up.
    Abandoned,
}

/// Fixed-tick limit on a session handshake (`handshake_ticks` in `assets/security.ron`).
/// Counts engine steps only: no wall-clock. Holds no key; signing and sealing are not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandshakeTimer {
    limit: u32,
    elapsed: u32,
    state: HandshakeState,
}

impl HandshakeTimer {
    /// A waiting handshake abandoned after `limit` steps; a zero limit is held to one step.
    pub const fn new(limit: u32) -> Self {
        Self { limit: if limit == 0 { 1 } else { limit }, elapsed: 0, state: HandshakeState::Waiting }
    }

    pub const fn limit(&self) -> u32 {
        self.limit
    }

    pub const fn state(&self) -> HandshakeState {
        self.state
    }

    /// Steps left before a waiting handshake is abandoned.
    pub const fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.elapsed)
    }

    /// Advances one fixed step; a waiting handshake is abandoned on the step that reaches the limit.
    pub fn step(&mut self) -> HandshakeState {
        if self.state == HandshakeState::Waiting {
            self.elapsed = self.elapsed.saturating_add(1);
            if self.elapsed >= self.limit {
                self.state = HandshakeState::Abandoned;
            }
        }
        self.state
    }

    /// Advances up to `steps` fixed steps in one call, with the same result as stepping singly.
    pub fn advance(&mut self, steps: u32) -> HandshakeState {
        if self.state == HandshakeState::Waiting {
            self.elapsed = self.elapsed.saturating_add(steps).min(self.limit);
            if self.elapsed >= self.limit {
                self.state = HandshakeState::Abandoned;
            }
        }
        self.state
    }

    /// Marks a waiting handshake finished; an abandoned one stays abandoned.
    pub fn complete(&mut self) -> HandshakeState {
        if self.state == HandshakeState::Waiting {
            self.state = HandshakeState::Complete;
        }
        self.state
    }
}

/// Separates handshake signatures from any other use of the same identity key.
const HELLO_DOMAIN: &[u8] = b"VXMP session hello v1";

/// One side's opening handshake message: its session value signed by its identity key
/// together with the world and the role it claims, so the message cannot be reused in
/// another world or under another role. Key agreement and frame sealing are not built;
/// `session` is carried and signed but not yet used to derive a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedHello {
    pub identity: PeerId,
    pub session: [u8; 32],
    pub role: Role,
    pub signature: [u8; 64],
}

fn hello_message(session: &[u8; 32], world_id: u64, role: Role) -> Vec<u8> {
    let mut message = Vec::with_capacity(HELLO_DOMAIN.len() + 32 + 8 + 4);
    message.extend_from_slice(HELLO_DOMAIN);
    message.extend_from_slice(session);
    message.extend_from_slice(&world_id.to_le_bytes());
    message.extend_from_slice(&role.code().to_le_bytes());
    message
}

/// Signs a handshake hello with the identity `secret` (an Ed25519 key seed).
pub fn sign_hello(secret: &[u8; 32], session: [u8; 32], world_id: u64, role: Role) -> SignedHello {
    use ed25519_dalek::Signer;
    let key = ed25519_dalek::SigningKey::from_bytes(secret);
    SignedHello {
        identity: key.verifying_key().to_bytes(),
        session,
        role,
        signature: key.sign(&hello_message(&session, world_id, role)).to_bytes(),
    }
}

/// Whether `hello` was signed by its stated identity for this world and its stated role.
pub fn verify_hello(hello: &SignedHello, world_id: u64) -> bool {
    use ed25519_dalek::Verifier;
    ed25519_dalek::VerifyingKey::from_bytes(&hello.identity).is_ok_and(|key| {
        let signature = ed25519_dalek::Signature::from_bytes(&hello.signature);
        key.verify(&hello_message(&hello.session, world_id, hello.role), &signature).is_ok()
    })
}

/// What a host decides about a guest's handshake hello.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelloOutcome {
    /// The hello is genuine and the roster grants its key at least the claimed role.
    Admitted(Role),
    /// The signature does not match the key, the world or the claimed role.
    BadSignature,
    /// The hello is genuine but claims more than the roster grants its key.
    RoleNotGranted { claimed: Role, granted: Role },
}

/// Host-side check of a guest's hello: the signature must hold for this world, and the
/// claimed role must not exceed the role the roster grants the signing key (`Guest`
/// when it has no grant). A session is never admitted on the claim alone.
pub fn admit_hello(hello: &SignedHello, world_id: u64, roster: &Roster) -> HelloOutcome {
    if !verify_hello(hello, world_id) {
        return HelloOutcome::BadSignature;
    }
    let granted = roster.role_of_presented(&hello.identity);
    if hello.role > granted {
        return HelloOutcome::RoleNotGranted { claimed: hello.role, granted };
    }
    HelloOutcome::Admitted(hello.role)
}

/// Receive side of the sealed-frame counter rule: a frame counter is accepted once, and
/// only while it is within `width` of the highest counter accepted so far. Holds no key
/// and no cipher; sealing itself is not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayWindow {
    width: u32,
    highest: Option<u64>,
    /// Bit `n` is set when counter `highest - n` was accepted.
    seen: u64,
}

impl ReplayWindow {
    pub const MAX_WIDTH: u32 = 64;

    /// A window `width` counters wide, held to 1..=64.
    pub const fn new(width: u32) -> Self {
        let width = if width == 0 { 1 } else if width > Self::MAX_WIDTH { Self::MAX_WIDTH } else { width };
        Self { width, highest: None, seen: 0 }
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Lowest counter still acceptable; older frames are dropped.
    pub fn floor(&self) -> u64 {
        self.highest.map_or(0, |h| h.saturating_sub(u64::from(self.width) - 1))
    }

    /// Whether a frame with this counter is taken; a repeat or a counter below the floor is not.
    pub fn accept(&mut self, counter: u64) -> bool {
        let Some(highest) = self.highest else {
            self.highest = Some(counter);
            self.seen = 1;
            return true;
        };
        if counter > highest {
            let shift = counter - highest;
            self.seen = if shift >= 64 { 0 } else { self.seen << shift };
            self.seen |= 1;
            self.highest = Some(counter);
            return true;
        }
        let back = highest - counter;
        if back >= u64::from(self.width) {
            return false;
        }
        let bit = 1u64 << back;
        if self.seen & bit != 0 {
            return false;
        }
        self.seen |= bit;
        true
    }
}
