//! Nested profiler zones. Without the `profile_zones` feature, `zone` is a no-op guard.

#[cfg(feature = "profile_zones")]
mod on {
    use std::cell::{Cell, RefCell};
    use std::time::Instant;

    #[derive(Clone, Debug)]
    pub struct ZoneStat {
        pub name: &'static str,
        pub depth: u8,
        pub calls: u32,
        pub total_ns: u64,
        pub max_ns: u64,
    }

    #[derive(Default)]
    pub struct ZoneFrame {
        pub zones: Vec<ZoneStat>,
    }

    const MAX_ZONES: usize = 64;

    thread_local! {
        static ZONES: RefCell<ZoneFrame> = RefCell::new(ZoneFrame::default());
        static DEPTH: Cell<u8> = const { Cell::new(0) };
    }

    pub struct ZoneGuard {
        name: &'static str,
        depth: u8,
        start: Instant,
    }

    pub fn zone(name: &'static str) -> ZoneGuard {
        let depth = DEPTH.with(|d| {
            let v = d.get();
            d.set(v.saturating_add(1));
            v
        });
        ZoneGuard { name, depth, start: Instant::now() }
    }

    impl Drop for ZoneGuard {
        fn drop(&mut self) {
            let ns = self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            DEPTH.with(|d| d.set(self.depth));
            ZONES.with(|z| {
                let mut z = z.borrow_mut();
                if let Some(s) = z.zones.iter_mut().find(|s| s.name == self.name && s.depth == self.depth) {
                    s.calls = s.calls.saturating_add(1);
                    s.total_ns = s.total_ns.saturating_add(ns);
                    s.max_ns = s.max_ns.max(ns);
                } else if z.zones.len() < MAX_ZONES {
                    z.zones.push(ZoneStat { name: self.name, depth: self.depth, calls: 1, total_ns: ns, max_ns: ns });
                }
            });
        }
    }

    /// Take and clear this thread's accumulated zones.
    pub fn take_frame() -> ZoneFrame {
        ZONES.with(|z| std::mem::take(&mut *z.borrow_mut()))
    }

    #[derive(Default)]
    struct ZoneWindow {
        frames: u32,
        last: Option<Instant>,
        frame_ns: u64,
        frame_max_ns: u64,
        zones: Vec<ZoneStat>,
    }

    thread_local! {
        static WINDOW: RefCell<ZoneWindow> = RefCell::new(ZoneWindow::default());
    }

    /// Call once per frame: folds this frame's zones into a window and logs every 120 frames.
    pub fn end_frame() {
        let now = Instant::now();
        let frame = take_frame();
        let line = WINDOW.with(|w| {
            let mut w = w.borrow_mut();
            if let Some(last) = w.last {
                let ns = now.duration_since(last).as_nanos().min(u64::MAX as u128) as u64;
                w.frame_ns = w.frame_ns.saturating_add(ns);
                w.frame_max_ns = w.frame_max_ns.max(ns);
            }
            w.last = Some(now);
            w.frames += 1;
            for s in frame.zones {
                if let Some(t) = w.zones.iter_mut().find(|t| t.name == s.name && t.depth == s.depth) {
                    t.calls = t.calls.saturating_add(s.calls);
                    t.total_ns = t.total_ns.saturating_add(s.total_ns);
                    t.max_ns = t.max_ns.max(s.max_ns);
                } else {
                    w.zones.push(s);
                }
            }
            if w.frames < 120 {
                return None;
            }
            let n = w.frames as f64;
            let mut line = format!(
                "[zones] frames={} frame_avg_ms={:.2} frame_max_ms={:.2}",
                w.frames, w.frame_ns as f64 / n / 1e6, w.frame_max_ns as f64 / 1e6
            );
            for s in &w.zones {
                line.push_str(&format!(
                    " {}{}:avg_ms={:.3},max_ms={:.3},calls={}",
                    "-".repeat(s.depth as usize), s.name, s.total_ns as f64 / n / 1e6, s.max_ns as f64 / 1e6, s.calls
                ));
            }
            *w = ZoneWindow::default();
            Some(line)
        });
        if let Some(line) = line {
            crate::perf::session_log::header(line);
        }
    }
}

#[cfg(feature = "profile_zones")]
pub use on::*;

#[cfg(not(feature = "profile_zones"))]
pub struct ZoneGuard;

#[cfg(not(feature = "profile_zones"))]
#[inline(always)]
pub fn zone(_name: &'static str) -> ZoneGuard {
    ZoneGuard
}

#[cfg(not(feature = "profile_zones"))]
#[inline(always)]
pub fn end_frame() {}
