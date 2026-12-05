//! Plays a composed piece on a few additive voices with a soft stereo echo.
use crate::dsp::{advance, sine, Noise, OnePole};
use crate::music::{Piece, Timbre};

/// Release after a note's length, seconds; `compose` adds it to the piece.
pub(crate) const RELEASE_S: f32 = 0.6;
const MAX_VOICES: usize = 14;
/// Longest plucked-string period held, samples: 47 Hz at the synth rate.
const STRING_LEN: usize = 1024;
/// Fade applied when a piece is stopped early, seconds.
const STOP_S: f32 = 3.0;

struct Voice {
    hz: f32,
    gain: f32,
    left: f32,
    right: f32,
    timbre: Timbre,
    age: u32,
    hold: u32,
    attack: u32,
    decay: f32,
    decay_mult: f32,
    bright: f32,
    bright_mult: f32,
    phase: [f32; 3],
    priority: u8,
    started: u32,
    /// Plucked-string loop for `Timbre::Guitar`: delay line, its length, read
    /// position, the damping filter's last input and the tuning all-pass state.
    string: [f32; STRING_LEN],
    string_len: usize,
    string_pos: usize,
    string_last: f32,
    tune: f32,
    tune_state: [f32; 2],
}

impl Voice {
    fn new(note: &crate::music::Note, rate: f32) -> Self {
        // (attack s, decay time constant s, overtone decay s)
        let (attack, decay, bright) = match note.timbre {
            Timbre::Bell => (0.004, 1.8, 0.25),
            Timbre::Pad => (0.7, 6.0, 4.0),
            Timbre::Pluck => (0.003, 0.45, 0.08),
            // The string loop makes its own decay; this only bounds a long hold.
            Timbre::Guitar => (0.002, 5.0, 1.0),
        };
        let pan = note.pan.clamp(-1.0, 1.0);
        // Loop delay = line + half a sample (damping average) + the all-pass fraction.
        let period = (rate / note.hz.max(1.0)).clamp(4.0, STRING_LEN as f32);
        let string_len = ((period - 0.6).floor() as usize).clamp(2, STRING_LEN);
        let fraction = (period - 0.5 - string_len as f32).clamp(0.05, 1.5);
        let mut string = [0.0; STRING_LEN];
        if note.timbre == Timbre::Guitar {
            // A soft pluck: low-passed noise, the same for a given pitch.
            let mut noise = Noise::new(note.hz.to_bits());
            let mut soft = OnePole::default();
            for cell in &mut string[..string_len] {
                *cell = soft.low(noise.next(), 0.45) * 1.6;
            }
        }
        Self {
            hz: note.hz,
            gain: note.gain,
            left: ((1.0 - pan) * 0.5).sqrt(),
            right: ((1.0 + pan) * 0.5).sqrt(),
            timbre: note.timbre,
            age: 0,
            hold: (note.length_s.max(0.0) * rate) as u32,
            attack: ((attack * rate) as u32).max(1),
            decay: 1.0,
            decay_mult: (-1.0 / (decay * rate)).exp(),
            bright: 1.0,
            bright_mult: (-1.0 / (bright * rate)).exp(),
            phase: [0.0; 3],
            priority: match note.timbre {
                Timbre::Pad => 2,
                Timbre::Bell => 1,
                Timbre::Pluck | Timbre::Guitar => 0,
            },
            started: 0,
            string,
            string_len,
            string_pos: 0,
            string_last: 0.0,
            tune: (1.0 - fraction) / (1.0 + fraction),
            tune_state: [0.0; 2],
        }
    }

    /// Next sample, or `None` once the release has finished.
    fn sample(&mut self, rate: f32) -> Option<f32> {
        let release = (RELEASE_S * rate) as u32;
        if self.age >= self.hold + release || self.decay < 1.0e-4 {
            return None;
        }
        let attack = (self.age as f32 / self.attack as f32).min(1.0);
        let releasing = if self.age > self.hold {
            1.0 - (self.age - self.hold) as f32 / release as f32
        } else {
            1.0
        };
        let (ratios, mix) = match self.timbre {
            Timbre::Bell => ([1.0, 2.76, 5.40], [1.0, 0.35, 0.12]),
            Timbre::Pad => ([1.0, 2.0, 1.004], [0.8, 0.18, 0.5]),
            Timbre::Pluck => ([1.0, 2.0, 3.0], [1.0, 0.5, 0.25]),
            Timbre::Guitar => ([1.0; 3], [0.0; 3]),
        };
        let mut value = 0.0;
        if self.timbre == Timbre::Guitar {
            let out = self.string[self.string_pos];
            let damped = (out + self.string_last) * 0.5 * 0.9985;
            self.string_last = out;
            let tuned = self.tune * damped + self.tune_state[0] - self.tune * self.tune_state[1];
            self.tune_state = [damped, tuned];
            self.string[self.string_pos] = tuned;
            self.string_pos = (self.string_pos + 1) % self.string_len;
            value = out;
        } else {
            for i in 0..3 {
                advance(&mut self.phase[i], self.hz * ratios[i], rate);
                let weight = if i == 0 || self.timbre == Timbre::Pad { mix[i] } else { mix[i] * self.bright };
                value += sine(self.phase[i]) * weight;
            }
        }
        self.decay *= self.decay_mult;
        self.bright *= self.bright_mult;
        self.age += 1;
        Some(value * self.gain * attack * releasing * self.decay)
    }
}

/// Two damped delay lines crossed left to right.
struct Echo {
    left: Vec<f32>,
    right: Vec<f32>,
    index: usize,
    damp: [OnePole; 2],
}

impl Echo {
    fn new(rate: f32) -> Self {
        Self {
            left: vec![0.0; (rate * 0.37) as usize],
            right: vec![0.0; (rate * 0.29) as usize],
            index: 0,
            damp: [OnePole::default(); 2],
        }
    }

    fn process(&mut self, dry: [f32; 2]) -> [f32; 2] {
        let li = self.index % self.left.len();
        let ri = self.index % self.right.len();
        let wet_l = self.damp[0].low(self.left[li], 0.25);
        let wet_r = self.damp[1].low(self.right[ri], 0.25);
        self.left[li] = dry[0] * 0.5 + wet_r * 0.38;
        self.right[ri] = dry[1] * 0.5 + wet_l * 0.38;
        self.index = (self.index + 1) % (self.left.len() * self.right.len());
        [dry[0] + wet_l * 0.45, dry[1] + wet_r * 0.45]
    }
}

/// Default voice budget and whether `VOXEL_AUDIO_VOICE_STEAL` is set.
pub(crate) fn probe() -> (usize, bool) {
    (MAX_VOICES, std::env::var_os("VOXEL_AUDIO_VOICE_STEAL").is_some())
}

pub(crate) struct Performer {
    rate: f32,
    piece: Option<Piece>,
    next: usize,
    clock: u32,
    voices: Vec<Voice>,
    max_voices: usize,
    steal_policy: bool,
    echo: Echo,
    level: f32,
    stopping: bool,
    /// 0 sparse to 1 full; decides which parts of the piece sound.
    intensity: f32,
}

impl Performer {
    pub(crate) fn new(rate: u32) -> Self {
        let rate = rate as f32;
        let mut this = Self {
            rate,
            piece: None,
            next: 0,
            clock: 0,
            voices: Vec::with_capacity(MAX_VOICES),
            max_voices: MAX_VOICES,
            steal_policy: std::env::var_os("VOXEL_AUDIO_VOICE_STEAL").is_some(),
            echo: Echo::new(rate),
            level: 1.0,
            stopping: false,
            intensity: 0.5,
        };
        // Optional voice budget; unset keeps the default.
        if let Some(n) = std::env::var("VOXEL_AUDIO_VOICE_BUDGET")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            this.set_budget(n);
        }
        this
    }

    /// Lowest priority goes first, then the oldest start.
    fn pick_victim(&self) -> usize {
        self.voices
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| (v.priority, v.started))
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    pub(crate) fn set_budget(&mut self, max: usize) {
        self.max_voices = max.clamp(1, 64);
    }

    pub(crate) fn start(&mut self, piece: Piece) {
        self.piece = Some(piece);
        self.next = 0;
        self.clock = 0;
        self.level = 1.0;
        self.stopping = false;
    }

    /// Takes effect on the next notes, so parts enter and leave on the beat.
    pub(crate) fn set_intensity(&mut self, intensity: f32) {
        self.intensity = if intensity.is_finite() { intensity.clamp(0.0, 1.0) } else { 0.5 };
    }

    pub(crate) fn stop(&mut self) {
        self.stopping = true;
    }

    #[cfg(test)]
    pub(crate) fn playing(&self) -> bool {
        self.piece.is_some() || !self.voices.is_empty()
    }

    pub(crate) fn frame(&mut self) -> [f32; 2] {
        if let Some(piece) = &self.piece {
            let now = self.clock as f32 / self.rate;
            while let Some(note) = piece.notes.get(self.next).filter(|n| n.start_s <= now) {
                let part_gain = note.part.gain_at(self.intensity);
                if part_gain < 0.02 {
                    self.next += 1;
                    continue;
                }
                if self.steal_policy {
                    // Fade the victim out through its release instead of a click;
                    // hard-remove only if fading voices pile up past twice the budget.
                    let live = self.voices.iter().filter(|v| v.age <= v.hold).count();
                    if live >= self.max_voices.max(1) {
                        let victim = self
                            .voices
                            .iter()
                            .enumerate()
                            .filter(|(_, v)| v.age <= v.hold)
                            .min_by_key(|(_, v)| (v.priority, v.started))
                            .map(|(i, _)| i);
                        if let Some(i) = victim {
                            self.voices[i].hold = self.voices[i].age;
                        }
                    }
                    if self.voices.len() >= self.max_voices.max(1) * 2 {
                        let victim = self.pick_victim();
                        self.voices.remove(victim);
                    }
                } else if self.voices.len() >= self.max_voices.max(1) {
                    self.voices.remove(0);
                }
                let mut voice = Voice::new(note, self.rate);
                voice.gain *= part_gain;
                voice.started = self.clock;
                self.voices.push(voice);
                self.next += 1;
            }
            self.clock += 1;
            if self.next >= piece.notes.len() && now >= piece.length_s {
                self.piece = None;
            }
        }
        if self.stopping {
            self.level -= 1.0 / (STOP_S * self.rate);
            if self.level <= 0.0 {
                self.piece = None;
                self.voices.clear();
                self.stopping = false;
                self.level = 1.0;
            }
        }
        let mut dry = [0.0f32; 2];
        let rate = self.rate;
        self.voices.retain_mut(|voice| match voice.sample(rate) {
            Some(value) => {
                dry[0] += value * voice.left;
                dry[1] += value * voice.right;
                true
            }
            None => false,
        });
        let wet = self.echo.process(dry);
        [wet[0] * 0.18 * self.level, wet[1] * 0.18 * self.level]
    }
}

/// Renders a whole piece offline at a fixed intensity, as the game would play
/// it at full music volume. Used by the `music_lab` development tool.
pub fn render(piece: &Piece, intensity: f32, rate: u32) -> Vec<[f32; 2]> {
    let mut performer = Performer::new(rate);
    performer.set_intensity(intensity);
    let frames = ((piece.length_s + 2.0) * rate as f32) as usize;
    performer.start(piece.clone());
    (0..frames).map(|_| performer.frame()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{compose, tests::table};

    #[test]
    fn a_piece_plays_audibly_and_then_falls_silent() {
        let table = table();
        let piece = compose(&table.pieces[0], 5);
        let frames = ((piece.length_s + 2.0) * 48_000.0) as usize;
        let mut performer = Performer::new(48_000);
        performer.start(piece);
        let (mut peak, mut energy) = (0.0f32, 0.0f64);
        for _ in 0..frames {
            let [l, r] = performer.frame();
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs()).max(r.abs());
            energy += (l * l) as f64;
        }
        assert!(peak < 0.9, "peak {peak}");
        assert!(energy / frames as f64 > 1.0e-5, "music is audible");
        assert!(!performer.playing());
    }

    #[test]
    fn stopping_fades_out_within_the_stop_time() {
        let table = table();
        let mut performer = Performer::new(48_000);
        performer.start(compose(&table.pieces[0], 1));
        for _ in 0..48_000 {
            performer.frame();
        }
        performer.stop();
        for _ in 0..(STOP_S * 48_000.0) as usize + 10 {
            performer.frame();
        }
        assert!(!performer.playing());
    }
}
