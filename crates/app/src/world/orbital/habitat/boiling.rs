//! Vacuum boiling and sun-exposure thermal balance for habitat water.
//! Simplified model, see `assets/vacuum_boiling.ron`: a fixed sunlit or shaded
//! temperature per voxel, Magnus vapour pressure, boiled water is vented.
use super::*;
use engine_sim::atmosphere as gas;

#[derive(Deserialize)]
struct Rules {
    sun_axis: (i32, i32, i32),
    sunlit_c: f64,
    shaded_c: f64,
    sealed_pressure_pa: f64,
    max_changes: usize,
    #[serde(default)]
    sublimate_below_pa: f64,
    /// Extra sun directions cycled in order after `sun_axis`; empty keeps a fixed sun.
    #[serde(default)]
    orbit_axes: Vec<(i32, i32, i32)>,
    /// Checks per orbit step (fixed steps, no wall clock).
    #[serde(default)]
    orbit_period_turns: u32,
    /// Gas added to the cell (Pa m3) per voxel boiled or sublimated.
    #[serde(default)]
    vapour_pa_m3: f64,
    /// Sunlit water cools by this many C per Pa of vapour pressure in the cell.
    #[serde(default)]
    vapour_cooling_c_per_pa: f64,
    /// Cell air temperature, C; air conducts water toward it as pressure rises.
    #[serde(default)]
    air_c: f64,
    /// Pressure at which air conduction fully sets water to `air_c`; 0 disables.
    #[serde(default)]
    conduction_full_pa: f64,
    /// Pull toward 0 C per adjacent ice voxel (0..1); 0 disables.
    #[serde(default)]
    ice_contact_weight: f64,
    /// Added to `air_c` when the cell's corner voxel is sunlit (per-cell air temperature).
    #[serde(default)]
    air_sunlit_bonus_c: f64,
}

fn rules() -> &'static Rules {
    static RULES: std::sync::LazyLock<Rules> = std::sync::LazyLock::new(|| {
        ron::from_str(include_str!("../../../../../../assets/vacuum_boiling.ron")).unwrap_or(Rules {
            sun_axis: (1, 0, 0), sunlit_c: 120.0, shaded_c: -100.0,
            sealed_pressure_pa: 30_000.0, max_changes: 8,
            sublimate_below_pa: 611.0, orbit_axes: Vec::new(), orbit_period_turns: 0,
            vapour_pa_m3: 0.0, vapour_cooling_c_per_pa: 0.0,
            air_c: 0.0, conduction_full_pa: 0.0,
            ice_contact_weight: 0.0, air_sunlit_bonus_c: 0.0,
        })
    });
    &RULES
}

/// Loaded rules plus the fate of water at the given state, as JSON.
pub(super) fn snapshot(celsius: Option<f64>, pressure_pa: Option<f64>) -> serde_json::Value {
    let r = rules();
    let c = celsius.filter(|v| v.is_finite()).unwrap_or(r.sunlit_c).clamp(-200.0, 500.0);
    let p = pressure_pa.filter(|v| v.is_finite()).unwrap_or(r.sealed_pressure_pa).max(0.0);
    let fate = match fate(c, p) { Some(B::Ice) => "ice", Some(_) => "vented", None => "liquid" };
    serde_json::json!({
        "sun_axis": [r.sun_axis.0, r.sun_axis.1, r.sun_axis.2], "sunlit_c": r.sunlit_c, "shaded_c": r.shaded_c,
        "sealed_pressure_pa": r.sealed_pressure_pa, "max_changes": r.max_changes,
        "sublimate_below_pa": r.sublimate_below_pa, "orbit_axes": r.orbit_axes.len(),
        "orbit_period_turns": r.orbit_period_turns, "celsius": c, "pressure_pa": p,
        "vapour_pressure_pa": vapour_pressure_pa(c), "fate": fate,
    })
}

/// Saturation vapour pressure of water over liquid, Pa (Magnus form).
pub(super) fn vapour_pressure_pa(celsius: f64) -> f64 {
    610.94 * (17.625 * celsius / (celsius + 243.04)).exp()
}

/// What happens to water held at `celsius` under `pressure_pa`.
pub(super) fn fate(celsius: f64, pressure_pa: f64) -> Option<B> {
    if celsius < 0.0 { return Some(B::Ice); }
    (pressure_pa < vapour_pressure_pa(celsius)).then_some(B::Air)
}

fn sunlit(world: &World, h: &Habitat, p: IVec3, n: i32, turn: u32) -> bool {
    let r = rules();
    let (x, y, z) = if r.orbit_axes.is_empty() || r.orbit_period_turns == 0 { r.sun_axis } else {
        let k = (turn / r.orbit_period_turns) as usize % (r.orbit_axes.len() + 1);
        if k == 0 { r.sun_axis } else { r.orbit_axes[k - 1] }
    };
    let axis = IVec3::new(x, y, z).clamp(IVec3::NEG_ONE, IVec3::ONE);
    if axis == IVec3::ZERO { return false; }
    let mut q = p + axis;
    // The grid edge is the exterior; bounded by the grid's longest side.
    for _ in 0..h.grid.size.max_element().max(1) * n {
        if h.index(q.div_euclid(IVec3::splat(n)) - h.origin).is_none() { return true; }
        if world.get(q).is_solid() { return false; }
        q += axis;
    }
    true
}

/// Checks one gas cell; `turn` advances the round-robin.
pub(super) fn step(world: &mut World, h: &mut Habitat, turn: u32) {
    if !world.rules.systems.enabled("space") || h.gas.is_empty() || h.gas.len() != h.volumes.len() { return; }
    let i = turn as usize % h.gas.len();
    let volume = h.volumes[i];
    if volume <= 0.0 { return; }
    let pressure = gas::pressure([h.gas[i][0].max(0.0), h.gas[i][1].max(0.0)], volume);
    let r = rules();
    if pressure >= r.sealed_pressure_pa { return; }
    let n = world.voxel_scale.meters().recip().round().max(1.0) as i32;
    let base = (h.origin + h.grid.local(i)) * n;
    let mut edits = Vec::new();
    for y in 0..n { for z in 0..n { for x in 0..n {
        let p = base + IVec3::new(x, y, z);
        if edits.len() >= r.max_changes { continue; }
        // Sunlit ice below the triple-point pressure sublimates and is vented.
        if world.get(p) == B::Ice {
            if pressure < r.sublimate_below_pa && sunlit(world, h, p, n, turn) { edits.push((p, B::Air)); }
            continue;
        }
        if world.get(p) != B::Water { continue; }
        // Vapour already in the cell carries latent heat away, cooling sunlit water.
        let cool = r.vapour_cooling_c_per_pa * volume.recip() * h.gas[i][1].max(0.0);
        let radiant = if sunlit(world, h, p, n, turn) { r.sunlit_c - cool } else { r.shaded_c };
        // Air conduction pulls the water toward the cell air temperature.
        let k = if r.conduction_full_pa > 0.0 { (pressure / r.conduction_full_pa).clamp(0.0, 1.0) } else { 0.0 };
        let air = r.air_c + if r.air_sunlit_bonus_c != 0.0 && sunlit(world, h, base, n, turn) { r.air_sunlit_bonus_c } else { 0.0 };
        let mut celsius = radiant + (air - radiant) * k;
        // Each adjacent ice voxel pulls the water toward 0 C (neighbour conduction).
        if r.ice_contact_weight > 0.0 {
            let ice = [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z]
                .iter().filter(|d| world.get(p + **d) == B::Ice).count() as f64;
            let w = (ice * r.ice_contact_weight).clamp(0.0, 1.0);
            celsius -= celsius * w;
        }
        if let Some(block) = fate(celsius, pressure) { edits.push((p, block)); }
    } } }
    if !edits.is_empty() {
        // Boiled or sublimated voxels leave vapour in the cell gas (slot 1), raising pressure.
        let vented = edits.iter().filter(|(_, b)| *b == B::Air).count() as f64;
        h.gas[i][1] = h.gas[i][1].max(0.0) + vented * r.vapour_pa_m3;
        world.set_many_mechanism(&edits);
    }
}
