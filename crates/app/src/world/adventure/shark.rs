//! Shark controller: patrol, circle, telegraph, bite lunge. Targets are scored
//! by distance, with bleeding targets (fish, players) pulling from farther away.
//! Fixed-step, no randomness. Tuning in assets/sharks.ron. Not yet spawned in
//! play; the headless `SharkTrial` scenario step drives it.
use serde::Deserialize;

const SRC: &str = include_str!("../../../../../assets/sharks.ron");

#[derive(Deserialize, Clone, Debug)]
pub struct Tuning {
    pub patrol_speed: f32,
    pub circle_speed: f32,
    pub lunge_speed: f32,
    pub sense_range: f32,
    pub blood_range: f32,
    pub circle_range: f32,
    pub circle_ticks: u32,
    pub telegraph_ticks: u32,
    pub lunge_ticks: u32,
    pub recover_ticks: u32,
    pub bite_damage: f32,
    pub blood_weight: f32,
}

pub fn tuning() -> Option<Tuning> {
    ron::from_str(SRC).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Patrol,
    Circle,
    Telegraph,
    Lunge,
    Recover,
}

#[derive(Clone, Copy, Debug)]
pub struct Prey {
    pub pos: [f32; 3],
    pub bleeding: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Shark {
    pub phase: Phase,
    pub timer: u32,
}

impl Default for Shark {
    fn default() -> Self {
        Self { phase: Phase::Patrol, timer: 0 }
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Nearest-by-score target index: bleeding prey count as closer by blood_weight
/// and are sensed out to blood_range.
pub fn pick_target(t: &Tuning, at: [f32; 3], prey: &[Prey]) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, p) in prey.iter().enumerate() {
        let d = dist(at, p.pos);
        let (range, score) = if p.bleeding {
            (t.blood_range, d / t.blood_weight.max(1.0))
        } else {
            (t.sense_range, d)
        };
        if d > range {
            continue;
        }
        if best.map_or(true, |(_, s)| score < s) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

/// Body speed for a phase (telegraph and recover hold still).
pub fn phase_speed(t: &Tuning, p: Phase) -> f32 {
    match p {
        Phase::Patrol => t.patrol_speed,
        Phase::Circle => t.circle_speed,
        Phase::Lunge => t.lunge_speed,
        Phase::Telegraph | Phase::Recover => 0.0,
    }
}

/// True only on the Lunge to Recover change with prey within circle_range/4.
pub fn bite_hits(t: &Tuning, phase_before: Phase, phase_after: Phase, at: [f32; 3], prey: [f32; 3]) -> bool {
    phase_before == Phase::Lunge && phase_after == Phase::Recover && dist(at, prey) <= t.circle_range * 0.25
}

impl Shark {
    /// One fixed step. Returns true on the tick the lunge ends in a bite
    /// (target within circle_range/2 at lunge end).
    pub fn step(&mut self, t: &Tuning, at: [f32; 3], prey: &[Prey]) -> bool {
        let target = pick_target(t, at, prey).map(|i| prey[i]);
        self.timer = self.timer.saturating_add(1);
        match self.phase {
            Phase::Patrol => {
                if target.is_some() {
                    self.phase = Phase::Circle;
                    self.timer = 0;
                }
            }
            Phase::Circle => match target {
                None => {
                    self.phase = Phase::Patrol;
                    self.timer = 0;
                }
                Some(_) if self.timer >= t.circle_ticks => {
                    self.phase = Phase::Telegraph;
                    self.timer = 0;
                }
                _ => {}
            },
            Phase::Telegraph => {
                if self.timer >= t.telegraph_ticks {
                    self.phase = Phase::Lunge;
                    self.timer = 0;
                }
            }
            Phase::Lunge => {
                if self.timer >= t.lunge_ticks {
                    self.phase = Phase::Recover;
                    self.timer = 0;
                    return target.is_some_and(|p| dist(at, p.pos) <= t.circle_range * 0.5);
                }
            }
            Phase::Recover => {
                if self.timer >= t.recover_ticks {
                    self.phase = Phase::Patrol;
                    self.timer = 0;
                }
            }
        }
        false
    }
}
