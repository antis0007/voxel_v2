use super::*;
use crate::world::factory::Kind;

/// Wild essence (resource 18) one powered Matron emergence consumes.
pub(super) const ESSENCE_COST: u32 = 64;
/// Living residents within this radius stop powered emergence.
pub(super) const POPULATION_CAP: usize = 4;
pub(super) const POPULATION_RADIUS: f32 = 16.0;
const ESSENCE: usize = 18;

/// A powered (port-linked) Matron needs one wild essence per emergence.
pub(super) fn powered_spawner(world: &World, source: &Source) -> bool {
    source.family == Family::Matron && source.receiver && world.rules.systems.enabled("automation")
}

/// Nearest enabled storage port within 2.5 m holding a full essence charge.
pub(super) fn essence_port(world: &World, p: Vec3) -> Option<IVec3> {
    let scale = world.voxel_scale.meters();
    let half = super::super::factory::step(world) as f32 * 0.5;
    world.factory.nodes.iter()
        .filter(|(_, n)| n.kind == Kind::Storage && n.enabled && n.input[ESSENCE] >= ESSENCE_COST)
        .map(|(q, _)| (*q, ((q.as_vec3() + Vec3::splat(half)) * scale).distance_squared(p)))
        .filter(|(_, d)| *d <= 2.5 * 2.5)
        .min_by(|(a, da), (b, db)| da.total_cmp(db).then(a.to_array().cmp(&b.to_array())))
        .map(|(q, _)| q)
}

pub(super) fn take_essence(world: &mut World, q: IVec3) {
    if let Some(node) = world.factory.nodes.get_mut(&q) {
        node.input[ESSENCE] -= ESSENCE_COST.min(node.input[ESSENCE]);
        world.factory.stats.used(ESSENCE, ESSENCE_COST);
    }
}

/// Fonts supply finite receiver charge without consuming player mana.
pub(super) fn supply_mana(world:&mut World,source:&mut Source,p:Vec3) {
    if !source.emitter && !source.automatic && source.beacon == Beacon::Off { return; }
    let wanted=64u32.saturating_sub(source.charge).min(4);
    if wanted==0 {return;}
    let scale=world.voxel_scale.meters();
    let half=super::super::factory::step(world) as f32*0.5;
    let font=world.factory.nodes.iter()
        .filter(|(_,n)|n.kind==Kind::Battery && n.enabled && n.mode==3 && n.energy>=4)
        .map(|(q,_)|(*q,((q.as_vec3()+Vec3::splat(half))*scale).distance_squared(p)))
        .filter(|(_,d)|*d<=6.0*6.0)
        .min_by(|(a,da),(b,db)|da.total_cmp(db).then(a.to_array().cmp(&b.to_array())))
        .map(|(q,_)|q);
    if let Some(node)=font.and_then(|q|world.factory.nodes.get_mut(&q)) {
        let amount=wanted.min(node.energy/4);
        node.energy -= amount * 4;
        node.activity = 1.0;
        world.factory.stats.power(0, amount * 4);
        source.charge += amount;
    }
}
