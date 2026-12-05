//! Grab tool: holds one rigid assembly in front of the player and can throw it.
//! The pull itself is the sandbox grip, stepped with the other rigid bodies.
use super::{CreativeState, ToolKind};
use crate::world::World;
use glam::{IVec3, Vec3};

/// Nearest and farthest hold distance in metres.
pub const GRAB_NEAR_M: f32 = 1.5;
pub const GRAB_FAR_M: f32 = 24.0;
/// Speed a weightless assembly leaves at when thrown, in metres per second.
const THROW_M: f32 = 30.0;

/// Button state the grab tool reads for one frame.
#[derive(Clone, Copy, Default)]
pub struct GrabInput {
    /// The break button went down this frame.
    pub press: bool,
    /// The break button is down.
    pub hold: bool,
    /// The place button went down this frame.
    pub throw: bool,
}

impl CreativeState {
    pub fn adjust_grab_distance(&mut self, delta: i32) {
        self.grab_distance_m = (self.grab_distance_m + delta as f32 * 0.5).clamp(GRAB_NEAR_M, GRAB_FAR_M);
    }

    /// Runs the grab tool for one frame. `eye` and `aim` are in voxel units and
    /// `forward` is a unit vector. Any other tool, a locked world or a released
    /// button lets go of whatever is held.
    pub fn grab_step(&mut self, world: &mut World, eye: Vec3, forward: Vec3, aim: Option<IVec3>, input: GrabInput) {
        let scale = world.voxel_scale.meters();
        // Only a grip this tool took is its to release; the sandbox may hold one for another caller.
        self.grab_holding &= world.sandbox.grip.is_some();
        if self.tool != ToolKind::Grab || self.locked || !world.rules.mode.creative_tools() {
            if std::mem::take(&mut self.grab_holding) { world.sandbox.release_grip(Vec3::ZERO, scale); }
            return;
        }
        if !self.grab_holding {
            let Some(cell) = aim.filter(|_| input.press && world.sandbox.grip.is_none()) else { return };
            let centre = cell.as_vec3() + Vec3::splat(0.5);
            // A loose assembly is taken as it is; a construction block still
            // in the world is cut free first.
            if world.sandbox.grip_at(cell, centre)
                || crate::simulation::rigid::detach_cell(world, cell) && world.sandbox.grip_at(cell, centre)
            {
                self.grab_distance_m = ((centre - eye).length() * scale).clamp(GRAB_NEAR_M, GRAB_FAR_M);
                self.grab_holding = true;
            }
        } else if input.throw {
            self.grab_holding = false;
            world.sandbox.release_grip(forward * (THROW_M / scale), scale);
        } else if !input.hold {
            self.grab_holding = false;
            world.sandbox.release_grip(Vec3::ZERO, scale);
        } else {
            world.sandbox.grip_target(eye + forward * (self.grab_distance_m / scale));
        }
    }
}
