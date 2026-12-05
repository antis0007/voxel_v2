//! Generator 294: a mission graph over the room tree.
//!
//! The critical path runs from the entry to the Core through the spanning tree.
//! Up to two critical-path corridors take a Locked Door; the corridor into the
//! Core takes a Great Door. Every lock's key waits in a cache reachable before
//! that lock, preferably off the critical path, so the player sees a door early
//! and opens it after a detour. The Great Key waits beyond the last small lock.
//! Keys are dungeon-bound: the app counts them per complex.
use engine_content::BlockId as B;

pub const VERSION: u32 = 294;
/// Small locks on one critical path.
const MAX_LOCKS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Small,
    Great,
    /// Magnetic boots for the bronze climb (generator 699).
    Boots,
}

#[derive(Clone, Debug, Default)]
pub struct Quest {
    /// Room index and the key its cache holds.
    pub keys: Vec<(usize, KeyKind)>,
    /// Tree edges that carry a door, with the door block.
    pub doors: Vec<((usize, usize), B)>,
    /// Room that holds the reading lectern.
    pub lectern: Option<usize>,
    /// Tree edge whose passage is a bronze climb (generator 699).
    pub climb: Option<(usize, usize)>,
    /// The boots wait in a crate at the foot of the climb: no room on its
    /// near side could hold them.
    pub foot_cache: bool,
    /// Loop passages closed by a Barred Door (generator 733).
    pub shortcuts: Vec<Shortcut>,
}

/// A loop passage across a lock: a door that opens from one side only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shortcut {
    pub edge: (usize, usize),
    /// Room on the side the door opens from.
    pub from: usize,
    /// Centre of the door slab, metres.
    pub at: glam::Vec3,
    /// Unit vector along the passage toward `from`.
    pub toward: glam::Vec3,
}

impl Quest {
    pub fn key_in(&self, room: usize) -> Option<KeyKind> {
        self.keys.iter().find(|(r, _)| *r == room).map(|(_, k)| *k)
    }
    pub fn door_on(&self, a: usize, b: usize) -> Option<B> {
        self.doors.iter().find(|((x, y), _)| (*x, *y) == (a.min(b), a.max(b))).map(|(_, d)| *d)
    }
    pub fn climb_on(&self, a: usize, b: usize) -> bool {
        self.climb == Some((a.min(b), a.max(b)))
    }
    pub fn small_locks(&self) -> usize {
        self.doors.iter().filter(|(_, d)| *d == B::LockedDoor).count()
    }
    pub fn great_lock(&self) -> bool {
        self.doors.iter().any(|(_, d)| *d == B::BossDoor)
    }
}

fn neighbours(i: usize, tree: &[(usize, usize)]) -> impl Iterator<Item = usize> + '_ {
    tree.iter().filter_map(move |&(a, b)| if a == i { Some(b) } else if b == i { Some(a) } else { None })
}

/// Component label of every room once `cut` edges are removed from the tree.
pub(super) fn regions(n: usize, tree: &[(usize, usize)], cut: &[(usize, usize)], entry: usize) -> Vec<usize> {
    let mut label = vec![usize::MAX; n];
    let mut next = 0;
    for start in std::iter::once(entry).chain(0..n) {
        if label[start] != usize::MAX {
            continue;
        }
        let mut stack = vec![start];
        label[start] = next;
        while let Some(i) = stack.pop() {
            for j in neighbours(i, tree) {
                let edge = (i.min(j), i.max(j));
                if label[j] == usize::MAX && !cut.contains(&edge) {
                    label[j] = next;
                    stack.push(j);
                }
            }
        }
        next += 1;
    }
    label
}

/// The room a Barred Door between `a` and `b` opens from: the one that lies
/// behind every gate (`cut` edge) on the way to the other, and at least one
/// more. Whoever stands there has already passed all the other side needs, so
/// the door skips no lock. `None` for sibling wings, where either direction
/// would trade one gate for another.
pub(super) fn opens_from(tree: &[(usize, usize)], cut: &[(usize, usize)], entry: usize, a: usize, b: usize) -> Option<usize> {
    let n = tree.iter().map(|e| e.0.max(e.1) + 1).max().unwrap_or(0).max(entry + 1);
    // Gates on the tree path from the entry to each room.
    let mut gates: Vec<Option<Vec<(usize, usize)>>> = vec![None; n];
    gates[entry] = Some(Vec::new());
    let mut stack = vec![entry];
    while let Some(i) = stack.pop() {
        let own = gates[i].clone().unwrap_or_default();
        for j in neighbours(i, tree) {
            if gates[j].is_none() {
                let edge = (i.min(j), i.max(j));
                let mut path = own.clone();
                if cut.contains(&edge) {
                    path.push(edge);
                }
                gates[j] = Some(path);
                stack.push(j);
            }
        }
    }
    let (ga, gb) = (gates.get(a)?.as_ref()?, gates.get(b)?.as_ref()?);
    let within = |x: &[(usize, usize)], y: &[(usize, usize)]| x.len() < y.len() && x.iter().all(|e| y.contains(e));
    if within(ga, gb) { Some(b) } else if within(gb, ga) { Some(a) } else { None }
}

/// Plans locks and keys. `eligible[i]` is true for rooms whose cache spot can
/// hold a key (ordinary rooms, not the entry, reveal, Core, puzzles or voids).
/// `climbs` lists passages that can become a bronze climb, as (room walked
/// from, room walked to), empty before generator 699; `boots[i]` is true for
/// rooms whose cache may hold the boots.
pub(super) fn assign(
    tree: &[(usize, usize)],
    hops: &[u32],
    entry: usize,
    objective: Option<usize>,
    eligible: &[bool],
    boots: &[bool],
    climbs: &[(usize, usize)],
    salt: f32,
    great_first: bool,
) -> Quest {
    let n = hops.len();
    let mut quest = Quest { lectern: Some(entry), ..Quest::default() };
    let Some(objective) = objective else { return quest };
    // Walk back from the objective to the entry along decreasing hops.
    let mut path = vec![objective];
    while let Some(&last) = path.last() {
        if last == entry {
            break;
        }
        let Some(prev) = neighbours(last, tree).find(|&p| hops[p].wrapping_add(1) == hops[last]) else { return quest };
        path.push(prev);
    }
    path.reverse();
    let on_path = |i: usize| path.contains(&i);
    let great_edge = (path.len() >= 2).then(|| {
        let (a, b) = (path[path.len() - 2], objective);
        (a.min(b), a.max(b))
    });
    // Generator 699: one passage past the reveal hall that is walked up a
    // whole level becomes a bronze climb, ahead of any lock. Dungeons descend,
    // so the critical path seldom rises; a side branch serves as well, and the
    // Great Key then waits beyond it. The boots lie in a room reached without
    // the climb; a lock before the climb may stand between the entry and them.
    let on_route = |e: &(usize, usize)| path.windows(2).any(|w| (w[0], w[1]) == *e);
    let edge_of = |e: &(usize, usize)| (e.0.min(e.1), e.0.max(e.1));
    let mut wanted: Vec<&(usize, usize)> =
        climbs.iter().filter(|e| hops[e.0] < hops[e.1] && Some(edge_of(e)) != great_edge).collect();
    // The entry passage last: the reveal hall should come before the climb.
    wanted.sort_by_key(|e| (hops[e.0] < 1, !on_route(e), hops[e.0], e.0, e.1));
    // The first of them with a room for the boots on its near side. Complexes
    // are small and few rooms hold a cache, so failing that the first passage
    // keeps the boots in a crate at its own foot.
    let with_room = wanted.iter().find_map(|e| {
        let label = regions(n, tree, &[edge_of(e)], entry);
        (0..n)
            .filter(|&r| label[r] == label[entry] && boots[r])
            .max_by_key(|&r| (eligible[r], !on_path(r), hops[r], r))
            .map(|room| (edge_of(e), room))
    });
    if let Some((edge, room)) = with_room {
        quest.keys.push((room, KeyKind::Boots));
        quest.climb = Some(edge);
    } else if let Some(e) = wanted.first() {
        quest.climb = Some(edge_of(e));
        quest.foot_cache = true;
    }
    // Rooms beyond the climb, which need the boots.
    let far = quest.climb.map(|edge| regions(n, tree, &[edge], entry));
    let beyond = |r: usize| far.as_ref().is_some_and(|label| label[r] != label[entry]);
    // Small-lock candidates: past the reveal hall, short of the Great Door.
    let candidates: Vec<(usize, usize)> = path
        .windows(2)
        .skip(1)
        .map(|w| (w[0].min(w[1]), w[0].max(w[1])))
        .filter(|e| Some(*e) != great_edge && quest.climb != Some(*e))
        .collect();
    let want = candidates.len().min(MAX_LOCKS);
    // Generator 735: the Great Key takes its room before any small key, so a
    // complex with a single free room still gets its boss door.
    let early_great = great_edge.filter(|_| great_first).and_then(|edge| {
        let label = regions(n, tree, &[edge], entry);
        (0..n)
            .filter(|&r| label[r] == label[entry] && eligible[r] && r != objective && quest.key_in(r).is_none())
            .max_by_key(|&r| (beyond(r), !on_path(r), hops[r], r))
    });
    if let Some(room) = early_great {
        quest.keys.push((room, KeyKind::Great));
    }
    let mut locks: Vec<(usize, usize)> = (0..want)
        .map(|k| candidates[((k as f32 + 0.5 + (salt - 0.5) * 0.4) / want as f32 * candidates.len() as f32) as usize % candidates.len()])
        .collect();
    locks.dedup();

    // Each lock's key lies in the region just before it; drop locks without one.
    let mut placed: Vec<(usize, (usize, usize))> = Vec::new();
    for (i, &lock) in locks.iter().enumerate() {
        let mut cut: Vec<(usize, usize)> = locks[i..].to_vec();
        cut.extend(great_edge);
        // A key for a lock on the near side never lies beyond the climb: the
        // boots may sit behind that lock.
        if !(beyond(lock.0) && beyond(lock.1)) {
            cut.extend(quest.climb);
        }
        let label = regions(n, tree, &cut, entry);
        let reachable = |r: usize| label[r] == label[entry];
        let taken = |r: usize| quest.keys.iter().any(|(k, _)| *k == r);
        let pick = (0..n)
            .filter(|&r| reachable(r) && eligible[r] && !taken(r))
            .max_by_key(|&r| (!on_path(r), hops[r], r));
        if let Some(room) = pick {
            quest.keys.push((room, KeyKind::Small));
            placed.push((room, lock));
        }
    }
    let locks: Vec<(usize, usize)> = placed.iter().map(|(_, l)| *l).collect();
    for &lock in &locks {
        quest.doors.push((lock, B::LockedDoor));
    }
    if great_first {
        if let (Some(edge), Some(_)) = (great_edge, early_great) {
            quest.doors.push((edge, B::BossDoor));
        }
        return quest;
    }
    // The Great Key: beyond every small lock if possible, otherwise anywhere open.
    if let Some(edge) = great_edge {
        let cut = [edge];
        let label = regions(n, tree, &cut, entry);
        let taken = |r: usize| quest.keys.iter().any(|(k, _)| *k == r);
        let behind_last = |r: usize| {
            let mut before = locks.clone();
            before.push(edge);
            regions(n, tree, &before, entry)[r] != label[entry] || locks.is_empty()
        };
        let pick = (0..n)
            .filter(|&r| label[r] == label[entry] && eligible[r] && !taken(r) && r != objective)
            .max_by_key(|&r| (beyond(r), behind_last(r), !on_path(r), hops[r], r));
        if let Some(room) = pick {
            quest.keys.push((room, KeyKind::Great));
            quest.doors.push((edge, B::BossDoor));
        }
    }
    quest
}
