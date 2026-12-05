//! Survey site geography and probe immutable terrain away from the simulation thread.
use crate::world::{World, WorldSnapshot, chunk_coord_from_world_block, collision::collides_with};
use engine_worldgen::{WorldSampleConfig, sites};
use glam::{IVec3, Vec3};
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}, mpsc};

const MAX_DRIFT_M: f32 = 24.0;

#[derive(Clone, Copy)]
struct Origin {
    cfg: WorldSampleConfig,
    feet: Vec3,
}

impl Origin {
    fn current(self, cfg: WorldSampleConfig, feet: Vec3) -> bool {
        self.cfg == cfg && self.feet.distance_squared(feet) <= MAX_DRIFT_M * MAX_DRIFT_M
    }
}

pub(super) struct Candidate {
    pub site: IVec3,
    pub placement: Option<Placement>,
    pub kind: u32,
}

pub(super) struct Result {
    pub snapshot: WorldSnapshot,
    pub candidates: Vec<Candidate>,
}

pub(super) struct Placement {
    pos: Vec3,
    support: Option<Vec3>,
    chunks: crate::fast_hash::FastSet<IVec3>,
}

impl Placement {
    pub(super) fn current(self, world: &World, snapshot: &WorldSnapshot) -> Option<Vec3> {
        let Some(support) = self.support else { return Some(self.pos); };
        if self.chunks.iter().any(|&chunk| !super::super::encounter_placement::unchanged(world, snapshot, chunk))
            || !match (&world.ca_view, &snapshot.ca_view) {
                (None, None) => true,
                (Some(now), Some(then)) => Arc::ptr_eq(now, then),
                _ => false,
            }
        {
            return None;
        }
        let scale = snapshot.cfg.voxel_meters();
        let (min, max) = super::body_bounds(self.pos, 0, scale);
        let low = min.floor().as_ivec3();
        let high = (max - Vec3::splat(0.001)).floor().as_ivec3();
        if world.ca_reservations.iter().any(|p| p.cmpge(low).all() && p.cmple(high).all()) {
            return None;
        }
        let support_cell = support.floor().as_ivec3();
        super::factory::conduit_bounds(world, support_cell)
            .is_none_or(|bounds| bounds.iter().any(|&(a, b)| support.cmpge(a).all() && support.cmple(b).all()))
            .then_some(self.pos)
    }
}

struct Pending {
    origin: Origin,
    reply: Mutex<mpsc::Receiver<Result>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Pending {
    fn drop(&mut self) { self.cancelled.store(true, Ordering::Relaxed); }
}

struct Job {
    origin: Origin,
    snapshot: WorldSnapshot,
    reply: mpsc::SyncSender<Result>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub(crate) struct Discovery {
    pending: Option<Pending>,
    published: Option<Origin>,
}

fn lane() -> Option<&'static mpsc::SyncSender<Job>> {
    static LANE: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
    LANE.get_or_init(|| {
        // One running survey and at most two queued requests across all players.
        let (send, receive) = mpsc::sync_channel::<Job>(2);
        match std::thread::Builder::new().name("relic-discovery".into()).spawn(move || {
            while let Ok(job) = receive.recv() {
                if job.cancelled.load(Ordering::Relaxed) { continue; }
                let mut trace = crate::gameplay_trace::Trace::new();
                let encounters = sites::encounters(&job.origin.cfg, job.origin.feet);
                if job.cancelled.load(Ordering::Relaxed) { continue; }
                let mut read = job.snapshot.voxel_reader();
                let candidates = encounters.into_iter()
                    .take_while(|_| !job.cancelled.load(Ordering::Relaxed))
                    .map(|(site, centre, _)| Candidate {
                        site, placement: place(job.origin.cfg, centre, &mut read),
                        kind: sites::reward_kind(&job.origin.cfg, site),
                    }).collect();
                trace.mark("reliquary-site-worker");
                drop(read);
                let _ = job.reply.try_send(Result { snapshot: job.snapshot, candidates });
            }
        }) {
            Ok(_) => Some(send),
            Err(error) => {
                eprintln!("[reliquary] discovery worker unavailable: {error}");
                None
            }
        }
    }).as_ref()
}

fn place(
    cfg: WorldSampleConfig, centre: Vec3, read: &mut impl FnMut(IVec3) -> crate::world::BlockId,
) -> Option<Placement> {
    // The stand sits in the shell's hollow and follows its local surface.
    if cfg.world_type == crate::world::WorldType::Manyfold
        && let Some(pos) = engine_worldgen::manyfold::shell_curve(cfg.generator_version)
            .map(|curve| curve.floor_point(centre, 0.04))
            .filter(|&pos| super::finite_position(pos))
    {
        return Some(Placement { pos, support: None, chunks: Default::default() });
    }
    let mut chunks = crate::fast_hash::FastSet::default();
    let scale = cfg.voxel_meters();
    let pos = super::find_placement(centre, |pos| {
        let support = ((pos - Vec3::Y * 0.18) / scale).floor().as_ivec3();
        let mut get = |p| {
            chunks.insert(chunk_coord_from_world_block(p));
            read(p)
        };
        // Include the support dependency even if the world floor answers it.
        let block = get(support);
        if support.y > cfg.min_world_y() && !block.is_solid() { return false; }
        let (min, max) = super::body_bounds(pos, 0, scale);
        !collides_with(cfg, min, max, IVec3::ZERO, get, None)
    })?;
    Some(Placement { pos, support: Some((pos - Vec3::Y * 0.18) / scale), chunks })
}

impl Discovery {
    /// Drop old geography before interaction after a teleport or world change.
    pub(super) fn invalidate(&mut self, cfg: WorldSampleConfig, feet: Vec3) -> bool {
        if self.pending.as_ref().is_some_and(|p| !p.origin.current(cfg, feet)) {
            self.pending = None;
        }
        if self.published.is_some_and(|origin| !origin.current(cfg, feet)) {
            self.published = None;
            return true;
        }
        false
    }

    pub(super) fn request(&mut self, world: &mut World, feet: Vec3) {
        if self.pending.is_some() || !feet.is_finite() { return; }
        let Some(lane) = lane() else { return; };
        let (reply, receive) = mpsc::sync_channel(1);
        let snapshot = world.snapshot();
        let origin = Origin { cfg: snapshot.cfg, feet };
        let cancelled = Arc::new(AtomicBool::new(false));
        if lane.try_send(Job { origin, snapshot, reply, cancelled: Arc::clone(&cancelled) }).is_ok() {
            self.pending = Some(Pending { origin, reply: Mutex::new(receive), cancelled });
        }
    }

    /// Called each tick; never waits for the worker and publishes each reply once.
    pub(super) fn take(&mut self, cfg: WorldSampleConfig, feet: Vec3) -> Option<Result> {
        let pending = self.pending.as_mut()?;
        let reply = pending.reply.get_mut().unwrap_or_else(|error| error.into_inner()).try_recv();
        match reply {
            Ok(candidates) => {
                let origin = pending.origin;
                self.pending = None;
                if !origin.current(cfg, feet) { return None; }
                self.published = Some(origin);
                Some(candidates)
            }
            Err(mpsc::TryRecvError::Disconnected) => { self.pending = None; None }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}
