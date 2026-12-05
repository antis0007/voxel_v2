//! Per-kind behaviour registry: call sites ask the registry instead of matching on kind.
use super::{engine, hart, matron, tollkeeper, Enemy};
use glam::Vec3;

pub(super) trait BossBehaviour: Sync {
    fn kind(&self) -> u32;
    /// Runs on the raw hit, before the exposed multiplier.
    fn on_hurt(&self, _e: &mut Enemy, _amount: f32) {}
    /// Runs after the exposed multiplier.
    fn on_pressure(&self, _e: &mut Enemy, _amount: f32) {}
    fn damage_taken(&self, _e: &Enemy) -> f32 { 1.0 }
    fn guarded(&self, _e: &Enemy, _dir: Vec3) -> bool { false }
    /// Custom projectile hit shape; None keeps the default sphere test.
    fn projectile_hit(&self, _e: &Enemy, _pos: Vec3, _pad: f32) -> Option<bool> { None }
    /// First death of a site boss: hand held stock/hardware back to the world.
    fn on_slain(&self, _e: &mut Enemy, _world: &mut super::World) {}
    /// Living boss left the loaded area: stash its state for the next visit.
    fn on_far(&self, _e: &Enemy, _stash: &mut FarStash) {}
    /// After the first death is recorded: drop or replace the stashed state.
    fn on_record(&self, _e: &Enemy, _stash: &mut FarStash) {}
    /// Collision (height, half width); None keeps the default lookup.
    fn body_size(&self) -> Option<(f32, f32)> { None }
}

pub(super) struct FarStash<'a> {
    pub engines: &'a mut std::collections::HashMap<glam::IVec3, engine::Saved>,
    pub tollkeepers: &'a mut std::collections::HashMap<glam::IVec3, tollkeeper::Saved>,
}

struct Hart;
struct Tollkeeper;
struct Engine;
struct Matron;

impl BossBehaviour for Hart {
    fn kind(&self) -> u32 { 8 }
    fn damage_taken(&self, e: &Enemy) -> f32 { hart::damage_taken(e) }
    fn projectile_hit(&self, e: &Enemy, pos: Vec3, pad: f32) -> Option<bool> { Some(hart::hit(e, pos, pad)) }
}
impl BossBehaviour for Tollkeeper {
    fn kind(&self) -> u32 { tollkeeper::KIND }
    fn on_pressure(&self, e: &mut Enemy, amount: f32) { tollkeeper::pressure(e, amount); }
    fn on_far(&self, e: &Enemy, s: &mut FarStash) { s.tollkeepers.insert(e.site, tollkeeper::snapshot(e)); }
    fn guarded(&self, e: &Enemy, dir: Vec3) -> bool { tollkeeper::guarded(e, dir) }
    fn on_record(&self, e: &Enemy, s: &mut FarStash) { s.tollkeepers.remove(&e.site); }
    fn on_slain(&self, e: &mut Enemy, world: &mut super::World) { tollkeeper::release_stock(e, world); }
}
impl BossBehaviour for Engine {
    fn kind(&self) -> u32 { engine::KIND }
    fn guarded(&self, e: &Enemy, dir: Vec3) -> bool { engine::guarded(e, dir) }
    fn body_size(&self) -> Option<(f32, f32)> { Some((1.9, 0.95)) }
    fn on_record(&self, e: &Enemy, s: &mut FarStash) {
        s.engines.remove(&e.site);
        if !e.engine.cargo.is_empty() { s.engines.insert(e.site, engine::snapshot(e)); }
    }
    fn on_far(&self, e: &Enemy, s: &mut FarStash) { s.engines.insert(e.site, engine::snapshot(e)); }
    fn on_slain(&self, e: &mut Enemy, world: &mut super::World) {
        engine::release_hardware(e);
        engine::release_cargo(e, world);
    }
    fn projectile_hit(&self, e: &Enemy, pos: Vec3, pad: f32) -> Option<bool> { Some(engine::hit(e, pos, pad)) }
}
impl BossBehaviour for Matron {
    fn kind(&self) -> u32 { matron::KIND }
    fn on_hurt(&self, e: &mut Enemy, amount: f32) { matron::hurt(e, amount); }
    fn body_size(&self) -> Option<(f32, f32)> { Some((2.5, 1.1)) }
}

static REGISTRY: [&dyn BossBehaviour; 4] = [&Hart, &Tollkeeper, &Engine, &Matron];

pub(super) fn behaviour(kind: u32) -> Option<&'static dyn BossBehaviour> {
    REGISTRY.iter().copied().find(|b| b.kind() == kind)
}
