//! Adaptive view distance. When frames stay slow, the governor sheds one chunk
//! of streamed view distance at a time, never below the near detail distance,
//! and restores one chunk only after a long stretch of fast frames, never above
//! the player's own setting. Off by default (`auto_view_distance`): it changes
//! the resident chunk set, so trace comparison scenarios keep it off.
//! Frame times are wall time, which render decisions may use (decision 0022).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Median frame time above this (ms) over the window sheds a chunk.
const OVER_MS: f32 = 33.3;
/// Frames under this (ms) count toward a restore.
const UNDER_MS: f32 = 25.0;
/// Frames in the median window.
const WINDOW: usize = 120;
/// Consecutive fast frames before one chunk comes back.
const RESTORE_FRAMES: u32 = 600;
/// Frames longer than this are hitches (loading, a stall), not sustained cost.
const HITCH_MS: f32 = 250.0;
/// Near detail distance in metres; the view never sheds below it.
pub const NEAR_DETAIL_M: f32 = 64.0;
/// Most chunks the governor will shed.
pub const MAX_BUMP: u32 = 60;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SHED: AtomicU32 = AtomicU32::new(0);

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Chunks currently shed, for the perf line and probes.
pub fn shed() -> u32 {
    SHED.load(Ordering::Relaxed)
}

/// Fewest view chunks that still cover the near detail distance.
pub fn floor_chunks(chunk_m: f32) -> u32 {
    if !chunk_m.is_finite() || chunk_m <= 0.0 {
        return 4;
    }
    ((NEAR_DETAIL_M / chunk_m).ceil() as u32).max(4)
}

#[derive(Debug, Default)]
pub struct ViewGovernor {
    window: Vec<f32>,
    next: usize,
    fast_frames: u32,
    bump: u32,
    /// The player's setting the shed is measured from.
    user_chunks: u32,
}

impl ViewGovernor {
    pub fn bump(&self) -> u32 {
        self.bump
    }

    /// The player's own setting, before any shed.
    pub fn user_chunks(&self) -> u32 {
        self.user_chunks
    }

    /// Forget the trend and the shed (switch off, benchmark, loading).
    /// Returns the setting to put back when chunks were shed and the player
    /// has not changed the live distance since (`current`).
    pub fn reset(&mut self, current: u32) -> Option<u32> {
        self.window.clear();
        self.next = 0;
        self.fast_frames = 0;
        let back = (self.bump > 0 && current == self.user_chunks.saturating_sub(self.bump)).then_some(self.user_chunks);
        self.bump = 0;
        SHED.store(0, Ordering::Relaxed);
        back
    }

    /// Feed one frame. `current` is the live view distance in chunks and
    /// `floor` the fewest chunks allowed. Returns the new view distance when
    /// it should change.
    pub fn update(&mut self, frame_ms: f32, current: u32, floor: u32) -> Option<u32> {
        // The player changed the setting: take it as the new ceiling.
        if self.user_chunks == 0 || current != self.user_chunks.saturating_sub(self.bump) {
            self.user_chunks = current;
            self.bump = 0;
            self.fast_frames = 0;
            self.window.clear();
            self.next = 0;
        }
        SHED.store(self.bump, Ordering::Relaxed);
        if !frame_ms.is_finite() || frame_ms <= 0.0 || frame_ms > HITCH_MS {
            return None;
        }
        if self.window.len() < WINDOW {
            self.window.push(frame_ms);
        } else if let Some(slot) = self.window.get_mut(self.next) {
            *slot = frame_ms;
        }
        self.next = (self.next + 1) % WINDOW;
        self.fast_frames = if frame_ms < UNDER_MS { self.fast_frames.saturating_add(1) } else { 0 };
        if self.window.len() == WINDOW {
            let mut sorted = self.window.clone();
            sorted.sort_by(f32::total_cmp);
            let median = sorted.get(WINDOW / 2).copied().unwrap_or(0.0);
            if median > OVER_MS && self.bump < MAX_BUMP && current > floor {
                self.bump += 1;
                self.window.clear();
                self.next = 0;
                self.fast_frames = 0;
                SHED.store(self.bump, Ordering::Relaxed);
                return Some(self.user_chunks - self.bump);
            }
        }
        if self.fast_frames >= RESTORE_FRAMES && self.bump > 0 {
            self.bump -= 1;
            self.fast_frames = 0;
            self.window.clear();
            self.next = 0;
            SHED.store(self.bump, Ordering::Relaxed);
            return Some(self.user_chunks - self.bump);
        }
        None
    }
}
