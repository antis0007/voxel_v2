//! Camera comfort scales and the hold-to-zoom lens.
//!
//! Scales only touch presentation (camera bob, held-item sway, FOV kick), never
//! simulation state, so a player's setting cannot change a replay or a peer's world.

use std::sync::atomic::{AtomicU32, Ordering};

static CAMERA_MOTION_PERCENT: AtomicU32 = AtomicU32::new(100);
static FOV_EFFECTS_PERCENT: AtomicU32 = AtomicU32::new(100);
static MOVING_ITEM_SWAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Walk and sprint sway on the held item; off by default.
static RAPID_FIRE_HEAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn rapid_fire_heat() -> bool {
    RAPID_FIRE_HEAT.load(Ordering::Relaxed)
}

pub fn set_rapid_fire_heat(on: bool) {
    RAPID_FIRE_HEAT.store(on, Ordering::Relaxed);
}

pub fn moving_item_sway() -> bool {
    MOVING_ITEM_SWAY.load(Ordering::Relaxed)
}

pub fn set_moving_item_sway(on: bool) {
    MOVING_ITEM_SWAY.store(on, Ordering::Relaxed);
}

/// Field-of-view fraction at full zoom, measured on the tangent so aim feels linear.
const ZOOM_RATIO: f32 = 0.25;
const ZOOM_RATE: f32 = 16.0;

pub fn camera_motion_percent() -> u32 {
    CAMERA_MOTION_PERCENT.load(Ordering::Relaxed)
}

pub fn set_camera_motion_percent(percent: u32) {
    CAMERA_MOTION_PERCENT.store(percent.min(100), Ordering::Relaxed);
}

/// Multiplier for walk bob and held-item sway, 0 to 1.
pub fn camera_motion() -> f32 {
    camera_motion_percent() as f32 / 100.0
}

pub fn fov_effects_percent() -> u32 {
    FOV_EFFECTS_PERCENT.load(Ordering::Relaxed)
}

pub fn set_fov_effects_percent(percent: u32) {
    FOV_EFFECTS_PERCENT.store(percent.min(100), Ordering::Relaxed);
}

static FLASH_PERCENT: AtomicU32 = AtomicU32::new(100);

pub fn flash_percent() -> u32 {
    FLASH_PERCENT.load(Ordering::Relaxed)
}

pub fn set_flash_percent(percent: u32) {
    FLASH_PERCENT.store(percent.min(100), Ordering::Relaxed);
}

/// Multiplier for HUD flash strength, 0 to 1.
pub fn flash_scale() -> f32 {
    flash_percent() as f32 / 100.0
}

/// Multiplier for sprint and dash FOV kick, 0 to 1.
pub fn fov_effects() -> f32 {
    fov_effects_percent() as f32 / 100.0
}

/// Hold-to-zoom state; eases toward the zoomed lens unless FOV effects are off.
#[derive(Default, Clone, Copy)]
pub struct Zoom {
    t: f32,
    latched: bool,
    was_down: bool,
}

static ZOOM_TOGGLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn zoom_toggle() -> bool {
    ZOOM_TOGGLE.load(Ordering::Relaxed)
}

pub fn set_zoom_toggle(on: bool) {
    ZOOM_TOGGLE.store(on, Ordering::Relaxed);
}

static SPRINT_TOGGLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static WAND_FAILED_CAST_POSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WAND_RECOIL_BY_COST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static LOOK_AT_TEMPERATURE_TREND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn look_at_temperature_trend() -> bool {
    LOOK_AT_TEMPERATURE_TREND.load(Ordering::Relaxed)
}

pub fn set_look_at_temperature_trend(on: bool) {
    LOOK_AT_TEMPERATURE_TREND.store(on, Ordering::Relaxed);
}

static WAND_CAST_HOLD_SWAY:std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn wand_cast_hold_sway() -> bool {
    WAND_CAST_HOLD_SWAY.load(Ordering::Relaxed)
}

pub fn set_wand_cast_hold_sway(on: bool) {
    WAND_CAST_HOLD_SWAY.store(on, Ordering::Relaxed);
}

static MACHINE_HOVER_CARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn machine_hover_card() -> bool {
    MACHINE_HOVER_CARD.load(Ordering::Relaxed)
}

pub fn set_machine_hover_card(on: bool) {
    MACHINE_HOVER_CARD.store(on, Ordering::Relaxed);
}

static REPORT_RIPPLES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Adds ripple cell counts to the water stats reply.
pub fn report_ripples() -> bool {
    REPORT_RIPPLES.load(Ordering::Relaxed)
}

pub fn set_report_ripples(on: bool) {
    REPORT_RIPPLES.store(on, Ordering::Relaxed);
}

pub fn wand_failed_cast_pose() -> bool {
    WAND_FAILED_CAST_POSE.load(Ordering::Relaxed)
}

pub fn set_wand_failed_cast_pose(on: bool) {
    WAND_FAILED_CAST_POSE.store(on, Ordering::Relaxed);
}

static WAND_DECK_MARKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn wand_deck_marks() -> bool {
    WAND_DECK_MARKS.load(Ordering::Relaxed)
}

pub fn set_wand_deck_marks(on: bool) {
    WAND_DECK_MARKS.store(on, Ordering::Relaxed);
}

pub fn wand_recoil_by_cost() -> bool {
    WAND_RECOIL_BY_COST.load(Ordering::Relaxed)
}

pub fn set_wand_recoil_by_cost(on: bool) {
    WAND_RECOIL_BY_COST.store(on, Ordering::Relaxed);
}

static LOW_MANA_WAND_DIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn low_mana_wand_dim() -> bool {
    LOW_MANA_WAND_DIM.load(Ordering::Relaxed)
}

pub fn set_low_mana_wand_dim(on: bool) {
    LOW_MANA_WAND_DIM.store(on, Ordering::Relaxed);
}

/// Mixes a spell colour toward its luminance below 25% mana (up to 80% grey).
pub fn dim_spell_for_mana(spell: [f32; 3], mana: f32, max_mana: f32) -> [f32; 3] {
    if !low_mana_wand_dim() {
        return spell;
    }
    let f = (mana / max_mana.max(1.0)).clamp(0.0, 1.0);
    let k = (1.0 - f / 0.25).clamp(0.0, 1.0) * 0.8;
    let l = spell[0] * 0.2126 + spell[1] * 0.7152 + spell[2] * 0.0722;
    spell.map(|c| c + (l - c) * k)
}

pub fn sprint_toggle() -> bool {
    SPRINT_TOGGLE.load(Ordering::Relaxed)
}

pub fn set_sprint_toggle(on: bool) {
    SPRINT_TOGGLE.store(on, Ordering::Relaxed);
}

static SNEAK_TOGGLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn sneak_toggle() -> bool {
    SNEAK_TOGGLE.load(Ordering::Relaxed)
}

pub fn set_sneak_toggle(on: bool) {
    SNEAK_TOGGLE.store(on, Ordering::Relaxed);
}

static SAFE_PALETTE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Swaps green/red status colours for a blue/orange pair.
pub fn safe_palette() -> bool {
    SAFE_PALETTE.load(Ordering::Relaxed)
}

pub fn set_safe_palette(on: bool) {
    SAFE_PALETTE.store(on, Ordering::Relaxed);
}

/// Success colour: `normal` unless the colour-blind palette is on, then blue.
pub fn success_colour(normal: egui::Color32) -> egui::Color32 {
    if safe_palette() { egui::Color32::from_rgb(90, 160, 255) } else { normal }
}

impl Zoom {
    pub fn update(&mut self, down: bool, dt: f32) {
        let held = if zoom_toggle() {
            if down && !self.was_down {
                self.latched = !self.latched;
            }
            self.latched
        } else {
            self.latched = false;
            down
        };
        self.was_down = down;
        let target = f32::from(u8::from(held));
        if fov_effects_percent() == 0 || !dt.is_finite() {
            self.t = target;
            return;
        }
        self.t += (target - self.t) * (1.0 - (-ZOOM_RATE * dt.max(0.0)).exp());
        if (self.t - target).abs() < 1.0e-3 {
            self.t = target;
        }
    }

    fn tangent_scale(&self) -> f32 {
        1.0 + (ZOOM_RATIO - 1.0) * self.t.clamp(0.0, 1.0)
    }

    /// Lens FOV for an unzoomed FOV of `base` degrees.
    pub fn fov_degrees(&self, base: f32) -> f32 {
        if self.t <= 0.0 {
            return base;
        }
        let half = (base.to_radians() * 0.5).tan() * self.tangent_scale();
        (half.atan() * 2.0).to_degrees()
    }

    /// Render FOV from the chosen FOV and the movement kick, after comfort scaling.
    pub fn lens(&self, base: f32, kick: f32) -> f32 {
        self.fov_degrees(base + kick * fov_effects())
    }

    /// Mouse-look multiplier that keeps screen-space aim speed constant while zoomed.
    pub fn sensitivity_scale(&self) -> f32 {
        self.tangent_scale()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_is_identity_at_rest_and_narrows_when_held() {
        let mut zoom = Zoom::default();
        assert_eq!(zoom.fov_degrees(70.0), 70.0);
        assert_eq!(zoom.sensitivity_scale(), 1.0);
        for _ in 0..240 {
            zoom.update(true, 1.0 / 120.0);
        }
        let narrow = zoom.fov_degrees(70.0);
        let expected = ((35.0_f32.to_radians().tan() * ZOOM_RATIO).atan() * 2.0).to_degrees();
        assert!((narrow - expected).abs() < 1.0e-3, "{narrow} vs {expected}");
        assert!((zoom.sensitivity_scale() - ZOOM_RATIO).abs() < 1.0e-6);
        for _ in 0..240 {
            zoom.update(false, 1.0 / 120.0);
        }
        assert_eq!(zoom.fov_degrees(70.0), 70.0);
    }

    #[test]
    fn zoom_rejects_non_finite_time() {
        let mut zoom = Zoom::default();
        zoom.update(true, f32::NAN);
        assert!(zoom.fov_degrees(70.0).is_finite());
    }
}
