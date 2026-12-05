//! Release-build stub for horizon_review: inert, same signatures.
use crate::{player::Player, world::{World, WorldSampleConfig}};
use glam::{IVec3, Vec3};
use std::collections::HashSet;
pub fn probe_only(_cfg: WorldSampleConfig) -> std::io::Result<()> { Ok(()) }
pub fn frame(
    _player: &mut Player,
    _world: &mut World,
    _elapsed: f32,
    _dirty_blocks: &mut HashSet<IVec3>,
    _dirty_chunks: &mut HashSet<IVec3>,
) -> Option<Vec3> { None }
