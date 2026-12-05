use engine_content::BlockId;
use glam::Vec3;
use std::{hint::black_box, time::Instant};

mod before;
mod after;

struct Player { alive: bool, feet: Vec3 }
struct Session { players: Vec<Player> }
struct World { multiplayer: Option<Session> }

fn measure<T>(mut classify: impl FnMut() -> T) -> u128 {
    let start = Instant::now();
    for _ in 0..131_072 { black_box(classify()); }
    start.elapsed().as_nanos()
}

fn main() {
    let feet = Vec3::ZERO;
    let world = World { multiplayer: Some(Session { players: vec![
        Player { alive: true, feet: Vec3::new(90.0, 0.0, 0.0) },
        Player { alive: true, feet: Vec3::new(107.0, 0.0, 2.0) },
        Player { alive: false, feet: Vec3::new(26.0, 0.0, 0.0) },
    ] }) };
    let transparent = (0..=255).map(BlockId::from_u32)
        .find(|block| block.is_solid() && !block.is_opaque()).expect("a transparent solid material");
    eprintln!("Transparent footing fixture: {transparent:?}");
    let sites = [
        ("accepted", BlockId::Stone, Vec3::new(26.0, 0.0, 0.0), true),
        ("transparent", transparent, Vec3::new(26.0, 0.0, 0.0), false),
        ("near_guest", BlockId::Stone, Vec3::new(80.0, 0.0, 0.0), false),
    ];
    for (case, ground, at, expected) in sites {
        assert!(before::footing(BlockId::Air, ground));
        assert_eq!(after::footing(BlockId::Air, ground) && after::distance(&world, 1.0, feet, at), expected, "{case}");
        for turn in 0..18 {
            let a = || measure(|| before::footing(black_box(BlockId::Air), black_box(ground)));
            let b = || measure(|| after::footing(black_box(BlockId::Air), black_box(ground)) &&
                after::distance(black_box(&world), 1.0, black_box(feet), black_box(at)));
            let (old, new) = if turn % 2 == 0 { (a(), b()) } else {
                let new = b();
                (a(), new)
            };
            if turn >= 2 { println!("{case} {old} {new}"); }
        }
    }
}
