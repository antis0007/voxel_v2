//! Release-build stub for river_review: inert, same signatures.
use crate::{player::Player, world::{World, WorldSampleConfig}};
use glam::IVec3;
pub fn transfer(_from: IVec3, _to: IVec3, _amount: u64) {}
pub fn camera(_player: &mut Player, _cfg: &WorldSampleConfig) -> bool { false }
pub fn observe(_world: &World) {}
