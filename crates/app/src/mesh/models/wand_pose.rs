//! Data-driven attachments and layered held-equipment poses.
use super::wand::WandView;
use glam::{Mat3, Quat, Vec3};
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Clone, Copy, Deserialize)]
struct Key {
    offset: [f32;3],
    axis: [f32;3],
    roll: f32,
}

/// Finger joint for the RON hand meshes in `wand_asset`.
#[derive(Clone, Copy, Deserialize)]
pub struct Bone {
    pub pivot: [f32;3],
    pub axis: [f32;3],
    pub angle: f32,
}

#[derive(Deserialize)]
pub struct Rig {
    pub scale: f32,
    pub fov_degrees: f32,
    pub left_handed: bool,
    rest: Key, aim: Key, inspect: Key, interact: Key, sprint: Key,
    windup_offset: [f32;3], release_offset: [f32;3],
    elbow: [f32;3],
    pub bones: [Bone;5],
    #[serde(default)]
    pub sprint_lower: f32,
    #[serde(default)]
    pub sprint_tilt: f32,
    #[serde(default)]
    pub recoil_by_cost: RecoilByCost,
    #[serde(default)]
    pub continuous_cast: ContinuousCast,
    #[serde(default)]
    pub failed_cast: FailedCast,
    /// Per-head release glow; off keeps one identical glow for every head.
    #[serde(default)]
    pub head_glow: bool,
    /// Spell-slot marks follow the authored family wand's muzzle.
    #[serde(default)]
    pub deck_on_family_muzzle: bool,
    #[serde(default)]
    pub head_glows: Vec<HeadGlow>,
    #[serde(default)]
    pub heat_push: HeatPushBack,
}

/// Rapid-fire push-back and tip glow limits; `enabled: false` keeps the fixed 4 mm / 1.2 gain.
#[derive(Clone, Copy, Deserialize)]
#[serde(default)]
pub struct HeatPushBack {
    pub enabled: bool,
    pub push_m: f32,
    pub max_m: f32,
    pub light_gain: f32,
    pub light_max: f32,
}

impl Default for HeatPushBack {
    fn default() -> Self {
        Self { enabled: false, push_m: 0.006, max_m: 0.012, light_gain: 1.2, light_max: 2.0 }
    }
}

impl HeatPushBack {
    fn on(&self) -> bool {
        self.enabled || crate::dev_switches::is("VOXEL_WAND_HEAT_PUSH", "1")
    }
    /// Forward-axis kick in metres for the given heat.
    pub fn kick(&self, heat: f32) -> f32 {
        if !self.on() { return heat * 0.004; }
        let k = (heat * self.push_m).min(self.max_m);
        if k.is_finite() { k } else { 0.0 }
    }
    /// Tip light term for the given heat.
    pub fn light(&self, heat: f32) -> f32 {
        if !self.on() { return heat * 1.2; }
        let l = (heat * self.light_gain).min(self.light_max);
        if l.is_finite() { l } else { 0.0 }
    }
}

/// Release glow size, brightness and pulse for one wand head.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct HeadGlow {
    pub size_m: f32,
    pub emission: f32,
    pub pulse_hz: f32,
}

/// Short dip and roll on a cast refused for lack of mana.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default)]
pub struct FailedCast {
    pub ticks: u32,
    pub dip_m: f32,
    pub roll_deg: f32,
}

impl Default for FailedCast {
    fn default() -> Self {
        Self { ticks: 22, dip_m: 0.012, roll_deg: 4.0 }
    }
}

/// Release kick scaled by the cast's mana cost; `enabled: false` keeps one fixed kick.
#[derive(Clone, Copy, Deserialize)]
#[serde(default)]
pub struct RecoilByCost {
    pub enabled: bool,
    pub light_below: u32,
    pub heavy_above: u32,
    pub light_scale: f32,
    pub heavy_scale: f32,
}

impl Default for RecoilByCost {
    fn default() -> Self {
        Self { enabled: false, light_below: 10, heavy_above: 40, light_scale: 0.6, heavy_scale: 1.6 }
    }
}

impl RecoilByCost {
    /// On when the rig says so, or when `VOXEL_WAND_RECOIL_BY_COST=1` turns it on for
    /// a run without rebuilding the embedded rig. Unset keeps the RON value.
    pub fn active(&self) -> bool {
        self.enabled || crate::comfort::wand_recoil_by_cost() || crate::dev_switches::is("VOXEL_WAND_RECOIL_BY_COST", "1")
    }

    /// Kick multiplier for a cast cost: light below `light_below`, heavy above
    /// `heavy_above`, 1.0 between and whenever the switch is off.
    pub fn scale(&self, cost: u32) -> f32 {
        if !self.active() { return 1.0; }
        let s = if cost < self.light_below { self.light_scale }
            else if cost > self.heavy_above { self.heavy_scale } else { 1.0 };
        if s.is_finite() { s.clamp(0.0, 4.0) } else { 1.0 }
    }
}

/// Keeps the wand raised while the cast button stays held; off by default.
#[derive(Clone, Copy, Deserialize)]
#[serde(default)]
pub struct ContinuousCast {
    pub enabled: bool,
    pub hold_s: f32,
    pub settle_s: f32,
}

impl Default for ContinuousCast {
    fn default() -> Self { Self { enabled: false, hold_s: 0.25, settle_s: 0.18 } }
}

impl ContinuousCast {
    pub fn active(&self) -> bool {
        self.enabled || crate::dev_switches::is("VOXEL_WAND_CONTINUOUS_CAST", "1")
    }
}

static CAST_HELD_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Fixed-step ticks the cast has been held (`None` = not held).
pub fn set_cast_held(held: Option<u64>) {
    CAST_HELD_TICKS.store(held.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
}

static CAST_COST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Mana cost of the cast now playing, from `Adventure::last_cast_cost`.
pub fn set_cast_cost(cost: u32) { CAST_COST.store(cost, std::sync::atomic::Ordering::Relaxed); }

static FAILED_CAST_ELAPSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Fixed-step ticks elapsed since the last mana-refused cast (`u64::MAX` = none).
pub fn set_failed_cast_elapsed(elapsed: Option<u64>) {
    FAILED_CAST_ELAPSED.store(elapsed.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
}

/// Opt-in emote hand gesture (env AXIOM_EMOTE_HAND_POSE=1); off keeps the old pose.
static EMOTE_HAND_POSE: LazyLock<std::sync::atomic::AtomicBool> =
    LazyLock::new(|| std::sync::atomic::AtomicBool::new(std::env::var("AXIOM_EMOTE_HAND_POSE").is_ok_and(|v| v=="1")));
pub fn set_emote_hand_pose(on: bool) {
    EMOTE_HAND_POSE.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn emote_hand_pose_on() -> bool {
    EMOTE_HAND_POSE.load(std::sync::atomic::Ordering::Relaxed)
}
static EMOTE_ELAPSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Read-only: (hand pose enabled, ticks since gesture start if any).
pub fn emote_hand_pose_state() -> (bool, Option<u64>) {
    let t = EMOTE_ELAPSED.load(std::sync::atomic::Ordering::Relaxed);
    (emote_hand_pose_on(), (t != u64::MAX).then_some(t))
}
/// Fixed-step ticks since an emote clip started (`None` = no gesture).
pub fn set_emote_elapsed(elapsed: Option<u64>) {
    EMOTE_ELAPSED.store(elapsed.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
}

static CAST_HOLD_TICK:std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Fixed-step tick while a cast is held with no recent refusal (`None` = off).
static RAPID_CYCLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True while the remaining cast cycle is under 0.25 s.
pub fn set_rapid_cycle(v: bool) { RAPID_CYCLE.store(v, std::sync::atomic::Ordering::Relaxed); }
pub fn set_cast_hold_tick(tick: Option<u64>) {
    CAST_HOLD_TICK.store(tick.unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
}

pub static RIG: LazyLock<Rig> = LazyLock::new(|| {
    // Review runs may frame from a file so placement iterates without a rebuild.
    let review = std::env::args().any(|a| a.starts_with("--benchmark-"))
        .then(|| std::env::var("VOXEL_VIEWMODEL_RIG").ok()).flatten()
        .and_then(|path| std::fs::read_to_string(&path)
            .inspect_err(|error| eprintln!("[viewmodel] rig {path}: {error}")).ok())
        .and_then(|text| ron::from_str(&text)
            .inspect_err(|error| eprintln!("[viewmodel] rig parse: {error}")).ok());
    review.unwrap_or_else(|| ron::from_str(include_str!("../../../../../assets/runtime/viewmodels/presentation.ron"))
        .unwrap_or_else(|error| panic!("invalid held-equipment rig: {error}")))
});

pub fn smooth(t: f32) -> f32 {
    let t=t.clamp(0.0,1.0);
    t*t*(3.0-2.0*t)
}

/// Opt-in recoil on a refused cast (env VOXEL_WAND_FAILED_CAST_POSE=1); off keeps the old pose.
static FAILED_CAST_POSE: LazyLock<bool> =
    LazyLock::new(|| std::env::var("VOXEL_WAND_FAILED_CAST_POSE").is_ok_and(|v| v=="1"));
static FAIL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static MOVE_POSE: std::sync::Mutex<Option<(Vec3, Quat)>> = std::sync::Mutex::new(None);
pub fn set_move_pose(p: Option<crate::player::viewmodel::clips::Pose>) {
    if let Ok(mut g) = MOVE_POSE.lock() { *g = p.map(|p| (p.offset, p.rotation)); }
}
fn current_move_pose() -> Option<(Vec3, Quat)> { MOVE_POSE.lock().ok().and_then(|g| *g) }
/// Read-only: (offset, pitch radians) of the wand move clip pose last stored, if any.
pub fn move_pose_observed() -> Option<([f32; 3], f32)> {
    current_move_pose().map(|(o, r)| (o.to_array(), r.to_euler(glam::EulerRot::XYZ).0))
}
pub fn set_fail(v: f32) { FAIL.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed); }

pub struct Pose {
    pub grip: Vec3,
    pub rotation: Quat,
    pub cast: f32,
    pub cast_left: f32,
    pub time: f32,
    pub fingers: f32,
}

fn camera(v: &WandView, local: Vec3) -> Vec3 {
    v.right*local.x + v.up*local.y + v.forward*local.z
}

/// Shoulder-side end of the sleeve; it follows part of the hand's lag so the
/// whole forearm swings instead of pivoting at a camera-fixed point.
pub fn elbow(v:&WandView) -> Vec3 {
    let sway=v.motion.sway.value*0.6;
    v.eye+camera(v,Vec3::from_array(RIG.elbow)+Vec3::new(sway.x,sway.y,0.0))
}

fn review(v: &WandView) -> (f32,f32,f32,f32,f32,f32) {
    static OVERRIDE: LazyLock<Option<(Option<f32>,String)>> = LazyLock::new(|| {
        if !std::env::args().any(|a| a.starts_with("--benchmark-")) { return None; }
        Some((std::env::var("VOXEL_VIEWMODEL_TIME").ok().and_then(|t| t.parse().ok()),
            std::env::var("VOXEL_VIEWMODEL_POSE").unwrap_or_default()))
    });
    let (mut time,mut cast,mut aim,mut inspect,mut interact,mut speed)=
        (v.time,v.cast,v.motion.aim,v.motion.inspect,v.motion.interact,v.motion.speed);
    if let Some((fixed,mode)) = OVERRIDE.as_ref() {
        time=fixed.filter(|t| t.is_finite()).unwrap_or(time);
        match mode.as_str() {
            "aim" => aim=1.0,
            "inspect" => inspect=1.0,
            "interact" => interact=1.0,
            "sprint" => speed=8.5,
            "windup" => cast=0.82,
            "release" => cast=0.60,
            "cycle" => {
                let phase=time.rem_euclid(5.0);
                cast=if phase<0.4 { 1.0-phase/0.4 } else { 0.0 };
                inspect=smooth((phase-1.3)/0.5)*(1.0-smooth((phase-3.1)/0.5));
                aim=smooth((phase-3.7)/0.3)*(1.0-smooth((phase-4.5)/0.3));
            }
            mode => { cast=mode.parse::<f32>().ok().filter(|x| x.is_finite()).unwrap_or(cast); }
        }
    }
    (time,cast.clamp(0.0,1.0),aim,inspect,interact,speed)
}

pub fn pose(v: &WandView) -> Pose {
    let (time,left,aim,mut inspect,interact,pace)=review(v);
    if emote_hand_pose_on() && left==0.0 {
        let t=EMOTE_ELAPSED.load(std::sync::atomic::Ordering::Relaxed);
        if t<60 { inspect=(inspect+(std::f32::consts::PI*t as f32/60.0).sin()).min(1.0); }
    }
    let held=CAST_HELD_TICKS.load(std::sync::atomic::Ordering::Relaxed);
    let aim = if RIG.continuous_cast.active() && held != u64::MAX && held >= 1 {
        let ramp=(RIG.continuous_cast.hold_s.max(0.01)*120.0).max(1.0);
        aim.max((held as f32/ramp).clamp(0.0,1.0))
    } else { aim };
    let mut offset=Vec3::from_array(RIG.rest.offset);
    let mut axis=Vec3::from_array(RIG.rest.axis);
    let mut roll=RIG.rest.roll;
    // Lowered sprint carry between walk (5.5 m/s) and sprint (8.5 m/s); a cast
    // raises the hand again before the release.
    let sprint=((pace-6.0)/2.0).clamp(0.0,1.0)*(1.0-(left*4.0).min(1.0));
    for (key,weight) in [(RIG.sprint,sprint),(RIG.aim,aim),(RIG.inspect,inspect),(RIG.interact,interact)] {
        let t=smooth(weight);
        offset=offset.lerp(Vec3::from_array(key.offset),t);
        axis=axis.lerp(Vec3::from_array(key.axis),t);
        roll += (key.roll-roll)*t;
    }
    let progress=1.0-left;
    let prepare=smooth(progress/0.24)*(1.0-smooth((progress-0.24)/0.16));
    let release=smooth((progress-0.24)/0.16)*(1.0-smooth((progress-0.40)/0.60));
    // Off: exactly the old single kick. On: class scale, then the comfort setting.
    let kick=if RIG.recoil_by_cost.active() {
        RIG.recoil_by_cost.scale(CAST_COST.load(std::sync::atomic::Ordering::Relaxed))
            *crate::comfort::camera_motion()
    } else { 1.0 };
    let release_kick=release*kick;
    offset += Vec3::from_array(RIG.windup_offset)*prepare
        + Vec3::from_array(RIG.release_offset)*release_kick;
    let move_pose = if crate::dev_switches::is_set("VOXEL_WAND_MOVE_CLIP") { current_move_pose() } else { None };
    let speed=(v.motion.speed/6.0).clamp(0.0,1.5)*(1.0-inspect);
    let bob = if move_pose.is_some() { 0.0 } else { speed };
    if let Some((o, r)) = move_pose {
        offset += o*(1.0-inspect);
        let (pitch, _, _) = r.to_euler(glam::EulerRot::XYZ);
        axis = Quat::from_rotation_x(pitch*(1.0-inspect)) * axis;
    }
    offset.x += v.motion.sway.value.x + v.motion.gait.sin()*0.009*bob;
    // Dip at mid-sway, matching held items (`held_item::frame`).
    offset.y += v.motion.sway.value.y - (v.motion.gait*2.0).cos()*0.006*bob
        + (time*1.3).sin()*0.0015 - v.boost*0.035 - v.motion.hit*0.025;
    offset.z -= v.boost*0.035 + v.motion.hit*0.030;
    // Holster from the wrist; changing equipment never changes gameplay timing.
    let equip=if v.motion.tier==0 { 1.0 } else { v.motion.equip };
    offset.y -= (1.0-smooth(equip))*0.35;
    roll += -prepare*0.12 + release*0.10 + v.motion.fidget*0.08 + v.motion.hit*0.15;
    axis.z += release_kick*0.12;
    if (*FAILED_CAST_POSE || crate::comfort::wand_failed_cast_pose()) && left==0.0 {
        let fail=f32::from_bits(FAIL.load(std::sync::atomic::Ordering::Relaxed));
        if fail>0.0 {
            let t=1.0-fail/0.25;
            let a=(t/0.2).min(1.0)*(1.0-smooth((t-0.2)/0.8));
            offset.z -= 0.04*a;
            axis=Quat::from_rotation_x(-0.35*a)*axis;
        }
    }
    if crate::dev_switches::is_set("VOXEL_FAILED_CAST_RESPONSE") {
        let raw = FAILED_CAST_ELAPSED.load(std::sync::atomic::Ordering::Relaxed);
        let elapsed = (raw != u64::MAX).then_some(raw);
        let (dip, fail_roll) = super::wand::failed_cast_response(RIG.failed_cast, elapsed);
        offset.y -= dip;
        roll += fail_roll;
    }
    let hold = CAST_HOLD_TICK.load(std::sync::atomic::Ordering::Relaxed);
    if hold != u64::MAX
        && (crate::comfort::wand_cast_hold_sway() || crate::dev_switches::is_set("VOXEL_CAST_HOLD_CLIP"))
    {
        if let Some(clip) = crate::player::viewmodel::clips::cast_hold_clip() {
            let p = clip.sample((hold % 29) as f32 / 120.0);
            offset += p.offset;
            let (pitch, _, _) = p.rotation.to_euler(glam::EulerRot::XYZ);
            axis = Quat::from_rotation_x(pitch) * axis;
        }
    }
    if hold != u64::MAX
        && RAPID_CYCLE.load(std::sync::atomic::Ordering::Relaxed)
        && crate::dev_switches::is_set("VOXEL_RAPID_FIRE_CLIP")
    {
        if let Some(clip) = crate::player::viewmodel::clips::rapid_fire_clip() {
            let p = clip.sample((hold % 14) as f32 / 120.0);
            offset += p.offset;
            let (pitch, _, _) = p.rotation.to_euler(glam::EulerRot::XYZ);
            axis = Quat::from_rotation_x(pitch) * axis;
        }
    }
    // Bank about the view axis with the lag spring and the stride, so turns,
    // strafes and steps lean the kit instead of only sliding it.
    let bank=Quat::from_axis_angle(v.forward,
        -v.motion.sway.value.x*2.3 + v.motion.gait.sin()*0.025*bob);
    let axis=(bank*camera(v,axis)).normalize_or_zero();
    let right=bank*v.right;
    let side=(right-axis*right.dot(axis)).normalize_or_zero();
    let rotation=Quat::from_mat3(&Mat3::from_cols(side,axis,side.cross(axis)))
        * Quat::from_rotation_y(roll);
    let grip=v.eye+camera(v,offset);
    Pose { grip,rotation,cast:release,cast_left:left,time,
        fingers:interact*0.60+inspect*0.16+v.motion.fidget*0.12-prepare*0.06 }
}

/// Preserve the depth projection while allowing independent held-equipment FOV.
pub fn present(v: &WandView, position: Vec3) -> Vec3 {
    let q=position-v.eye;
    let focal=36.0f32.to_radians().tan()/(RIG.fov_degrees.clamp(40.0,110.0)*0.5).to_radians().tan();
    let handed=if RIG.left_handed {-1.0} else {1.0};
    position+v.right*q.dot(v.right)*(focal*handed-1.0)+v.up*q.dot(v.up)*(focal-1.0)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> WandView {
        WandView { eye:Vec3::ZERO,forward:Vec3::NEG_Z,right:Vec3::X,up:Vec3::Y,time:0.0,cast:0.0,
            spell:[0.3,0.8,0.7],boost:0.0,
            motion:Default::default() }
    }

    #[test]
    fn strafe_lag_banks_the_kit_toward_the_motion() {
        let still=pose(&view());
        let mut v=view();
        // Strafing right leaves the spring trailing left.
        v.motion.sway.value.x = -0.03;
        let strafe=pose(&v);
        let lean=|p:&Pose| (p.rotation*Vec3::Y).dot(Vec3::X);
        assert!(lean(&strafe)>lean(&still)+0.03, "kit must bank clockwise into a right strafe");
        assert!(strafe.grip.x<still.grip.x);
    }

    #[test]
    fn sprint_lowers_the_carry_and_a_cast_restores_it() {
        let rest=pose(&view());
        let mut v=view();
        v.motion.speed=8.5;
        let sprint=pose(&v);
        assert!(sprint.grip.y<rest.grip.y-0.02, "sprint carry must drop the hand");
        v.cast=1.0;
        let casting=pose(&v);
        assert!((casting.grip.y-sprint.grip.y).abs()>0.02, "a cast leaves the sprint carry");
    }
}
