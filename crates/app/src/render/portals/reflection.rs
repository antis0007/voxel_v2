//! One local reflected view for the copper plane nearest the camera's aim.
//! Both eyes share the published world meshes and the ordinary light rig.
use super::{Camera, CameraUniform, ChunkCache, ChunkKey, ClipPlane, Stage, composite::Target, draw_list};
use super::super::Gpu;
use crate::world::{self, BlockId, World, WorldType};
use glam::{DVec3, Mat3, Quat, Vec3};
use std::time::Instant;

const REACH_M: f32 = 24.0;
const MAX_CAPTURE_SIDE: u32 = 768;

#[derive(Default)]
pub(super) struct PlanarReflection {
    plane: Option<ClipPlane>,
    candidate: Option<ClipPlane>,
    last_probe: Option<Instant>,
    strength: f32,
    updated: Option<Instant>,
    world: Option<(WorldType, u32, u32)>,
    target: Option<Target>,
    camera: Option<CameraUniform>,
    draws: Vec<ChunkKey>,
}

impl PlanarReflection {
    fn update(&mut self, candidate: Option<ClipPlane>) {
        let now = Instant::now();
        let elapsed = self.updated.replace(now).map_or(1.0 / 60.0,
            |last| now.duration_since(last).as_secs_f32());
        let step = (elapsed / 0.12).min(0.45);
        let same = self.plane.zip(candidate).is_some_and(|(a, b)| {
            a.normal == b.normal && (a.point - b.point).dot(a.normal).abs() < 0.001
        });
        if same {
            self.strength = (self.strength + step).min(1.0);
        } else {
            self.strength = (self.strength - step).max(0.0);
            if self.strength == 0.0 { self.plane = candidate; }
        }
    }
}

fn reflect(v: DVec3, normal: DVec3) -> DVec3 {
    v - 2.0 * v.dot(normal) * normal
}

impl Stage {
    pub(in crate::render) fn select_reflection(&mut self, world: &World, eye: DVec3,
        forward: Vec3, up: Vec3, scale: f32) {
        let identity = (world.world_type, world.seed, world.generator_version);
        if self.reflection.world != Some(identity) {
            self.reflection.plane = None;
            self.reflection.candidate = None;
            self.reflection.last_probe = None;
            self.reflection.strength = 0.0;
            self.reflection.updated = None;
            self.reflection.world = Some(identity);
        }
        if world.sample_config().is_planet() || world.world_type == WorldType::Manyfold {
            self.reflection.update(None);
            return;
        }
        let now = Instant::now();
        if self.reflection.last_probe.is_some_and(|last| now.duration_since(last).as_secs_f32() < 0.05) {
            self.reflection.update(self.reflection.candidate);
            return;
        }
        self.reflection.last_probe = Some(now);
        let right = forward.cross(up).normalize_or_zero();
        let eye_voxels = eye / f64::from(scale);
        let flat_hall = world.world_type == WorldType::Hall;
        for direction in [forward, forward + right * 0.36, forward - right * 0.36,
            forward + up * 0.28, forward - up * 0.28] {
            let Some((cell, air)) = world::raycast_loaded_block_precise(
                world, eye_voxels, direction.normalize_or_zero(), REACH_M / scale,
                |p| world.resident_block(p).or_else(|| flat_hall.then(|| world.get(p))),
            ) else { continue };
            if world.resident_block(cell).or_else(|| flat_hall.then(|| world.get(cell))) != Some(BlockId::CopperBlock) {
                continue;
            }
            let normal = (air - cell).as_dvec3();
            if normal.length_squared() != 1.0 { continue; }
            let point = (cell.as_dvec3() + DVec3::splat(0.5) + normal * 0.5) * f64::from(scale);
            if (eye - point).dot(normal) > 0.08 {
                self.reflection.candidate = Some(ClipPlane { point, normal });
                self.reflection.update(self.reflection.candidate);
                return;
            }
        }
        self.reflection.candidate = None;
        self.reflection.update(None);
    }

    pub(in crate::render) fn reflection_active(&self) -> bool { self.reflection.strength > 0.0 }

    pub(in crate::render) fn primary_reflection_plane(&self, eye: DVec3) -> [f32; 4] {
        self.reflection.plane.map_or([0.0; 4], |p| p.relative_to(eye).map(|v| v * self.reflection.strength))
    }

    pub(in crate::render) fn plan_reflection(&mut self, device: &wgpu::Device,
        cache: &ChunkCache, size: [u32; 2]) -> Vec<glam::IVec3> {
        self.reflection.camera = None;
        if !self.reflection_active() { return Vec::new(); }
        let (Some(root), Some(plane)) = (&self.root, self.reflection.plane) else {
            return Vec::new();
        };
        let eye = plane.point + reflect(root.camera.eye - plane.point, plane.normal);
        let forward = reflect(root.camera.rotation * DVec3::NEG_Z, plane.normal).as_vec3();
        let up = reflect(root.camera.rotation * DVec3::Y, plane.normal).as_vec3();
        let right = forward.cross(up).normalize();
        let rotation = Quat::from_mat3(&Mat3::from_cols(right, right.cross(forward), -forward));
        let camera = Camera {
            eye,
            rotation: rotation.normalize().as_dquat(),
            ..root.camera.clone()
        };
        // The mirror itself must stay outside the reflected scene.
        let clip = ClipPlane { point: plane.point + plane.normal * 0.012, ..plane };
        let Some(mut uniform) = self.virtual_uniform(&camera, clip) else { return Vec::new() };
        uniform.reflection_plane = (root.camera.eye - eye.as_vec3().as_dvec3()).as_vec3().extend(1.0).to_array();
        let largest = size[0].max(size[1]);
        let divisor = (largest as f32 / MAX_CAPTURE_SIDE as f32).max(2.0);
        let size = size.map(|axis| ((axis as f32 / divisor).ceil() as u32).max(1));
        if self.reflection.target.as_ref().is_none_or(|t| t.size != size) {
            self.reflection.target = Some(self.composite.target(device, size, std::mem::size_of::<CameraUniform>()));
        }
        self.reflection.draws = draw_list(cache, &camera, clip, root.scale, REACH_M * 2.0);
        self.reflection.camera = Some(uniform);
        self.reflection.draws.iter().map(|key| key.coord).collect()
    }
}

impl Gpu {
    pub(in crate::render) fn record_planar_reflection(&self, encoder: &mut wgpu::CommandEncoder, cache: &ChunkCache) {
        let reflection = &self.portals.reflection;
        let (Some(uniform), Some(target)) = (reflection.camera.as_ref(), reflection.target.as_ref()) else { return };
        if self.current_debug_view != super::super::RenderDebugView::None { return; }
        self.queue.write_buffer(&target.camera, 0, bytemuck::bytes_of(uniform));
        self.record_virtual_scene(encoder, cache, target, &reflection.draws, false);
        self.indirect.resolve_planar(&self.device, encoder, &self.camera_bind_group,
            &self.postprocess.scene, &self.depth, &target.scene);
    }
}
