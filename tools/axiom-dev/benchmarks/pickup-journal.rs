use std::{collections::BTreeMap, hint::black_box, time::Instant};

mod before;
mod after;

type Receipts = BTreeMap<(u32, u32), u32>;
struct Ui { ctx: egui::Context }
struct Progression { lore: u32, pickup_receipts: Receipts }
struct World { progression: Progression }

fn measure(mut update: impl FnMut()) -> u128 {
    let start = Instant::now();
    for _ in 0..2048 { update(); }
    start.elapsed().as_nanos()
}

fn main() {
    for (case, count) in [("empty", 0), ("full", 128)] {
        let world = World { progression: Progression {
            lore: 7,
            pickup_receipts: (0..count).map(|index| ((0, index), 1 + index % 7)).collect(),
        }};
        let baseline = Ui { ctx: egui::Context::default() };
        let candidate = Ui { ctx: egui::Context::default() };
        before::sync(&baseline, &world);
        after::sync(&candidate, &world);
        let lore = egui::Id::new("threshold_research");
        assert_eq!(baseline.ctx.data(|d| d.get_temp::<u32>(lore)), Some(7));
        assert_eq!(candidate.ctx.data(|d| d.get_temp::<u32>(lore)), Some(7));
        let receipts = egui::Id::new("pickup_receipts");
        assert_eq!(candidate.ctx.data(|d| d.get_temp::<Receipts>(receipts)).as_ref(), Some(&world.progression.pickup_receipts));
        for turn in 0..18 {
            let a = || measure(|| before::sync(black_box(&baseline), black_box(&world)));
            let b = || measure(|| after::sync(black_box(&candidate), black_box(&world)));
            let (old, new) = if turn % 2 == 0 { (a(), b()) } else {
                let new = b();
                (a(), new)
            };
            if turn >= 2 { println!("{case} {old} {new}"); }
        }
    }
}
