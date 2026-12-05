//! Deterministic two-body circular orbits above a compressed spherical datum.
//! The voxel world is a local surface chart; f64 observer frames project celestial
//! positions into its tangent sky. No aircraft-style translation or camera cards.
use glam::{DQuat,DVec3,Mat3,Quat,Vec3};
use crate::world::{hash_u32,DayNightCycle};
/// The celestial layer models a planet SKY_SCALE times smaller than Earth.
/// Orbits, tethers and altitudes shrink with it while hardware keeps its
/// authored size, so it reads SKY_SCALE times larger at the same sky angles.
pub const SKY_SCALE:f64=4.0;
pub const PLANET_RADIUS_M:f64=6_371_000.0/SKY_SCALE;
/// One world day on the orbital clock. The planet turns once per world day, so
/// the sun, planet spin and eclipses share one frame.
pub const DAY_SECONDS:f64=86400.0;
/// Laps per world day of the reference shell (the foundry's). Real low orbit is
/// about 15, which on the accelerated day gives three-second passes. 2.25 keeps
/// a pass watchable and slows the skyhook tethers to 9 s (Courier), 26 s (Talon)
/// and 88 s (Ark) per real turn, while staying clear of ground-synchronous creep
/// (the pass period diverges as laps per day approach 1).
pub const ORBITS_PER_DAY:f64=2.25;
const REFERENCE_RADIUS_M:f64=PLANET_RADIUS_M+420_000.0/SKY_SCALE;
const REFERENCE_RATE:f64=std::f64::consts::TAU*ORBITS_PER_DAY/DAY_SECONDS;
/// Gravitational parameter tuned so the reference shell meets ORBITS_PER_DAY;
/// other altitudes follow Kepler from it.
pub const MU:f64=REFERENCE_RATE*REFERENCE_RATE*REFERENCE_RADIUS_M*REFERENCE_RADIUS_M*REFERENCE_RADIUS_M;
/// Width of the soft eclipse edge, metres.
pub const PENUMBRA_M:f64=12_000.0/SKY_SCALE;
/// Coverage for supported atmospheric crowns only, not celestial objects.
pub const RANGE_M:f32=20_000.0;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind { Foundry,TwinHabitat,MirrorArray,DeadRelay }
impl Kind {
    pub fn name(self)->&'static str {match self {
        Self::Foundry=>"Loom orbital foundry",
        Self::TwinHabitat=>"Continuum twin habitat",
        Self::MirrorArray=>"Dawn mirror array",
        Self::DeadRelay=>"Derelict relay station",
    }}
    pub fn description(self)->&'static str {match self {
        Self::Foundry=>"9.6 km fabrication truss · sealed industrial districts",
        Self::TwinHabitat=>"Paired 7.6 km pressure cylinders · counter-rotating living drums",
        Self::MirrorArray=>"10 km solar mirror ring · surviving tracking petals",
        Self::DeadRelay=>"2.8 km relay truss · one wing snapped, unpowered",
    }}
    /// Stations are free-floating. Tethers belong to ground corridors and
    /// skyhooks, so no orbital station hangs from a cable.
    pub fn tethered(self)->bool {false}
    /// Overhead sweep on the default day (480 s, orbital clock x180): the foundry
    /// at 110 km crosses the sky at ~34 deg/s, the habitat at 130 km at ~28.
    /// Shells above ~200 km read as static from the ground; the smooth clock in
    /// main.rs (`lead_seconds`) is what keeps this speed from looking like jumps.
    pub fn altitude_m(self)->f64 {(match self {
        Self::Foundry=>440_000.0,Self::TwinHabitat=>520_000.0,
        Self::MirrorArray=>800_000.0,Self::DeadRelay=>600_000.0,
    })/SKY_SCALE}
    /// Altitude above the terrain sphere on planet worlds, metres: above the air and well
    /// inside the moon's orbit, on the real planet (`atlas::RADIUS_M`, home's own gravity).
    /// At these heights the structures span 7 to 21 degrees overhead.
    pub fn planet_altitude_m(self)->f64 {match self {
        Self::Foundry=>30_000.0,Self::TwinHabitat=>38_000.0,
        Self::DeadRelay=>46_000.0,Self::MirrorArray=>60_000.0,
    }}
    /// Physical hardware scale. Keep the largest overhead silhouette around five
    /// degrees rather than filling half the sky on the compressed orbital chart.
    pub fn scale(self)->f32 {match self {Self::Foundry=>1.5,Self::TwinHabitat=>2.0,Self::MirrorArray=>3.0,Self::DeadRelay=>4.0}}
    pub fn bound_m(self)->f64 {match self {Self::Foundry=>5_500.0,Self::TwinHabitat=>4_500.0,Self::MirrorArray=>5_500.0,Self::DeadRelay=>3_000.0}}
}
#[derive(Clone,Copy,Debug)]
pub struct Site {pub key:u32,pub kind:Kind,pub position:Vec3,pub orientation:Quat,pub sunlight:f32}
#[derive(Clone,Copy)]
pub struct Contact {pub site:Site,pub distance_m:f32,pub bearing:u32,pub elevation_deg:f32,pub period_seconds:f64}

/// Mesh detail for one structure. `Hull` keeps only the main body primitives.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum DetailLevel {Full,Hull,
    /// Middle distance tier (`orbital_megastructure_lod_enabled` only): the
    /// hull plus moving parts, with fine trusses, panels and lights skipped.
    Medium}
/// World system that turns on the distance tiers below; off keeps the old path.
pub const LOD_SWITCH:&str="orbital_megastructure_lod_enabled";
/// Slant range in metres where the medium tier starts.
pub const LOD_MEDIUM_FROM_M:f64=120_000.0;
/// Slant range in metres where the coarse silhouette tier starts.
pub const LOD_COARSE_FROM_M:f64=160_000.0;
pub fn lod_switch()->bool {crate::world::systems::Systems::active().enabled(LOD_SWITCH)}
/// Deterministic distance tier: full below 120 km, medium to 160 km, hull past it.
pub fn lod_level(slant_m:f64)->DetailLevel {
    if !slant_m.is_finite() || slant_m<LOD_MEDIUM_FROM_M {DetailLevel::Full}
    else if slant_m<LOD_COARSE_FROM_M {DetailLevel::Medium}
    else {DetailLevel::Hull}
}
/// Tier slot for counters: 0 full, 1 medium, 2 coarse.
pub const fn lod_slot(level:DetailLevel)->usize {match level {DetailLevel::Full=>0,DetailLevel::Medium=>1,DetailLevel::Hull=>2}}
static LOD_VERTICES:[std::sync::atomic::AtomicUsize;3]=[
    std::sync::atomic::AtomicUsize::new(0),std::sync::atomic::AtomicUsize::new(0),std::sync::atomic::AtomicUsize::new(0),
];
static LOD_STRUCTURES:[std::sync::atomic::AtomicUsize;3]=[
    std::sync::atomic::AtomicUsize::new(0),std::sync::atomic::AtomicUsize::new(0),std::sync::atomic::AtomicUsize::new(0),
];
/// Per-tier (structures, vertices) placed by the latest sky mesh build. The
/// mesh is a non-indexed triangle list, so the index count equals the vertex count.
pub fn lod_emitted()->[(usize,usize);3] {
    std::array::from_fn(|i| (LOD_STRUCTURES[i].load(std::sync::atomic::Ordering::Relaxed),LOD_VERTICES[i].load(std::sync::atomic::Ordering::Relaxed)))
}
pub(crate) fn record_lod(tiers:[(usize,usize);3]) {
    for (i,(s,v)) in tiers.into_iter().enumerate() {
        LOD_STRUCTURES[i].store(s,std::sync::atomic::Ordering::Relaxed);
        LOD_VERTICES[i].store(v,std::sync::atomic::Ordering::Relaxed);
    }
}
/// Beyond this many structure lengths of slant range a structure spans under
/// about one degree, so trusses, panels and lights are below a pixel or two.
pub const HULL_RANGE_LENGTHS:f64=60.0;
/// Detail for a structure `length_m` long seen at slant range `slant_m`.
pub fn detail_level(slant_m:f64,length_m:f64)->DetailLevel {
    if length_m>0.0 && slant_m>HULL_RANGE_LENGTHS*length_m {DetailLevel::Hull} else {DetailLevel::Full}
}
impl Kind {
    /// Stable slot index for runtime-only per-structure state.
    pub const fn index(self)->usize {match self {
        Self::Foundry=>0,Self::TwinHabitat=>1,Self::MirrorArray=>2,Self::DeadRelay=>3,
    }}
    /// Conservative physical length used for the distance detail test.
    pub fn length_m(self)->f64 {2.0*self.bound_m()}
    /// Physical span in metres for far-tier distance ratios.
    pub fn span_m(self)->f32 {self.length_m() as f32}
}
/// Runtime-only previous far-tier state per structure (`0` = Full, `1` = Silhouette).
static PREV_FAR_TIER:[std::sync::atomic::AtomicU8;4]=[
    std::sync::atomic::AtomicU8::new(0),std::sync::atomic::AtomicU8::new(0),
    std::sync::atomic::AtomicU8::new(0),std::sync::atomic::AtomicU8::new(0),
];
/// True when `VOXEL_MEGASTRUCTURE_FAR_TIER` is set; unset always builds Full.
pub fn far_tier_switch()->bool {crate::dev_switches::is_set("VOXEL_MEGASTRUCTURE_FAR_TIER")}
/// Previous runtime-only far-tier flag for a structure (`true` = Silhouette).
pub fn prev_far_tier(kind:Kind)->bool {
    PREV_FAR_TIER[kind.index()].load(std::sync::atomic::Ordering::Relaxed)!=0
}
/// Store the runtime-only far-tier flag for a structure; returns the previous flag.
pub fn set_prev_far_tier(kind:Kind,silhouette:bool)->bool {
    PREV_FAR_TIER[kind.index()].swap(u8::from(silhouette),std::sync::atomic::Ordering::Relaxed)!=0
}
/// Session switch "Megastructure far detail"; off keeps full geometry.
static FAR_DETAIL:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static VERTICES:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
pub fn far_detail()->bool {FAR_DETAIL.load(std::sync::atomic::Ordering::Relaxed)}
pub fn set_far_detail(on:bool) {FAR_DETAIL.store(on,std::sync::atomic::Ordering::Relaxed)}
/// Megastructure vertices emitted by the latest sky mesh build.
pub fn vertices_emitted()->usize {VERTICES.load(std::sync::atomic::Ordering::Relaxed)}
pub(crate) fn record_vertices(n:usize) {VERTICES.store(n,std::sync::atomic::Ordering::Relaxed)}
static REBUILDS:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
static REBUILDS_TOTAL:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
static SKY_BUILDS_TOTAL:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
/// Megastructure piece assets built by the latest sky mesh build (0 once all are resident).
pub fn rebuilds()->usize {REBUILDS.load(std::sync::atomic::Ordering::Relaxed)}
/// (structure rebuilds, sky mesh builds) since start, for rebuilds-per-N-frames.
pub fn rebuild_totals()->(u64,u64) {
    (REBUILDS_TOTAL.load(std::sync::atomic::Ordering::Relaxed),SKY_BUILDS_TOTAL.load(std::sync::atomic::Ordering::Relaxed))
}
/// Structure rebuilds scaled to 600 sky builds (0 before the first build).
pub fn rebuilds_per_600(rebuilt:u64,builds:u64)->f64 {
    if builds==0 {0.0} else {rebuilt as f64*600.0/builds as f64}
}
pub(crate) fn record_rebuilds(n:usize) {
    REBUILDS.store(n,std::sync::atomic::Ordering::Relaxed);
    REBUILDS_TOTAL.fetch_add(n as u64,std::sync::atomic::Ordering::Relaxed);
    SKY_BUILDS_TOTAL.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
}
/// Detail for a contact under the session switch.
pub fn contact_detail(c:&Contact)->DetailLevel {
    if far_detail() {detail_level(c.distance_m as f64,c.site.kind.length_m())} else {DetailLevel::Full}
}
#[cfg(test)]
mod detail_tests {
    use super::*;
    #[test]
    fn hull_starts_past_sixty_lengths() {
        assert_eq!(detail_level(59.0*1000.0,1000.0),DetailLevel::Full);
        assert_eq!(detail_level(61.0*1000.0,1000.0),DetailLevel::Hull);
    }
}

/// The shared orbital clock in world seconds. Skyhooks use the same clock and
/// planet spin, so every orbital object agrees on where the ground and the sun are.
pub fn seconds(day:&DayNightCycle)->f64 {super::skyhook::clock(day)}

/// Visible mechanical rotation is paced in world days independently of the
/// compressed orbital clock used for trajectories and eclipses.
pub(crate) fn rotation_angle(day: &DayNightCycle, turns_per_day: f64) -> f32 {
    let turns = seconds(day) / DAY_SECONDS * turns_per_day;
    (turns.rem_euclid(1.0) * std::f64::consts::TAU) as f32
}
fn planet_spin(time:f64)->DQuat {DQuat::from_rotation_z(-(super::skyhook::EARTH_RATE*time).rem_euclid(std::f64::consts::TAU))}
fn unit(key:u32)->f64 {(hash_u32(key)>>8) as f64/16777216.0}

// The surface chart uses east=X, north=-Z, altitude=Y at its origin.
struct Observer {position:DVec3,east:DVec3,up:DVec3,south:DVec3}
impl Observer {
    fn new(viewer:Vec3,time:f64)->Self {
        let lat=-(viewer.z as f64)/PLANET_RADIUS_M;
        let lon=viewer.x as f64/PLANET_RADIUS_M;
        let up=DVec3::new(lon.sin()*lat.cos(),lon.cos()*lat.cos(),-lat.sin());
        let east=DVec3::new(lon.cos(),-lon.sin(),0.0);
        let south=DVec3::new(lon.sin()*lat.sin(),lon.cos()*lat.sin(),lat.cos());
        let rotation=planet_spin(time);
        Self {position:rotation*up*(PLANET_RADIUS_M+viewer.y as f64),east:rotation*east,up:rotation*up,south:rotation*south}
    }
    fn local(&self,v:DVec3)->Vec3 {Vec3::new(v.dot(self.east) as f32,v.dot(self.up) as f32,v.dot(self.south) as f32)}
}

/// `planet` selects the real planet frame (cube-sphere worlds); flat worlds keep the
/// compressed sky planet, which has no ground sphere to agree with.
pub fn contacts(planet:bool,seed:u32,day:&DayNightCycle,viewer:Vec3)->Vec<Contact> {
    if planet && let Some(found)=planet_contacts_at(seed,crate::planet::tick_of(day),viewer) {return found;}
    contacts_inner(seed,day,viewer,true)
}

/// Planet-world contacts at one rails tick. The sky mesh passes the world's own tick,
/// not its orbit display clock, so what is drawn shares a clock with the ground, the
/// moon and every gameplay reader of `contacts`.
pub fn planet_contacts_at(seed:u32,tick:u64,viewer:Vec3)->Option<Vec<Contact>> {
    PlanetView::new(tick,viewer).map(|view|planet_contacts(seed,&view,viewer))
}

/// Ephemerides need only geometry; do not evaluate weather and solar lighting
/// for every future sample in the service ledger.
pub(super) fn geometric_contacts(planet:bool,seed:u32,day:&DayNightCycle,viewer:Vec3)->Vec<Contact> {
    if planet && let Some(found)=planet_contacts_at(seed,crate::planet::tick_of(day),viewer) {return found;}
    contacts_inner(seed,day,viewer,false)
}

/// Rails run at 120 ticks per simulation second (`planet::tick_of`).
const RAIL_TICKS_PER_SECOND:f64=120.0;
/// Soft eclipse edge behind the real planet: the star's disc is about a degree wide from home.
const PLANET_PENUMBRA_M:f64=900.0;

/// The viewer and the sun in home's body axes at one rails tick, with home's gravity.
struct PlanetView {viewer_b:DVec3,to_local:glam::DMat3,spin:DQuat,sun_b:DVec3,mu:f64,time:f64}
impl PlanetView {
    fn new(tick:u64,viewer:Vec3)->Option<Self> {
        use engine_core::cube_sphere::atlas;
        let system=crate::planet::influence::system()?;
        let (home,star)=(system.id("home")?,system.id("star")?);
        let spin=system.orientation(home,tick);
        let sun=crate::planet::rails::with_snapshot(system,tick,|s|s.position(star)-s.position(home)).normalize();
        let p=viewer.as_dvec3();
        Some(Self {viewer_b:atlas::to_body(p),to_local:atlas::frame(p).transpose(),spin,sun_b:spin.inverse()*sun,
            mu:engine_space::G*system.mass(home),time:tick as f64/RAIL_TICKS_PER_SECOND})
    }
    fn local(&self,body:DVec3)->Vec3 {(self.to_local*body).as_vec3()}
}

/// The viewer's local sun direction on a planet world at one rails tick.
pub fn planet_sun_local(tick:u64,viewer:Vec3)->Option<Vec3> {
    let view=PlanetView::new(tick,viewer)?;
    Some(view.local(view.sun_b).normalize())
}

/// Circular Kepler orbits about home on the real planet: true radius, true gravity,
/// true spin and the rails' sun. One frame with the ground, the moon and the day.
fn planet_contacts(seed:u32,view:&PlanetView,viewer:Vec3)->Vec<Contact> {
    use engine_core::cube_sphere::atlas::RADIUS_M;
    let pole=view.spin*DVec3::Y;
    let a=pole.cross(if pole.x.abs()<0.9 {DVec3::X} else {DVec3::Z}).normalize();
    let b=pole.cross(a);
    let altitude=(view.viewer_b.length()-RADIUS_M).max(0.0);
    let dip=(RADIUS_M/(RADIUS_M+altitude)).clamp(0.0,1.0).acos();
    let mut result=Vec::with_capacity(4);
    for (kind,salt) in [(Kind::Foundry,0x10a1_u32),(Kind::TwinHabitat,0x10a2),(Kind::MirrorArray,0x10a3),(Kind::DeadRelay,0x10a4)] {
        let key=hash_u32(seed^salt);
        let radius=RADIUS_M+kind.planet_altitude_m();
        let rate=(view.mu/radius.powi(3)).sqrt();
        let angle=(unit(key^3)*std::f64::consts::TAU+view.time*rate).rem_euclid(std::f64::consts::TAU);
        let inclination=(32.0+unit(key^7)*28.0).to_radians();
        let node=unit(key^11)*std::f64::consts::TAU;
        let u=a*node.cos()+b*node.sin();
        let v=pole.cross(u)*inclination.cos()+pole*inclination.sin();
        let to_body=view.spin.inverse();
        let radial=to_body*(u*angle.cos()+v*angle.sin());
        let tangent=to_body*(-u*angle.sin()+v*angle.cos());
        let position=radial*radius;
        let relative=view.local(position-view.viewer_b);
        let distance=relative.length();
        let elevation=(relative.y/distance).clamp(-1.0,1.0).asin();
        if (elevation as f64) < -dip-(kind.bound_m()/distance as f64).min(1.0).asin() {continue;}
        let behind=position.dot(view.sun_b);
        let shadow_distance=(position-view.sun_b*behind).length();
        let sunlight=if behind<0.0 {((shadow_distance-RADIUS_M)/PLANET_PENUMBRA_M+0.5).clamp(0.0,1.0)} else {1.0};
        let x=view.local(tangent);let y=view.local(radial);let z=x.cross(y).normalize();
        result.push(Contact {site:Site {key,kind,position:viewer+relative,
            orientation:Quat::from_mat3(&Mat3::from_cols(x,y,z)),sunlight:sunlight as f32},
            distance_m:distance,bearing:relative.x.atan2(-relative.z).to_degrees().rem_euclid(360.0).round() as u32%360,
            elevation_deg:elevation.to_degrees(),period_seconds:std::f64::consts::TAU/rate});
    }
    result.sort_by(|a,b|a.distance_m.total_cmp(&b.distance_m));result
}

fn contacts_inner(seed:u32,day:&DayNightCycle,viewer:Vec3,lit:bool)->Vec<Contact> {
    let time=seconds(day);
    let observer=Observer::new(viewer,time);
    // Lighting gives the local sun direction. Rotate the same world-origin
    // direction into inertial space for the planet's cylindrical eclipse test.
    let spin=planet_spin(time);
    let sun=if lit {spin*day.lighting().sun_dir.as_dvec3().normalize()} else {DVec3::Y};
    let mut result=Vec::with_capacity(4);
    for (kind,salt) in [(Kind::Foundry,0x10a1_u32),(Kind::TwinHabitat,0x10a2),(Kind::MirrorArray,0x10a3),(Kind::DeadRelay,0x10a4)] {
        // One of each, as the lore has it ("the Loom", "the Continuum"). Three
        // members spaced member/3 day apart were a whole lap apart at
        // ORBITS_PER_DAY = 3, so they all hung in the same patch of sky.
        for member in 0..1_u32 {
            let key=hash_u32(seed^salt^member.wrapping_mul(0x9e3779b9));
            let epoch=(1.45+unit(key)*0.02+member as f64/3.0)*DAY_SECONDS;
            let radius=PLANET_RADIUS_M+kind.altitude_m();
            let rate=(MU/radius.powi(3)).sqrt();
            let angle=((time-epoch)*rate).rem_euclid(std::f64::consts::TAU);
            let inclination=(32.0+unit(key^7)*28.0).to_radians();
            let epoch_frame=DQuat::from_rotation_z(-(epoch/DAY_SECONDS).rem_euclid(1.0)*std::f64::consts::TAU);
            let u=epoch_frame*DVec3::Y;
            let v=epoch_frame*DVec3::new(inclination.cos(),0.0,-inclination.sin());
            let radial=u*angle.cos()+v*angle.sin();
            let tangent=-u*angle.sin()+v*angle.cos();
            let position=radial*radius;
            let relative=observer.local(position-observer.position);
            let distance=relative.length();
            let elevation=(relative.y/distance).clamp(-1.0,1.0).asin();
            // Keep bodies intersecting the limb; the fragment ray/sphere test
            // clips the hidden part instead of popping the entire object.
            let dip=(PLANET_RADIUS_M/(PLANET_RADIUS_M+viewer.y.max(0.0) as f64)).clamp(0.0,1.0).acos();
            if (elevation as f64) < -dip-(kind.bound_m()/distance as f64).asin() {continue;}
            let behind=position.dot(sun);
            let shadow_distance=(position-sun*behind).length();
            let sunlight=if behind<0.0 {((shadow_distance-PLANET_RADIUS_M)/PENUMBRA_M+0.5).clamp(0.0,1.0)} else {1.0};
            let x=observer.local(tangent);let y=observer.local(radial);let z=x.cross(y).normalize();
            result.push(Contact {site:Site {key,kind,position:viewer+relative,
                orientation:Quat::from_mat3(&Mat3::from_cols(x,y,z)),sunlight:sunlight as f32},
                distance_m:distance,bearing:relative.x.atan2(-relative.z).to_degrees().rem_euclid(360.0).round() as u32%360,
                elevation_deg:elevation.to_degrees(),period_seconds:std::f64::consts::TAU/rate});
        }
    }
    result.sort_by(|a,b|a.distance_m.total_cmp(&b.distance_m));result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Overhead apparent sweep in degrees per real second on the default day.
    /// The object's orbital speed over its distance, converted from orbital seconds.
    fn overhead_sweep_deg_per_real_s(kind: Kind) -> f64 {
        let h = kind.altitude_m();
        let r = PLANET_RADIUS_M + h;
        let w = (MU / r.powi(3)).sqrt();
        let real_per_orbital = DAY_SECONDS / crate::world::DEFAULT_DAY_LENGTH_SECONDS as f64;
        (r * w / h).to_degrees() * real_per_orbital
    }

    #[test]
    fn orbital_sweeps_cross_the_sky_quickly() {
        for kind in [Kind::Foundry, Kind::TwinHabitat] {
            let sweep = overhead_sweep_deg_per_real_s(kind);
            assert!((20.0..40.0).contains(&sweep), "{kind:?} sweeps {sweep:.1} deg/s");
        }
    }

    #[test]
    fn derelicts_and_mirrors_drift_slower_than_the_working_stations() {
        for kind in [Kind::MirrorArray, Kind::DeadRelay] {
            let sweep = overhead_sweep_deg_per_real_s(kind);
            assert!((8.0..20.0).contains(&sweep), "{kind:?} sweeps {sweep:.1} deg/s");
        }
    }

    #[test]
    fn stations_are_free_floating() {
        for kind in [Kind::Foundry, Kind::TwinHabitat, Kind::MirrorArray, Kind::DeadRelay] {
            assert!(!kind.tethered(), "{kind:?} must not hang from a tether");
        }
    }

    #[test]
    fn every_kind_can_be_seen_from_the_ground() {
        let mut seen = std::collections::BTreeSet::new();
        // Four days across a few worlds: each kind clears the horizon at some point.
        for seed in [7_u32, 74, 123, 9001] {
            for step in 0..480 {
                let mut d = DayNightCycle::default();
                d.advance(step as f32 * 4.0);
                for c in contacts(false, seed, &d, Vec3::new(0.0, 50.0, 0.0)) {
                    if c.elevation_deg > 5.0 {
                        seen.insert(c.site.kind.name());
                    }
                }
            }
        }
        assert_eq!(seen.len(), 4, "{seen:?}");
    }
}
