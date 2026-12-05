//! One local reading for recovery, living air and sound. The existing voxel
//! probe runs off the frame thread; stale readings never follow a teleport.
use super::{LightingState, World, WorldSampleConfig, WorldType, adventure::affinity, lerp_color};
use crate::soundscape::{ambience::Surroundings, probe::Probe};
use engine_worldgen::landscape::Biome;
use glam::Vec3;
use std::time::Instant;

pub const NATURAL_DENSITY_MAX: f32 = 1.90;
pub const MANA_RECOVERY_MAX: f32 = 6.0;
pub const HEALTH_RECOVERY_MAX: f32 = 3.0;
pub const SAMPLE_LIFETIME_S: f32 = 3.0;
pub const SAMPLE_REACH_M: f32 = 16.0;
pub const TRANSITION_SPEED: f32 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tuning {
    pub natural_density_max: f32,
    pub mana_recovery_max: f32,
    pub health_recovery_max: f32,
    pub particles: f32,
    pub sparkles: bool,
    pub mist: f32,
    pub colour_grade: f32,
    pub transition_speed: f32,
}
impl Default for Tuning {
    fn default() -> Self {
        Self { natural_density_max: NATURAL_DENSITY_MAX, mana_recovery_max: MANA_RECOVERY_MAX,
            health_recovery_max: HEALTH_RECOVERY_MAX, particles: 1.0, sparkles: true,
            mist: 1.0, colour_grade: 1.0, transition_speed: TRANSITION_SPEED }
    }
}
static TUNING: std::sync::LazyLock<std::sync::RwLock<Tuning>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(Tuning::default()));
pub fn tuning() -> Tuning { *TUNING.read().unwrap_or_else(|p| p.into_inner()) }
pub fn tune(value: Tuning) -> Result<(), String> {
    for (name, v, lo, hi) in [
        ("natural_density_max", value.natural_density_max, 1.05, 1.95),
        ("mana_recovery_max", value.mana_recovery_max, 1.0, 12.0),
        ("health_recovery_max", value.health_recovery_max, 1.0, 6.0),
        ("particles", value.particles, 0.0, 2.0), ("mist", value.mist, 0.0, 2.0),
        ("colour_grade", value.colour_grade, 0.0, 2.0),
        ("transition_speed", value.transition_speed, 0.1, 6.0),
    ] {
        if !v.is_finite() || !(lo..=hi).contains(&v) { return Err(format!("{name}: expected {lo}..{hi}")); }
    }
    *TUNING.write().unwrap_or_else(|p| p.into_inner()) = value;
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub name: &'static str,
    /// Healthy abundance, not raw magical pressure. Always below poisoning.
    pub vitality: f32,
    /// Fireflies, pollen, ice crystals, embers.
    pub motes: [f32; 4],
    /// Petals, spores, water spray, dry dust. None of these glint.
    pub drift: [f32; 4],
    pub tint: [f32; 3],
    pub mist: f32,
    pub sparkles: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self { name: "Still air", vitality: 0.0, motes: [0.0; 4], drift: [0.0; 4],
            tint: [1.0; 3], mist: 0.0, sparkles: 0.0 }
    }
}

fn biome_place(b: Biome) -> Place {
    use Biome::*;
    let (name, vitality, motes, drift, tint, mist, sparkles) = match b {
        Meadow => ("Meadow", 0.48, [0.40, 0.55, 0.0, 0.0], [0.30, 0.0, 0.0, 0.0], [1.04, 1.03, 0.94], 0.12, 0.12),
        Forest => ("Woodland", 0.64, [0.65, 0.30, 0.0, 0.0], [0.12, 0.08, 0.0, 0.0], [0.94, 1.04, 0.97], 0.28, 0.28),
        Taiga => ("Pine woods", 0.56, [0.22, 0.14, 0.15, 0.0], [0.0, 0.0, 0.0, 0.0], [0.94, 1.01, 1.07], 0.23, 0.15),
        Rainforest | CycadMarsh => ("Rainforest", 0.76, [0.75, 0.25, 0.0, 0.0], [0.20, 0.22, 0.0, 0.0], [0.91, 1.05, 0.99], 0.52, 0.30),
        CloudForest => ("Cloud forest", 0.84, [0.55, 0.20, 0.0, 0.0], [0.22, 0.16, 0.0, 0.0], [0.95, 1.04, 1.08], 0.65, 0.48),
        RedwoodGrove => ("Redwood grove", 0.80, [0.50, 0.25, 0.0, 0.0], [0.18, 0.12, 0.0, 0.0], [1.03, 1.02, 0.92], 0.40, 0.38),
        OvergrownGardens => ("Flower garden", 0.86, [0.65, 0.45, 0.0, 0.0], [0.70, 0.0, 0.0, 0.0], [1.05, 1.00, 0.97], 0.20, 0.55),
        Marsh | Fen => ("Wetland", 0.63, [0.90, 0.12, 0.0, 0.0], [0.0, 0.20, 0.0, 0.0], [0.93, 1.04, 1.01], 0.68, 0.24),
        FungalGrove => ("Fungal grove", 0.73, [0.28, 0.0, 0.0, 0.0], [0.0, 0.80, 0.0, 0.0], [0.98, 0.97, 1.08], 0.45, 0.38),
        Ocean | Coast | LastShore => ("Shore", 0.46, [0.12, 0.0, 0.0, 0.0], [0.0, 0.0, 0.30, 0.0], [0.96, 1.03, 1.08], 0.34, 0.12),
        Alpine | Tundra => ("Alpine air", 0.54, [0.0, 0.0, 0.70, 0.0], [0.0; 4], [0.96, 1.01, 1.10], 0.16, 0.25),
        LostPlateau | KarstUpland => ("Highland refuge", 0.66, [0.25, 0.25, 0.12, 0.0], [0.12, 0.0, 0.0, 0.0], [1.03, 1.02, 1.05], 0.18, 0.40),
        Heathland => ("Flower heath", 0.57, [0.30, 0.40, 0.0, 0.0], [0.45, 0.0, 0.0, 0.0], [1.05, 0.98, 1.03], 0.20, 0.20),
        Savanna => ("Dry grassland", 0.35, [0.18, 0.30, 0.0, 0.0], [0.0, 0.0, 0.0, 0.16], [1.06, 1.02, 0.92], 0.10, 0.0),
        Desert | Badlands => ("Dry air", 0.28, [0.0; 4], [0.0, 0.0, 0.0, 0.65], [1.06, 1.01, 0.93], 0.05, 0.0),
        VolcanicField => ("Ash air", 0.0, [0.0, 0.0, 0.0, 0.45], [0.0, 0.0, 0.0, 0.60], [1.04, 0.97, 0.94], 0.15, 0.0),
    };
    Place { name, vitality, motes, drift, tint, mist, sparkles }
}

/// Biome transitions blend in space. Nearby living materials add bounded
/// bonuses, so a planted refuge works without rewarding stacks of one flower.
pub fn place(cfg: &WorldSampleConfig, biomes: [Biome; 5], s: &Surroundings, burial: f32, sacred: bool, cosmos: f32) -> Place {
    if let Some(kind) = cfg.world_type.realm().filter(|kind| kind.has_sky()) {
        if s.underground > 0.64 && s.canopy.iter().sum::<f32>() < 0.8 {
            return Place { name: "Sheltered stone", ..Place::default() };
        }
        let mut out = Place { name: realm_place(kind, biomes[0]).name, tint: [0.0; 3], ..Place::default() };
        for (biome, weight) in biomes.into_iter().zip([0.4, 0.15, 0.15, 0.15, 0.15]) {
            let profile = realm_place(kind, biome);
            out.mist += profile.mist * weight;
            for i in 0..4 {
                out.motes[i] += profile.motes[i] * weight;
                out.drift[i] += profile.drift[i] * weight;
            }
            for i in 0..3 { out.tint[i] += profile.tint[i] * weight; }
        }
        return out;
    }
    if matches!(cfg.world_type, WorldType::Hall | WorldType::Manyfold | WorldType::Realm(_)) {
        return Place::default();
    }
    if cfg.world_type == WorldType::Nether {
        return if cfg.is_hell() { biome_place(Biome::VolcanicField) } else { Place::default() };
    }
    if !s.grounded && burial == 0.0 && !sacred && cosmos == 0.0 && s.water < 0.1 { return Place::default(); }
    let canopy = s.canopy.iter().sum::<f32>() / 8.0;
    let [flowers, fungi, crystals, hot] = s.flora;
    let mut out = Place { name: biome_place(biomes[0]).name, tint: [0.0; 3], ..Place::default() };
    for (biome, w) in biomes.into_iter().zip([0.4, 0.15, 0.15, 0.15, 0.15]) {
        let p = biome_place(biome);
        out.vitality += p.vitality * w;
        out.mist += p.mist * w;
        out.sparkles += p.sparkles * w;
        for i in 0..4 { out.motes[i] += p.motes[i] * w; out.drift[i] += p.drift[i] * w; }
        for i in 0..3 { out.tint[i] += p.tint[i] * w; }
    }
    {
        // Real cover distinguishes a bare room from its regional biome, while
        // a canopy admits sheltered woodland ambience below the leaves.
        let outdoors = (s.sky + canopy * 1.4).clamp(0.0, 1.0);
        out.vitality *= outdoors * 1.12;
        out.vitality += canopy * 0.23 + flowers * 0.45 + s.greenery * 0.28 + fungi * 0.13
            + s.water * 0.10 + s.water * s.water_motion * 0.10 + s.exposure * 0.10;
        out.drift[0] = (out.drift[0] + flowers * 0.65) * outdoors;
        out.drift[1] = (out.drift[1] + fungi * 0.55) * outdoors;
        // Spray comes from moving water or from surf on an open coast. Sea
        // water is static in the cell simulation, so the motion term alone left
        // every ocean shore without spray; the shore biomes' own weight keeps it,
        // stronger where water fills the view and the coast is exposed.
        let surf = out.drift[2] * (0.4 + 0.6 * s.water.min(1.0)) * (0.6 + 0.4 * s.exposure.min(1.0)) * 2.0;
        out.drift[2] = (s.water * s.water_motion * 0.80).max(surf).min(1.0) * outdoors;
        out.drift[3] *= outdoors;
        for mote in &mut out.motes { *mote *= outdoors; }
        out.mist *= outdoors;
        out.sparkles = (out.sparkles + flowers * 0.35 + s.greenery * 0.12 + canopy * s.water * 0.25) * outdoors;
        if flowers >= 0.35 { out.name = "Flower garden"; }
        else if s.water_motion > 0.65 && s.water > 0.35 { out.name = "Riverbank"; }
        else if out.vitality > 0.30 && biomes[0] == Biome::Desert { out.name = "Oasis"; }
    }
    if burial > 0.0 {
        let cavern = if crystals > 0.0 {
            Place { name: "Crystal grotto", vitality: crystals * 0.10,
                sparkles: crystals * 0.35, tint: [0.95, 1.02, 1.10], ..Place::default() }
        } else {
            Place { name: if fungi > 0.0 { "Fungal hollow" } else { "Stone cavern" },
                vitality: fungi * 0.15, drift: [0.0, fungi * 0.85, 0.0, 0.0],
                mist: fungi * 0.24, tint: [0.96, 1.04, 1.06], ..Place::default() }
        };
        out = blend_place(out, cavern, burial);
    }
    if sacred {
        out = Place { name: "Sacred ground", vitality: 0.79,
            sparkles: 0.64, mist: 0.31, tint: [1.09, 1.04, 0.92], ..Place::default() };
    }
    if cosmos > 0.0 {
        out = blend_place(out, Place { name: "Hall of Wandering Stars", vitality: 1.0,
            tint: [0.88, 0.95, 1.20], ..Place::default() }, cosmos);
    }
    // Hot material reduces the refuge bonus. Mere high mana never does.
    out.vitality = (out.vitality * (1.0 - hot)).clamp(0.0, 1.0);
    out.sparkles *= 1.0 - hot;
    out.motes[3] = out.motes[3].max(hot * 0.7);
    out
}

fn blend_place(from: Place, to: Place, weight: f32) -> Place {
    let mix = |a, b| a + (b - a) * weight;
    Place {
        name: if weight >= 0.5 { to.name } else { from.name },
        vitality: mix(from.vitality, to.vitality),
        motes: std::array::from_fn(|i| mix(from.motes[i], to.motes[i])),
        drift: std::array::from_fn(|i| mix(from.drift[i], to.drift[i])),
        tint: lerp_color(from.tint, to.tint, weight),
        mist: mix(from.mist, to.mist),
        sparkles: mix(from.sparkles, to.sparkles),
    }
}

pub(crate) fn uses_surface_mana(kind: WorldType) -> bool {
    matches!(kind, WorldType::Hills | WorldType::Ridged | WorldType::Planet)
}

pub(crate) fn burial(s: &Surroundings, below_surface: f32) -> f32 {
    let depth = ((below_surface - 2.0) / 11.0).clamp(0.0, 1.0);
    let roof = ((s.underground - 0.24) / 0.46).clamp(0.0, 1.0);
    let covered = (1.0 - s.sky).mul_add(0.5, 0.5);
    let t = depth * roof.max(depth * covered);
    t * t * (3.0 - 2.0 * t)
}

fn realm_place(kind: engine_voxel::RealmKind, biome: Biome) -> Place {
    use engine_voxel::RealmKind::{Gloaming, Highfold};
    use Biome::*;
    let (name, tint, mist, motes, drift) = match (kind, biome) {
        (Gloaming, Marsh) => ("Mistwater Fen", [0.71, 1.12, 1.12], 0.86, [0.88, 0.0, 0.0, 0.0], [0.0, 0.22, 0.18, 0.0]),
        (Gloaming, FungalGrove) => ("Sporewood", [1.12, 0.79, 1.22], 0.56, [0.32, 0.0, 0.0, 0.0], [0.0, 0.92, 0.0, 0.0]),
        (Gloaming, OvergrownGardens) => ("Flooded Shrine", [0.77, 1.08, 1.20], 0.46, [0.65, 0.0, 0.0, 0.0], [0.0, 0.28, 0.26, 0.0]),
        (Gloaming, _) => ("Old Growth", [1.05, 1.04, 0.91], 0.28, [0.72, 0.0, 0.0, 0.0], [0.12, 0.26, 0.0, 0.0]),
        (Highfold, Alpine) => ("Windcut Crags", [0.83, 0.96, 1.17], 0.18, [0.0, 0.04, 0.62, 0.0], [0.0, 0.0, 0.0, 0.40]),
        (Highfold, CloudForest) => ("Cloudwood", [0.79, 1.09, 1.15], 0.56, [0.0, 0.23, 0.16, 0.0], [0.10, 0.40, 0.0, 0.0]),
        (Highfold, Coast) => ("Open Sky", [0.86, 0.98, 1.13], 0.08, [0.0, 0.0, 0.12, 0.0], [0.0; 4]),
        (Highfold, _) => ("Sky Meadows", [1.16, 1.05, 0.88], 0.12, [0.0, 0.55, 0.12, 0.0], [0.66, 0.0, 0.0, 0.0]),
        _ => return Place::default(),
    };
    Place { name, tint, mist, motes, drift, ..Place::default() }
}

#[derive(Clone, Copy)]
pub struct Reading {
    pub position: Vec3,
    pub around: Surroundings,
    pub voice: crate::audio::Fauna,
    pub place: Place,
    pub ground_m: f32,
    pub label: &'static str,
    pub regional_air: [f32; 2],
    pub cosmos: f32,
    pub burial: f32,
    pub sacred: bool,
}

#[derive(Default)]
pub struct State {
    probe: Probe,
    sample: Option<Reading>,
    config: Option<WorldSampleConfig>,
    position: Vec3,
    received: Option<Instant>,
    requested: Option<Instant>,
    pub shielded: bool,
    /// Planet `mana` constant from `assets/planets.ron` (W08); 0 while system `dimensions` is off.
    planet_mana: f32,
    /// Planet `radiation` constant from `assets/planets.ron` (W08); 0 while system `dimensions` is off.
    planet_radiation: f32,
    /// Planet `magnetic` constant from `assets/planets.ron` (W08); 0 while system `dimensions` is off.
    planet_magnetic: f32,
    /// Fixed steps since the last probe request (step cadence only).
    steps_since_request: u32,
    /// A step-cadence request has been made since the last reset.
    step_primed: bool,
    /// Fixed steps since the last reading arrived (step cadence only).
    steps_since_received: u32,
}

/// `SAMPLE_LIFETIME_S` in 120 Hz fixed steps, used when `VOXEL_AMBIENCE_STEP_CADENCE=1`.
pub const SAMPLE_LIFETIME_STEPS: u32 = (SAMPLE_LIFETIME_S * 120.0) as u32;

/// `VOXEL_AMBIENCE_STEP_CADENCE=1` paces probe requests by fixed steps; read once.
fn step_cadence() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_AMBIENCE_STEP_CADENCE").is_ok_and(|v| v == "1"))
}

/// Day clock rate from the planet constants: 1200 s / `day_length_s`, exactly 1 for the
/// default 1200 or while world system `dimensions` is off. Bounded to 0.1..=10.
pub fn planet_day_rate(world: &World) -> f32 {
    if !world.rules.systems.enabled("dimensions") {
        return 1.0;
    }
    let length = engine_content::climate::planet("home").map_or(1_200.0, |p| p.day_length_s);
    if !length.is_finite() || length <= 0.0 || length == 1_200.0 {
        return 1.0;
    }
    (1_200.0 / length).clamp(0.1, 10.0) as f32
}

/// Player fall gravity factor from the `overworld` row of `assets/dimensions.ron`:
/// exactly 1 for the default 1.0 or while world system `dimensions` is off. Bounded to 0.1..=4.
pub fn dimension_gravity_factor(world: &World) -> f32 {
    if !world.rules.systems.enabled("dimensions") {
        return 1.0;
    }
    let gravity = engine_content::dimension_def("overworld").map_or(1.0, |d| d.gravity);
    if !gravity.is_finite() || gravity <= 0.0 {
        return 1.0;
    }
    gravity.clamp(0.1, 4.0)
}

impl State {
    /// Magnet reach factor from the planet constants: 1 + `magnetic`, exactly 1 for the default 0.
    pub fn planet_magnetic_factor(&self) -> f32 {
        1.0 + self.planet_magnetic.clamp(0.0, 1.0)
    }

    /// Hazard build-up factor from the planet constants: 1 + `radiation`, exactly 1 for the default 0.
    pub fn planet_hazard_factor(&self) -> f32 {
        1.0 + self.planet_radiation.clamp(0.0, 1.0)
    }

    /// Mana recovery factor from the planet constants: 1 + `mana`, exactly 1 for the default 0.
    pub fn planet_mana_factor(&self) -> f32 {
        1.0 + self.planet_mana.clamp(0.0, 1.0)
    }

    pub(super) fn invalidate(&mut self) {
        self.sample = None;
        self.probe = Probe::default();
        self.requested = None;
        self.steps_since_request = 0;
        self.step_primed = false;
    }

    /// Advances the step cadence by `n` fixed steps; true when a probe request is due.
    /// A zero-step call never requests; the first non-zero call after a reset does.
    pub fn advance_steps(&mut self, n: u32) -> bool {
        if n == 0 {
            return false;
        }
        self.steps_since_request = self.steps_since_request.saturating_add(n);
        if !self.step_primed || self.steps_since_request >= crate::soundscape::ambience::PROBE_STEPS {
            self.step_primed = true;
            self.steps_since_request = 0;
            return true;
        }
        false
    }

    /// True when the held reading is older than its lifetime: fixed steps with the
    /// step cadence switch on, wall time otherwise.
    fn sample_expired(&self) -> bool {
        if step_cadence() {
            self.received.is_none() || self.steps_since_received > SAMPLE_LIFETIME_STEPS
        } else {
            self.received.is_none_or(|t| t.elapsed().as_secs_f32() > SAMPLE_LIFETIME_S)
        }
    }

    /// `steps` is the number of fixed steps this call covers (0 for presentation refreshes).
    pub fn update(&mut self, world: &mut World, eye_m: Vec3, shielded: bool, steps: u32) {
        self.shielded = shielded;
        (self.planet_mana, self.planet_radiation, self.planet_magnetic) = if world.rules.systems.enabled("dimensions") {
            engine_content::climate::planet("home").map_or((0.0, 0.0, 0.0), |p| (p.mana, p.radiation, p.magnetic))
        } else {
            (0.0, 0.0, 0.0)
        };
        let cfg = world.sample_config();
        self.steps_since_received = self.steps_since_received.saturating_add(steps);
        if self.config != Some(cfg) || self.position.distance_squared(eye_m) > SAMPLE_REACH_M.powi(2)
            || self.sample_expired() {
            self.sample = None;
        }
        if let Some(reading) = self.probe.poll(world, eye_m) {
            self.sample = Some(reading);
            self.config = Some(cfg);
            self.position = reading.position;
            self.received = Some(Instant::now());
            self.steps_since_received = 0;
        }
        if step_cadence() {
            if self.advance_steps(steps) {
                self.probe.request(world, (eye_m / world.voxel_scale.meters()).floor().as_ivec3());
            }
        } else if self.requested.is_none_or(|t| t.elapsed().as_secs_f32() >= crate::soundscape::ambience::PROBE_SECONDS) {
            self.requested = Some(Instant::now());
            self.probe.request(world, (eye_m / world.voxel_scale.meters()).floor().as_ivec3());
        }
    }

    pub fn reading(&self) -> Option<Reading> { self.sample }

    /// Presentation can run before this frame's gameplay refresh. Never carry
    /// a previous world's or a distant location's label/lighting across a jump.
    pub fn reading_at(&self, cfg: WorldSampleConfig, point_m: Vec3) -> Option<Reading> {
        if self.config != Some(cfg)
            || self.position.distance_squared(point_m) > SAMPLE_REACH_M.powi(2)
            || self.sample_expired()
        { return None; }
        self.sample
    }

    pub fn density(&self, seed: u32, feet: Vec3) -> f32 {
        if self.shielded || self.config.is_some_and(|cfg| cfg.world_type.realm().is_some()) { return 1.0; }
        let Some(s) = self.sample else { return 1.0; };
        let max = tuning().natural_density_max;
        let natural = 1.0 + (max - 1.0) * s.place.vitality;
        if s.sacred { return natural; }
        if s.place.name == "Still air" && s.burial == 0.0 { return 1.0; }
        let raw = affinity::multiplier(seed, feet);
        let ecology = (s.place.vitality * 5.0).clamp(0.0, 1.0);
        let surface = raw + (natural - raw) * ecology;
        if !self.config.is_some_and(|cfg| uses_surface_mana(cfg.world_type)) { return surface; }
        // Scarcity slows recovery while keeping ordinary caves above the blight threshold.
        let scarce = affinity::BLIGHT_BELOW + 0.12 * (raw.min(1.4) - 0.4) + s.place.vitality * 0.12;
        let local = surface + (scarce - surface) * s.burial;
        local + (max - local) * s.cosmos
    }
}

/// Presentation also runs in replicas and fixed-camera reviews. Refreshing
/// here never heals or damages a player, and wall-clock throttling shares the
/// gameplay probe rather than submitting a second terrain scan.
pub fn refresh(world: &mut World, player: &crate::player::Player) {
    let scale = world.voxel_scale.meters();
    let eye = player.precise_eye(world.voxel_scale) * f64::from(scale);
    let shielded = shielded(world, player, eye);
    let mut state = std::mem::take(&mut world.adventure.location);
    state.update(world, eye.as_vec3(), shielded, 0);
    let density = state.density(world.seed, player.pos * scale);
    world.adventure.observe_mana_density(density);
    world.adventure.hedron_exposure = super::adventure::hedrons::exposure(world, eye.as_vec3());
    world.adventure.location = state;
}

pub fn shielded(world: &World, player: &crate::player::Player, eye: glam::DVec3) -> bool {
    crate::altitude::altitude_m(eye, crate::altitude::planet_world(world)) >= crate::altitude::ORBIT_M
        || super::orbital::habitat::readings(world, player).is_some_and(|(pressure, _)| {
            pressure >= super::orbital::habitat::MIN_BREATHING_PRESSURE_PA
        })
}

pub fn diagnostics(world: &World) -> String {
    let a = &world.adventure;
    let density = a.mana_density();
    let Some(s) = a.location.reading() else { return "Ambience: awaiting local sample · Mana regen: 1.0x".into(); };
    format!("{} · density {:.3} · mana regen {:.2}x · health regen {:.2}x · mana {:.2}/{:.2} · health {:.2}/{:.2} · poison {:.2}/s · vitality {:.3} · sky {:.2} · cave {:.2} · water {:.2}/{:.2} · flora {:?} · sparkles {:.2} · shielded {}",
        s.place.name, density, mana_recovery(density), health_recovery(density),
        a.mana, a.max_mana(), a.health, a.max_health(), affinity::poison_dps(density), s.place.vitality,
        s.around.sky, s.around.underground, s.around.water, s.around.water_motion, s.around.flora,
        s.place.sparkles, a.location.shielded)
}

/// Density and recovery deliberately use different scales. A rich forest is
/// below 2x pressure but can refill a wand six times as quickly.
pub fn mana_recovery(density: f32) -> f32 {
    let t = tuning();
    if density <= 1.0 { density.max(0.0) }
    else { 1.0 + (t.mana_recovery_max - 1.0) * ((density - 1.0) / (t.natural_density_max - 1.0)).min(1.4) }
}

pub fn health_recovery(density: f32) -> f32 {
    if density >= affinity::POISON_AT { return 0.0; }
    let t = tuning();
    1.0 + (t.health_recovery_max - 1.0) * ((density - 1.0) / (t.natural_density_max - 1.0)).clamp(0.0, 1.0)
}

#[derive(Default)]
pub struct Presentation {
    motes: [f32; 4],
    drift: [f32; 4],
    mana: [f32; 4],
    tint: [f32; 4],
}

impl Presentation {
    pub fn apply(&mut self, world: &World, lighting: &mut LightingState, underwater: bool, rain: f32,
        event: Option<super::mood::ActiveEvent>, dt: f32) {
        let state = &world.adventure.location;
        let tuning = tuning();
        let sample = state.reading();
        let pocket_sky = world.world_type.realm().is_some_and(|kind| kind.has_sky());
        let mut p = sample.map_or_else(Place::default, |s| s.place);
        let day = lighting.daylight;
        let night = 1.0 - day;
        let winter = ((lighting.foliage_tint[2] - lighting.foliage_tint[0] - 0.10) / 0.20).clamp(0.0, 1.0);
        let rain = ((rain - 0.10) / 0.65).clamp(0.0, 1.0);
        let cave = sample.is_some_and(|s| s.burial > 0.55 || s.around.underground > 0.55);
        p.motes[0] *= if cave { 1.0 } else { night * night * (1.0 - winter) * (1.0 - rain) };
        p.motes[1] *= day * (1.0 - winter) * (1.0 - rain);
        p.motes[2] *= 0.3 + 0.7 * day;
        p.drift[0] *= (0.25 + 0.75 * day) * (1.0 - winter) * (1.0 - rain);
        p.drift[3] *= 1.0 - rain;
        if !cave && let Some(event) = event.filter(|e| matches!(e.kind,
            super::mood::SkyEvent::BloodMoon | super::mood::SkyEvent::Emberglow)) {
            p.motes[3] = p.motes[3].max(event.intensity * 0.8);
        }
        let density = world.adventure.mana_density();
        let mut mana = [p.sparkles * p.vitality, 0.0, 0.0, p.mist * (0.4 + p.vitality * 0.6)];
        if density < affinity::BLIGHT_BELOW {
            mana[1] = ((affinity::BLIGHT_BELOW - density) * 8.0).clamp(0.0, 1.0);
        } else if density >= affinity::POISON_AT {
            mana[2] = (0.4 + density - affinity::POISON_AT).min(1.0);
        }
        let suppressed = underwater || state.shielded || sample.is_none();
        for weight in p.motes.iter_mut() { *weight *= tuning.particles; }
        for weight in p.drift.iter_mut() { *weight *= tuning.particles; }
        for weight in &mut mana[..3] { *weight *= tuning.particles; }
        if !tuning.sparkles { mana[0] = 0.0; p.motes[2] = 0.0; self.mana[0] = 0.0; self.motes[2] = 0.0; }
        mana[3] *= tuning.mist;
        let grade_weight = if pocket_sky { 0.72 } else { p.vitality * 0.45 };
        let mut tint = [p.tint[0], p.tint[1], p.tint[2], grade_weight * tuning.colour_grade];
        if suppressed {
            p.motes = [0.0; 4]; p.drift = [0.0; 4]; mana = [0.0; 4]; tint = [1.0, 1.0, 1.0, 0.0];
            // Clear immediately on invalidation, submersion or realm travel.
            self.motes = [0.0; 4]; self.drift = [0.0; 4]; self.mana = [0.0; 4]; self.tint = tint;
        }
        let k = 1.0 - (-dt.max(0.0) * tuning.transition_speed).exp();
        for i in 0..4 {
            self.motes[i] += (p.motes[i] - self.motes[i]) * k;
            self.drift[i] += (p.drift[i] - self.drift[i]) * k;
            self.mana[i] += (mana[i] - self.mana[i]) * k;
            self.tint[i] += (tint[i] - self.tint[i]) * k;
        }
        lighting.ambience = self.motes;
        lighting.biome_ambience = self.drift;
        lighting.mana_ambience = self.mana;
        lighting.location_mood = self.tint;
        let grade = |c: [f32; 3]| lerp_color(c, [c[0] * self.tint[0], c[1] * self.tint[1], c[2] * self.tint[2]], self.tint[3]);
        lighting.ambient_color = grade(lighting.ambient_color);
        lighting.fog_color = grade(lighting.fog_color);
    }
}

#[cfg(test)]
mod step_cadence_tests {
    use super::State;

    fn requests(per_frame: u32, total: u32) -> Vec<u32> {
        let mut state = State::default();
        let mut out = Vec::new();
        let mut step = 0;
        while step < total {
            if state.advance_steps(per_frame) { out.push(step); }
            assert!(!state.advance_steps(0));
            step += per_frame;
        }
        out
    }

    #[test]
    fn grouping_does_not_change_request_ticks() {
        let single = requests(1, 1200);
        let grouped = requests(4, 1200);
        assert_eq!(single.len(), grouped.len());
        assert_eq!(single, grouped);
        assert_eq!(single.len() as u32, 1200 / crate::soundscape::ambience::PROBE_STEPS);
    }
}
