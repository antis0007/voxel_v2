//! Complete authoritative gameplay images. Transient combat and machinery state
//! travel alongside the existing bounded subsystem checkpoint formats.
use super::*;
use super::replication::{components::{self, SnapshotSections}, words};
use crate::world::{adventure::Adventure,expedition::Expedition,inventory::SurvivalInventory};
use std::io::Write;
use engine_netcode::wire::{put_bits, put_f32q, put_u64, Reader, WireError};
use std::f32::consts::{FRAC_PI_2, PI};
const CONTROLS_MAX: usize = 64;
const QUAT_LIMIT: f32 = 0.70711;
/// Compact `Controls` message (tag 30). Yaw and pitch are 16-bit quantised, damage is in
/// quarter steps; body position is raw f32 and velocity is i16 at 1/256.
pub(super) fn controls_to_bytes(c: &Controls) -> Vec<u8> {
    let mut out = vec![AppTag::ControlsBin.byte()];
    let bools = [c.cast, c.cycle, c.dash, c.interact, c.alt, c.ctrl, c.forward, c.back, c.left, c.right,
        c.jump, c.sprint, c.sneak, c.flying, c.mine, c.place, c.use_secondary];
    let mut flags = bools.iter().enumerate().fold(0u64, |a, (i, &b)| a | (u64::from(b) << i));
    if c.body.is_some() { flags |= 1 << 17; }
    put_bits(&mut out, flags, 3);
    out.push(c.slot);
    put_u64(&mut out, c.seq);
    put_f32q(&mut out, (c.yaw + PI).rem_euclid(2.0 * PI) - PI, -PI, PI, 16);
    put_f32q(&mut out, c.pitch, -FRAC_PI_2, FRAC_PI_2, 16);
    let q = c.gravity_frame;
    if q == glam::Quat::IDENTITY || !q.is_finite() || q.length_squared() < 1e-6 {
        out.push(0);
    } else {
        let a = q.normalize().to_array();
        let big = (0..4).fold(0, |m, i| if a[i].abs() > a[m].abs() { i } else { m });
        let sign = if a[big] < 0.0 { -1.0 } else { 1.0 };
        out.push(0x80 | big as u8);
        for i in (0..4).filter(|&i| i != big) {
            put_f32q(&mut out, a[i] * sign, -QUAT_LIMIT, QUAT_LIMIT, 16);
        }
    }
    put_u64(&mut out, u64::from(c.block));
    put_bits(&mut out, u64::from(c.ack), 2);
    out.push((c.damage.max(0.0) * 4.0).round().min(255.0) as u8);
    if let Some((pos, vel)) = c.body {
        pos.iter().for_each(|p| put_bits(&mut out, u64::from(p.to_bits()), 4));
        vel.iter().for_each(|v| put_bits(&mut out, u64::from((((*v * 256.0).round()).clamp(-32768.0, 32767.0) as i16) as u16), 2));
    }
    out
}
pub(super) fn controls_from_bytes(bytes: &[u8]) -> Result<Controls, WireError> {
    if bytes.len() > CONTROLS_MAX { return Err(WireError("controls too long")); }
    let mut r = Reader::new(bytes);
    if r.u8()? != AppTag::ControlsBin.byte() { return Err(WireError("wrong tag")); }
    let flags = r.bits(3)?;
    if flags >> 18 != 0 { return Err(WireError("unknown flags")); }
    let bit = |i: u32| flags & (1 << i) != 0;
    let mut c = Controls {
        cast: bit(0), cycle: bit(1), dash: bit(2), interact: bit(3), alt: bit(4), ctrl: bit(5),
        forward: bit(6), back: bit(7), left: bit(8), right: bit(9), jump: bit(10), sprint: bit(11),
        sneak: bit(12), flying: bit(13), mine: bit(14), place: bit(15), use_secondary: bit(16),
        ..Controls::default()
    };
    c.slot = r.u8()?;
    c.seq = r.u64()?;
    c.yaw = r.f32q(-PI, PI, 16)?;
    c.pitch = r.f32q(-FRAC_PI_2, FRAC_PI_2, 16)?;
    let g = r.u8()?;
    if g != 0 {
        if g & 0x7c != 0 || g & 0x80 == 0 { return Err(WireError("bad gravity frame")); }
        let big = usize::from(g & 3);
        let mut a = [0.0f32; 4];
        for i in (0..4).filter(|&i| i != big) { a[i] = r.f32q(-QUAT_LIMIT, QUAT_LIMIT, 16)?; }
        let rest: f32 = a.iter().map(|v| v * v).sum();
        a[big] = (1.0 - rest).max(0.0).sqrt();
        c.gravity_frame = glam::Quat::from_array(a).normalize();
    }
    c.block = r.u32()?;
    c.ack = r.bits(2)? as u16;
    c.damage = f32::from(r.u8()?) / 4.0;
    if bit(17) {
        let mut pos = [0.0f32; 3];
        let mut vel = [0.0f32; 3];
        for p in &mut pos {
            *p = f32::from_bits(r.bits(4)? as u32);
            if !p.is_finite() { return Err(WireError("non-finite position")); }
        }
        for v in &mut vel { *v = f32::from(r.bits(2)? as u16 as i16) / 256.0; }
        c.body = Some((pos, vel));
    }
    if !r.done() { return Err(WireError("trailing bytes")); }
    Ok(c)
}
pub const MAX_IMAGE:usize=16*1024*1024;
pub struct Target {pub id:PlayerId,pub feet:Vec3,pub min:Vec3,pub max:Vec3,pub alive:bool}
pub struct Hit {pub id:PlayerId,pub amount:f32,pub direction:Vec3}
pub struct ContextFrame {pub actor:PlayerId,pub players:Vec<Target>,pub shared_tick:bool,pub damage:Vec<Hit>,
    pub contacts:Vec<(PlayerId,super::audio_events::ContactEvent)>,pub creature_tick:u64}
impl ContextFrame {
    pub fn owns(&self,pos:Vec3)->bool {
        self.players.iter().min_by(|a,b| b.alive.cmp(&a.alive)
            .then_with(|| a.feet.distance_squared(pos).total_cmp(&b.feet.distance_squared(pos)))
            .then_with(|| a.id.cmp(&b.id)))
            .is_none_or(|p|p.id==self.actor)
    }

    pub fn opponents(&self) -> impl Iterator<Item = &Target> {
        self.players.iter().filter(|player| player.id != self.actor && player.alive)
    }
}
#[derive(Serialize,Deserialize,Default)]
pub struct Personal {
    pub adventure:Adventure,
    pub inventory:SurvivalInventory,
    pub expedition:Expedition,
    #[serde(skip)]
    pub progression: world::progression::State,
    /// Records and goal track; saved beside `progression` in the player record.
    #[serde(skip)]
    pub stats: world::stats::State,
    #[serde(skip)]
    pub goals: world::goals::State,
    #[serde(skip)]
    pub ride: Option<world::travel::Ride>,
    #[serde(skip)]
    cast: Option<world::travel::fishing::Cast>,
    #[serde(skip)]
    last_colour: Option<u32>,
    pub focus:Option<IVec3>,
    pub bench:Option<IVec3>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    realm_spawns: BTreeMap<String, Vec3>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    realm_hell_spawns: BTreeMap<String, world::spawn::Binding>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    realm_recovery: BTreeMap<String, world::spawn::RealmSpawn>,
}
impl Personal {
    pub(super) fn transfer_spawn(&mut self, source: &str, target: &World, arrival_m: Vec3) {
        for (realm, point) in std::mem::take(&mut self.realm_spawns) {
            if point.is_finite() {
                self.realm_recovery.entry(realm).or_default().point.get_or_insert(point);
            }
        }
        for (realm, binding) in std::mem::take(&mut self.realm_hell_spawns) {
            self.realm_recovery.entry(realm).or_default().binding = binding;
        }
        let mut destination = self.realm_recovery.remove(target.regions.view.session_name()).unwrap_or_default();
        let previous = self.adventure.realm_spawn();
        if previous.point.is_some() || previous.binding.bed.is_some() || previous.binding.arrival.is_some() {
            self.realm_recovery.insert(source.to_owned(), previous);
        }
        destination.on_arrival(target, arrival_m, false);
        self.adventure.set_realm_spawn(destination);
    }

    /// The shared creature/encounter ledger and dropped items never become a
    /// player's private copy. Calling twice restores the original mounted actor.
    pub fn swap(&mut self,w:&mut World) {
        self.adventure.swap_multiplayer_shared(&mut w.adventure);
        std::mem::swap(&mut self.adventure,&mut w.adventure);
        std::mem::swap(&mut self.inventory.dropped,&mut w.inventory.dropped);
        std::mem::swap(&mut self.inventory,&mut w.inventory);
        if w.inventory.balance != w.rules.stacks { w.inventory.migrate_balance(w.rules.stacks); }
        std::mem::swap(&mut self.expedition,&mut w.expedition);
        std::mem::swap(&mut self.progression, &mut w.progression);
        std::mem::swap(&mut self.stats, &mut w.stats);
        std::mem::swap(&mut self.goals, &mut w.goals);
        std::mem::swap(&mut self.ride, &mut w.travel.riding);
        std::mem::swap(&mut self.cast, &mut w.travel.cast);
        std::mem::swap(&mut self.last_colour, &mut w.travel.last_colour);
        world::progression::study::restore_spells(w);
        std::mem::swap(&mut self.focus,&mut w.factory.focus);
        std::mem::swap(&mut self.bench,&mut w.factory.bench);
        // Kit counters belong to the mounted inventory, not the shared factory.
        for kind in world::factory::Kind::ALL {
            w.factory.kits[kind as usize] = w.inventory.count_item(world::inventory::Item::Block(kind.block()));
        }
        crate::world::containers::refresh(w);
    }
}
pub fn pack<T:Serialize>(value:&T)->Result<Vec<u8>> {
    let text=ron::to_string(value)?;
    compress_image(text.as_bytes())
}
pub fn unpack<T:serde::de::DeserializeOwned>(bytes:&[u8])->Result<T> {unpack_limit(bytes,MAX_IMAGE)}
pub fn unpack_limit<T:serde::de::DeserializeOwned>(bytes:&[u8],limit:usize)->Result<T> {
    let decoded = expand_image(bytes, limit)?;
    Ok(ron::from_str(std::str::from_utf8(&decoded)?)?)
}

pub(super) fn compress_image(raw: &[u8]) -> Result<Vec<u8>> {
    ensure!(raw.len() <= MAX_IMAGE, "gameplay image exceeds budget");
    log_digest("send", raw);
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(raw)?;
    let bytes = encoder.finish()?;
    ensure!(bytes.len() <= engine_net::transfer::MAX_TRANSFER, "compressed image exceeds budget");
    Ok(bytes)
}

pub(super) fn expand_image(bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    ensure!(bytes.len() <= MAX_IMAGE, "oversized gameplay image");
    let mut decoded = Vec::new();
    flate2::read::ZlibDecoder::new(bytes).take(limit as u64 + 1).read_to_end(&mut decoded)?;
    ensure!(decoded.len() <= limit, "expanded gameplay image exceeds budget");
    log_digest("recv", &decoded);
    Ok(decoded)
}
/// Latest edited-terrain hash, published by the world owner (only when `--multiplayer-digest`); 0 = unset.
pub static EDITED_TERRAIN_DIGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Prints a gameplay checksum per image when `--multiplayer-digest` is given (default off).
fn log_digest(side: &str, raw: &[u8]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    let terrain = EDITED_TERRAIN_DIGEST.load(Ordering::Relaxed);
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if !*ON.get_or_init(|| std::env::args().any(|a| a == "--multiplayer-digest")) { return; }
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    eprintln!("[multiplayer] {side} {}", super::digest::digest_line(n, terrain, super::digest::gameplay_digest(raw)));
}
#[derive(Serialize)]
struct ImageRef<'a> {
    caches: Vec<u8>, block_data: Vec<u8>, rules: Vec<u8>,
    version:u32, command_ack:u64, body:&'a Player, day:DayNightCycle, adventure:&'a Adventure, inventory:&'a SurvivalInventory, expedition:&'a Expedition,
    factory:&'a world::factory::Factory, parts:Vec<Vec<u8>>, water:Vec<(IVec3,u8,glam::Vec2)>,
    others:Vec<&'a Adventure>,
    farming:Vec<u8>, travel:Vec<u8>,
    progression: Vec<u8>,
    industry:Vec<u8>,
    manyfold_weight: crate::manyfold::Weight,
}
#[derive(Deserialize)]
pub struct Image {
    #[serde(default)]
    caches: Vec<u8>,
    #[serde(default)]
    block_data: Vec<u8>,
    #[serde(default)]
    rules: Vec<u8>,
    version:u32, pub command_ack:u64, body:Player, day:DayNightCycle, adventure:Adventure, inventory:SurvivalInventory, expedition:Expedition,
    factory:world::factory::Factory, parts:Vec<Vec<u8>>, water:Vec<(IVec3,u8,glam::Vec2)>,
    others:Vec<Adventure>,
    #[serde(default)]
    industry:Vec<u8>,
    #[serde(default)]
    farming:Vec<u8>,
    #[serde(default)]
    travel:Vec<u8>,
    #[serde(default)]
    progression: Vec<u8>,
    #[serde(default)]
    manyfold_weight: crate::manyfold::Weight,
}
pub fn capture<'a>(w:&'a World, body:&'a Player, day:&DayNightCycle, command_ack:u64, others:Vec<&'a Adventure>)->Result<Vec<u8>> {
    static DIGEST_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *DIGEST_ON.get_or_init(|| std::env::args().any(|a| a == "--multiplayer-digest")) {
        let cells: Vec<(IVec3, Vec<u16>)> = w.chunks.iter()
            .map(|(c, ch)| (*c, ch.blocks.iter().map(|b| b.as_u32() as u16).collect())).collect();
        let h = super::digest::terrain_digest(cells.iter().map(|(c, v)| (*c, v.as_slice())));
        EDITED_TERRAIN_DIGEST.store(h, std::sync::atomic::Ordering::Relaxed);
    }
    pack(&capture_image(w,body,day,command_ack,others)?)
}
/// Raw RON text of the gameplay image, uncompressed; for cheap change detection.
pub fn capture_text(w:&World, body:&Player, day:&DayNightCycle)->Result<String> {
    Ok(ron::to_string(&capture_image(w,body,day,0,Vec::new())?)?)
}
/// FNV-1a hash and byte length of `capture_text`; deterministic, no clock.
pub fn save_mark(w:&World, body:&Player, day:&DayNightCycle)->Result<(u64,usize)> {
    let t = capture_text(w,body,day)?;
    let mut h:u64 = 0xcbf29ce484222325;
    for b in t.as_bytes() { h ^= *b as u64; h = h.wrapping_mul(0x100000001b3); }
    Ok((h,t.len()))
}
fn capture_image<'a>(w:&'a World, body:&'a Player, day:&DayNightCycle, command_ack:u64, others:Vec<&'a Adventure>)->Result<ImageRef<'a>> {
    let SnapshotSections { parts, block_data, caches, farming, travel } = components::capture_snapshot(w);
    let snapshot=w.water_levels.snapshot_all();
    let mut water:Vec<_>=snapshot.iter().map(|(&p,&v)|(p,v,w.water_levels.velocity(p))).collect();
    water.sort_by_key(|(p,_,_)|p.to_array());
    let mut industry=Vec::new();w.industry.encode(&mut industry);
    Ok(ImageRef{caches,block_data,rules:w.rules.encode(),version:1,command_ack,body,day:*day,adventure:&w.adventure,inventory:&w.inventory,expedition:&w.expedition,
        factory:&w.factory,parts,water,others,industry,farming,travel,
        progression: world::progression::sidecar::encode(&w.progression, &w.inventory),
        manyfold_weight:w.manyfold_weight})
}
impl Image {
    pub fn apply(self,w:&mut World,p:&mut Player,day:&mut DayNightCycle,blocks:&mut HashSet<IVec3>,chunks:&mut HashSet<IVec3>)->Result<()> {
        ensure!(self.version==1 && self.others.len()<=16,"invalid gameplay image schema");
        ensure!(self.adventure.enemies.len()<=512 && self.adventure.projectiles.len()<=4096
            && self.factory.nodes.len()<=crate::world::factory::MAX_ASSEMBLIES && self.inventory.dropped.len()<=1024 && self.water.len()<=262144,"gameplay entity budget exceeded");
        // Decode every component before publishing any of them.
        let industry=if self.industry.is_empty(){world::industry::State::default()}else{words(&self.industry,|r|world::industry::State::decode(&mut ||r()))?};
        let components = components::prepare_snapshot(
            &SnapshotSections {
                parts: self.parts,
                block_data: self.block_data,
                caches: self.caches,
                farming: self.farming,
                travel: self.travel,
            },
            w,
            &self.inventory,
        )?;
        let progression = if self.progression.is_empty() {
            world::progression::State::default()
        } else {
            world::progression::sidecar::decode(&self.progression)?
        };
        let rules=if self.rules.is_empty(){None}else{Some(world::rules::Rules::decode(&self.rules)?)};
        ensure!(self.manyfold_weight.valid(), "Invalid Manyfold weight");
        let old=w.water_levels.snapshot_all();
        let mut levels=world::water::WaterLevels::default();
        for (p,v,velocity) in self.water {
            super::validate_cell(p.to_array(),BlockId::Water.as_u32())?;
            ensure!(v>0 && v<=8 && velocity.is_finite(),"invalid water replica");
            levels.insert(p,v);levels.set_velocity(p,velocity);
        }
        // Validate the complete image first. Quiet water must not rebuild its
        // surrounding chunks every time another player's state arrives.
        let current = levels.snapshot_all();
        let mut changed = HashSet::new();
        for (&p, &v) in current.iter() {
            if old.get(&p).copied().unwrap_or(8) != v { changed.insert(p); }
        }
        for (&p, &v) in old.iter() {
            if current.get(&p).copied().unwrap_or(8) != v { changed.insert(p); }
        }
        for p in changed { blocks.insert(p);world::mark_chunk_and_neighbors_dirty(chunks,p); }
        w.industry=industry;
        w.manyfold_weight=self.manyfold_weight;
        let location = std::mem::take(&mut w.adventure.location);
        w.adventure=self.adventure;w.inventory=self.inventory;w.expedition=self.expedition;
        w.adventure.location = location;
        w.progression = progression;
        world::progression::study::restore_spells(w);
        w.factory=self.factory;
        for publish in components {
            publish(w, blocks, chunks);
        }
        w.water_levels=levels;
        if let Some(rules)=rules {w.rules=rules;}
        // Movement state stays with the joiner, which steps its own body.
        p.scale=self.body.scale;p.viewmodel=self.body.viewmodel;
        p.traversal.fuel_seconds=self.body.traversal.fuel_seconds;
        p.traversal.charge_fe=self.body.traversal.charge_fe;
        *day=self.day;
        for other in self.others {w.adventure.merge_multiplayer_visuals(other);}
        w.sync_from_inventory();
        Ok(())
    }
}

pub struct SavedPlayer {
    pub player: Player,
    pub personal: Personal,
}

pub fn load_player(bytes: &[u8]) -> Result<SavedPlayer> {
    #[derive(Deserialize)]
    struct Record {
        player: Player,
        personal: Personal,
        #[serde(default)]
        progression: Vec<u8>,
        #[serde(default)]
        stats: Vec<u8>,
        #[serde(default)]
        goals: Vec<u8>,
    }
    let Record { player, mut personal, progression, stats, goals } = unpack(bytes)?;
    if !progression.is_empty() {
        personal.progression = world::progression::sidecar::decode(&progression)?;
    }
    // Records written before these fields existed start a fresh track.
    if !stats.is_empty() {
        personal.stats = world::stats::sidecar::decode(&stats)?;
    }
    if !goals.is_empty() {
        personal.goals.completed = world::goals::sidecar::decode(&goals)?;
    }
    Ok(SavedPlayer { player, personal })
}

pub fn save_player(player:&Player,personal:&Personal)->Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Ref<'a> {
        player: &'a Player,
        personal: &'a Personal,
        progression: Vec<u8>,
        stats: Vec<u8>,
        goals: Vec<u8>,
    }
    pack(&Ref {
        player,
        personal,
        progression: world::progression::sidecar::encode(&personal.progression, &personal.inventory),
        stats: world::stats::sidecar::encode(&personal.stats),
        goals: world::goals::sidecar::encode(&personal.goals.completed),
    })
}

pub fn profile()->Result<String> {
    if let Some(token)=std::env::args().find_map(|a|a.strip_prefix("--multiplayer-profile=").map(str::to_owned)) {
        ensure!(valid_profile(&token),"profile must contain 32 hexadecimal characters");return Ok(token);
    }
    let path=world::storage::save_directory().join("multiplayer-profile");
    if path.exists() {let token=std::fs::read_to_string(&path)?;let token=token.trim().to_owned();ensure!(valid_profile(&token),"invalid multiplayer profile file");return Ok(token);}
    let mut random=[0u8;16];getrandom::fill(&mut random).map_err(|e|anyhow::anyhow!("profile random source: {e}"))?;
    let token:String=random.iter().map(|b|format!("{b:02x}")).collect();
    if let Some(parent)=path.parent(){std::fs::create_dir_all(parent)?;}
    let mut file=private_file(&path)?;
    file.write_all(token.as_bytes())?;file.sync_all()?;Ok(token)
}
/// Creates a secret file readable only by its owner. Windows profile folders already are.
fn private_file(path:&std::path::Path)->Result<std::fs::File> {
    let mut options=std::fs::OpenOptions::new();options.write(true).create_new(true);
    #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
    Ok(options.open(path)?)
}
pub fn valid_profile(token:&str)->bool {token.len()==32 && token.bytes().all(|b|b.is_ascii_hexdigit())}

/// Name shown to other players: `--multiplayer-name=`, then the saved name, then the OS user.
pub fn player_name()->String {
    let saved=||std::fs::read_to_string(world::storage::save_directory().join("multiplayer-name")).ok();
    let candidates=std::env::args().find_map(|a|a.strip_prefix("--multiplayer-name=").map(str::to_owned)).into_iter()
        .chain(saved()).chain(std::env::var("USERNAME").ok()).chain(std::env::var("USER").ok());
    for raw in candidates {
        let cleaned:String=raw.trim().chars().filter(|c|c.is_ascii_alphanumeric()||matches!(c,'_'|'-'|'.'|' ')).take(16).collect();
        if let Ok(name)=engine_net::social::sanitize_name(&cleaned) {return name;}
    }
    "Player".to_owned()
}

/// Remembers a chosen name for later sessions.
pub fn save_player_name(name:&str)->Result<()> {
    let name=engine_net::social::sanitize_name(name).map_err(|e|anyhow::anyhow!(e))?;
    let dir=world::storage::save_directory();std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("multiplayer-name"),name)?;Ok(())
}

/// This install's signing key. Created once; the host keys bans and operators on it.
pub fn player_key()->Result<engine_net::identity::PlayerKey> {
    use engine_net::identity::PlayerKey;
    let path=world::storage::save_directory().join("multiplayer-key");
    if path.exists() {
        let text=std::fs::read_to_string(&path)?;let text=text.trim();
        ensure!(text.len()==64 && text.bytes().all(|b|b.is_ascii_hexdigit()),"invalid multiplayer key file");
        let mut secret=[0u8;32];
        for (i,byte) in secret.iter_mut().enumerate() {*byte=u8::from_str_radix(&text[i*2..i*2+2],16)?;}
        return Ok(PlayerKey::from_bytes(secret));
    }
    let key=PlayerKey::generate().map_err(|e|anyhow::anyhow!("player key: {e}"))?;
    let text:String=key.to_bytes().iter().map(|b|format!("{b:02x}")).collect();
    if let Some(parent)=path.parent(){std::fs::create_dir_all(parent)?;}
    let mut file=private_file(&path)?;
    file.write_all(text.as_bytes())?;file.sync_all()?;Ok(key)
}

#[cfg(test)]
#[path = "personal_inventory_tests.rs"]
mod personal_inventory_tests;
