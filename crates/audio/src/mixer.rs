//! Platform-neutral mixer: voice admission and per-frame mixing into i16 stereo.
use super::*;

/// Overall mix level. It sits under the final knee, so ordinary stacks of
/// beds, steps and cues stay in its linear range instead of saturating.
const MASTER: f32 = 0.5;

/// Read-only: the fixed mix level under the final knee.
pub(super) fn mix_level() -> f32 {
    MASTER
}

struct Voice {
    play: Play,
    cursor: f32,
}

/// Repeated voices share one equal-power bus: n copies of a cue sum to
/// sqrt(n) loudness, not n, and not a flat 1.
fn equal_cue_gain(count: u32) -> f32 {
    1.0 / (count.max(1) as f32).sqrt()
}

/// Linear to 0.55, then rolls off toward 0.95. The slope is continuous at the
/// knee, so peaks bend instead of hitting the i16 cast.
fn soft_knee(value: f32) -> f32 {
    let abs = value.abs();
    if abs <= 0.55 {
        value
    } else {
        value.signum() * (0.55 + 0.40 * (1.0 - (-((abs - 0.55) / 0.40)).exp()))
    }
}

pub(super) struct Mixer {
    bank: Vec<Vec<Vec<f32>>>,
    voices: Vec<Voice>,
    reverb: crate::reverb::Reverb,
    muffle: crate::dsp::Muffle,
    tap: Option<tap::Tap>,
    gain: f32,
}

impl Mixer {
    pub(super) fn new() -> Self {
        Self {
            bank: super::synth::variants(),
            voices: Vec::with_capacity(16),
            reverb: crate::reverb::Reverb::new(synth::RATE),
            muffle: crate::dsp::Muffle::new(),
            tap: tap::Tap::from_env(),
            gain: 0.0,
        }
    }

    pub(super) fn admit(&mut self, rx: &mpsc::Receiver<Play>, enabled: bool) {
        let voices = &mut self.voices;
        if !enabled {
            voices.clear();
        }
        while let Ok(play) = rx.try_recv() {
            if enabled {
                // Bound both same-cue repeats and total voices so dense
                // combat cannot turn into a crunchy wall of sound.
                let cue = play.cue as usize;
                let same = voices.iter().filter(|v| v.play.cue as usize == cue).count();
                if same >= 4 {
                    // Replace the voice furthest into its sample; it is the
                    // closest to a natural release and least likely to
                    // click, while rapid fire remains audible.
                    if let Some(index) = voices
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| v.play.cue as usize == cue)
                        .max_by(|(_, a), (_, b)| a.cursor.total_cmp(&b.cursor))
                        .map(|(index, _)| index)
                    {
                        voices.remove(index);
                    }
                }
                if voices.len() < 16 {
                    voices.push(Voice { play, cursor: 0.0 });
                } else if let Some(index) = voices
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.cursor.total_cmp(&b.cursor))
                    .map(|(index, _)| index)
                {
                    // Under cross-cue overload, retire the most finished
                    // tail before admitting a new high-priority onset.
                    voices.remove(index);
                    voices.push(Voice { play, cursor: 0.0 });
                }
            }
        }
    }

    pub(super) fn fill(&mut self, out: &mut [i16], enabled: bool, layers: &mut layers::Layers) {
        let bank = &self.bank;
        let target = if enabled { volume() } else { 0.0 };
        // About one second to settle into a cave or back out to air.
        self.reverb.approach(layers::space(), 0.012);
        self.muffle.approach(layers::clarity(), 0.012, synth::RATE as f32);
        for frame in out.chunks_exact_mut(2) {
            let mut stereo = [0.0f32; 2];
            let mut cue_counts = [0u32; Cue::COUNT];
            let mut active_count = 0u32;
            let mut cue_send = 0.0f32;
            self.gain += (target - self.gain) * 0.002;
            let gain = self.gain;
            for voice in &mut self.voices {
                if voice.play.wait > 0.0 {
                    voice.play.wait -= 1.0;
                    continue;
                }
                let cue = voice.play.cue as usize;
                let sample = &bank[cue][voice.play.variant];
                let i = voice.cursor as usize;
                if i + 1 < sample.len() {
                    active_count += 1;
                    cue_counts[cue] += 1;
                    let value = sample[i] + (sample[i + 1] - sample[i]) * voice.cursor.fract();
                    // Equal-cue voices share one bus so repeated
                    // Sparks do not grow linearly in loudness.
                    let norm = equal_cue_gain(cue_counts[cue]);
                    let ears = voice.play.ears.process(value * voice.play.gain * norm);
                    stereo[0] += ears[0];
                    stereo[1] += ears[1];
                    cue_send += value * voice.play.gain * norm * voice.play.reverb;
                    voice.cursor += voice.play.rate;
                } else {
                    voice.cursor = sample.len() as f32;
                }
            }
            let (layered, layer_send) = layers.frame();
            // Recompute from voices that are actually sounding this
            // frame so quiet tails don't suppress a new cast.
            let bus_gain = (1.0 / (active_count.max(1) as f32).sqrt()).max(0.42);
            // Vacuum has no room to ring; the layers already scale their own send.
            let wet = self
                .reverb
                .process(cue_send * bus_gain * gain * self.muffle.air() + layer_send);
            let stereo = self.muffle.process(stereo);
            for ch in 0..2 {
                let limited = stereo[ch] * bus_gain;
                // The knee must run on the final sum: a loud bed plus
                // footsteps past the i16 cast clips hard, which is the crunch.
                let sum = (soft_knee(limited) * gain + layered[ch] + wet[ch]) * MASTER;
                frame[ch] = (soft_knee(sum) * 24000.0) as i16;
            }
            if let Some(tap) = self.tap.as_mut() {
                tap.push([frame[0], frame[1]]);
            }
        }
        self.voices
            .retain(|v| (v.cursor as usize) < bank[v.play.cue as usize][v.play.variant].len());
    }

    pub(super) fn flush(&mut self) {
        if let Some(tap) = self.tap.as_mut() {
            tap.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_cue_voices_share_one_normalized_bus() {
        assert_eq!(equal_cue_gain(0), 1.0);
        assert_eq!(equal_cue_gain(1), 1.0);
        assert_eq!(equal_cue_gain(4), 0.5);
        assert!(equal_cue_gain(16) < equal_cue_gain(2));
    }

    #[test]
    fn soft_knee_is_linear_below_the_knee_and_bounded_above() {
        for step in 0..=55 {
            let x = step as f32 * 0.01;
            assert_eq!(soft_knee(x), x);
            assert_eq!(soft_knee(-x), -x);
        }
        let mut last = soft_knee(0.55);
        for step in 1..=400 {
            let x = 0.55 + step as f32 * 0.01;
            let y = soft_knee(x);
            assert!(y >= last, "soft knee must not fold back at {x}");
            assert!(y < 0.951, "soft knee output {y} escaped its ceiling");
            last = y;
        }
        assert!(soft_knee(4.0) < 0.951);
    }
}
