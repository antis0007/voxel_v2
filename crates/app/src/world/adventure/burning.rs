//! Attached, bounded pixel tongues make active burning readable on every body.
use super::{Enemy, Model, Quat, Vec3};

pub(super) fn draw(enemy: &Enemy, m: &mut Model, time: f32) {
    if enemy.status.burn <= 0.0 || enemy.health <= 0.0 { return; }
    let up = enemy.up.normalize_or_zero();
    let up = if up.length_squared() > 0.5 { up } else { Vec3::Y };
    let frame = Quat::from_rotation_arc(Vec3::Y, up);
    let height = (enemy.center()-enemy.pos).length().clamp(0.35,1.1);
    let clock = (time*12.0).floor()/12.0;
    // Six short tongues, at most 24 glowing voxels per burning creature.
    for lane in 0..6 {
        let angle = lane as f32 * std::f32::consts::TAU/6.0;
        let phase = clock*5.0 + lane as f32*2.1;
        let steps = 3 + usize::from(phase.sin()>0.15);
        for step in 0..steps {
            let h = step as f32;
            let width = 0.12-h*0.023;
            let bend = phase.sin()*h*0.025;
            let local = Vec3::new(angle.cos()*(0.32+bend),
                height*0.35+h*0.12+(lane%2) as f32*height*0.4,
                angle.sin()*(0.32+bend));
            let colour = if step == 0 { [1.0,0.55,0.035] }
                else if step == steps-1 { [0.95,0.17,0.008] }
                else { [1.0,0.34,0.012] };
            m.glow_voxel(enemy.pos+frame*local,Vec3::new(width,0.14,width),frame,colour,0.85,0.83);
        }
    }
}
