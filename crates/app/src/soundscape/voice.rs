//! Proximity voice: how loud and how muffled a nearby speaker reaches the listener.
//! Uses the same path occlusion as world sounds, with water also counted.
//! Voice capture and transport are not built yet; this is the mix they will feed.
//! The world switch is hidden (`offered: false` in assets/systems.ron) until they are; bit 7 stays reserved.
#![allow(dead_code)]
use super::occlusion;
use crate::world::World;
use glam::Vec3;

/// Speakers past this distance (metres) are not heard.
pub const VOICE_RANGE_M: f32 = 48.0;
/// A water cell muffles voice like this share of a solid cell.
const WATER_WEIGHT: f32 = 0.5;
/// Gain left at full occlusion; a sealed wall still lets a trace through.
const SEALED_GAIN: f32 = 0.15;

/// One speaker's mix for the listener.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceMix {
    /// Linear gain after distance falloff and occlusion, 0..=1.
    pub gain: f32,
    /// Path occlusion, 0 clear to 1 sealed; drives the low-pass on the voice.
    pub muffle: f32,
}

/// Distance falloff alone: full up close, silent at `VOICE_RANGE_M`.
pub fn falloff(distance_m: f32) -> f32 {
    if !distance_m.is_finite() || distance_m >= VOICE_RANGE_M {
        return 0.0;
    }
    let t = (distance_m / VOICE_RANGE_M).max(0.0);
    (1.0 - t) * (1.0 - t * 0.5)
}

/// Combines falloff and occlusion into a mix; `None` when the speaker is out of range.
pub fn combine(distance_m: f32, muffle: f32) -> Option<VoiceMix> {
    let near = falloff(distance_m);
    if near <= 0.0 {
        return None;
    }
    let muffle = if muffle.is_finite() { muffle.clamp(0.0, 1.0) } else { 0.0 };
    Some(VoiceMix { gain: near * (1.0 - muffle * (1.0 - SEALED_GAIN)), muffle })
}

/// Most simultaneous speaker streams kept.
pub const MAX_STREAMS: usize = 8;
/// Jitter buffer capacity in samples (200 ms at 48 kHz mono).
pub const RING_CAP: usize = 9600;

/// One speaker's playback state.
#[derive(Clone, Debug)]
pub struct VoiceStream {
    pub speaker: u32,
    pub ring: std::collections::VecDeque<i16>,
    pub lp_state: f32,
    pub gain: f32,
    pub distance_m: f32,
}

/// Per-speaker playback stage: low-pass by muffle, gain ramp, jitter buffer.
#[derive(Clone, Debug, Default)]
pub struct VoiceBus {
    pub streams: Vec<VoiceStream>,
}

impl VoiceBus {
    /// Queues samples for a speaker, dropping the oldest past the cap. When the bus is
    /// full the farthest stream (lower id on ties) is dropped.
    pub fn push(&mut self, speaker: u32, distance_m: f32, samples: &[i16]) {
        let i = match self.streams.iter().position(|s| s.speaker == speaker) {
            Some(i) => i,
            None => {
                if self.streams.len() >= MAX_STREAMS {
                    let far = (0..self.streams.len()).max_by(|&a, &b| {
                        let (x, y) = (&self.streams[a], &self.streams[b]);
                        x.distance_m.total_cmp(&y.distance_m).then(y.speaker.cmp(&x.speaker))
                    });
                    if let Some(f) = far {
                        self.streams.remove(f);
                    }
                }
                self.streams.push(VoiceStream { speaker, ring: Default::default(), lp_state: 0.0, gain: 0.0, distance_m });
                self.streams.len() - 1
            }
        };
        let s = &mut self.streams[i];
        s.distance_m = distance_m;
        s.ring.extend(samples.iter().copied());
        while s.ring.len() > RING_CAP {
            s.ring.pop_front();
        }
    }

    /// Mixes every stream into `out` (mono, added). `positions` gives speaker positions in metres.
    pub fn render(&mut self, world: &World, listener_m: Vec3, positions: &[(u32, Vec3)], out: &mut [f32]) {
        out.fill(0.0);
        for s in &mut self.streams {
            let target = positions
                .iter()
                .find(|p| p.0 == s.speaker)
                .and_then(|p| mix(world, listener_m, p.1));
            let (goal, muffle) = target.map_or((0.0, 1.0), |m| (m.gain, m.muffle));
            let alpha = 1.0 - 0.9 * muffle;
            let step = (goal - s.gain) / out.len().max(1) as f32;
            for o in out.iter_mut() {
                s.gain += step;
                let x = s.ring.pop_front().map_or(0.0, |v| v as f32 / 32768.0);
                s.lp_state += alpha * (x - s.lp_state);
                *o += s.lp_state * s.gain;
            }
        }
        self.streams.retain(|s| !s.ring.is_empty() || s.gain > 1e-3);
    }
}

/// The mix of a speaker at `speaker_m` for a listener at `listener_m`, both in metres.
/// `None` when out of range or the world switched proximity voice off.
pub fn mix(world: &World, listener_m: Vec3, speaker_m: Vec3) -> Option<VoiceMix> {
    if !world.rules.systems.enabled("proximity_voice") {
        return None;
    }
    let distance = listener_m.distance(speaker_m);
    if !distance.is_finite() || distance >= VOICE_RANGE_M {
        return None;
    }
    let muffle = occlusion::between_wet(|c| world.get(c), listener_m, speaker_m, world.voxel_scale.meters(), WATER_WEIGHT);
    combine(distance, muffle)
}
