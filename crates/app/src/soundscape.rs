//! Footsteps, ambience beds and music, driven from the listener's surroundings.
pub(crate) mod ambience;
mod fauna;
pub mod footsteps;
mod occlusion;
pub(crate) mod probe;
pub(crate) mod voice;

use crate::audio::{Audio, Contact, Director, Mood, MusicTable};
use crate::player::Player;
use crate::world::{self, DayNightCycle, World};
use engine_content::BlockId;
use glam::{IVec3, Vec3, Vec3Swizzles};
use std::sync::LazyLock;

const MUSIC_TABLE: &str = include_str!("../../../assets/music.ron");
static MUSIC: LazyLock<Option<MusicTable>> = LazyLock::new(|| ron::from_str(MUSIC_TABLE).ok());
/// A living boss this close (metres) selects the phase music.
const BOSS_RADIUS_M: f32 = 40.0;
/// Work added per block set or broken; three in quick succession reach `WORK_MOOD`.
const WORK_PER_BLOCK: f32 = 0.22;
/// Work above this selects building music.
const WORK_MOOD: f32 = 0.6;
/// Time constant of the work decay, seconds.
const WORK_FADE_S: f32 = 30.0;
/// A living enemy this close (metres) counts as combat for music.
const COMBAT_RADIUS_M: f32 = 20.0;

/// Plays `event`, muffled by the solid cells between it and the listener.
pub fn play_event(audio: &mut Audio, world: &World, event: crate::audio::Event, eye_m: Vec3, forward: Vec3) {
    let blocked = event.pos.map_or(0.0, |at| occlusion::between(|c| world.get(c), eye_m, at, world.voxel_scale.meters()));
    audio.play_occluded(event, eye_m, forward, blocked);
}

/// Plays a contact sound, muffled by the solid cells between it and the listener.
#[allow(clippy::too_many_arguments)]
pub fn contact_event(audio: &mut Audio, world: &World, contact: Contact, surface: crate::audio::Surface, pos: Option<Vec3>, gain: f32, seed: u32, eye_m: Vec3, forward: Vec3) {
    let blocked = pos.map_or(0.0, |at| occlusion::between(|c| world.get(c), eye_m, at, world.voxel_scale.meters()));
    audio.contact_occluded(contact, surface, pos, gain, seed, eye_m, forward, blocked);
}

#[derive(Default)]
pub struct Soundscape {
    steps: footsteps::Tracker,
    mood: Option<Mood>,
    /// World seed the director was made for; a new world restarts the schedule.
    director: Option<(u32, Director)>,
    /// Recent block work, raised by each block set or broken and decaying over
    /// about half a minute; it selects building music and fills the piece.
    work: f32,
    dig_contacts: u32,
    strikes: u32,
    /// Frame counter that varies each animal's call roll.
    calls: u32,
}

/// Grazers past this distance (metres) are not heard calling.
const CALL_RADIUS_M: f32 = 32.0;
/// Mean seconds between one animal's calls.
const CALL_EVERY_S: f32 = 11.0;

/// Listener yaw in turns clockwise from -z, the frame placed animal calls pan in.
fn listener_yaw(forward: Vec3) -> f32 {
    (forward.x.atan2(-forward.z) / std::f32::consts::TAU).rem_euclid(1.0)
}

/// Rain strength from storm clouds, matching the wet-surface response in `material_studio`.
fn rain(cumulonimbus: f32) -> f32 {
    ((cumulonimbus - 0.10) / 0.65).clamp(0.0, 1.0)
}

impl Soundscape {
    /// Plays a block breaking or being set down, in its material's voice.
    pub fn block(&mut self, audio: &mut Audio, contact: Contact, block: BlockId, cell: IVec3, world: &World, eye_m: Vec3, forward: Vec3) {
        let at = (cell.as_vec3() + Vec3::splat(0.5)) * world.voxel_scale.meters();
        self.strikes = self.strikes.wrapping_add(1);
        self.work = (self.work + WORK_PER_BLOCK).min(1.5);
        let seed = crate::audio::hash(world.seed ^ self.strikes, cell.x as u32 ^ (cell.z as u32).rotate_left(16));
        contact_event(audio, world, contact, footsteps::surface(block), Some(at), 1.0, seed, eye_m, forward);
    }

    /// Grazers near the listener call at random, each on its own roll.
    fn animal_calls(&mut self, audio: &mut Audio, world: &World, eye_m: Vec3, forward: Vec3, dt: f32) {
        self.calls = self.calls.wrapping_add(1);
        let chance = dt / CALL_EVERY_S;
        for (i, e) in world.adventure.enemies.iter().enumerate() {
            if e.health <= 0.0 || e.pos.distance_squared(eye_m) > CALL_RADIUS_M * CALL_RADIUS_M {
                continue;
            }
            let Some(pitch) = e.call_pitch() else { continue };
            let roll = crate::audio::hash(world.seed ^ self.calls, i as u32) as f32 / u32::MAX as f32;
            if roll < chance {
                let event = crate::audio::Event { cue: crate::audio::Cue::Bleat, pos: Some(e.pos), gain: 0.55, pitch };
                play_event(audio, world, event, eye_m, forward);
                crate::egui_ui::subtitles::note(&event, eye_m, forward);
            }
        }
    }

    /// Plays a contact sound if the viewmodel reached contact while working a block.
    pub fn dig(&mut self, audio: &mut Audio, target: Option<(IVec3, BlockId)>, contacts: u32, world: &World, eye_m: Vec3, forward: Vec3) {
        let landed = contacts.wrapping_sub(self.dig_contacts) as i32 > 0;
        self.dig_contacts = contacts;
        if landed && let Some((cell, block)) = target {
            self.block(audio, Contact::Hit, block, cell, world, eye_m, forward);
        }
    }

    pub fn skip_dig_contacts(&mut self, contacts: u32) {
        self.dig_contacts = contacts;
    }

    pub fn tick(&mut self, audio: &mut Audio, world: &mut World, player: &Player, day_night: &DayNightCycle, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let mut trace = crate::gameplay_trace::Trace::new();
        let meters = world.voxel_scale.meters();
        let eye = player.eye(world.voxel_scale);
        let (eye_m, forward) = (eye * meters, player.forward_dir());
        let gait = footsteps::Gait {
            phase: player.walk_phase(),
            on_ground: player.on_ground,
            flying: player.flying,
            swimming: player.swimming,
            crouch: player.crouch_t,
        };
        if let Some((gain, stride)) = self.steps.advance(gait) {
            let feet = (player.pos - Vec3::Y * 0.05).floor().as_ivec3();
            let wading = world.get(feet + glam::IVec3::Y) == engine_content::BlockId::Water;
            let surface = if wading { crate::audio::Surface::Water } else { footsteps::surface(world.get(feet)) };
            audio.footstep(surface, None, gain, crate::audio::hash(world.seed, stride), eye_m, forward);
        }
        self.animal_calls(audio, world, eye_m, forward, dt);
        trace.mark("soundscape-contacts");
        audio.set_listener_yaw(listener_yaw(forward));
        let sample = world.adventure.location.reading();
        trace.mark("soundscape-probe-handoff");
        if let Some(sample) = sample {
            let mut around = sample.around;
            let mut base_voice = sample.voice;
            around.submerged = f32::from(u8::from(player.underwater));
            let weather_at_eye = crate::world::synoptic::controls_at(
                day_night.cloud_controls(),
                Some(world.sample_config()),
                (player.precise_eye(world.voxel_scale) * f64::from(meters)).xz(),
                crate::world::synoptic::days(day_night),
                day_night.weather_seed(),
            );
            let clouds = weather_at_eye.cumulonimbus;
            let daylight = day_night.lighting_at(crate::planet::local_time(world.world_type,
                player.precise_eye(world.voxel_scale) * f64::from(meters), day_night)).daylight;
            let dusk = world.world_type.realm() == Some(engine_voxel::RealmKind::Gloaming);
            let weather = ambience::Weather { rain: rain(clouds), storm: clouds.clamp(0.0, 1.0), night: if dusk { 0.8 } else { 1.0 - daylight } };
            let profile = match world.world_type {
                engine_voxel::WorldType::Planet => ambience::PLANET_AIR,
                engine_voxel::WorldType::Nether | engine_voxel::WorldType::Hall | engine_voxel::WorldType::Manyfold => ambience::VOID_AIR,
                engine_voxel::WorldType::Realm(kind) if !kind.has_sky() => ambience::VOID_AIR,
                _ => ambience::EARTH_AIR,
            };
            let mut levels = ambience::levels(&around, &weather, profile);
            // Lively refuges sound fuller, while blight quiets the same local
            // birds and insects. Keep water, rain and physical wind audible.
            let density = world.adventure.mana_density();
            let life = if density < world::adventure::affinity::BLIGHT_BELOW { 0.25 }
                else { 0.85 + sample.place.vitality * 0.35 };
            base_voice.birds = (base_voice.birds * life).min(1.0);
            base_voice.frogs = (base_voice.frogs * life).min(1.0);
            levels[crate::audio::Bed::Insects as usize] *= life;
            levels[crate::audio::Bed::Wind as usize] *= 1.0 - sample.place.vitality * 0.15;
            let airflow = crate::world::wind_at(day_night, Some(world.sample_config()),
                (player.precise_eye(world.voxel_scale) * f64::from(meters)).xz());
            let wind = airflow.length();
            audio.set_wind_bearing((wind >= 0.2).then(|| {
                listener_yaw(Vec3::new(-airflow.x, 0.0, -airflow.y))
            }));
            // Real m/s: a breeze fills the bed by about 8 m/s; gale to eyewall raises its pitch.
            levels[crate::audio::Bed::Wind as usize] *= engine_content::wind_scale::wind_scale().row(wind).bed;
            // The body's own speed through air is wind in the ears: silent at a
            // sprint, building through slides, wall runs and falls. Heard in
            // caves too, never under water or in vacuum.
            let own_speed = player.vel.length() * meters;
            let rush = ((own_speed - 8.0) / 16.0).clamp(0.0, 1.0);
            let rush = rush * rush * (3.0 - 2.0 * rush)
                * ambience::air(profile, around.altitude_m) * (1.0 - around.submerged);
            let bed = &mut levels[crate::audio::Bed::Wind as usize];
            *bed = bed.max(0.8 * rush);
            audio.set_wind_force(engine_content::wind_scale::wind_scale().row(wind).force.max(0.35 * rush));
            if world.orbital.express.ride.is_some() {
                // Sealed cabin: the drive carries, outside beds fall to a trace.
                for level in &mut levels { *level *= 0.15; }
                levels[crate::audio::Bed::Drive as usize] = 1.0;
            }
            let (resonance, instability) = world::adventure::hedrons::hum(world, player.precise_eye(world.voxel_scale).as_vec3() * meters);
            levels[crate::audio::Bed::Resonance as usize] = resonance;
            audio.set_resonance(instability);
            audio.set_ambience(levels);
            audio.set_space(ambience::space(&around));
            audio.set_air(ambience::air(profile, around.altitude_m));
            audio.set_submerged(around.submerged);
            let (voice, placement) = fauna::voice(
                base_voice,
                &fauna::Listening {
                    daylight,
                    underground: around.underground.max(around.submerged),
                    rain: weather.rain,
                    air: ambience::air(profile, around.altitude_m),
                },
                &around,
                listener_yaw(forward),
            );
            audio.set_fauna(voice, placement);
            let vitals = &world.adventure;
            audio.set_strain(1.0 - (vitals.health / vitals.max_health().max(1.0)).clamp(0.0, 1.0));
            let combat = world.adventure.enemies.iter().any(|e| {
                e.health > 0.0 && e.pos.distance_squared(eye_m) < COMBAT_RADIUS_M * COMBAT_RADIUS_M
            });
            let boss = crate::world::adventure::boss_music_phase(&world.adventure.enemies, eye_m, BOSS_RADIUS_M);
            self.work *= (-dt / WORK_FADE_S).exp();
            let work = self.work.min(1.0);
            let stride = (player.vel.length() * meters / 6.0).clamp(0.0, 1.0);
            let strain = 1.0 - (vitals.health / vitals.max_health().max(1.0)).clamp(0.0, 1.0);
            // Calm play fills with work and travel; a fight starts full and peaks as health drops.
            audio.set_music_intensity(if combat || boss.is_some() {
                0.7 + 0.3 * strain
            } else {
                0.3 + 0.45 * work + 0.25 * stride
            });
            self.mood = Some(if let Some(phase) = boss {
                [Mood::Boss1, Mood::Boss2, Mood::Boss3][usize::from(phase).min(2)]
            } else if combat {
                Mood::Combat
            } else if self.work > WORK_MOOD {
                Mood::Building
            } else if around.underground > 0.5 {
                Mood::Underground
            } else if daylight < 0.35 {
                Mood::Night
            } else {
                Mood::Day
            });
        } else {
            // A previous grove or cave must not remain audible after travel.
            audio.set_ambience([0.0; crate::audio::BED_COUNT]);
            audio.set_fauna(Default::default(), Default::default());
        }
        trace.mark("soundscape-mix");
        let (Some(table), Some(mood)) = (MUSIC.as_ref(), self.mood) else { return };
        if self.director.as_ref().is_none_or(|(seed, _)| *seed != world.seed) {
            self.director = Some((world.seed, Director::new(table, world.seed)));
        }
        if let Some((_, director)) = self.director.as_mut() {
            let piece = director.update(table, dt, mood);
            if director.take_stop() {
                audio.stop_music();
            }
            if let Some(piece) = piece {
                audio.start_music(piece);
            }
        }
        trace.mark("soundscape-music");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_ron_parses_with_a_piece_for_every_mood() {
        let table: MusicTable = ron::from_str(MUSIC_TABLE).expect("assets/music.ron");
        for mood in [Mood::Day, Mood::Night, Mood::Underground, Mood::Combat, Mood::Building, Mood::Boss1, Mood::Boss2, Mood::Boss3] {
            assert!(table.pieces.iter().any(|p| p.moods.contains(&mood)), "{mood:?}");
        }
        assert!(table.gap_s.0 >= 60.0, "pieces are separated by long silences");
        for def in &table.pieces {
            let piece = crate::audio::compose(def, 1);
            assert!(!piece.notes.is_empty() && piece.length_s < 240.0, "{}", def.name);
            assert!(def.scale.windows(2).all(|w| w[0] < w[1]) && def.scale.iter().all(|s| *s < 12), "{}", def.name);
        }
    }

    #[test]
    fn listener_yaw_turns_clockwise_from_north() {
        assert!((listener_yaw(Vec3::new(0.0, 0.0, -1.0))).abs() < 1e-6);
        assert!((listener_yaw(Vec3::new(1.0, 0.0, 0.0)) - 0.25).abs() < 1e-6);
        assert!((listener_yaw(Vec3::new(0.0, 0.0, 1.0)) - 0.5).abs() < 1e-6);
        assert!((listener_yaw(Vec3::new(-1.0, 0.0, 0.0)) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn rain_starts_with_storm_clouds() {
        assert_eq!(rain(0.0), 0.0);
        assert_eq!(rain(0.02), 0.0);
        assert!(rain(0.5) > 0.5);
        assert_eq!(rain(1.0), 1.0);
    }
}
