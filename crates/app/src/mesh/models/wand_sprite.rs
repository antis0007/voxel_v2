//! Held wand from the authored families in `assets/wands.ron`, hung on the hand's grip socket.
use super::{Model, wand::WandView};
use crate::wand_style::WandStyle;
use glam::Vec3;

pub(super) fn enabled() -> bool { crate::viewmodel_review::selected().is_none() }
pub(super) fn muzzle(style: WandStyle) -> Vec3 { super::wand_kit::muzzle(style) }
/// Scales emitter colour by `0.25 + 0.75*mana fraction` when `VOXEL_WAND_MANA_GLOW` is set.
pub(super) fn mana_glow(c: [f32; 3], mana: f32, capacity: f32) -> [f32; 3] {
    if !crate::dev_switches::is_set("VOXEL_WAND_MANA_GLOW") { return c; }
    let f = if capacity > 0.0 && mana.is_finite() { (mana / capacity).clamp(0.0, 1.0) } else { 1.0 };
    let k = 0.25 + 0.75 * f;
    c.map(|v| v * k)
}
pub(super) fn draw(m: &mut Model, v: &WandView, style: WandStyle) {
    let pose = super::wand_pose::pose(v);
    super::wand_kit::draw_cast(m, super::wayfarer::attachment(v), style,
        style.clamped().glow_colour(v.spell), pose.cast, pose.cast_left);
}
