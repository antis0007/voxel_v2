//! Bounded local schooling for visual populations, not authoritative ecology.
//! Fixed 20 Hz updates, read-old/write-new neighbors and render interpolation.
use glam::{IVec3, Vec3};
use std::{cell::RefCell, collections::HashMap};

const STEP:f32=0.05;
const COUNT:usize=6;
#[derive(Clone,Copy,Default)]
pub(super) struct Fish {pub pos:Vec3,pub velocity:Vec3,pub phase:f32,pub bank:f32}
struct School {old:[Fish;COUNT],fish:[Fish;COUNT],time:f32,seen:f32}
#[derive(Default)]
struct Cache {seed:u32,time:f32,threat:Vec3,schools:HashMap<IVec3,School>}
thread_local! {static CACHE:RefCell<Cache>=RefCell::new(Cache::default());}

pub(super) fn begin(seed:u32,time:f32,home:IVec3,threat:Vec3) {
    CACHE.with_borrow_mut(|cache| {
        cache.threat=threat;
        if cache.seed!=seed || time<cache.time {cache.schools.clear();}
        cache.seed=seed;cache.time=time;
        // At most the 27 currently addressed spatial cells; never grow with travel.
        cache.schools.retain(|cell,_| (*cell-home).abs().max_element()<=1);
    });
}

pub(super) fn sample(cell:IVec3,anchor:Vec3,key:f32,time:f32,count:usize,
    wet:impl Fn(Vec3)->bool)->[Fish;COUNT] {
    CACHE.with_borrow_mut(|cache| {
        let threat=cache.threat;
        let school=cache.schools.entry(cell).or_insert_with(|| {
            let fish=std::array::from_fn(|i| {
                let angle=key*6.28+i as f32*0.7;
                let spawn=anchor+Vec3::new(angle.cos(),(i as f32-2.5)*0.12,angle.sin())*0.8;
                Fish{pos:if wet(spawn) {spawn} else {anchor},
                    velocity:Vec3::new(-angle.sin(),0.0,angle.cos())*0.65,
                    phase:i as f32*1.8,bank:0.0}
            });
            School{old:fish,fish,time,seen:time}
        });
        // No unbounded catch-up after pause/return. This cache never owns saves.
        if time-school.seen>0.5 {school.time=time;school.old=school.fish;}
        school.seen=time;
        for _ in 0..4 {
            if time-school.time<STEP {break;}
            school.old=school.fish;
            for i in 0..count {
                let f=school.old[i];
                let heading=f.velocity.normalize_or_zero();
                let mut separation=Vec3::ZERO;let mut alignment=Vec3::ZERO;
                let mut centre=Vec3::ZERO;let mut weight=0.0;
                for j in 0..count {
                    if i==j {continue;}
                    let other=school.old[j];let delta=other.pos-f.pos;let d2=delta.length_squared();
                    if d2<0.65*0.65 {separation-=delta/d2.max(0.025);}
                    if d2>9.0 || delta.dot(heading)< -0.35*d2.sqrt() {continue;}
                    // Modest speed-biased attention; no permanently designated leader.
                    let w=(other.velocity.length()/0.9).clamp(0.6,1.4);
                    alignment+=other.velocity*w;centre+=other.pos*w;weight+=w;
                }
                let wander=Vec3::new((school.time*0.37+key*19.0).cos(),
                    (school.time*0.23+key*9.0).sin()*0.22,(school.time*0.37+key*19.0).sin());
                let mut force=(anchor-f.pos)*0.48+wander*0.45+separation*0.65;
                if weight>0.0 {force+=(alignment/weight-f.velocity)*0.65+(centre/weight-f.pos)*0.28;}
                // Flee the viewer/player: push away within 4 m, stronger when closer.
                let away=f.pos-threat;let ad=away.length();
                if ad<4.0 {force+=away.normalize_or_zero()*(4.0-ad)*2.0;}
                let ahead=f.pos+heading*0.85;
                if !wet(ahead) {
                    let lateral=heading.cross(Vec3::Y).normalize_or_zero();
                    let turn=if wet(f.pos+lateral*0.65) {lateral} else {-lateral};
                    force+=turn*3.0-heading*2.0;
                }
                // Scatter burst: fish within 1.5 m dart away faster than cruising speed.
                let burst=if ad<1.5 {1.0+(1.5-ad)} else {1.0};
                let velocity=(f.velocity+force.clamp_length_max(2.4*burst)*STEP).clamp_length_max((1.15+key*0.25)*burst);
                let next=f.pos+velocity*STEP;
                let dir=velocity.normalize_or_zero();
                let mut updated=f;
                // Resident wet support only; no terrain generation or fluid writes.
                if wet(next) && wet(next+dir*0.48) && wet(next-dir*0.56) {
                    updated.pos=next;updated.velocity=velocity;
                } else {updated.velocity=f.velocity*0.65;}
                updated.phase+=(1.8+updated.velocity.length()*6.0)*STEP;
                let turn=heading.cross(dir).y/STEP;
                updated.bank+=(turn.mul_add(-0.12,0.0).clamp(-0.28,0.28)-f.bank)*0.18;
                school.fish[i]=updated;
            }
            school.time+=STEP;
        }
        if time-school.time>=STEP {
            school.time=time;
            school.old=school.fish;
        }
        let alpha=((time-school.time)/STEP).clamp(0.0,1.0);
        std::array::from_fn(|i| Fish {
            pos:school.old[i].pos.lerp(school.fish[i].pos,alpha),
            velocity:school.old[i].velocity.lerp(school.fish[i].velocity,alpha),
            phase:school.old[i].phase+(school.fish[i].phase-school.old[i].phase)*alpha,
            bank:school.old[i].bank+(school.fish[i].bank-school.old[i].bank)*alpha,
        })
    })
}
