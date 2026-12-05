//! Development-time music lab: measures, renders and tunes `assets/music.ron`.
//! It never runs in the game. Run from the repository root:
//!
//! `cargo run -p engine_audio --example music_lab -- report`
//! `cargo run -p engine_audio --example music_lab -- wav <dir>`
//! `cargo run -p engine_audio --example music_lab -- improve [piece]`
//!
//! `report` scores every piece against a target range per measure. `wav`
//! writes each piece at three intensities for listening. `improve` hill-climbs
//! a piece's numbers toward the targets and writes a proposal under
//! `docs/music/proposals/`; it never edits the asset. Listening scores in
//! `docs/music/ratings.ron` (`[("piece_name", 1..=5), ...]`) replace the
//! built-in targets with the ranges of the pieces scored 4 or 5, so each
//! listening pass moves what the next `improve` aims for.
use engine_audio::{compose, hash, render_piece, Mood, MusicTable, Part, Piece, PieceDef};
use std::error::Error;
use std::path::Path;

const TABLE: &str = "assets/music.ron";
const RATINGS: &str = "docs/music/ratings.ron";
const PROPOSALS: &str = "docs/music/proposals";
const RATE: u32 = 48_000;
const SEEDS: [u32; 3] = [11, 23, 47];
const NAMES: [&str; 8] = ["rate", "steps", "leaps", "range", "rest", "repeat", "bright", "fill_db"];
type Measures = [f32; 8];
type Targets = [(f32, f32); 8];

/// Calm play: unhurried stepwise melody with room to breathe.
const CALM: Targets = [(0.7, 1.8), (0.55, 1.0), (0.0, 0.1), (7.0, 17.0), (0.2, 0.55), (0.3, 0.75), (120.0, 1300.0), (2.0, 9.0)];
/// Fights: busier and denser, same melodic manners.
const DRIVE: Targets = [(1.4, 3.5), (0.5, 1.0), (0.0, 0.15), (7.0, 19.0), (0.05, 0.4), (0.3, 0.8), (120.0, 1300.0), (1.0, 9.0)];

fn drives(def: &PieceDef) -> bool {
    def.moods.iter().any(|m| matches!(m, Mood::Combat | Mood::Boss1 | Mood::Boss2 | Mood::Boss3))
}

fn rms_db(frames: &[[f32; 2]]) -> f32 {
    let sum: f64 = frames.iter().map(|f| f64::from(f[0] * f[0] + f[1] * f[1])).sum();
    10.0 * ((sum / (frames.len().max(1) * 2) as f64).max(1.0e-12)).log10() as f32
}

/// Zero-crossing rate as a rough brightness in hertz.
fn brightness(frames: &[[f32; 2]]) -> f32 {
    let crossings = frames.windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count();
    crossings as f32 * RATE as f32 / (2.0 * frames.len().max(1) as f32)
}

fn measure_piece(def: &PieceDef, piece: &Piece) -> Measures {
    let melody: Vec<_> = piece.notes.iter().filter(|n| n.part == Part::Melody).collect();
    let seconds = piece.length_s.max(1.0);
    let semis: Vec<f32> = melody.iter().map(|n| 12.0 * (n.hz / def.root_hz).log2()).collect();
    let moves: Vec<f32> = semis.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let share = |test: &dyn Fn(f32) -> bool| moves.iter().filter(|&&m| test(m)).count() as f32 / moves.len().max(1) as f32;
    let range = semis.iter().fold(f32::MIN, |a, &b| a.max(b)) - semis.iter().fold(f32::MAX, |a, &b| a.min(b));
    let sounding: f32 = melody.iter().map(|n| n.length_s).sum();
    let bar_s = 60.0 / def.tempo_bpm * def.beats_per_bar as f32;
    let mut bars: Vec<Vec<(i32, i32)>> = vec![Vec::new(); def.bars as usize + 1];
    for (note, semi) in melody.iter().zip(&semis) {
        let bar = ((note.start_s / bar_s) as usize).min(def.bars as usize);
        bars[bar].push((((note.start_s - bar as f32 * bar_s) * 8.0).round() as i32, semi.round() as i32));
    }
    let repeated = (1..bars.len()).filter(|&i| !bars[i].is_empty() && bars[..i].contains(&bars[i])).count();
    let quiet = render_piece(piece, 0.0, RATE);
    let full = render_piece(piece, 1.0, RATE);
    [
        melody.len() as f32 / seconds,
        share(&|m| m <= 2.5),
        share(&|m| m > 7.0),
        if melody.is_empty() { 0.0 } else { range },
        (1.0 - sounding / seconds).clamp(0.0, 1.0),
        repeated as f32 / def.bars.max(1) as f32,
        brightness(&full),
        rms_db(&full) - rms_db(&quiet),
    ]
}

/// Mean measures over the fixed seeds.
fn measure(def: &PieceDef) -> Measures {
    let mut mean = [0.0; 8];
    for seed in SEEDS {
        let m = measure_piece(def, &compose(def, seed));
        for (sum, value) in mean.iter_mut().zip(m) {
            *sum += value / SEEDS.len() as f32;
        }
    }
    mean
}

/// Distance outside each target range, in range widths; 0 is on target.
fn penalty(measures: &Measures, targets: &Targets) -> f32 {
    measures
        .iter()
        .zip(targets)
        .map(|(&m, &(lo, hi))| ((lo - m).max(0.0) + (m - hi).max(0.0)) / (hi - lo).max(1.0e-3))
        .sum()
}

/// Targets for calm and fight pieces: the built-in ranges, or the ranges of
/// the pieces the owner scored 4 or 5 when at least two of that kind exist.
fn targets(table: &MusicTable) -> Result<[Targets; 2], Box<dyn Error>> {
    let mut out = [CALM, DRIVE];
    let Ok(text) = std::fs::read_to_string(RATINGS) else { return Ok(out) };
    let ratings: Vec<(String, u8)> = ron::from_str(&text)?;
    for (kind, slot) in out.iter_mut().enumerate() {
        let liked: Vec<Measures> = table
            .pieces
            .iter()
            .filter(|def| usize::from(drives(def)) == kind)
            .filter(|def| ratings.iter().any(|(name, score)| *name == def.name && *score >= 4))
            .map(measure)
            .collect();
        if liked.len() < 2 {
            continue;
        }
        for (i, range) in slot.iter_mut().enumerate() {
            let lo = liked.iter().map(|m| m[i]).fold(f32::MAX, f32::min);
            let hi = liked.iter().map(|m| m[i]).fold(f32::MIN, f32::max);
            let slack = ((hi - lo) * 0.15).max(lo.abs() * 0.05);
            *range = (lo - slack, hi + slack);
        }
        println!("targets for {} pieces come from {} liked pieces", ["calm", "fight"][kind], liked.len());
    }
    Ok(out)
}

fn report(table: &MusicTable) -> Result<(), Box<dyn Error>> {
    let targets = targets(table)?;
    println!("{:<26}{:>8} {}", "piece", "penalty", NAMES.map(|n| format!("{n:>8}")).join(""));
    for def in &table.pieces {
        let m = measure(def);
        let t = &targets[usize::from(drives(def))];
        let cells: String = m
            .iter()
            .zip(t)
            .map(|(v, (lo, hi))| format!("{v:>7.2}{}", if v < lo || v > hi { '!' } else { ' ' }))
            .collect();
        println!("{:<26}{:>8.2} {cells}", def.name, penalty(&m, t));
    }
    println!("! marks a measure outside its target range");
    Ok(())
}

fn write_wav(path: &Path, frames: &[[f32; 2]]) -> std::io::Result<()> {
    let peak = frames.iter().flat_map(|f| f.iter()).fold(1.0e-6f32, |a, &b| a.max(b.abs()));
    let scale = 0.7 / peak * 32767.0;
    let bytes = frames.len() as u32 * 4;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for frame in frames {
        for sample in frame {
            out.extend_from_slice(&((sample * scale) as i16).to_le_bytes());
        }
    }
    std::fs::write(path, out)
}

/// One file per piece and intensity, each normalised to the same peak.
fn wav(table: &MusicTable, dir: &Path) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(dir)?;
    for def in &table.pieces {
        let piece = compose(def, SEEDS[0]);
        for intensity in [0.3, 0.65, 1.0] {
            let path = dir.join(format!("{}_i{:03}.wav", def.name, (intensity * 100.0) as u32));
            write_wav(&path, &render_piece(&piece, intensity, RATE))?;
        }
    }
    println!("wrote {} files to {}", table.pieces.len() * 3, dir.display());
    Ok(())
}

fn mutate(def: &PieceDef, key: u32) -> PieceDef {
    let roll = |salt: u32| hash(key, salt) as f32 / u32::MAX as f32;
    let mut next = def.clone();
    match hash(key, 1) % 4 {
        0 => next.tempo_bpm = (def.tempo_bpm * (0.92 + 0.16 * roll(2))).clamp(40.0, 140.0).round(),
        1 => next.density = ((def.density + (roll(3) - 0.5) * 0.16).clamp(0.2, 0.95) * 100.0).round() / 100.0,
        2 => next.span = (def.span as i32 + if roll(4) < 0.5 { -1 } else { 1 }).clamp(5, 12) as u32,
        _ if !def.chords.is_empty() => {
            let at = hash(key, 5) as usize % def.chords.len();
            next.chords[at] = [0, 3, 4, 5, 1, 6][hash(key, 6) as usize % 6];
        }
        _ => {}
    }
    next
}

fn improve(table: &MusicTable, only: Option<&str>) -> Result<(), Box<dyn Error>> {
    let targets = targets(table)?;
    std::fs::create_dir_all(PROPOSALS)?;
    for (index, def) in table.pieces.iter().enumerate() {
        if only.is_some_and(|name| name != def.name) {
            continue;
        }
        let t = &targets[usize::from(drives(def))];
        let start = penalty(&measure(def), t);
        let (mut best, mut best_penalty) = (def.clone(), start);
        for step in 0..120 {
            if best_penalty <= 0.0 {
                break;
            }
            let candidate = mutate(&best, hash(index as u32 + 1, step));
            let p = penalty(&measure(&candidate), t);
            if p < best_penalty {
                (best, best_penalty) = (candidate, p);
            }
        }
        if best_penalty < start {
            let path = Path::new(PROPOSALS).join(format!("{}.ron", def.name));
            std::fs::write(&path, ron::ser::to_string_pretty(&best, ron::ser::PrettyConfig::default())?)?;
            println!("{:<26} penalty {start:.2} -> {best_penalty:.2}  {}", def.name, path.display());
        } else {
            println!("{:<26} penalty {start:.2}  no better variant found", def.name);
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let table: MusicTable = ron::from_str(&std::fs::read_to_string(TABLE)?)?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["report"] => report(&table),
        ["wav", dir] => wav(&table, Path::new(dir)),
        ["improve"] => improve(&table, None),
        ["improve", name] => improve(&table, Some(name)),
        _ => Err("usage: music_lab report | wav <dir> | improve [piece]".into()),
    }
}
