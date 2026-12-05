use engine_content::BlockId as B;
use glam::IVec3;
use std::{hint::black_box, time::Instant};

mod before;
mod after;

const POSITIONS: [IVec3; 7] = [
    IVec3::ZERO, IVec3::X, IVec3::Y, IVec3::Z, IVec3::NEG_X, IVec3::NEG_Y, IVec3::NEG_Z,
];

fn measure(mut contact: impl FnMut() -> Option<IVec3>) -> u128 {
    let start = Instant::now();
    for _ in 0..131_072 { black_box(contact()); }
    start.elapsed().as_nanos()
}

fn main() {
    for (case, neighbour) in [("dry", B::Stone), ("contact", B::Water)] {
        let mut blocks = [(B::Stone, 1.0); 6];
        blocks[3] = (neighbour, 1.0);
        let expected = (neighbour == B::Water).then_some(IVec3::NEG_X);
        assert_eq!(before::contact(&POSITIONS, &blocks, B::Lava), expected);
        assert_eq!(after::contact(&POSITIONS, &blocks, B::Lava), expected);
        for turn in 0..18 {
            let a = || measure(|| before::contact(black_box(&POSITIONS), black_box(&blocks), black_box(B::Lava)));
            let b = || measure(|| after::contact(black_box(&POSITIONS), black_box(&blocks), black_box(B::Lava)));
            let (old, new) = if turn % 2 == 0 { (a(), b()) } else {
                let new = b();
                (a(), new)
            };
            if turn >= 2 { println!("{case} {old} {new}"); }
        }
    }
}
