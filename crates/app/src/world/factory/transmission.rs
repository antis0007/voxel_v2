//! Metre-scale AC distribution over an overhead spanning forest. Cable tiers
//! retain their existing capacity and transformer boundaries.
use super::{DIRS, Factory, Kind, ports};
use crate::fast_hash::FastMap;
use crate::world::{World, chunk_coord_from_world_block};
use glam::{IVec3, Vec3, Vec3Swizzles};

#[cfg(test)]
mod survival_review;

pub const SPAN_M: i32 = 40;
pub const COVER_XZ_M: i32 = 6;
pub const COVER_Y_M: i32 = 4;
pub const CROSSARM_Y_M: f32 = 5.15;
pub const SEGMENTS: usize = 8;

/// One wireless endpoint: who owns it, its channel, and where it sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkEndpoint {
    pub owner: u64,
    pub frequency: u32,
    pub pos: IVec3,
}

/// Mana burst thrown from `from` along unit-ish `aim`: the first receiver of
/// the same owner and frequency within `range` cells whose offset lies
/// within a cone around the aim. Integer maths only; ties go to nearest.
pub fn aimed_mana_target(receivers: &[LinkEndpoint], owner: u64, frequency: u32, from: IVec3, aim: IVec3, range: i32) -> Option<IVec3> {
    receivers
        .iter()
        .filter(|r| r.owner == owner && r.frequency == frequency)
        .filter_map(|r| {
            let d = r.pos - from;
            let l2 = d.length_squared();
            let dot = d.dot(aim);
            let a2 = aim.length_squared();
            // within range, forward, and cos^2 >= 3/4 (about 30 degrees)
            (l2 > 0 && l2 <= range * range && dot > 0 && 4 * (dot as i64) * (dot as i64) >= 3 * (l2 as i64) * (a2 as i64)).then_some((l2, r.pos))
        })
        .min_by_key(|(l2, p)| (*l2, p.x, p.y, p.z))
        .map(|(_, p)| p)
}

/// What a local probe reports for one channel. Never carries positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkProbe {
    /// No endpoint of the caller on that frequency.
    NoChannel,
    InRange,
    OutOfRange,
}

/// Read-only probe of the caller's own channel. Only endpoints with the same
/// owner and frequency are read; other owners' endpoints are never consulted.
/// `range` (blocks) comes from data; the compare is squared and integer-only.
pub fn probe_link(endpoints: &[LinkEndpoint], owner: u64, frequency: u32, from: IVec3, range: i32) -> LinkProbe {
    let r2 = i64::from(range) * i64::from(range);
    let mut any = false;
    for e in endpoints.iter().filter(|e| e.owner == owner && e.frequency == frequency) {
        any = true;
        let d = e.pos - from;
        let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
        if d2 <= r2 {
            return LinkProbe::InRange;
        }
    }
    if any { LinkProbe::OutOfRange } else { LinkProbe::NoChannel }
}

#[derive(serde::Deserialize, Clone, Copy, Debug)]
pub struct PeripheralRules { pub modem_range: i32, pub queue_cap: usize, pub sends_per_tick: u32, pub max_len: usize }

pub fn peripheral_rules() -> PeripheralRules {
    match ron::from_str(include_str!("../../../../../assets/peripherals.ron")) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("peripherals.ron: {e}");
            PeripheralRules { modem_range: 0, queue_cap: 0, sends_per_tick: 0, max_len: 0 }
        }
    }
}

/// Modem message: same owner and frequency, within data range; bounded queue and length.
/// Returns true when queued into `inbox`. `sent_this_tick` is the caller's per-tick counter.
pub fn modem_send(
    rules: &PeripheralRules, src: &LinkEndpoint, dst: &LinkEndpoint, msg: &str,
    inbox: &mut Vec<String>, sent_this_tick: &mut u32,
) -> Result<(), LinkRefusal> {
    if src.owner != dst.owner || src.frequency != dst.frequency { return Err(LinkRefusal::NoChannel); }
    if probe_link(std::slice::from_ref(dst), src.owner, src.frequency, src.pos, rules.modem_range) != LinkProbe::InRange {
        return Err(LinkRefusal::OutOfRange);
    }
    if *sent_this_tick >= rules.sends_per_tick || inbox.len() >= rules.queue_cap || msg.len() > rules.max_len {
        return Err(LinkRefusal::DestinationFull);
    }
    *sent_this_tick += 1;
    inbox.push(msg.to_string());
    Ok(())
}

/// Signal strength 0..=15 for the caller's own channel: 15 at the nearest own
/// endpoint, falling linearly to 0 at `range`. Integer-only; 0 when none in range.
pub fn link_strength(net: &LinkNetwork, owner: u64, frequency: u32, from: IVec3, range: i32) -> u32 {
    let r = i64::from(range.max(1));
    net.transmitters.iter().chain(net.receivers.iter())
        .filter(|e| e.owner == owner && e.frequency == frequency)
        .map(|e| {
            let d = e.pos - from;
            let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
            if d2 > r * r { return 0; }
            let mut dist = 0i64;
            while (dist + 1) * (dist + 1) <= d2 { dist += 1; }
            (15 - dist * 15 / r).clamp(0, 15) as u32
        })
        .max()
        .unwrap_or(0)
}

/// Count of the caller's own endpoints on one frequency. Other owners' are never counted.
pub fn own_endpoint_count(net: &LinkNetwork, owner: u64, frequency: u32) -> usize {
    net.transmitters.iter().chain(net.receivers.iter())
        .filter(|e| e.owner == owner && e.frequency == frequency)
        .count()
}

/// One interdiction event: the endpoint's original owner is kept as-is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterdictionRecord {
    pub tick: u64,
    pub emitter_owner: u64,
    pub endpoint: LinkEndpoint,
}

/// Identity-filtered area rule: endpoints within `radius` of `center` whose owner
/// is neither the emitter's owner nor in `allowed` are cut from the list. Each cut
/// is logged with its unchanged owner. Returns the number cut. Integer-only.
pub fn interdict(
    endpoints: &mut Vec<LinkEndpoint>,
    log: &mut Vec<InterdictionRecord>,
    emitter_owner: u64,
    allowed: &[u64],
    center: IVec3,
    radius: i32,
    tick: u64,
) -> usize {
    let r2 = i64::from(radius) * i64::from(radius);
    let before = endpoints.len();
    endpoints.retain(|e| {
        let d = e.pos - center;
        let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
        let cut = d2 <= r2 && e.owner != emitter_owner && !allowed.contains(&e.owner);
        if cut {
            log.push(InterdictionRecord { tick, emitter_owner, endpoint: *e });
        }
        !cut
    });
    before - endpoints.len()
}

#[derive(serde::Deserialize)]
struct LinkPricing {
    range: i32,
    loss_permille_per_block: u64,
    max_loss_permille: u64,
}

static PRICING: std::sync::LazyLock<Option<LinkPricing>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/wireless_power.ron")).ok()
});

/// Result of one priced wireless transfer; `sent == delivered + lost`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LinkTransfer {
    pub sent: u32,
    pub delivered: u32,
    pub lost: u32,
}

/// Packs three color indices (each clamped to 0..=15) into a link frequency.
/// Identity stays (owner, frequency); there is no shared channel.
pub fn color_frequency(colors: [u8; 3]) -> u32 {
    let c = |i: usize| u32::from(colors[i].min(15));
    c(0) | c(1) << 4 | c(2) << 8
}

#[cfg(test)]
mod color_frequency_tests {
    use super::*;

    fn ep(owner: u64, colors: [u8; 3]) -> LinkEndpoint {
        LinkEndpoint { owner, frequency: color_frequency(colors), pos: IVec3::ZERO }
    }

    #[test]
    fn same_colors_different_owner_never_match() {
        assert_eq!(color_frequency([1, 2, 99]), 1 | 2 << 4 | 15 << 8);
        let (mut a, mut b) = (100u32, 0u32);
        let t = apply_transfer(&ep(1, [1, 2, 3]), &ep(2, [1, 2, 3]), &mut a, &mut b, 1000);
        assert_eq!((t, a, b), (LinkTransfer::default(), 100, 0));
    }

    #[test]
    fn full_destination_moves_nothing() {
        let t = price_transfer(&ep(1, [1, 2, 3]), &ep(1, [1, 2, 3]), 100, 0);
        assert_eq!(t, LinkTransfer::default());
    }

    #[test]
    fn sent_is_delivered_plus_cost() {
        let t = price_transfer(&ep(1, [1, 2, 3]), &ep(1, [1, 2, 3]), 100, 1000);
        assert_eq!(t.sent, t.delivered + t.lost);
    }
}

/// Moves energy between two stored counters: debits `sent`, credits `delivered`.
pub fn apply_transfer(
    src: &LinkEndpoint, dst: &LinkEndpoint, src_stored: &mut u32, dst_stored: &mut u32, dst_cap: u32,
) -> LinkTransfer {
    let t = price_transfer(src, dst, *src_stored, dst_cap.saturating_sub(*dst_stored));
    *src_stored = src_stored.saturating_sub(t.sent);
    *dst_stored = dst_stored.saturating_add(t.delivered).min(dst_cap);
    t
}

/// Prices one transfer between two endpoints. `want` is the energy the source
/// offers, `space` the destination's free capacity. Owner/frequency must match,
/// the distance must be within data range, and a full destination admits
/// nothing (so the source keeps its energy: `sent` is 0). Integer-only.
pub fn price_transfer(src: &LinkEndpoint, dst: &LinkEndpoint, want: u32, space: u32) -> LinkTransfer {
    let Some(p) = PRICING.as_ref() else { return LinkTransfer::default() };
    if src.owner != dst.owner || src.frequency != dst.frequency || space == 0 || want == 0 {
        return LinkTransfer::default();
    }
    let d = dst.pos - src.pos;
    let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
    let r = i64::from(p.range.max(0));
    if d2 > r * r {
        return LinkTransfer::default();
    }
    let dist = (d2 as f64).sqrt().ceil() as u64;
    let permille = (dist * p.loss_permille_per_block).min(p.max_loss_permille).min(1000);
    let keep = 1000 - permille;
    // Largest send whose delivered share fits the free space.
    let fit = (u64::from(space) * 1000).div_ceil(keep.max(1)).min(u64::from(u32::MAX));
    let sent = u64::from(want).min(fit);
    let delivered = (sent * keep / 1000).min(u64::from(space));
    if delivered == 0 {
        return LinkTransfer::default();
    }
    LinkTransfer { sent: sent as u32, delivered: delivered as u32, lost: (sent - delivered) as u32 }
}

/// Why a pair transfer moved nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkRefusal { NoChannel, OutOfRange, DestinationFull, NoEnergy, Budget }

/// Energy cost of travelling between two anchors: same owner/frequency and
/// data range as `price_transfer`; cost grows with ceil distance. Integer-only.
pub fn price_travel(src: &LinkEndpoint, dst: &LinkEndpoint) -> Result<u32, LinkRefusal> {
    let Some(p) = PRICING.as_ref() else { return Err(LinkRefusal::NoChannel) };
    if src.owner != dst.owner || src.frequency != dst.frequency {
        return Err(LinkRefusal::NoChannel);
    }
    let d = dst.pos - src.pos;
    let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
    let r = i64::from(p.range.max(0));
    if d2 > r * r {
        return Err(LinkRefusal::OutOfRange);
    }
    let dist = (d2 as f64).sqrt().ceil() as u64;
    let cost = dist.saturating_mul(p.loss_permille_per_block.max(1)).max(1);
    Ok(cost.min(u64::from(u32::MAX)) as u32)
}

/// A warp stone: a travel endpoint with wear and a cooldown (L132).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarpStone { pub ep: LinkEndpoint, pub durability: u16, pub ready_tick: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarpRefusal { Link(LinkRefusal), Broken, Cooling, NoEnergy }

/// Travel src -> dst: checks wear and cooldown, debits energy, wears the source
/// and starts its cooldown. Pure; no caller wired yet.
pub fn warp_travel(
    src: &mut WarpStone, dst: &WarpStone, now: u64, energy: &mut u32, cooldown_ticks: u64,
) -> Result<u32, WarpRefusal> {
    if src.durability == 0 || dst.durability == 0 {
        return Err(WarpRefusal::Broken);
    }
    if now < src.ready_tick {
        return Err(WarpRefusal::Cooling);
    }
    let cost = price_travel(&src.ep, &dst.ep).map_err(WarpRefusal::Link)?;
    if *energy < cost {
        return Err(WarpRefusal::NoEnergy);
    }
    *energy -= cost;
    src.durability -= 1;
    src.ready_tick = now.saturating_add(cooldown_ticks);
    Ok(cost)
}

/// Recurring cost of one jump, shown before activation (C-MC1):
/// (energy per jump, jumps left before the source breaks, cooldown ticks).
pub fn warp_recurring_preview(
    src: &WarpStone, dst: &WarpStone, cooldown_ticks: u64,
) -> Result<(u32, u16, u64), WarpRefusal> {
    let cost = price_travel(&src.ep, &dst.ep).map_err(WarpRefusal::Link)?;
    Ok((cost, src.durability.min(dst.durability), cooldown_ticks))
}

/// Registry of warp stones; travel looks the destination up by owner+frequency.
#[derive(Clone, Debug, Default)]
pub struct WarpTable { pub stones: Vec<WarpStone> }

impl WarpTable {
    /// Replaces any stone at the same position, keeping deterministic order.
    pub fn register(&mut self, s: WarpStone) {
        self.stones.retain(|w| w.ep.pos != s.ep.pos);
        self.stones.push(s);
        self.stones.sort_by_key(|w| w.ep.pos.to_array());
    }

    /// Jump from the stone at `from` to the first other stone of the same
    /// owner and frequency; other owners' stones are never consulted.
    pub fn travel(&mut self, from: IVec3, now: u64, energy: &mut u32, cooldown_ticks: u64) -> Result<IVec3, WarpRefusal> {
        let si = self.stones.iter().position(|w| w.ep.pos == from).ok_or(WarpRefusal::Link(LinkRefusal::NoChannel))?;
        let ep = self.stones[si].ep;
        let di = self.stones.iter().position(|w| {
            w.ep.pos != from && w.ep.owner == ep.owner && w.ep.frequency == ep.frequency
        }).ok_or(WarpRefusal::Link(LinkRefusal::NoChannel))?;
        let dst = self.stones[di];
        let mut src = self.stones[si];
        warp_travel(&mut src, &dst, now, energy, cooldown_ticks)?;
        self.stones[si] = src;
        Ok(dst.ep.pos)
    }
}

/// Owner id of waypoints shared by every player (L133).
pub const SHARED_WAYPOINT_OWNER: u64 = 0;

/// A warp stone on the shared channel: any player's global waypoints match
/// because they all carry the same owner id.
pub fn global_waypoint(frequency: u32, pos: IVec3, durability: u16) -> WarpStone {
    WarpStone {
        ep: LinkEndpoint { owner: SHARED_WAYPOINT_OWNER, frequency, pos },
        durability,
        ready_tick: 0,
    }
}

/// Warp-stone rules from `assets/warp_stones.ron`. Blocks, fixed steps, energy units.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct WarpRules {
    pub range: i32,
    pub global_range_free: bool,
    pub durability: u16,
    pub wear_per_use: u16,
    pub cooldown_ticks: u64,
    pub base_cost: u32,
    pub cost_per_block: u32,
    pub admissions_per_tick: u32,
}

static WARP_RULES: std::sync::LazyLock<Option<WarpRules>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/warp_stones.ron")).ok()
});

pub fn warp_rules() -> Option<&'static WarpRules> {
    WARP_RULES.as_ref()
}

impl WarpTable {
    /// One jump from the stone at `from` under the data rules. Check order:
    /// channel, admission, range, cooldown, wear, energy. On success debits
    /// `energy`, wears and cools the source; returns (destination, cost).
    pub fn use_stone(&mut self, from: IVec3, now: u64, energy: &mut u32, rules: &WarpRules) -> Result<(IVec3, u32), WarpRefusal> {
        let no_channel = WarpRefusal::Link(LinkRefusal::NoChannel);
        let si = self.stones.iter().position(|w| w.ep.pos == from).ok_or(no_channel)?;
        let src = self.stones[si];
        let dst = *self.pair_of(&src).ok_or(no_channel)?;
        let admitted = admit_transfers(&[(src.ep.owner, src.ep.frequency)], rules.admissions_per_tick);
        if admitted.first() != Some(&true) {
            return Err(WarpRefusal::Link(LinkRefusal::Budget));
        }
        let d = dst.ep.pos - from;
        let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
        let r = i64::from(rules.range.max(0));
        let shared = src.ep.owner == SHARED_WAYPOINT_OWNER && rules.global_range_free;
        if !shared && d2 > r * r {
            return Err(WarpRefusal::Link(LinkRefusal::OutOfRange));
        }
        if now < src.ready_tick {
            return Err(WarpRefusal::Cooling);
        }
        if src.durability == 0 {
            return Err(WarpRefusal::Broken);
        }
        let dist = (d2 as f64).sqrt().ceil() as u64;
        let cost = u64::from(rules.base_cost)
            .saturating_add(dist.saturating_mul(u64::from(rules.cost_per_block)))
            .min(u64::from(u32::MAX)) as u32;
        if *energy < cost {
            return Err(WarpRefusal::NoEnergy);
        }
        *energy -= cost;
        let stone = &mut self.stones[si];
        stone.durability = stone.durability.saturating_sub(rules.wear_per_use);
        stone.ready_tick = now.saturating_add(rules.cooldown_ticks);
        Ok((dst.ep.pos, cost))
    }
}

impl WarpTable {
    /// Registers a player-set stone. A stone already at that position keeps
    /// its wear and cooldown, so setting it again changes only owner and
    /// channel and cannot skip the cooldown or mend the stone.
    ///
    /// Returns false and changes nothing when the save could not keep the
    /// stone: the registry is full or the position is outside the saved range.
    pub fn place(&mut self, mut s: WarpStone) -> bool {
        if s.ep.pos.to_array().iter().any(|v| v.unsigned_abs() > MAX_WARP_COORD) {
            return false;
        }
        match self.stones.iter().find(|w| w.ep.pos == s.ep.pos) {
            Some(old) => {
                s.durability = old.durability.min(s.durability);
                s.ready_tick = old.ready_tick.max(s.ready_tick);
            }
            None if self.stones.len() >= MAX_SAVED_WARP_STONES => return false,
            None => {}
        }
        self.register(s);
        true
    }

    pub fn has_stone(&self, pos: IVec3) -> bool {
        self.stones.iter().any(|w| w.ep.pos == pos)
    }

    /// The stone a jump from `src` lands on: the nearest other stone of the
    /// same owner and channel. Equal distances keep registry (position) order,
    /// so a channel with two stones pairs exactly as before.
    fn pair_of(&self, src: &WarpStone) -> Option<&WarpStone> {
        self.stones
            .iter()
            .filter(|w| w.ep.pos != src.ep.pos && w.ep.owner == src.ep.owner && w.ep.frequency == src.ep.frequency)
            .min_by_key(|w| {
                let d = w.ep.pos - src.ep.pos;
                i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2)
            })
    }

    /// Blocks (rounded up) from the stone at `from` to the stone it pairs
    /// with. `None` off a stone or without a pair. Read-only.
    pub fn pair_distance(&self, from: IVec3) -> Option<u32> {
        let src = self.stones.iter().find(|w| w.ep.pos == from)?;
        let d = self.pair_of(src)?.ep.pos - from;
        let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
        Some((d2 as f64).sqrt().ceil().min(f64::from(u32::MAX)) as u32)
    }

    /// Tail of the set reply: whether the stone at `pos` has a pair yet and
    /// whether that pair is within reach. Read-only.
    fn pair_note(&self, pos: IVec3, rules: &WarpRules) -> String {
        let Some(blocks) = self.pair_distance(pos) else { return "no paired stone yet".to_owned() };
        let shared = self.stones.iter().any(|w| w.ep.pos == pos && w.ep.owner == SHARED_WAYPOINT_OWNER);
        let limit = rules.range.max(0);
        if !(shared && rules.global_range_free) && i64::from(blocks) > i64::from(limit) {
            format!("pair is {blocks} blocks away, limit {limit}")
        } else {
            format!("pair is {blocks} blocks away")
        }
    }

    /// Out-of-range reply naming how far the pair is and the limit.
    fn out_of_range_text(&self, from: IVec3, rules: &WarpRules) -> String {
        match self.pair_distance(from) {
            Some(blocks) => format!("Stone is out of range: {blocks} blocks away, limit {}", rules.range.max(0)),
            None => "Stone is out of range".to_owned(),
        }
    }

    /// What a jump from the stone at `from` would cost under the data rules,
    /// without changing anything: (energy, uses left on the source, steps
    /// until the source is ready). Refuses no pair and out of range like `use_stone`.
    pub fn preview(&self, from: IVec3, now: u64, rules: &WarpRules) -> Result<(u32, u16, u64), WarpRefusal> {
        let no_channel = WarpRefusal::Link(LinkRefusal::NoChannel);
        let src = self.stones.iter().find(|w| w.ep.pos == from).ok_or(no_channel)?;
        let dst = self.pair_of(src).ok_or(no_channel)?;
        let d = dst.ep.pos - from;
        let d2 = i64::from(d.x).pow(2) + i64::from(d.y).pow(2) + i64::from(d.z).pow(2);
        let r = i64::from(rules.range.max(0));
        let shared = src.ep.owner == SHARED_WAYPOINT_OWNER && rules.global_range_free;
        if !shared && d2 > r * r {
            return Err(WarpRefusal::Link(LinkRefusal::OutOfRange));
        }
        let dist = (d2 as f64).sqrt().ceil() as u64;
        let cost = u64::from(rules.base_cost)
            .saturating_add(dist.saturating_mul(u64::from(rules.cost_per_block)))
            .min(u64::from(u32::MAX)) as u32;
        let uses = src.durability.checked_div(rules.wear_per_use).unwrap_or(u16::MAX);
        Ok((cost, uses, src.ready_tick.saturating_sub(now)))
    }
}

/// Most stones one save keeps; extra stones are not written.
pub const MAX_SAVED_WARP_STONES: usize = 4096;
const MAX_WARP_COORD: u32 = 30_000_000;

impl WarpTable {
    /// Save words: count, then per stone owner (lo, hi), frequency, x, y, z,
    /// durability, ready step (lo, hi). Registry order, which is sorted.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let kept = || self.stones.iter()
            .filter(|w| w.ep.pos.to_array().iter().all(|v| v.unsigned_abs() <= MAX_WARP_COORD))
            .take(MAX_SAVED_WARP_STONES);
        let mut push = |v: u32| out.extend_from_slice(&v.to_le_bytes());
        push(kept().count() as u32);
        for w in kept() {
            push(w.ep.owner as u32);
            push((w.ep.owner >> 32) as u32);
            push(w.ep.frequency);
            for v in w.ep.pos.to_array() { push(v as u32); }
            push(u32::from(w.durability));
            push(w.ready_tick as u32);
            push((w.ready_tick >> 32) as u32);
        }
    }

    /// Reads what `encode` wrote. `None` on a count, position or wear outside
    /// the bounds, or when `word` runs out.
    pub fn decode(word: &mut dyn FnMut() -> Option<u32>) -> Option<Self> {
        let count = word()? as usize;
        if count > MAX_SAVED_WARP_STONES {
            return None;
        }
        let mut stones = Vec::with_capacity(count);
        for _ in 0..count {
            let owner = u64::from(word()?) | u64::from(word()?) << 32;
            let frequency = word()?;
            let pos = IVec3::new(word()? as i32, word()? as i32, word()? as i32);
            let durability = u16::try_from(word()?).ok()?;
            let ready_tick = u64::from(word()?) | u64::from(word()?) << 32;
            if pos.to_array().iter().any(|v| v.unsigned_abs() > MAX_WARP_COORD) {
                return None;
            }
            stones.push(WarpStone { ep: LinkEndpoint { owner, frequency, pos }, durability, ready_tick });
        }
        stones.sort_by_key(|w| w.ep.pos.to_array());
        stones.dedup_by_key(|w| w.ep.pos);
        Some(Self { stones })
    }
}

/// Owner id of the local player's private stones (0 is the shared channel).
const LOCAL_WARP_OWNER: u64 = 1;

/// `/warp set <channel>` marks a stone at the player's feet; `/warp go` jumps
/// from the stone underfoot to its pair. Only with the warp_stones system on.
pub fn warp_command(world: &mut World, player: &mut crate::player::Player, args: &str) -> String {
    const USAGE: &str = "Usage: /warp set <channel> | share <channel> | remove | cost | go | list";
    const NO_ROOM: &str = "No room for another warp stone";
    if !world.rules.systems.enabled("warp_stones") {
        return "Warp stones are off in this world".to_owned();
    }
    let Some(rules) = warp_rules() else { return "Warp stones are unavailable".to_owned() };
    let feet = player.pos.floor().as_ivec3();
    let mut words = args.split_whitespace();
    match words.next() {
        Some("set") => {
            let Some(frequency) = words.next().and_then(|w| w.parse::<u32>().ok()) else { return USAGE.to_owned() };
            let placed = world.factory.warps.place(WarpStone {
                ep: LinkEndpoint { owner: LOCAL_WARP_OWNER, frequency, pos: feet },
                durability: rules.durability,
                ready_tick: 0,
            });
            if !placed { return NO_ROOM.to_owned(); }
            format!("Warp stone set on channel {frequency}, {}", world.factory.warps.pair_note(feet, rules))
        }
        // L133: a shared stone pairs with every shared stone on its channel.
        Some("share") => {
            let Some(frequency) = words.next().and_then(|w| w.parse::<u32>().ok()) else { return USAGE.to_owned() };
            if !world.factory.warps.place(global_waypoint(frequency, feet, rules.durability)) {
                return NO_ROOM.to_owned();
            }
            format!("Shared warp stone set on channel {frequency}, {}", world.factory.warps.pair_note(feet, rules))
        }
        Some("remove") => {
            let stones = &mut world.factory.warps.stones;
            let before = stones.len();
            stones.retain(|w| w.ep.pos != feet);
            if stones.len() < before { "Warp stone removed".to_owned() } else { "No stone here".to_owned() }
        }
        Some("list") => {
            let stones = &world.factory.warps.stones;
            let shared = stones.iter().filter(|w| w.ep.owner == SHARED_WAYPOINT_OWNER).count();
            let total = format!("Warp stones: {} ({shared} shared)", stones.len());
            // Standing on a stone also names its channel and wear, which no
            // other reply shows once the stone is set.
            match stones.iter().find(|w| w.ep.pos == feet) {
                Some(here) => {
                    let kind = if here.ep.owner == SHARED_WAYPOINT_OWNER { "shared channel" } else { "channel" };
                    let uses = here.durability.checked_div(rules.wear_per_use).unwrap_or(u16::MAX);
                    format!("{total}. This stone: {kind} {}, {uses} uses left", here.ep.frequency)
                }
                None => total,
            }
        }
        // Shows the price before the jump; changes nothing.
        Some("cost") => {
            if !world.factory.warps.has_stone(feet) {
                return "No stone here".to_owned();
            }
            match world.factory.warps.preview(feet, world.environment.fixed_steps, rules) {
                Ok((_, 0, _)) => "Stone is worn out".to_owned(),
                Ok((cost, uses, wait)) => {
                    let state = if wait == 0 { "ready" } else { "cooling down" };
                    format!("Jump costs {cost} energy, {uses} uses left, {state}")
                }
                Err(WarpRefusal::Link(LinkRefusal::OutOfRange)) => world.factory.warps.out_of_range_text(feet, rules),
                Err(_) => "No matching stone".to_owned(),
            }
        }
        Some("go") => {
            if world.adventure.is_dead() {
                return "Respawn before travelling".to_owned();
            }
            if !world.factory.warps.has_stone(feet) {
                return "No stone here".to_owned();
            }
            let free = world.rules.mode.creative_tools();
            let held = if free { u32::MAX } else { crate::world::mining::crater::carried_energy(world) };
            let mut energy = held;
            let now = world.environment.fixed_steps;
            match world.factory.warps.use_stone(feet, now, &mut energy, rules) {
                Ok((to, cost)) => {
                    if !free {
                        crate::world::mining::crater::drain_carried(world, held - energy);
                    }
                    crate::world_commands::place(player, to.as_vec3() + Vec3::new(0.5, 0.0, 0.5));
                    format!("Travelled to the paired stone for {cost} energy")
                }
                Err(WarpRefusal::Link(LinkRefusal::OutOfRange)) => world.factory.warps.out_of_range_text(feet, rules),
                Err(WarpRefusal::Link(_)) => "No matching stone".to_owned(),
                Err(WarpRefusal::Cooling) => "Still cooling down".to_owned(),
                Err(WarpRefusal::Broken) => "Stone is worn out".to_owned(),
                // Names the shortfall; the preview reads the same rules and changes nothing.
                Err(WarpRefusal::NoEnergy) => match world.factory.warps.preview(feet, now, rules) {
                    Ok((cost, _, _)) => format!("Not enough energy: jump costs {cost}, you carry {held}"),
                    Err(_) => "Not enough energy".to_owned(),
                },
            }
        }
        _ => USAGE.to_owned(),
    }
}

#[cfg(test)]
mod travel_price_tests {
    use super::*;

    fn ep(owner: u64, frequency: u32, x: i32) -> LinkEndpoint {
        LinkEndpoint { owner, frequency, pos: IVec3::new(x, 0, 0) }
    }

    #[test]
    fn travel_refusals_and_distance_cost() {
        assert_eq!(price_travel(&ep(1, 5, 0), &ep(2, 5, 1)), Err(LinkRefusal::NoChannel));
        assert_eq!(price_travel(&ep(1, 5, 0), &ep(1, 6, 1)), Err(LinkRefusal::NoChannel));
        assert_eq!(price_travel(&ep(1, 5, 0), &ep(1, 5, 1_000_000)), Err(LinkRefusal::OutOfRange));
        let near = price_travel(&ep(1, 5, 0), &ep(1, 5, 2));
        let far = price_travel(&ep(1, 5, 0), &ep(1, 5, 6));
        assert!(near.is_ok() && far.is_ok());
        assert!(far.unwrap_or(0) > near.unwrap_or(u32::MAX));
    }
}

/// Placeholder per-tick admissions for one (owner, frequency) pair.
pub const LINK_ADMISSIONS_PER_TICK: u32 = 8;

/// Admits at most `cap` requests per (owner, frequency) in input order.
pub fn admit_transfers(requests: &[(u64, u32)], cap: u32) -> Vec<bool> {
    let mut used: FastMap<(u64, u32), u32> = FastMap::default();
    requests
        .iter()
        .map(|k| {
            let n = used.entry(*k).or_insert(0);
            if *n < cap {
                *n += 1;
                true
            } else {
                false
            }
        })
        .collect()
}

/// Spark transfer: moves up to `amount` mana from `src` to a same-owner,
/// same-frequency receiver pool (`room` free space). Returns moved amount;
/// source loses exactly what the destination gains. Other owners are refused.
pub fn spark_transfer(src: &LinkEndpoint, dst: &LinkEndpoint, admitted: bool, amount: u32, src_stock: &mut u32, dst_room: &mut u32) -> u32 {
    if !admitted || src.owner != dst.owner || src.frequency != dst.frequency {
        return 0;
    }
    let moved = amount.min(*src_stock).min(*dst_room);
    *src_stock -= moved;
    *dst_room -= moved;
    moved
}

/// Identity-bound orb access: only the bound owner may move essence between
/// the orb (`orb_stock`) and a network pool (`pool_room`). Quantities are
/// conserved; returns the amount moved. Not wired: no orb kind yet.
pub fn orb_transfer(bound_owner: u64, actor: u64, amount: u32, orb_stock: &mut u32, pool_room: &mut u32) -> u32 {
    if bound_owner == SHARED_WAYPOINT_OWNER || bound_owner != actor {
        return 0;
    }
    let moved = amount.min(*orb_stock).min(*pool_room);
    *orb_stock -= moved;
    *pool_room -= moved;
    moved
}

/// Paired-chest item transfer: same owner and frequency, within range, and
/// energy per item. Conserved; returns items moved. Debits both sides.
pub fn linked_item_transfer(
    a: &LinkEndpoint, b: &LinkEndpoint, range: i32, energy_per_item: u32,
    src_items: &mut u32, dst_room: &mut u32, energy: &mut u32, want: u32,
) -> Result<u32, LinkRefusal> {
    if a.owner != b.owner || a.frequency != b.frequency || a.pos == b.pos { return Err(LinkRefusal::NoChannel); }
    if (a.pos - b.pos).length_squared() > range * range { return Err(LinkRefusal::NoChannel); }
    let by_energy = if energy_per_item == 0 { want } else { *energy / energy_per_item };
    let moved = want.min(*src_items).min(*dst_room).min(by_energy);
    if moved == 0 { return Err(LinkRefusal::NoEnergy); }
    *src_items -= moved;
    *dst_room -= moved;
    *energy -= moved * energy_per_item;
    Ok(moved)
}

/// Refusal for a request that `admit_transfers` turned down.
pub fn refusal_if_unadmitted(admitted: bool) -> Result<(), LinkRefusal> {
    if admitted { Ok(()) } else { Err(LinkRefusal::NoChannel) }
}

/// Deterministic DFS over link edges (from, to) sorted by position; returns a
/// node on a cycle (self-loops included) or None when the routes are acyclic.
pub fn link_cycle(edges: &[(IVec3, IVec3)]) -> Option<IVec3> {
    let key = |p: IVec3| (p.x, p.y, p.z);
    let mut e: Vec<(IVec3, IVec3)> = edges.to_vec();
    e.sort_by_key(|&(a, b)| (key(a), key(b)));
    e.dedup();
    let mut nodes: Vec<IVec3> = e.iter().flat_map(|&(a, b)| [a, b]).collect();
    nodes.sort_by_key(|&p| key(p));
    nodes.dedup();
    // 0 = unvisited, 1 = on stack, 2 = done
    let mut state = vec![0u8; nodes.len()];
    let idx = |p: IVec3| nodes.binary_search_by_key(&key(p), |&n| key(n)).unwrap_or(0);
    for start in 0..nodes.len() {
        if state[start] != 0 { continue; }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        state[start] = 1;
        while let Some(&mut (n, ref mut next)) = stack.last_mut() {
            let from = nodes[n];
            let lo = e.partition_point(|&(a, _)| key(a) < key(from));
            let pos = lo + *next;
            if pos < e.len() && e[pos].0 == from {
                *next += 1;
                let m = idx(e[pos].1);
                if state[m] == 1 { return Some(nodes[m]); }
                if state[m] == 0 {
                    state[m] = 1;
                    stack.push((m, 0));
                }
            } else {
                state[n] = 2;
                stack.pop();
            }
        }
    }
    None
}

/// Signal reservation: a train claims every segment of `route` at once, or
/// none when any segment is held by another train. Returns true when granted.
pub fn reserve_route(held: &mut Vec<(IVec3, u32)>, route: &[IVec3], train: u32) -> bool {
    if route.iter().any(|p| held.iter().any(|&(h, t)| h == *p && t != train)) {
        return false;
    }
    for p in route {
        if !held.iter().any(|&(h, _)| h == *p) {
            held.push((*p, train));
        }
    }
    true
}

/// Release all segments held by `train`.
pub fn release_route(held: &mut Vec<(IVec3, u32)>, train: u32) {
    held.retain(|&(_, t)| t != train);
}

/// Typed purpose of a point-to-point route.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkKind { #[default] Energy, Travel, Mana, Item }

/// Shared wireless registry: transmitters and receivers keyed by owner+frequency.
/// Not saved; callers rebuild it from machines. Range and loss come from data.
#[derive(Clone, Debug, Default)]
pub struct LinkNetwork {
    pub transmitters: Vec<LinkEndpoint>,
    pub receivers: Vec<LinkEndpoint>,
}

impl LinkNetwork {
    /// Diagnostic for the caller's own channel across transmitters and
    /// receivers; other owners' endpoints are never consulted or disclosed.
    pub fn probe(&self, owner: u64, frequency: u32, from: IVec3, range: i32) -> LinkProbe {
        let a = probe_link(&self.transmitters, owner, frequency, from, range);
        let b = probe_link(&self.receivers, owner, frequency, from, range);
        match (a, b) {
            (LinkProbe::InRange, _) | (_, LinkProbe::InRange) => LinkProbe::InRange,
            (LinkProbe::NoChannel, LinkProbe::NoChannel) => LinkProbe::NoChannel,
            _ => LinkProbe::OutOfRange,
        }
    }

    /// True when `edges` (from -> to) contain a cycle, including self-loops.
    pub fn has_recursive_route(edges: &[(IVec3, IVec3)]) -> bool {
        let mut nodes: Vec<IVec3> = edges.iter().flat_map(|e| [e.0, e.1]).collect();
        nodes.sort_by_key(|p| (p.x, p.y, p.z));
        nodes.dedup();
        let mut indeg: Vec<usize> = vec![0; nodes.len()];
        let idx = |p: IVec3| nodes.iter().position(|n| *n == p).unwrap_or(0);
        for e in edges { indeg[idx(e.1)] += 1; }
        let mut stack: Vec<usize> = (0..nodes.len()).filter(|&i| indeg[i] == 0).collect();
        let mut seen = 0;
        while let Some(i) = stack.pop() {
            seen += 1;
            for e in edges.iter().filter(|e| e.0 == nodes[i]) {
                let j = idx(e.1);
                indeg[j] -= 1;
                if indeg[j] == 0 { stack.push(j); }
            }
        }
        seen < nodes.len()
    }

    /// Typed route: only Energy routes carry the priced energy transfer; other
    /// kinds are refused with NoChannel until their owners price them.
    pub fn transfer_kind(&self, kind: LinkKind, rx: &LinkEndpoint, want: u32, space: u32) -> Result<LinkTransfer, LinkRefusal> {
        if kind != LinkKind::Energy { return Err(LinkRefusal::NoChannel); }
        self.transfer(rx, want, space)
    }

    /// Moves up to `want` energy from the first transmitter paired with `rx`.
    /// Returns the priced transfer; the caller debits `sent` at the source and
    /// credits `delivered` at the destination (`lost` is the explicit cost).
    pub fn transfer(&self, rx: &LinkEndpoint, want: u32, space: u32) -> Result<LinkTransfer, LinkRefusal> {
        if want == 0 { return Err(LinkRefusal::NoEnergy); }
        let mut edges: Vec<(IVec3, IVec3)> = Vec::new();
        for t in self.transmitters.iter().filter(|t| t.owner == rx.owner && t.frequency == rx.frequency) {
            edges.push((t.pos, rx.pos));
            for r in self.receivers.iter().filter(|r| r.owner == rx.owner && r.frequency == rx.frequency) {
                edges.push((t.pos, r.pos));
            }
        }
        if link_cycle(&edges).is_some() { return Err(LinkRefusal::NoChannel); }
        let mut seen = false;
        let mut in_range = false;
        for tx in self.transmitters.iter().filter(|t| t.owner == rx.owner && t.frequency == rx.frequency) {
            seen = true;
            if space == 0 { continue; }
            let t = price_transfer(tx, rx, want, space);
            if t.sent > 0 { return Ok(t); }
            in_range = true;
        }
        if !seen { return Err(LinkRefusal::NoChannel); }
        if space == 0 { return Err(LinkRefusal::DestinationFull); }
        let _ = in_range;
        let near = probe_link(&self.transmitters, rx.owner, rx.frequency, rx.pos, i32::MAX / 4);
        let _ = near;
        Err(LinkRefusal::OutOfRange)
    }
}

#[cfg(test)]
mod cell_capacity_tests {
    use super::super::induction::CELL_CAPACITY;
    use super::*;

    fn ep(owner: u64, frequency: u32, x: i32) -> LinkEndpoint {
        LinkEndpoint { owner, frequency, pos: IVec3::new(x, 0, 0) }
    }

    #[test]
    fn in_range_conserves_and_debits() {
        let (mut a, mut b) = (10_000u32, 0u32);
        let t = apply_transfer(&ep(1, 5, 0), &ep(1, 5, 4), &mut a, &mut b, CELL_CAPACITY);
        assert_eq!(t.sent, t.delivered + t.lost);
        assert_eq!(a, 10_000 - t.sent);
        assert_eq!(b, t.delivered);
    }

    #[test]
    fn full_cell_admits_nothing() {
        let (mut a, mut b) = (10_000u32, CELL_CAPACITY);
        let t = apply_transfer(&ep(1, 5, 0), &ep(1, 5, 4), &mut a, &mut b, CELL_CAPACITY);
        assert_eq!((t, a, b), (LinkTransfer::default(), 10_000, CELL_CAPACITY));
    }

    #[test]
    fn mismatch_or_far_moves_nothing() {
        for dst in [ep(2, 5, 4), ep(1, 6, 4), ep(1, 5, 10_000_000)] {
            let (mut a, mut b) = (10_000u32, 0u32);
            let t = apply_transfer(&ep(1, 5, 0), &dst, &mut a, &mut b, CELL_CAPACITY);
            assert_eq!((t, a, b), (LinkTransfer::default(), 10_000, 0));
        }
    }
}

#[cfg(test)]
mod remote_link_tests {
    use super::*;

    fn ep(owner: u64, frequency: u32, x: i32) -> LinkEndpoint {
        LinkEndpoint { owner, frequency, pos: IVec3::new(x, 0, 0) }
    }

    #[test]
    fn wrong_owner_or_frequency_moves_nothing() {
        let net = LinkNetwork { transmitters: vec![ep(1, 5, 0)], receivers: vec![] };
        assert_eq!(net.transfer(&ep(2, 5, 1), 100, 100), Err(LinkRefusal::NoChannel));
        assert_eq!(net.transfer(&ep(1, 6, 1), 100, 100), Err(LinkRefusal::NoChannel));
        let (mut a, mut b) = (100u32, 0u32);
        let t = apply_transfer(&ep(1, 5, 0), &ep(2, 5, 1), &mut a, &mut b, 1000);
        assert_eq!((t, a, b), (LinkTransfer::default(), 100, 0));
    }

    #[test]
    fn out_of_range_moves_nothing() {
        let net = LinkNetwork { transmitters: vec![ep(1, 5, 0)], receivers: vec![] };
        assert_eq!(net.transfer(&ep(1, 5, 10_000_000), 100, 100), Err(LinkRefusal::OutOfRange));
        let (mut a, mut b) = (100u32, 0u32);
        apply_transfer(&ep(1, 5, 0), &ep(1, 5, 10_000_000), &mut a, &mut b, 1000);
        assert_eq!((a, b), (100, 0));
    }

    #[test]
    fn recursive_routes_refused() {
        let net = LinkNetwork { transmitters: vec![ep(1, 5, 0)], receivers: vec![ep(1, 5, 0)] };
        assert_eq!(net.transfer(&ep(1, 5, 1), 100, 100), Err(LinkRefusal::NoChannel));
        let a = IVec3::new(0, 0, 0);
        let b = IVec3::new(1, 0, 0);
        let c = IVec3::new(2, 0, 0);
        assert!(link_cycle(&[(a, a)]).is_some());
        assert!(link_cycle(&[(a, b), (b, a)]).is_some());
        assert!(link_cycle(&[(a, b), (b, c)]).is_none());
        let (mut x, mut y) = (100u32, 0u32);
        let t = apply_transfer(&ep(1, 5, 0), &ep(1, 5, 1), &mut x, &mut y, 1000);
        assert_eq!(x + t.sent, 100);
        assert_eq!(y, t.delivered);
    }

    #[test]
    fn full_destination_and_conservation() {
        let net = LinkNetwork { transmitters: vec![ep(1, 5, 0)], receivers: vec![] };
        assert_eq!(net.transfer(&ep(1, 5, 1), 100, 0), Err(LinkRefusal::DestinationFull));
        let (mut a, mut b) = (100u32, 0u32);
        let t = apply_transfer(&ep(1, 5, 0), &ep(1, 5, 1), &mut a, &mut b, 1000);
        assert_eq!(t.sent, t.delivered + t.lost);
        assert_eq!(a + t.sent, 100);
        assert_eq!(b, t.delivered);
    }
}

impl LinkNetwork {
    /// Shares `supply` from the paired transmitters among receivers of one
    /// channel. `wants` = (receiver index, priority, free space); higher
    /// priority is served first, ties by position then index (deterministic).
    /// Returns (receiver index, transfer) in service order; total `sent` <= supply.
    pub fn distribute(&self, wants: &[(usize, u8, u32)], mut supply: u32) -> Vec<(usize, LinkTransfer)> {
        let mut order: Vec<&(usize, u8, u32)> = wants.iter().filter(|w| w.0 < self.receivers.len()).collect();
        order.sort_by_key(|w| {
            let p = self.receivers[w.0].pos;
            (std::cmp::Reverse(w.1), p.x, p.y, p.z, w.0)
        });
        let mut out = Vec::new();
        for &&(i, _, space) in &order {
            if supply == 0 { break; }
            if let Ok(t) = self.transfer(&self.receivers[i], supply, space) {
                supply -= t.sent;
                out.push((i, t));
            }
        }
        out
    }
}

#[derive(serde::Deserialize)]
struct ExchangeOffer {
    id: String,
    give: u32,
    take: u32,
    stock: u32,
    refresh_ticks: u64,
}

#[derive(serde::Deserialize)]
struct ExchangeTable {
    offers: Vec<ExchangeOffer>,
}

static EXCHANGE: std::sync::LazyLock<Option<ExchangeTable>> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../../../../assets/elven_exchange.ron")).ok()
});

/// Persistent state of one offer: units already sold and the fixed tick of the last refill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OfferState {
    pub sold: u32,
    pub refreshed_tick: u64,
}

/// Prices an exchange of `units` batches of offer `id`. Returns (paid, received) and
/// updates `state`; (0,0) on unknown offer or short stock. Stock refills every
/// `refresh_ticks` fixed ticks. Caller must hold `paid` before committing.
pub fn exchange_offer(id: &str, units: u32, state: &mut OfferState, tick: u64) -> (u32, u32) {
    let Some(o) = EXCHANGE.as_ref().and_then(|t| t.offers.iter().find(|o| o.id == id)) else { return (0, 0) };
    if o.refresh_ticks > 0 && tick.saturating_sub(state.refreshed_tick) >= o.refresh_ticks {
        state.sold = 0;
        state.refreshed_tick = tick;
    }
    if units == 0 || o.stock.saturating_sub(state.sold) < units {
        return (0, 0);
    }
    state.sold += units;
    (o.give.saturating_mul(units), o.take.saturating_mul(units))
}

/// Units of offer `id` still available at `tick` (0 for unknown offers).
pub fn exchange_stock_left(id: &str, state: &OfferState, tick: u64) -> u32 {
    let Some(o) = EXCHANGE.as_ref().and_then(|t| t.offers.iter().find(|o| o.id == id)) else { return 0 };
    if o.refresh_ticks > 0 && tick.saturating_sub(state.refreshed_tick) >= o.refresh_ticks {
        return o.stock;
    }
    o.stock.saturating_sub(state.sold)
}

/// Offer ids in the loaded exchange table (empty when the table failed to load).
pub fn exchange_offer_ids() -> Vec<String> {
    EXCHANGE.as_ref().map(|t| t.offers.iter().map(|o| o.id.clone()).collect()).unwrap_or_default()
}

pub fn mast(anchor_m: Vec3) -> Vec3 {
    anchor_m + Vec3::new(0.5, CROSSARM_Y_M, 0.5)
}

pub fn segments(a: Vec3, b: Vec3) -> impl Iterator<Item = (Vec3, Vec3)> {
    let delta = (a - b).abs();
    let arm = if delta.x > delta.z { Vec3::Z } else { Vec3::X };
    let sag = (a - b).xz().length() * 0.052;
    [-0.73, 0.0, 0.73].into_iter().flat_map(move |phase| {
        (0..SEGMENTS).map(move |i| {
            let point = |j| {
                let t = j as f32 / SEGMENTS as f32;
                a.lerp(b, t) + arm * phase - Vec3::Y * (4.0 * t * (1.0 - t) * sag)
            };
            (point(i), point(i + 1))
        })
    })
}

/// Watches only chunks touched by checked spans. Region versions survive
/// eviction and writeback, so moving away from a factory cannot cut its power.
#[derive(Clone, Default)]
pub(super) struct Terrain {
    chunks: FastMap<IVec3, Option<u64>>,
    checked: FastMap<(IVec3, IVec3), Option<IVec3>>,
}

fn ordered_span(a: IVec3, b: IVec3) -> (IVec3, IVec3) {
    if a.to_array() < b.to_array() {
        (a, b)
    } else {
        (b, a)
    }
}

impl Terrain {
    pub fn changed(&self, world: &World) -> bool {
        self.chunks
            .iter()
            .any(|(&chunk, &version)| world.regions.source_version(chunk) != version)
    }

    pub fn obstruction(&mut self, world: &World, a: IVec3, b: IVec3) -> Option<IVec3> {
        let key = ordered_span(a, b);
        if let Some(&obstruction) = self.checked.get(&key) {
            return obstruction;
        }
        let obstruction = self.scan(world, key.0, key.1);
        if self.checked.len() < super::MAX_MACHINERY * 2 {
            self.checked.insert(key, obstruction);
        }
        obstruction
    }

    fn scan(&mut self, world: &World, a: IVec3, b: IVec3) -> Option<IVec3> {
        let scale = world.voxel_scale.meters();
        let endpoints = [a, b].map(|p| mast(p.as_vec3() * scale));
        let mut last_chunk = None;
        for (a, b) in segments(endpoints[0], endpoints[1]) {
            if let Some(block) = first_solid(a / scale, b / scale, |cell| {
                let chunk = chunk_coord_from_world_block(cell);
                if last_chunk != Some(chunk) {
                    self.chunks
                        .entry(chunk)
                        .or_insert_with(|| world.regions.source_version(chunk));
                    last_chunk = Some(chunk);
                }
                world.get(cell).is_solid()
            }) {
                return Some(block);
            }
        }
        None
    }
}

/// Voxel traversal of one chord of the drawn span. Do not skip cells on
/// diagonals or depend on a density of point samples at a given voxel scale.
fn first_solid(a: Vec3, b: Vec3, mut blocked: impl FnMut(IVec3) -> bool) -> Option<IVec3> {
    let delta = b - a;
    let mut p = a.floor().as_ivec3();
    let end = b.floor().as_ivec3();
    let direction = (end - p).signum();
    let mut next = Vec3::splat(f32::INFINITY);
    let mut stride = next;
    for axis in 0..3 {
        if direction[axis] != 0 {
            let edge = p[axis] as f32 + (direction[axis] > 0) as u8 as f32;
            next[axis] = (edge - a[axis]) / delta[axis];
            stride[axis] = delta[axis].abs().recip();
        }
    }
    for _ in 0..=(end - p).abs().element_sum() {
        if blocked(p) {
            return Some(p);
        }
        if p == end {
            break;
        }
        let axis = if next.x <= next.y && next.x <= next.z {
            0
        } else if next.y <= next.z {
            1
        } else {
            2
        };
        p[axis] += direction[axis];
        next[axis] = if p[axis] == end[axis] {
            f32::INFINITY
        } else {
            next[axis] + stride[axis]
        };
    }
    None
}

pub(super) struct Towers {
    size: i32,
    buckets: FastMap<IVec3, [Vec<IVec3>; 3]>,
}

impl Towers {
    fn key(&self, p: IVec3) -> IVec3 {
        p.div_euclid(IVec3::splat(SPAN_M * self.size))
    }

    fn keys(&self, p: IVec3, reach: IVec3) -> impl Iterator<Item = IVec3> + use<> {
        let a = self.key(p - reach);
        let b = self.key(p + reach);
        (a.x..=b.x).flat_map(move |x| {
            (a.y..=b.y).flat_map(move |y| (a.z..=b.z).map(move |z| IVec3::new(x, y, z)))
        })
    }

    pub(super) fn new(size: i32, positions: impl Iterator<Item = (IVec3, u32)>) -> Self {
        let mut towers = Self {
            size,
            buckets: FastMap::default(),
        };
        for (p, tier) in positions {
            towers.buckets.entry(towers.key(p)).or_default()[tier as usize].push(p);
        }
        towers
    }

    fn nearest_port_tower(&self, p: IVec3) -> Option<IVec3> {
        let reach = IVec3::new(COVER_XZ_M, COVER_Y_M, COVER_XZ_M) * self.size;
        self.keys(p, reach)
            .filter_map(|key| self.buckets.get(&key))
            .flatten()
            .flatten()
            .copied()
            .filter(|&q| ((p - q).abs().cmple(reach)).all())
            .min_by_key(|&q| ((p - q).length_squared(), q.to_array()))
    }

    pub(super) fn assign_ports(&self, f: &Factory) -> FastMap<IVec3, Vec<IVec3>> {
        let mut ports = FastMap::<IVec3, Vec<IVec3>>::default();
        if self.buckets.is_empty() {
            return ports;
        }
        for (&p, n) in &f.nodes {
            // A wired port keeps its cable connections. Overlapping fields
            // never use a machine or battery as an automatic tie between grids.
            if n.kind.conduit()
                || super::residential::wired_only(n.kind)
                || !ports::supports(n.kind, ports::Domain::Power)
                || DIRS.into_iter().enumerate().any(|(side, d)| {
                    let q = p + d * self.size;
                    f.nodes
                        .get(&q)
                        .is_some_and(|n| n.kind == Kind::Cable && f.side_open(q, side ^ 1))
                })
            {
                continue;
            }
            if let Some(tower) = self.nearest_port_tower(p) {
                ports.entry(tower).or_default().push(p);
            }
        }
        ports
    }

    /// Each tower is removed when visited. Dense bases don't repeatedly scan
    /// all the towers already reached by a nearby span.
    pub(super) fn take_neighbors(
        &mut self,
        p: IVec3,
        tier: u32,
        mut visit: impl FnMut(IVec3) -> bool,
    ) {
        let span = SPAN_M * self.size;
        for key in self.keys(p, IVec3::splat(span)) {
            if let Some(bucket) = self.buckets.get_mut(&key) {
                bucket[tier as usize].retain(|&q| {
                    if (q - p).length_squared() > span * span {
                        return true;
                    }
                    q != p && !visit(q)
                });
            }
        }
    }
}

impl Factory {
    pub(super) fn install_power(&mut self, networks: Vec<super::Network>) {
        self.power = networks;
        self.power_net.clear();
        for (i, net) in self.power.iter().enumerate() {
            for &p in net.conduits.iter().chain(&net.ports) {
                self.power_net.entry(p).or_insert(i);
            }
        }
    }

    pub fn tower_spans(&self) -> impl Iterator<Item = (IVec3, IVec3, Reading)> + '_ {
        self.power.iter().enumerate().flat_map(move |(index, net)| {
            net.overhead
                .iter()
                .enumerate()
                .filter_map(move |(edge, &(a, b))| {
                    [a, b]
                        .into_iter()
                        .all(|p| {
                            self.nodes
                                .get(&p)
                                .is_some_and(|n| n.enabled && n.kind.tower_tier() == Some(net.tier))
                        })
                        .then(|| {
                            let stats = self.power_stats.get(index).copied().unwrap_or_default();
                            (
                                a,
                                b,
                                Reading {
                                    kind: self.nodes[&a].kind,
                                    tier: net.tier,
                                    flow: net.overhead_flow.get(edge).copied().unwrap_or_default(),
                                    grid_flow: stats.throughput,
                                    energized: stats.energized,
                                    length: Some((a - b).as_vec3().length()),
                                    service: None,
                                },
                            )
                        })
                })
        })
    }

    pub fn conductor_reading(&self, pos: IVec3, side: Option<usize>) -> Option<Reading> {
        let node = self.nodes.get(&pos)?;
        let stats = self.grid(pos).unwrap_or_default();
        if super::residential::wired_only(node.kind) {
            return Some(Reading {
                kind: node.kind, tier: 0, flow: node.service_delivered, grid_flow: 0,
                energized: node.service_delivered > 0, length: None,
                service: Some(self.service_readout(pos, node)),
            });
        }
        let tier = match node.kind {
            Kind::Cable => node.upgrade,
            kind => kind.tower_tier()?,
        };
        let flow = if node.kind == Kind::Cable {
            node.cable_trace.map_or(0, |samples| {
                side.map_or_else(
                    || {
                        samples
                            .iter()
                            .map(|sample| sample.unsigned_abs())
                            .max()
                            .unwrap_or(0)
                    },
                    |side| samples[side].unsigned_abs(),
                ) as u32
            })
        } else if node.enabled {
            stats.throughput
        } else {
            0
        };
        Some(Reading {
            kind: node.kind,
            tier,
            flow,
            grid_flow: stats.throughput,
            energized: stats.energized && (node.kind == Kind::Cable || node.enabled),
            length: None,
            service: None,
        })
    }
}

#[derive(Default)]
pub(super) struct PreviewCache {
    entry: Option<Forecast>,
}

pub(crate) struct Forecast {
    key: (u64, usize, bool, IVec3, Kind),
    survey: Terrain,
    pub spans: Vec<(IVec3, IVec3, Reading)>,
    pub summary: Summary,
    pub obstruction: Option<IVec3>,
}

#[derive(Clone, Copy)]
pub(crate) struct Summary {
    pub grid: Reading,
    pub requested: u32,
    pub links: usize,
    pub blocked: bool,
}

/// Dispatch the proposed topology on a private copy of its electrical
/// state. The forecast can use the same balancing and per-wire trace as the
/// next live tick without spending fuel, changing links or charging machines.
fn predict(world: &World, key: (u64, usize, bool, IVec3, Kind), mut survey: Terrain) -> Forecast {
    let (_, cursor, _, position, kind) = key;
    let size = super::step(world);
    let mut trial = Factory {
        cursor,
        nodes: world
            .factory
            .nodes
            .iter()
            .filter_map(|(&p, n)| {
                (ports::supports(n.kind, ports::Domain::Power) || n.kind == Kind::InductionCell)
                    .then(|| {
                        let mut n = n.clone();
                        if n.kind.generator() {
                            n.energy = n
                                .energy
                                .saturating_add(n.flow.max(0) as u32)
                                .min(super::power::GENERATOR_BUFFER);
                        }
                        (p, n)
                    })
            })
            .collect(),
        ..Factory::default()
    };
    trial.nodes.insert(position, super::Node::new(kind));
    let networks = trial.power_networks(size, |a, b| survey.obstruction(world, a, b).is_none());
    trial.install_power(networks);
    let index = trial.power_net[&position];
    let requested = trial.power[index]
        .ports
        .iter()
        .map(|p| {
            let n = &trial.nodes[p];
            if n.enabled && n.kind.powered() {
                super::residential::buffer(n).saturating_sub(n.energy)
            } else {
                0
            }
        })
        .sum();
    trial.distribute_power(size);

    let radius = (SPAN_M + 12) * size;
    let existing: FastMap<_, _> = world
        .factory
        .tower_spans()
        .map(|(a, b, reading)| (ordered_span(a, b), reading.flow))
        .collect();
    let mut links = 0;
    let spans = trial
        .tower_spans()
        .filter(|&(a, b, reading)| {
            if a == position || b == position {
                links += 1;
                return true;
            }
            if trial.power_net.get(&a) != Some(&index)
                || ![a, b]
                    .into_iter()
                    .any(|p| (p - position).abs().max_element() <= radius)
            {
                return false;
            }
            let flow = existing.get(&ordered_span(a, b));
            flow.is_none()
                || (reading.flow >= reading.capacity() && flow.copied() != Some(reading.flow))
        })
        .collect();
    let mut candidates: Vec<_> = world
        .factory
        .nodes
        .iter()
        .filter_map(|(&p, n)| {
            let delta = (p - position).abs();
            let range = SPAN_M * size;
            (n.enabled
                && n.kind.tower_tier() == kind.tower_tier()
                && delta.max_element() <= range
                && delta.length_squared() <= range * range)
                .then(|| (delta.length_squared(), p))
        })
        .collect();
    candidates.sort_unstable_by_key(|(distance, p)| (*distance, p.to_array()));
    let obstruction = candidates
        .into_iter()
        .take(8)
        .find_map(|(_, p)| survey.obstruction(world, position, p));
    let grid = trial.conductor_reading(position, None).unwrap();
    let summary = Summary {
        grid,
        requested,
        links,
        blocked: obstruction.is_some(),
    };
    Forecast {
        key,
        survey,
        spans,
        summary,
        obstruction,
    }
}

pub(crate) fn preview(world: &World, position: IVec3, kind: Kind) -> std::cell::Ref<'_, Forecast> {
    let key = (
        world.regions.instance_id,
        world.factory.cursor,
        world.factory.topology,
        position,
        kind,
    );
    {
        let mut cache = world.factory.wire_preview.borrow_mut();
        if cache
            .entry
            .as_ref()
            .is_none_or(|entry| entry.key != key || entry.survey.changed(world))
        {
            let survey = cache
                .entry
                .as_ref()
                .filter(|entry| {
                    entry.key.0 == key.0 && entry.key.3 == position && !entry.survey.changed(world)
                })
                .map(|entry| &entry.survey)
                .or_else(|| {
                    (!world.factory.wire_terrain.changed(world))
                        .then_some(&world.factory.wire_terrain)
                })
                .cloned()
                .unwrap_or_default();
            cache.entry = Some(predict(world, key, survey));
        }
    }
    std::cell::Ref::map(world.factory.wire_preview.borrow(), |cache| {
        cache.entry.as_ref().unwrap()
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub kind: Kind,
    pub tier: u32,
    pub flow: u32,
    pub grid_flow: u32,
    pub energized: bool,
    /// Overhead span length. Converted from cells to metres by the picker.
    pub length: Option<f32>,
    pub service: Option<super::residential::Readout>,
}

impl Reading {
    pub fn capacity(self) -> u32 {
        self.service.map_or_else(|| super::power::cable_capacity(self.tier), |service| service.rating)
    }

    pub fn status(self) -> (&'static str, [f32; 3]) {
        if let Some(service) = self.service { return service.status; }
        if self.flow >= self.capacity() {
            ("At Capacity", [1.0, 0.075, 0.055])
        } else if self.flow * 10 >= self.capacity() * 9 {
            ("Near Capacity", [1.0, 0.63, 0.18])
        } else if self.flow > 0 {
            ("Flowing", [0.24, 1.0, 0.36])
        } else if self.energized {
            ("Idle", [0.44, 0.65, 0.73])
        } else {
            ("Unpowered", [0.54, 0.53, 0.57])
        }
    }
}
