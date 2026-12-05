//! Generator 699: the bronze climb and the boots cached before it.
use super::*;
use crate::dungeon::v2::{climb, quest};
use glam::Vec3;

/// entry 0 - reveal 1 - 2 - 3 - Core 4 on the critical path, with side rooms
/// 5 off room 2 and 6 off room 3.
const TREE: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 3), (3, 4), (2, 5), (3, 6)];
const HOPS: [u32; 7] = [0, 1, 2, 3, 4, 3, 4];

fn plan(climbs: &[(usize, usize)]) -> quest::Quest {
    let eligible = [false, false, true, true, false, true, true];
    quest::assign(&TREE, &HOPS, 0, Some(4), &eligible, &eligible, climbs, 0.5, false)
}

#[test]
fn climb_takes_the_rising_passage_and_keeps_the_boots_before_it() {
    let q = plan(&[(2, 3)]);
    assert_eq!(q.climb, Some((2, 3)));
    let boots: Vec<usize> = q.keys.iter().filter(|(_, k)| *k == quest::KeyKind::Boots).map(|(r, _)| *r).collect();
    assert_eq!(boots.len(), 1, "one pair of boots: {:?}", q.keys);
    // Rooms 3, 4 and 6 lie beyond the climb.
    let near = quest::regions(7, &TREE, &[(2, 3)], 0);
    assert_eq!(near[boots[0]], near[0], "boots are reached without the climb: room {}", boots[0]);
    assert_eq!(boots[0], 5, "the side room off the path is preferred");
    assert!(q.door_on(2, 3).is_none(), "no lock stands on the climb");
    assert!(q.great_lock(), "the Great Door stays on the Core passage");
}

#[test]
fn climb_needs_a_passage_walked_upward() {
    // The same passage walked downward (room 3 is the lower end) is a drop.
    assert_eq!(plan(&[(3, 2)]).climb, None);
    // The Core passage keeps its Great Door.
    assert_eq!(plan(&[(3, 4)]).climb, None);
    // The entry passage is the last resort, behind any other passage; no room
    // comes before it, so its boots wait at its foot.
    assert_eq!(plan(&[(0, 1), (2, 3)]).climb, Some((2, 3)));
    let first = plan(&[(0, 1)]);
    assert_eq!(first.climb, Some((0, 1)));
    assert!(first.foot_cache);
    // No candidates: the plan is the generator 294 plan.
    let old = plan(&[]);
    assert_eq!(old.climb, None);
    assert!(old.keys.iter().all(|(_, k)| *k != quest::KeyKind::Boots));
    assert!(old.great_lock() && old.small_locks() >= 1);
}

#[test]
fn climb_without_a_cache_room_keeps_the_boots_at_its_foot() {
    // Only rooms beyond the climb can hold a cache.
    let roomy = [false, false, false, true, false, false, true];
    let q = quest::assign(&TREE, &HOPS, 0, Some(4), &roomy, &roomy, &[(2, 3)], 0.5, false);
    assert_eq!(q.climb, Some((2, 3)));
    assert!(q.foot_cache);
    assert!(room_of(&q, quest::KeyKind::Boots).is_empty());
}

fn room_of(q: &quest::Quest, kind: quest::KeyKind) -> Vec<usize> {
    q.keys.iter().filter(|(_, k)| *k == kind).map(|(r, _)| *r).collect()
}

#[test]
fn climb_on_a_side_branch_guards_the_great_key_without_a_deadlock() {
    // Room 5 hangs off room 2, one level up.
    let q = plan(&[(2, 5)]);
    assert_eq!(q.climb, Some((2, 5)));
    assert_eq!(room_of(&q, quest::KeyKind::Great), [5], "the Great Key waits beyond the climb");
    let boots = room_of(&q, quest::KeyKind::Boots);
    assert_eq!(boots.len(), 1);
    assert_ne!(boots[0], 5, "the boots are not beyond their own climb");
    // Walk the dungeon with what has been found so far; every key, the boots
    // and the Core must come within reach.
    let (mut small, mut boots_held, mut great) = (0usize, false, false);
    let mut opened: Vec<(usize, usize)> = Vec::new();
    let mut found: Vec<usize> = Vec::new();
    for _ in 0..8 {
        let shut: Vec<(usize, usize)> = q
            .doors
            .iter()
            .map(|(e, _)| *e)
            .filter(|e| !opened.contains(e))
            .chain(q.climb.filter(|_| !boots_held))
            .collect();
        let label = quest::regions(7, &TREE, &shut, 0);
        for &(room, kind) in &q.keys {
            if label[room] == label[0] && !found.contains(&room) {
                found.push(room);
                match kind {
                    quest::KeyKind::Small => small += 1,
                    quest::KeyKind::Great => great = true,
                    quest::KeyKind::Boots => boots_held = true,
                }
            }
        }
        for &(edge, door) in &q.doors {
            let at_door = label[edge.0] == label[0] || label[edge.1] == label[0];
            if opened.contains(&edge) || !at_door {
                continue;
            }
            if door == B::LockedDoor && small > 0 {
                small -= 1;
                opened.push(edge);
            } else if door == B::BossDoor && great {
                opened.push(edge);
            }
        }
    }
    assert_eq!(found.len(), q.keys.len(), "every key and the boots are found: {:?}", q.keys);
    assert_eq!(opened.len(), q.doors.len(), "every door opens: {:?}", q.doors);
}

/// Planned complexes at `version` and the climb passage of each that has one.
fn climbs(version: u32, n: usize) -> Vec<(std::rc::Rc<Complex>, Option<Corr>)> {
    let c = WorldSampleConfig { generator_version: version, ..cfg(77, VoxelScalePreset::OneMeter) };
    planned(&c, n)
        .into_iter()
        .map(|(_, d)| {
            let k = d.corrs.iter().find(|k| k.climb).cloned();
            (d, k)
        })
        .collect()
}

#[test]
fn climb_is_dormant_before_its_gate() {
    for (d, k) in climbs(crate::CURRENT_GENERATOR_VERSION, 40) {
        assert!(k.is_none() && d.quest.climb.is_none());
        assert!(d.quest.keys.iter().all(|(_, key)| *key != quest::KeyKind::Boots));
    }
}

#[test]
fn climb_passage_is_bronze_that_no_jump_reaches() {
    let all = climbs(climb::VERSION, 120);
    let with: Vec<_> = all.iter().filter_map(|(d, k)| k.as_ref().map(|k| (d, k))).collect();
    let steps = with.iter().filter(|(_, k)| climb::shape(k).is_some_and(|s| s.step)).count();
    eprintln!("{} of {} complexes got a climb ({steps} steps)", with.len(), all.len());
    assert!(with.len() * 2 >= all.len(), "{} of {} complexes got a climb", with.len(), all.len());
    let c = WorldSampleConfig { generator_version: climb::VERSION, ..cfg(77, VoxelScalePreset::OneMeter) };
    for (d, k) in with {
        assert_eq!(d.corrs.iter().filter(|k| k.climb).count(), 1);
        assert!(d.quest.climb.is_some());
        let boots = d.quest.keys.iter().filter(|(_, key)| *key == quest::KeyKind::Boots).count();
        assert_eq!(boots + usize::from(d.quest.foot_cache), 1, "one pair of boots, in a room or at the foot");
        assert!(d.quest.keys.iter().all(|(room, _)| d.rooms[*room].cache), "every key room holds a cache");
        let s = climb::shape(k).expect("a climb passage has a shape");
        assert!(s.crest - s.lo >= climb::MIN_RISE, "taller than a jump and a mantle");
        // The point `past` metres beyond the near face, on the centre line.
        let toward_upper = (k.fb >= k.fa) == (k.a1 >= k.a0);
        let at = |past: f32, y: f32| {
            let d = past - if s.step { 0.0 } else { climb::TOP * 0.5 };
            let along = (k.a0 + k.a1) * 0.5 + if toward_upper { d } else { -d };
            let p = if k.along_x { Vec3::new(along, y, (k.z0 + k.z1) * 0.5) } else { Vec3::new((k.x0 + k.x1) * 0.5, y, along) };
            assert!((k.past_cliff(p.x, p.z).unwrap() - past).abs() < 1e-3);
            p
        };
        let sample = |m: Vec3| d.sample(&c, m, 200);
        let solid = |m: Vec3| sample(m).map(|b| b.is_solid());
        if d.quest.foot_cache {
            // The crate stands 0.7 m in from the shaft's end, against the +across wall.
            let half = if k.along_x { (k.z1 - k.z0) * 0.5 } else { (k.x1 - k.x0) * 0.5 };
            let side = if k.along_x { Vec3::Z } else { Vec3::X } * (half - 0.5);
            let crate_at = at(0.7 - climb::SHAFT, s.lo + 0.7) + side;
            assert_eq!(sample(crate_at), Some(B::SalvageCrate), "crate at the foot");
            assert_eq!(sample(crate_at - Vec3::Y * 0.45), Some(B::Cobblestone), "on its plinth");
            assert!(climb::at_foot_cache(k, crate_at));
            assert!(!climb::at_foot_cache(k, at(-climb::SHAFT - 3.0, s.lo + 0.7)));
        }
        let on_bronze = s.bronze * 0.5;
        for y in [s.lo + 0.5, (s.lo + s.crest) * 0.5, s.crest - 0.5] {
            assert_eq!(sample(at(on_bronze, y)), Some(B::BronzeBlock), "bronze at y {y}");
            assert_eq!(sample(at(-1.0, y)), Some(B::Air), "near shaft at y {y}");
        }
        assert_eq!(sample(at(-1.0, s.crest + 1.0)), Some(B::Air), "the shaft reaches crest height");
        assert_eq!(sample(at(on_bronze, s.crest + 1.0)), Some(B::Air), "headroom on the crest");
        assert_eq!(solid(at(-1.0, s.lo - 0.5)), Some(true), "floor under the shaft");
        assert_eq!(solid(at(-1.0, s.roof + 0.5)), Some(true), "the shaft is roofed");
        if s.step {
            assert_eq!(k.floor_at(at(-1.0, 0.0).x, at(-1.0, 0.0).z), s.lo, "level floor up to the face");
            assert_eq!(k.floor_at(at(0.5, 0.0).x, at(0.5, 0.0).z), s.crest, "upper floor from the face on");
        } else {
            assert!((k.a1 - k.a0).abs() >= climb::MIN_FLAT_LEG);
            for y in [s.lo + 0.5, s.crest + 1.0] {
                assert_eq!(sample(at(s.bronze + 1.0, y)), Some(B::Air), "far shaft at y {y}");
            }
            assert_eq!(sample(at(s.end + 0.5, s.lo + 0.5)), Some(B::Air), "the passage goes on past the barrier");
            assert_eq!(sample(at(-climb::SHAFT - 0.5, s.lo + 0.5)), Some(B::Air), "and leads up to it");
        }
    }
}
