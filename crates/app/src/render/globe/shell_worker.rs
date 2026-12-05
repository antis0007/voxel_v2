//! Cooperative cloud raster worker; slices yield to the renderer and observe cancellation.
use super::shell::{Light, ShellConfig, anchorage_sites, night_lights_from, shell_texel};
use super::shell_sim::{ShellField, ShellWeather};
use crate::world::WeatherClock;
use engine_core::work::{WorkCursor, WorkSlice};
use engine_gpu::image::{RgbaMip, rgba_mips};
use glam::{DVec3, IVec2};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}, mpsc::{Receiver, Sender, channel}};
use std::time::{Duration, Instant};

pub struct ShellBake {
    pub face: u8,
    pub resolution: u32,
    pub coverage: Vec<u8>,
    pub mips: Vec<RgbaMip>,
    pub drift_m: [f32; 2],
    pub model_time: f32,
}

enum Job {
    Face(ShellConfig, f32, u8),
    Lights { seed: u32, clusters: Vec<(DVec3, u32)>, eye_body: DVec3 },
}
enum Done { Face(ShellBake), Lights(Vec<Light>) }

struct FaceWork {
    cfg: ShellConfig,
    clock: WeatherClock,
    face: u8,
    cursor: WorkCursor,
    coverage: Vec<u8>,
    texels: Vec<[u8; 4]>,
    column_opacity: f32,
    weather: Option<Arc<ShellField>>,
    field_selected: bool,
    hint: usize,
}
impl FaceWork {
    fn new(cfg: ShellConfig, time: f32, face: u8, planet: Option<engine_voxel::WorldSampleConfig>) -> Self {
        let count = (cfg.resolution * cfg.resolution) as usize;
        let clock = WeatherClock::new(&cfg.controls, time, cfg.days);
        let clock = planet.map_or(clock, |cfg| clock.with_planet(cfg));
        Self { cfg, clock, face,
            cursor: WorkCursor::new(count), coverage: Vec::with_capacity(count),
            texels: Vec::with_capacity(count), column_opacity: super::shell::column_opacity(&cfg.controls),
            weather: None, field_selected: false, hint: 0 }
    }
    fn advance(&mut self, stop: &AtomicBool) -> bool {
        let slice = WorkSlice::new(Duration::from_millis(1));
        loop {
            for index in self.cursor.take(32) {
                let x = index as u32 % self.cfg.resolution;
                let y = index as u32 / self.cfg.resolution;
                let value = match &self.weather {
                    Some(field) => super::shell::shell_weather_texel(&self.cfg,self.clock,
                        self.face,x,y,field,&mut self.hint),
                    None => shell_texel(&self.cfg,self.clock,self.face,x,y),
                };
                self.coverage.push(value);
                let dir = super::chart::to_body(DVec3::new(
                    f64::from(self.face) * super::chart::PITCH_M + super::shell::texel_chart_m(x, self.cfg.resolution),
                    0.0, super::shell::texel_chart_m(y, self.cfg.resolution))).normalize();
                let mut rgba = [0, 128, 128, 128];
                let mut opacity = self.column_opacity;
                if let Some(field) = &self.weather {
                    rgba[1..].copy_from_slice(&field.flow_at(dir));
                    if self.clock.planet.is_some() && opacity > 0.0 && value > 0 {
                        // Add optical depth where simulated convection is
                        // strong. Clear eyes and gaps retain their low coverage.
                        let storm = field.storm_share_at(dir);
                        opacity = 1.0 - (1.0 - opacity) * (-3.0 * storm * storm).exp();
                    }
                }
                rgba[0] = (f32::from(value) * opacity).round() as u8;
                self.texels.push(rgba);
            }
            if self.cursor.complete() { return true; }
            if stop.load(Ordering::Acquire) || slice.exhausted() { return false; }
        }
    }
    fn finish(self) -> ShellBake {
        let model_time = self.weather.as_ref().map_or(0.0, |field| field.time() as f32);
        ShellBake { face: self.face, resolution: self.cfg.resolution,
            // Filter opacity rather than thresholding an averaged density: distant
            // clouds retain their fractional coverage instead of disappearing.
            mips: rgba_mips(self.cfg.resolution, self.texels.into_iter().flatten().collect()),
            model_time,
            coverage: self.coverage, drift_m: self.clock.drift_m.to_array() }
    }
}
enum Pending { Face(FaceWork), Lights(Job) }
fn enqueue(queue: &mut VecDeque<Pending>, job: Job, planet: Option<engine_voxel::WorldSampleConfig>) {
    match job {
        Job::Face(cfg, time, face) => {
            queue.retain(|p| !matches!(p, Pending::Face(work) if work.face == face));
            queue.push_back(Pending::Face(FaceWork::new(cfg, time, face, planet)));
        }
        job @ Job::Lights { .. } => {
            queue.retain(|p| !matches!(p, Pending::Lights(_)));
            queue.push_back(Pending::Lights(job));
        }
    }
}

pub struct ShellWorker {
    requests: Sender<Job>,
    results: Receiver<Done>,
    alive: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    bake_nanos: Arc<AtomicU64>,
    /// Set when turns run on the shared job pool (`VOXEL_JOB_POOL=1`).
    pooled: Option<Arc<Pooled>>,
}

/// Everything one bake turn needs; owned by the worker thread or, on the
/// shared job pool, by `Pooled`.
struct Turns {
    requests: Receiver<Job>,
    results: Sender<Done>,
    planet: Option<engine_voxel::WorldSampleConfig>,
    cancelled: Arc<AtomicBool>,
    nanos: Arc<AtomicU64>,
    sites: Option<(u32, Vec<(DVec3, IVec2)>)>,
    weather: Option<ShellWeather>,
    pending: VecDeque<Pending>,
}

impl Turns {
    /// Takes queued requests and runs one slice. False once results have no reader.
    fn run_one(&mut self) -> bool {
        let planet = self.planet;
        for job in self.requests.try_iter() { enqueue(&mut self.pending, job, planet); }
        let start = Instant::now();
        let done = match self.pending.pop_front() {
            Some(Pending::Face(mut work)) => {
                if self.weather.as_ref().is_none_or(|w| w.seed != work.cfg.weather_seed) {
                    self.weather = ShellWeather::new(work.cfg.weather_seed, planet);
                }
                let field = self.weather.as_mut().and_then(|w| w.prepare(work.cfg.days));
                if !work.field_selected {
                    // Show planetary fronts during spin-up, with one
                    // density field for the entire face bake.
                    work.weather = field.or_else(|| {
                        self.weather.as_ref().map(|w| w.preview(work.cfg.days))
                    });
                    work.field_selected = true;
                }
                if work.advance(&self.cancelled) { Some(Done::Face(work.finish())) }
                else { self.pending.push_back(Pending::Face(work)); None }
            }
            Some(Pending::Lights(Job::Lights { seed, clusters, eye_body })) => {
                if self.sites.as_ref().is_none_or(|(s, _)| *s != seed) {
                    self.sites = Some((seed, anchorage_sites(seed, planet)));
                }
                let list: &[(DVec3, IVec2)] = self.sites.as_ref().map_or(&[], |(_, list)| list.as_slice());
                Some(Done::Lights(night_lights_from(seed, list, &clusters, eye_body)))
            }
            _ => None,
        };
        self.nanos.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        match done {
            Some(done) => self.results.send(done).is_ok(),
            None => true,
        }
    }
}

/// The bake loop as shared-pool jobs: one slice per far-terrain job, at most
/// one queued or running at a time, so slices stay in order (ENG-JOB-10).
struct Pooled {
    turns: Mutex<Turns>,
    /// A slice job is queued or running.
    scheduled: AtomicBool,
    /// There may be work: set by a request, cleared by a slice that found none.
    work: AtomicBool,
    alive: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Pooled {
    /// Queues one slice if there is work and none is queued. When the pool has
    /// no room or is not started yet, `work` stays set and the next request or
    /// drain retries.
    fn kick(self: &Arc<Self>) {
        if !self.work.load(Ordering::Acquire)
            || !self.alive.load(Ordering::Acquire)
            || self.stop.load(Ordering::Acquire)
        {
            return;
        }
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let slot_pool = crate::job_pool::current();
        let slot = slot_pool.as_ref().and_then(|pool| pool.try_reserve(crate::job_pool::Class::FarTerrain).ok());
        let Some(slot) = slot else {
            self.scheduled.store(false, Ordering::Release);
            return;
        };
        let this = Arc::clone(self);
        slot.submit(Box::new(move |_: &crate::job_pool::Worker<'_>| {
            // Cleared first, so a request that lands during the slice is kept.
            this.work.store(false, Ordering::Release);
            // A panicking bake must not take the game down; the shell just stops refining.
            let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut turns = this.turns.lock().unwrap_or_else(|e| e.into_inner());
                turns.run_one().then(|| !turns.pending.is_empty())
            }));
            match step {
                Ok(Some(true)) => this.work.store(true, Ordering::Release),
                Ok(Some(false)) => {}
                Ok(None) | Err(_) => this.alive.store(false, Ordering::Release),
            }
            this.scheduled.store(false, Ordering::Release);
            this.kick();
        }));
    }

    fn wake(self: &Arc<Self>) {
        self.work.store(true, Ordering::Release);
        self.kick();
    }
}

impl ShellWorker {
    #[cfg(test)]
    pub fn spawn() -> Option<ShellWorker> {
        Self::spawn_for(None)
    }

    pub fn spawn_for(planet: Option<engine_voxel::WorldSampleConfig>) -> Option<ShellWorker> {
        let planet = planet.filter(engine_worldgen::planetary::active);
        let (requests, request_rx) = channel::<Job>();
        let (result_tx, results) = channel();
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let bake_nanos = Arc::new(AtomicU64::new(0));
        let (flag, cancelled, nanos) = (alive.clone(), stop.clone(), bake_nanos.clone());
        let mut turns = Turns {
            requests: request_rx,
            results: result_tx,
            planet,
            cancelled: cancelled.clone(),
            nanos,
            sites: None,
            weather: None,
            pending: VecDeque::new(),
        };
        if crate::job_pool::enabled() {
            // On the shared pool no thread starts here: each slice runs as a
            // far-terrain job and borrows whatever worker is idle.
            let pooled = Arc::new(Pooled {
                turns: Mutex::new(turns),
                scheduled: AtomicBool::new(false),
                work: AtomicBool::new(false),
                alive: flag,
                stop: cancelled,
            });
            return Some(ShellWorker { requests, results, alive, stop, bake_nanos, pooled: Some(pooled) });
        }
        std::thread::Builder::new().name("globe-shell".into()).spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                while !cancelled.load(Ordering::Acquire) {
                    if turns.pending.is_empty() {
                        match turns.requests.recv_timeout(Duration::from_millis(20)) {
                            Ok(job) => enqueue(&mut turns.pending, job, turns.planet),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(_) => break,
                        }
                    }
                    if !turns.run_one() { break; }
                    // Limit sustained CPU use as well as the length of each turn.
                    std::thread::sleep(Duration::from_millis(1));
                }
            }));
            flag.store(false, Ordering::Release);
        }).ok()?;
        Some(ShellWorker { requests, results, alive, stop, bake_nanos, pooled: None })
    }
    pub fn request(&self, cfg: ShellConfig, time_s: f32, face: u8) {
        let _ = self.requests.send(Job::Face(cfg, time_s, face));
        if let Some(pooled) = &self.pooled { pooled.wake(); }
    }
    pub fn request_lights(&self, seed: u32, clusters: Vec<(DVec3, u32)>, eye_body: DVec3) {
        let _ = self.requests.send(Job::Lights { seed, clusters, eye_body });
        if let Some(pooled) = &self.pooled { pooled.wake(); }
    }
    pub fn alive(&self) -> bool { self.alive.load(Ordering::Acquire) }
    pub fn take_bake_nanos(&self) -> u64 { self.bake_nanos.swap(0, Ordering::Relaxed) }
    pub fn drain_into(&self, faces: &mut VecDeque<ShellBake>) -> Option<Vec<Light>> {
        // A slice the pool had no room for is retried here, once per frame.
        if let Some(pooled) = &self.pooled { pooled.kick(); }
        let mut lights = None;
        for done in self.results.try_iter() {
            match done { Done::Face(bake) => faces.push_back(bake), Done::Lights(list) => lights = Some(list) }
        }
        lights
    }
}
impl Drop for ShellWorker {
    fn drop(&mut self) { self.stop.store(true, Ordering::Release); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<T>(mut poll: impl FnMut() -> Option<T>) -> Option<T> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Some(v) = poll() {
                return Some(v);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        None
    }

    #[test]
    fn a_requested_face_comes_back_at_its_resolution() {
        let Some(w) = ShellWorker::spawn() else { panic!("spawn failed") };
        let cfg = ShellConfig { resolution: 16, controls: Default::default(), weather_seed: 1, days: 0.0 };
        w.request(cfg, 0.0, 3);
        let mut got = VecDeque::new();
        assert!(wait(|| { w.drain_into(&mut got); (!got.is_empty()).then_some(()) }).is_some());
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].face, got[0].coverage.len()), (3, 256));
    }

    #[test]
    fn lights_come_back_from_the_worker_thread() {
        let Some(w) = ShellWorker::spawn() else { panic!("spawn failed") };
        let eye = DVec3::new(0.0, 0.0, 7.0e6);
        w.request_lights(74, vec![(DVec3::new(0.0, 0.0, 6.4e6), 64)], eye);
        let mut faces = VecDeque::new();
        let lights = wait(|| w.drain_into(&mut faces)).expect("lights");
        let sites = anchorage_sites(74, None);
        assert_eq!(lights, night_lights_from(74, &sites, &[(DVec3::new(0.0, 0.0, 6.4e6), 64)], eye));
        assert!(!lights.is_empty());
    }
}
