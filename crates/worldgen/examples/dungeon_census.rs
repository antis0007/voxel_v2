//! Structure census of planned dungeon complexes over a run of seeds: rooms,
//! locks, item gates, loop passages and how each loop ends (open, sealed, or a
//! one-way Barred Door). Compares two generator versions side by side; the
//! defaults are the release before the dungeon spine (735) and the current one.
//! `cargo run -p engine_worldgen --example dungeon_census -- [seeds before after]`
use engine_content::BlockId as B;
use engine_worldgen::dungeon::v2;

#[derive(Default)]
struct Tally {
    complexes: u32,
    rooms: u32,
    caches: u32,
    small_locks: u32,
    great_doors: u32,
    climbs: u32,
    sealed_loops: u32,
    barred_doors: u32,
    /// Complexes with at least one lock or climb.
    gated: u32,
    /// Gated complexes with at least one Barred Door.
    with_shortcut: u32,
    /// Complexes with no small lock at all.
    no_lock: u32,
}

fn census(seeds: u32, version: u32) -> Tally {
    let mut t = Tally::default();
    for seed in 0..seeds {
        let c = v2::generate(seed.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995, 0.0, 0.0, 120.0, version);
        t.complexes += 1;
        t.rooms += c.rooms.len() as u32;
        t.caches += c.rooms.iter().filter(|r| r.cache).count() as u32;
        t.small_locks += c.quest.small_locks() as u32;
        t.great_doors += u32::from(c.quest.great_lock());
        t.climbs += u32::from(c.quest.climb.is_some());
        t.sealed_loops += c.corrs.iter().filter(|k| k.plug == Some(B::TombStone)).count() as u32;
        t.barred_doors += c.quest.shortcuts.len() as u32;
        t.no_lock += u32::from(c.quest.small_locks() == 0);
        if c.quest.small_locks() > 0 || c.quest.climb.is_some() {
            t.gated += 1;
            t.with_shortcut += u32::from(!c.quest.shortcuts.is_empty());
        }
    }
    t
}

fn main() {
    let arg = |i: usize, d: u32| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let (seeds, before, after) = (arg(1, 2000), arg(2, engine_voxel::PLANET_RELIEF_GENERATOR), arg(3, engine_voxel::CURRENT_GENERATOR_VERSION));
    println!("{seeds} seeds");
    for version in [before, after] {
        let t = census(seeds, version);
        let per = |x: u32| x as f32 / t.complexes.max(1) as f32;
        println!(
            "gen {version}: rooms {:.1}  caches {:.2}  small locks {:.2}  great doors {:.2}  climbs {:.2}  sealed loops {:.2}  barred doors {:.2}  gated {:.0}%  gated with shortcut {:.0}%",
            per(t.rooms), per(t.caches), per(t.small_locks), per(t.great_doors), per(t.climbs), per(t.sealed_loops), per(t.barred_doors),
            100.0 * per(t.gated), 100.0 * t.with_shortcut as f32 / t.gated.max(1) as f32,
        );
        println!("         no small lock {:.0}%", 100.0 * per(t.no_lock));
    }
}
