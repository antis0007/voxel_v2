//! Disposable native weapon review; only equipment and target placement are staged.
//! Swing timing, hit detection, damage and reactions run through ordinary input.
use super::*;
use crate::world::inventory::{Item, ItemStack};
use std::sync::Mutex;

static CLOCK: Mutex<(Option<f32>, u32, u32)> = Mutex::new((None, 0, u32::MAX));
pub(super) fn enabled() -> bool {
    scenario() == "blades" && crate::parse_benchmark_config().enabled
}
fn tier() -> u8 {
    std::env::var("VOXEL_REVIEW_WEAPON_TIER").ok().and_then(|s|s.parse().ok())
        .filter(|v| (6..=8).contains(v)).unwrap_or(6)
}
pub(super) fn install(world: &mut World, player: &mut Player) {
    let mut edits = Vec::new();
    for x in -8..=8 { for z in -8..=8 { for y in 79..=85 {
        edits.push((IVec3::new(x,y,z), if y == 79 { BlockId::StoneBricks } else { BlockId::Air }));
    } } }
    world.set_many(&edits);
    world.adventure.enemies.clear();
    world.rules.mode = crate::world::rules::GameMode::Survival;
    world.adventure.begin_journey();
    let weapon = tier();
    world.inventory.hotbar[0] = Some(ItemStack::new(Item::Weapon(weapon),1));
    world.sync_from_inventory();
    world.adventure.select_weapon(u32::from(weapon));
    world.adventure.hand_slot = 0;
    world.adventure.wand = 0;
    // A shieldless warden is held in place, but retains its normal health.
    let mut enemy = Enemy::new(IVec3::new(0,80,0),0,5,Vec3::new(0.0,80.02,0.0),0);
    enemy.guard = false;
    enemy.affixes = super::super::status::Affixes::default();
    if std::env::var("VOXEL_REVIEW_BLADE_TARGET").as_deref() == Ok("immune") {
        enemy.affixes = enemy.affixes.with(super::super::status::Affix::Fiery);
    }
    enemy.health = enemy.max_health();
    enemy.aware = 1.0;
    enemy.visible = true;
    world.adventure.enemies.push(enemy);
    camera(player,world.voxel_scale.meters());
    println!("[blade-review] staged weapon={} target=warden stationary=true normal_health=true; real input/hits/status",weapon);
}
pub(super) fn camera(player: &mut Player, scale: f32) -> bool {
    player.pos = Vec3::new(0.0,80.02,2.1)/scale;
    player.yaw = 0.0; player.pitch = -0.12; player.flying = false;
    true
}
pub(super) fn input(world: &World, player: &mut Player, input: &mut crate::player::Input) {
    input.forward=false; input.back=false; input.left=false; input.right=false;
    input.cast_spell=false; input.break_block=false; input.break_pressed=false;
    let Some(e)=world.adventure.enemies.first() else{return;};
    let direction=(e.center()-player.eye(world.voxel_scale)*world.voxel_scale.meters()).normalize_or_zero();
    player.yaw=direction.x.atan2(-direction.z); player.pitch=direction.y.asin();
    let Ok(state)=CLOCK.lock() else{return;};
    if let Some(start)=state.0 {
        let t=world.adventure.time-start;
        input.break_block=(2.0..2.08).contains(&t)||(3.5..3.58).contains(&t);
        input.break_pressed=input.break_block;
    }
}
pub(super) fn after(world: &mut World, _player: &mut Player) {
    let a=&mut world.adventure;
    let Ok(mut state)=CLOCK.lock() else{return;};
    if ARMED.load(Ordering::Relaxed) && state.0.is_none(){state.0=Some(a.time);}
    for e in &mut a.enemies {
        e.pos=e.home; e.velocity=Vec3::ZERO; e.knock=Vec3::ZERO;
        e.cooldown=999.0; e.tell=0.0; e.charge=0.0; e.aware=1.0; e.visible=true;
        if a.melee_landed == 0 && std::env::var("VOXEL_REVIEW_BLADE_TARGET").as_deref()==Ok("wet") {
            e.status.wet=8.0;
        }
        let tick=(a.time*4.0) as u32;
        if let Some(t0)=state.0.filter(|_| state.1!=a.melee_landed || state.2!=tick) {
            println!("[blade-live] t={:.2} weapon={} landed={} hp={:.2} burn={:.3} wet={:.3} shock={:.3} poison={:.3} stacks={} stagger={:.3}",
                a.time-t0,a.weapon,a.melee_landed,e.health,e.status.burn,e.status.wet,e.status.shock,e.status.poison,e.status.stacks,e.stagger);
            state.1=a.melee_landed;state.2=tick;
        }
    }
}
