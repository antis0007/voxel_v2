//! Procedural music: seeded pieces from `assets/music.ron` and the silence between them.
use crate::dsp::{hash, unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mood {
    Day,
    Night,
    Underground,
    Combat,
    /// The player has been placing or breaking blocks for a while.
    Building,
    /// A boss fight, by phase: opening, wounded, last stand.
    Boss1,
    Boss2,
    Boss3,
}

impl Mood {
    fn is_boss(self) -> bool {
        matches!(self, Mood::Boss1 | Mood::Boss2 | Mood::Boss3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Timbre {
    /// Struck, inharmonic, long decay.
    Bell,
    /// Slow swell, held.
    Pad,
    /// Plucked string, short and bright.
    Pluck,
    /// Fingered nylon string: a plucked delay line that rings and mellows.
    Guitar,
}

/// The role a note plays. The performer brings parts in as intensity rises,
/// so one piece thins or fills with what the player is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Melody,
    Bass,
    /// Held chord tones over the bass.
    Pad,
    /// Fingerpicked chord pattern.
    Picking,
    /// A quiet octave echo of the melody.
    Answer,
}

impl Part {
    /// Intensity (0..1) at which the part is fully in; it fades in over the 0.15 below.
    pub fn enters_at(self) -> f32 {
        match self {
            Part::Melody | Part::Bass => 0.0,
            Part::Picking => 0.2,
            Part::Pad => 0.45,
            Part::Answer => 0.85,
        }
    }

    /// Gain of the part at `intensity`.
    pub fn gain_at(self, intensity: f32) -> f32 {
        ((intensity - self.enters_at()) / 0.15 + 1.0).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PieceDef {
    pub name: String,
    pub moods: Vec<Mood>,
    pub root_hz: f32,
    /// Scale degrees as semitones above the root, ascending, within one octave.
    pub scale: Vec<u8>,
    pub tempo_bpm: f32,
    pub beats_per_bar: u32,
    pub bars: u32,
    /// Chance that a melody step sounds rather than rests.
    pub density: f32,
    /// Melody range in scale degrees above the root.
    pub span: u32,
    pub melody: Timbre,
    pub bass: Option<Timbre>,
    /// Chord root per bar as a scale degree, cycled. Empty keeps a root drone.
    #[serde(default)]
    pub chords: Vec<i8>,
    /// Voice for the fingerpicked chord pattern, if the piece has one.
    #[serde(default)]
    pub picking: Option<Timbre>,
    /// Melody steps per beat: 1 moves on beats, 2 on eighth notes.
    #[serde(default = "one")]
    pub subdivide: u32,
    /// A written melody; when set it replaces the seeded one and its bar count
    /// sets the length. Bars are separated by `|`. A token is a scale degree
    /// (7 is the octave in a seven-note scale) or `.` for a rest, with an
    /// optional `/n` length in melody steps: `4/3` holds degree 4 for three.
    #[serde(default)]
    pub tune: String,
}

/// The written melody as bars of (degree or rest, steps).
fn written(tune: &str) -> Vec<Vec<(Option<i32>, u32)>> {
    if tune.trim().is_empty() {
        return Vec::new();
    }
    tune.split('|')
        .map(|bar| {
            bar.split_whitespace()
                .map(|token| {
                    let (pitch, steps) = token.split_once('/').unwrap_or((token, "1"));
                    (pitch.parse().ok(), steps.parse().unwrap_or(1).clamp(1, 64))
                })
                .collect()
        })
        .collect()
}

fn one() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MusicTable {
    /// Silence before the first piece of a session, seconds (min, max).
    pub first_gap_s: (f32, f32),
    /// Silence after each piece, seconds (min, max).
    pub gap_s: (f32, f32),
    /// Combat may cut a silence short, but not before this long after a piece.
    pub combat_gap_s: f32,
    /// Name of the main theme. It opens a session whenever its mood fits and
    /// is twice as likely as any other piece afterwards.
    #[serde(default)]
    pub main: Option<String>,
    pub pieces: Vec<PieceDef>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub start_s: f32,
    pub length_s: f32,
    pub hz: f32,
    pub gain: f32,
    pub pan: f32,
    pub timbre: Timbre,
    pub part: Part,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub name: String,
    /// Sorted by start time.
    pub notes: Vec<Note>,
    /// Until the last note's release ends, seconds.
    pub length_s: f32,
}

fn degree_hz(def: &PieceDef, degree: i32, octave: i32) -> f32 {
    let len = def.scale.len().max(1) as i32;
    let step = def.scale.get(degree.rem_euclid(len) as usize).copied().unwrap_or(0) as i32;
    let semitones = step + 12 * (degree.div_euclid(len) + octave);
    def.root_hz * 2f32.powf(semitones as f32 / 12.0)
}

/// Writes one piece. Phrases follow A A' B A so a motif returns.
pub fn compose(def: &PieceDef, seed: u32) -> Piece {
    let beat = 60.0 / def.tempo_bpm.clamp(30.0, 200.0);
    let per_bar = def.beats_per_bar.clamp(2, 8);
    let tune = written(&def.tune);
    let bars = if tune.is_empty() { def.bars.clamp(2, 64) } else { tune.len().min(128) as u32 };
    let span = def.span.clamp(2, 24) as i32;
    let sub = def.subdivide.clamp(1, 4);
    let grid = beat / sub as f32;
    let phrase_bars = 2;
    let mut notes = Vec::new();
    let mut degree = span / 3;
    for bar in 0..bars {
        let phrase = (bar / phrase_bars) % 4;
        let letter = match phrase {
            2 => 1,
            _ => 0,
        };
        let in_phrase = bar % phrase_bars;
        // A' changes only its last bar.
        let variant = u32::from(phrase == 1 && in_phrase == phrase_bars - 1);
        let bar_start = bar as f32 * per_bar as f32 * beat;
        let chord = def.chords.get(bar as usize % def.chords.len().max(1)).map(|&c| i32::from(c));
        let root = chord.unwrap_or(0);
        if let Some(timbre) = def.bass {
            let fifth = if hash(seed ^ 0xba55, bar).is_multiple_of(3) { 4 } else { 0 };
            notes.push(Note {
                start_s: bar_start,
                length_s: per_bar as f32 * beat * 0.95,
                hz: degree_hz(def, root + fifth, -1),
                gain: 0.42,
                pan: 0.0,
                timbre,
                part: Part::Bass,
            });
        }
        if chord.is_some() {
            for (tone, pan) in [(2, -0.35), (4, 0.35)] {
                notes.push(Note {
                    start_s: bar_start,
                    length_s: per_bar as f32 * beat * 0.95,
                    hz: degree_hz(def, root + tone, 0),
                    gain: 0.3,
                    pan,
                    timbre: Timbre::Pad,
                    part: Part::Pad,
                });
            }
        }
        if let Some(timbre) = def.picking {
            // Thumb on the root, fingers over the upper chord tones; one pattern per piece.
            let patterns = [[0, 4, 7, 4, 9, 4, 7, 4], [0, 7, 4, 7, 2, 7, 4, 7], [0, 4, 9, 7, 4, 9, 7, 4]];
            let pattern = patterns[hash(seed, 0x91c4) as usize % patterns.len()];
            for eighth in 0..per_bar * 2 {
                let tone = pattern[eighth as usize % pattern.len()];
                notes.push(Note {
                    start_s: bar_start + eighth as f32 * beat * 0.5,
                    length_s: beat * 0.9,
                    hz: degree_hz(def, root + tone, -1),
                    gain: if eighth % 2 == 0 { 0.36 } else { 0.27 },
                    pan: -0.25,
                    timbre,
                    part: Part::Picking,
                });
            }
        }
        let mut beat_index = 0;
        if let Some(line) = tune.get(bar as usize) {
            for &(pitch, steps) in line {
                if beat_index >= per_bar * sub {
                    break;
                }
                let steps = steps.min(per_bar * sub - beat_index);
                if let Some(pitch) = pitch {
                    notes.push(Note {
                        start_s: bar_start + beat_index as f32 * grid,
                        length_s: steps as f32 * grid * 0.95,
                        hz: degree_hz(def, pitch.clamp(-14, 21), 0),
                        gain: if beat_index % sub == 0 { 0.72 } else { 0.6 },
                        pan: 0.12,
                        timbre: def.melody,
                        part: Part::Melody,
                    });
                }
                beat_index += steps;
            }
            // The written bar replaces the seeded walk below.
            beat_index = per_bar * sub;
        }
        while beat_index < per_bar * sub {
            let key = hash(seed ^ (letter * 0x51ed) ^ (variant * 0x2545), in_phrase * 16 * sub + beat_index);
            let held = 1 + (key >> 20) % 3;
            if unit(key, 1) < def.density.clamp(0.0, 1.0) {
                let moves = [-2, -1, -1, 0, 1, 1, 2];
                degree = (degree + moves[(key >> 4) as usize % moves.len()]).clamp(0, span - 1);
                // Phrase ends lean on the root so each phrase sounds closed.
                if in_phrase == phrase_bars - 1 && beat_index + held >= per_bar * sub {
                    degree = if degree > span / 2 { def.scale.len() as i32 } else { 0 };
                } else if let (Some(root), 0) = (chord, beat_index) {
                    // Downbeats land on a tone of the chord under them.
                    let len = def.scale.len().max(1) as i32;
                    let fits = |d: i32| matches!((d - root).rem_euclid(len), 0 | 2 | 4);
                    degree = [degree, degree - 1, degree + 1]
                        .into_iter()
                        .find(|&d| (0..span).contains(&d) && fits(d))
                        .unwrap_or(degree);
                }
                let start_s = bar_start + beat_index as f32 * grid;
                let pan = (unit(key, 3) - 0.5) * 0.6;
                notes.push(Note {
                    start_s,
                    length_s: held as f32 * grid * 0.9,
                    hz: degree_hz(def, degree, 0),
                    gain: 0.5 + unit(key, 2) * 0.3,
                    pan,
                    timbre: def.melody,
                    part: Part::Melody,
                });
                if held > 1 {
                    notes.push(Note {
                        start_s: start_s + beat * 0.5,
                        length_s: beat * 0.45,
                        hz: degree_hz(def, degree, 1),
                        gain: 0.16,
                        pan: -pan,
                        timbre: Timbre::Bell,
                        part: Part::Answer,
                    });
                }
            }
            beat_index += held;
        }
    }
    notes.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
    let end = notes.iter().map(|n| n.start_s + n.length_s).fold(0.0, f32::max);
    Piece { name: def.name.clone(), notes, length_s: end + crate::perform::RELEASE_S }
}

/// Decides when a piece plays; long silences separate pieces.
#[derive(Clone, Debug, PartialEq)]
pub struct Director {
    seed: u32,
    plays: u32,
    wait_s: f32,
    playing_s: f32,
    since_end_s: f32,
    boss: Option<Mood>,
    /// Mood the sounding piece was written for.
    current: Option<Mood>,
    /// Seconds the mood has been calm while a fight piece still plays.
    calm_s: f32,
    stop: bool,
}

/// A fight piece outlives the fight by this long before it is faded, seconds.
const FIGHT_LINGER_S: f32 = 6.0;

fn between(range: (f32, f32), key: u32) -> f32 {
    let (lo, hi) = (range.0.min(range.1).max(0.0), range.0.max(range.1).max(0.0));
    lo + (hi - lo) * unit(key, 0x6a09)
}

impl Director {
    pub fn new(table: &MusicTable, seed: u32) -> Self {
        Self {
            seed,
            plays: 0,
            wait_s: between(table.first_gap_s, hash(seed, 0xf1257)),
            playing_s: 0.0,
            since_end_s: f32::INFINITY,
            boss: None,
            current: None,
            calm_s: 0.0,
            stop: false,
        }
    }

    /// True once after the director decides the sounding piece should fade out.
    pub fn take_stop(&mut self) -> bool {
        std::mem::take(&mut self.stop)
    }

    pub fn plays(&self) -> u32 {
        self.plays
    }

    pub fn playing(&self) -> bool {
        self.playing_s > 0.0
    }

    /// Advances by `dt` seconds; returns a piece to start now.
    pub fn update(&mut self, table: &MusicTable, dt: f32, mood: Mood) -> Option<Piece> {
        if !dt.is_finite() || dt <= 0.0 {
            return None;
        }
        // A boss phase change cuts the current piece so the cue lands with the event.
        let phase_changed = mood.is_boss() && self.boss != Some(mood);
        self.boss = mood.is_boss().then_some(mood);
        if phase_changed {
            self.playing_s = 0.0;
            self.wait_s = 0.0;
        }
        let fight = mood == Mood::Combat || mood.is_boss();
        let fight_piece = self.current.is_some_and(|m| m == Mood::Combat || m.is_boss());
        if self.playing_s > 0.0 && fight && !fight_piece {
            // A fight breaks out over calm music: the fight piece cuts in.
            self.playing_s = 0.0;
            self.wait_s = 0.0;
        } else if self.playing_s > 0.0 && fight_piece && !fight {
            self.calm_s += dt;
            if self.calm_s >= FIGHT_LINGER_S {
                self.stop = true;
                self.playing_s = 0.0;
                self.current = None;
                self.wait_s = between(table.gap_s, hash(self.seed, self.plays));
                self.since_end_s = 0.0;
                return None;
            }
        } else {
            self.calm_s = 0.0;
        }
        if self.playing_s > 0.0 {
            self.playing_s -= dt;
            if self.playing_s <= 0.0 {
                self.wait_s = between(table.gap_s, hash(self.seed, self.plays));
                self.since_end_s = 0.0;
            }
            return None;
        }
        self.since_end_s += dt;
        self.wait_s -= dt;
        let combat_ready = (mood == Mood::Combat || mood.is_boss()) && self.since_end_s >= table.combat_gap_s;
        if self.wait_s > 0.0 && !combat_ready {
            return None;
        }
        let candidates: Vec<&PieceDef> =
            table.pieces.iter().filter(|p| p.moods.contains(&mood)).collect();
        if candidates.is_empty() {
            return None;
        }
        let main = table.main.as_deref().and_then(|name| candidates.iter().position(|p| p.name == name));
        let pool = candidates.len() + usize::from(main.is_some());
        let pick = hash(self.seed ^ 0x9e37, self.plays) as usize % pool;
        let def = match main {
            Some(theme) if self.plays == 0 || pick == candidates.len() => candidates[theme],
            _ => candidates[pick.min(candidates.len() - 1)],
        };
        let piece = compose(def, hash(self.seed, self.plays.wrapping_add(1)));
        self.plays = self.plays.wrapping_add(1);
        self.playing_s = piece.length_s;
        self.current = Some(mood);
        self.calm_s = 0.0;
        Some(piece)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn table() -> MusicTable {
        let def = |name: &str, moods: Vec<Mood>| PieceDef {
            name: name.into(),
            moods,
            root_hz: 220.0,
            scale: vec![0, 2, 4, 7, 9],
            tempo_bpm: 72.0,
            beats_per_bar: 4,
            bars: 8,
            density: 0.6,
            span: 8,
            melody: Timbre::Bell,
            bass: Some(Timbre::Pad),
            chords: Vec::new(),
            picking: None,
            subdivide: 1,
            tune: String::new(),
        };
        MusicTable {
            first_gap_s: (30.0, 90.0),
            gap_s: (300.0, 600.0),
            combat_gap_s: 60.0,
            main: None,
            pieces: vec![
                def("day", vec![Mood::Day]),
                def("night", vec![Mood::Night, Mood::Underground]),
                def("fight", vec![Mood::Combat]),
            ],
        }
    }

    /// Start times and pieces over `seconds` of a fixed mood.
    fn run(seed: u32, mood: Mood, seconds: f32) -> Vec<(f32, Piece)> {
        let table = table();
        let mut director = Director::new(&table, seed);
        let mut out = Vec::new();
        let dt = 0.05;
        for step in 0..(seconds / dt) as u32 {
            if let Some(piece) = director.update(&table, dt, mood) {
                out.push((step as f32 * dt, piece));
            }
        }
        out
    }

    #[test]
    fn scheduling_is_deterministic_for_a_seed() {
        let a = run(42, Mood::Day, 3600.0);
        assert!(a.len() >= 2, "an hour holds several pieces");
        assert_eq!(a, run(42, Mood::Day, 3600.0));
        assert_ne!(a, run(43, Mood::Day, 3600.0));
    }

    #[test]
    fn pieces_are_separated_by_the_silence_gap() {
        let table = table();
        let starts = run(7, Mood::Night, 4.0 * 3600.0);
        assert!(starts[0].0 >= table.first_gap_s.0 && starts[0].0 <= table.first_gap_s.1 + 0.1);
        for pair in starts.windows(2) {
            let silence = pair[1].0 - (pair[0].0 + pair[0].1.length_s);
            assert!(silence >= table.gap_s.0 - 0.2, "silence {silence}");
            assert!(silence <= table.gap_s.1 + 0.2, "silence {silence}");
            assert_eq!(pair[1].1.name, "night");
        }
    }

    #[test]
    fn combat_shortens_only_a_silence_that_is_already_long_enough() {
        let table = table();
        let mut director = Director::new(&table, 3);
        assert!(director.update(&table, 1.0, Mood::Combat).is_some(), "no piece before: combat starts at once");
        let length = director.playing_s;
        let mut t = 0.0;
        let mut next = None;
        while t < length + 200.0 {
            t += 0.5;
            if let Some(p) = director.update(&table, 0.5, Mood::Combat) {
                next = Some((t, p));
                break;
            }
        }
        let (t, piece) = next.expect("a second combat piece");
        assert_eq!(piece.name, "fight");
        assert!(t - length >= table.combat_gap_s - 0.6, "combat waited {}", t - length);
    }

    #[test]
    fn composed_notes_stay_in_scale_and_inside_the_piece() {
        let table = table();
        let def = &table.pieces[0];
        let piece = compose(def, 99);
        assert!(piece.notes.len() > 8);
        let allowed: Vec<f32> = (-12..36)
            .filter(|s: &i32| def.scale.contains(&(s.rem_euclid(12) as u8)))
            .map(|s| def.root_hz * 2f32.powf(s as f32 / 12.0))
            .collect();
        for note in &piece.notes {
            assert!(allowed.iter().any(|hz| (hz - note.hz).abs() < 0.01), "{} Hz off scale", note.hz);
            assert!(note.start_s + note.length_s <= piece.length_s);
        }
        assert_ne!(compose(def, 99), compose(def, 100));
    }
}
