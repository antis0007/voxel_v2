//! Environmental harm measured by the player step: falls, drowning, contact.
//! Damage is only queued here; the caller applies it where health lives, so the
//! single-player and host paths share one rule.
use super::{AIR_SECONDS, Player};
use crate::world::{GRAVITY, World, adventure::death::Cause, player_aabb};
use engine_content::BlockId;
use glam::{IVec3, Vec3};

/// Metres a body can drop without harm.
pub const SAFE_FALL_METRES: f32 = 5.0;
/// Health lost per metre fallen past the safe drop.
pub const FALL_DAMAGE_PER_METRE: f32 = 3.0;

/// Health a landing at `speed` metres per second costs.
pub fn fall_damage(speed: f32) -> f32 {
    fall_damage_in(speed, 1.0)
}

/// `fall_damage` where fall gravity was scaled by `gravity_factor` (W08
/// dimensions.ron), so the safe drop stays the same height. Factor 1 is identical.
pub fn fall_damage_in(speed: f32, gravity_factor: f32) -> f32 {
    let gravity_factor = if gravity_factor.is_finite() && gravity_factor > 0.0 { gravity_factor.clamp(0.1, 4.0) } else { 1.0 };
    // Free-fall height is v^2 / 2g in metres, so the threshold is the same
    // height at every voxel scale.
    // Planet gravity (planets.ron "home" = 9.81 m/s^2) scales the game's constant;
    // the home planet gives ratio 1, so existing damage is unchanged.
    let ratio = engine_content::climate::planet("home")
        .map_or(1.0, |c| (c.gravity_ms2 / 9.81) as f32)
        .clamp(0.05, 20.0);
    let height = speed * speed / (2.0 * GRAVITY * ratio * gravity_factor);
    (height - SAFE_FALL_METRES).max(0.0) * FALL_DAMAGE_PER_METRE
}

impl Player {
    /// Queues damage and its cause for the caller to apply.
    pub fn harm(&mut self, amount: f32, cause: Cause) {
        if amount > 0.0 {
            if cause == Cause::Fall && self.fall_ward_seconds > 0.0 {
                self.fall_ward_seconds = 0.0;
                return;
            }
            self.pending_damage += amount;
            self.pending_cause = Some(cause);
        }
    }

    /// Takes this step's environmental damage with its cause.
    pub fn take_pending_harm(&mut self) -> Option<(f32, Cause)> {
        let cause = self.pending_cause.take();
        let amount = std::mem::take(&mut self.pending_damage);
        (amount > 0.0).then(|| (amount, cause.unwrap_or_default()))
    }

    /// Remaining breath, 1.0 when full.
    pub fn breath(&self) -> f32 {
        (1.0 - self.air_seconds / AIR_SECONDS).clamp(0.0, 1.0)
    }
}

/// Queues contact damage from the most harmful block the body overlaps.
pub(crate) fn contact(player: &mut Player, world: &World, origin: IVec3, dt: f32) {
    // The current authoritative player mode also exempts grounded builders.
    if world.adventure.creative || player.flying {
        return;
    }
    let (lo, hi) = player_aabb(player.pos, world.voxel_scale, player.scale, player.crouch_t);
    let lo = lo.floor().as_ivec3();
    let hi = (hi - Vec3::splat(1e-4)).floor().as_ivec3();
    let mut worst: Option<(f32, BlockId)> = None;
    for y in lo.y..=hi.y {
        for z in lo.z..=hi.z {
            for x in lo.x..=hi.x {
                let block = world.get(IVec3::new(x, y, z) + origin);
                let rate = block.contact_damage();
                if rate > worst.map_or(0.0, |(best, _)| best) {
                    worst = Some((rate, block));
                }
            }
        }
    }
    if let Some((rate, block)) = worst {
        let resistance = if world.adventure.discoveries & (1 << 3) != 0
            && matches!(block, BlockId::Fire | BlockId::Lava) { 0.5 } else { 1.0 };
        player.harm(rate * dt * resistance, Cause::Contact(block));
    }
}

/// Host-side breath: submerged when the cell at the top of the body holds water.
pub(crate) fn drown(player: &mut Player, world: &World, dt: f32, suit: bool) {
    let (_, hi) = player_aabb(player.pos, world.voxel_scale, player.scale, player.crouch_t);
    let head = (hi - Vec3::new(0.0, 0.2 / world.voxel_scale.meters(), 0.0)).floor().as_ivec3();
    player.underwater = world.water_fill(head) > 0.0;
    player.update_air_with_rate(dt, if suit { 0.5 } else { 1.0 });
}

/// Seconds unlit the darkness meter holds at most.
pub const HUSH_MEMORY_S: f32 = 60.0;
/// Block light at or above this keeps the Hush away.
pub const HUSH_SAFE_LIGHT: u8 = 4;

/// Light the Hush will not enter: a lit cell, a held torch, the lamp, or a
/// glowing block within about 2 m. Generated chunks carry no light nibbles
/// until an edit relights them, so foxfire and shafts count by proximity.
pub fn lit(player: &Player, world: &World, origin: IVec3) -> bool {
    let scale = world.voxel_scale.meters();
    let eye = (player.eye(world.voxel_scale)).floor().as_ivec3() + origin;
    let feet = (player.pos + player.up_dir() * (0.3 / scale)).floor().as_ivec3() + origin;
    let cell_light = crate::world::block_light::level_at(world, eye).max(crate::world::block_light::level_at(world, feet));
    if cell_light >= HUSH_SAFE_LIGHT
        || world.expedition.lamp_enabled()
        || world.inventory.has_lumen_helm()
        || crate::mesh::models::held_item::offhand_torch(world)
        || crate::mesh::models::held_item::main_hand_torch(world, player)
    {
        return true;
    }
    let reach = ((2.0 / scale).ceil() as i32).clamp(2, 8);
    let step = (reach / 2).max(1);
    (-reach..=reach).step_by(step as usize).any(|dy| {
        (-reach..=reach).any(|dz| (-reach..=reach).any(|dx| world.get(feet + IVec3::new(dx, dy, dz)).is_light_source()))
    })
}

/// The Lightless darkness meter. Light drains it four times faster than the
/// dark fills it; the Hush colony (`world::lightless_life`) reads it to decide
/// when to close in and does the biting.
pub(super) fn darkness(player: &mut Player, world: &World, origin: IVec3, dt: f32) {
    if world.world_type.realm() != Some(engine_voxel::RealmKind::Lightless) || world.adventure.creative {
        player.dark_seconds = 0.0;
        return;
    }
    player.dark_seconds = if lit(player, world, origin) {
        (player.dark_seconds - dt * 4.0).max(0.0)
    } else {
        (player.dark_seconds + dt).min(HUSH_MEMORY_S)
    };
}

/// The deep-water table; see the header of `assets/deep_water.ron`.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
pub struct DeepWaterRules {
    pub scan_m: f32,
    pub show_m: f32,
    pub surface_kpa: f32,
    pub kpa_per_m: f32,
    pub surface_c: f32,
    pub deep_c: f32,
    pub cold_m: f32,
    pub light_falloff_m: f32,
    pub crush_m: f32,
    pub crush_per_m_s: f32,
    /// Depth where trench water begins; 0 disables the trench zone.
    #[serde(default)]
    pub trench_m: f32,
    #[serde(default)]
    pub trench_c: f32,
    #[serde(default)]
    pub trench_cold_m: f32,
    #[serde(default)]
    pub trench_light_falloff_m: f32,
    /// Water colder than this harms; 0 per second turns cold harm off.
    #[serde(default)]
    pub cold_harm_c: f32,
    #[serde(default)]
    pub cold_per_c_s: f32,
}

/// The deep-water table, or `None` (feature off) when it fails to parse.
pub fn deep_water_rules() -> Option<&'static DeepWaterRules> {
    static RULES: std::sync::OnceLock<Option<DeepWaterRules>> = std::sync::OnceLock::new();
    RULES
        .get_or_init(|| match ron::from_str(include_str!("../../../../assets/deep_water.ron")) {
            Ok(rules) => Some(rules),
            Err(e) => {
                eprintln!("[deep_water] assets/deep_water.ron: {e}");
                None
            }
        })
        .as_ref()
}

/// What the water above the head does to the body, recomputed every step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeepWater {
    /// Metres of water above the eye; 0 out of water.
    pub depth_m: f32,
    pub pressure_kpa: f32,
    pub temperature_c: f32,
    /// Fraction of daylight that reaches this depth, 0..1.
    pub light: f32,
    /// True once pressure is harming the body.
    pub crushing: bool,
    /// True past the trench depth: colder and darker water.
    pub trench: bool,
}

impl DeepWaterRules {
    /// Readings for `depth_m` metres of water; pure, so tests and tools share it.
    pub fn reading(&self, depth_m: f32) -> DeepWater {
        let depth_m = depth_m.max(0.0);
        let cold = if self.cold_m > 0.0 { (depth_m / self.cold_m).min(1.0) } else { 1.0 };
        let mut temperature_c = self.surface_c + (self.deep_c - self.surface_c) * cold;
        let mut light = if self.light_falloff_m > 0.0 { (-depth_m / self.light_falloff_m).exp() } else { 0.0 };
        let trench = self.trench_m > 0.0 && depth_m > self.trench_m;
        if trench {
            let past = depth_m - self.trench_m;
            let chill = if self.trench_cold_m > 0.0 { (past / self.trench_cold_m).min(1.0) } else { 1.0 };
            temperature_c += (self.trench_c - temperature_c) * chill;
            light *= if self.trench_light_falloff_m > 0.0 { (-past / self.trench_light_falloff_m).exp() } else { 0.0 };
        }
        DeepWater {
            depth_m,
            pressure_kpa: self.surface_kpa + depth_m * self.kpa_per_m,
            temperature_c,
            light,
            crushing: depth_m > self.crush_m,
            trench,
        }
    }
}

/// Measures the water column over the eye and queues pressure harm past the
/// crush depth. Reading only: nothing in the world changes.
pub(super) fn deep_water(player: &mut Player, world: &World, origin: IVec3, dt: f32) {
    let rules = match deep_water_rules() {
        Some(rules) if player.underwater && world.rules.systems.enabled("deep_water") => rules,
        _ => {
            player.deep_water = DeepWater::default();
            return;
        }
    };
    let scale = world.voxel_scale.meters();
    let eye = player.eye(world.voxel_scale);
    let mut cell = eye.floor().as_ivec3();
    // Water in the eye's own cell above the eye, then whole cells upward.
    let mut depth_cells = (world.water_fill(cell + origin) - (eye.y - cell.y as f32)).max(0.0);
    let max_cells = (rules.scan_m / scale).ceil().max(1.0) as i32;
    for _ in 0..max_cells {
        cell.y += 1;
        let fill = world.water_fill(cell + origin);
        if fill <= 0.0 {
            break;
        }
        depth_cells += fill;
    }
    let reading = rules.reading((depth_cells * scale).min(rules.scan_m));
    player.deep_water = reading;
    if reading.crushing && !world.adventure.creative && !player.flying {
        player.harm((reading.depth_m - rules.crush_m) * rules.crush_per_m_s * dt, Cause::Drowned);
    }
    if rules.cold_per_c_s > 0.0
        && reading.temperature_c < rules.cold_harm_c
        && !world.adventure.creative
        && !player.flying
    {
        player.harm((rules.cold_harm_c - reading.temperature_c) * rules.cold_per_c_s * dt, Cause::Drowned);
    }
}

#[cfg(test)]
#[path = "hazards_tests.rs"]
mod tests;
