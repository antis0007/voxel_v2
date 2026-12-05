//! Silent sink for platforms without an output backend yet. It runs the same
//! mixer at real-time pace and discards the samples, so voice admission, tails
//! and the capture tap behave as on a device and the command queues never fill.
use super::*;
use std::time::Duration;

/// Frames mixed per pass: 10 ms at the synth rate.
const BLOCK_FRAMES: usize = (synth::RATE / 100) as usize;

pub(super) fn run(
    rx: mpsc::Receiver<Play>,
    layer_rx: mpsc::Receiver<layers::Command>,
    running: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
) {
    // Status 3: no audible device on this platform.
    STATUS.store(3, Ordering::Relaxed);
    let mut layers = layers::Layers::new(synth::RATE);
    let mut mixer = mixer::Mixer::new();
    let mut block = vec![0i16; BLOCK_FRAMES * 2];
    while running.load(Ordering::Relaxed) {
        let enabled = active.load(Ordering::Relaxed);
        layers.begin(enabled);
        layers.receive(&layer_rx);
        mixer.admit(&rx, enabled);
        mixer.fill(&mut block, enabled, &mut layers);
        std::thread::sleep(Duration::from_millis(10));
    }
    mixer.flush();
}
