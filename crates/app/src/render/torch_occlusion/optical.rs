//! Bounded material occupancy for crystal/ice interiors. Appended to the existing
//! voxel storage buffer; 1152 KiB plus a 400-byte header/palette/cut metadata, shared storage and no temporal history.
//! Only exact published mesh sources qualify. Missing data suppresses the optical
//! effect instead of inventing material across a hole or an unloaded chunk.
use crate::{
    render::ChunkCache,
    world::{BlockId, CHUNK_SIZE},
};
use glam::{IVec3, Vec3};

const DIM: i32 = 64;
// Keep the appended ABI aligned with crystal_optics.wgsl, excluding the near origin.
const _: () = assert!(
    super::far::BUFFER_SIZE / 4 - 4
        == 192 * 192 * 192 / 32 + 48 * 48 * 48 / 32 + 1 + 262144 * 3 + 1024 * 4 + 512 * 1040
);
// Nearby installation centres orient the shared tetrahedral cut. Up to sixteen
// fit in this local volume; missing metadata disables the installed effect.
const CENTRES: usize = 16;
const HEADER_BYTES: usize = 144 + CENTRES * 16;
const WORDS: usize = DIM as usize * DIM as usize * DIM as usize / 8;
const FIELD_WORDS: usize = DIM as usize * DIM as usize * DIM as usize;
pub(super) const BYTES: usize = HEADER_BYTES + (WORDS + FIELD_WORDS) * 4;

#[derive(Default)]
pub(super) struct State {
    origin: Option<IVec3>,
    // Keep weak identities alive so allocator address reuse cannot preserve stale data.
    sources: Vec<(IVec3, std::sync::Weak<super::ResidentChunk>, u64)>,
}

impl State {
    pub(super) fn upload(&mut self, queue: &wgpu::Queue, buffer: &wgpu::Buffer, cache: &ChunkCache, eye: Vec3) {
        let origin = (eye.floor().as_ivec3() - IVec3::splat(DIM / 2)).div_euclid(IVec3::splat(8)) * 8;
        let end = origin + IVec3::splat(DIM);
        let lo = origin.div_euclid(IVec3::splat(CHUNK_SIZE));
        let hi = (end - IVec3::ONE).div_euclid(IVec3::splat(CHUNK_SIZE));
        let mut sources = Vec::with_capacity(27);
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let c = IVec3::new(x, y, z);
                    if cache.observation_source(c).is_some() {
                        sources.push((c, cache.shadow_mesh_source(c), cache.published_revision(c).unwrap_or(0)));
                    }
                }
            }
        }
        if self.origin == Some(origin)
            && self.sources.len() == sources.len()
            && self
                .sources
                .iter()
                .zip(&sources)
                .all(|(a, b)| a.0 == b.0 && a.2 == b.2 && std::sync::Weak::ptr_eq(&a.1, &b.1))
        {
            return;
        }
        // A chunk that drops out while the window stays put is being replaced (remesh swap, residency churn), not
        // gone: rebuilding now would mark its cells unknown and every gem in it would flash back to the block look
        // for a frame. Keep the last upload until the replacement is published (it then differs by revision).
        if self.origin == Some(origin) && self.sources.iter().any(|old| sources.iter().all(|new| new.0 != old.0)) {
            return;
        }
        // 15 is unknown, distinct from known air (0) and solid exit material (8). A missing chunk is never
        // mistaken for a measured exit face of a transparent material.
        let started = std::time::Instant::now();
        let mut words = vec![u32::MAX; WORDS];
        let mut field = vec![0x00007fff_u32; FIELD_WORDS];
        let mut centres: Vec<[f32; 4]> = Vec::with_capacity(CENTRES);
        let mut installation_bases = Vec::with_capacity(CENTRES);
        for (coord, _, _) in &sources {
            let Some(chunk) = cache.observation_source(*coord) else {
                continue;
            };
            let base = *coord * CHUNK_SIZE;
            let start = base.max(origin);
            let stop = (base + IVec3::splat(CHUNK_SIZE)).min(end);
            // Installation lookup is a column property. Do it once per X/Z,
            // not for every air cell of the volume on every mesh publication.
            let width = (stop.x - start.x) as usize;
            let columns: Vec<_> = (start.z..stop.z).flat_map(|z| (start.x..stop.x).map(move |x| {
                chunk.meta_without_blocks().material_config.as_ref().and_then(|cfg| engine_worldgen::hedrons::column(cfg, x, z))
            })).collect();
            for h in columns.iter().flatten() {
                if installation_bases.contains(&h.base) || centres.len() == CENTRES { continue; }
                installation_bases.push(h.base);
                let centre = h.centre(chunk.voxel_meters()) / chunk.voxel_meters();
                centres.push([centre.x, centre.y, centre.z,
                    engine_worldgen::hedrons::Hedron::radius(chunk.voxel_meters()) / chunk.voxel_meters()]);
            }
            for y in start.y..stop.y {
                for z in start.z..stop.z {
                    for x in start.x..stop.x {
                        let p = IVec3::new(x, y, z);
                        let hedron = columns[(z - start.z) as usize * width + (x - start.x) as usize];
                        let material = match chunk.get_world(p) {
                            BlockId::Crystal => hedron.filter(|h| h.material(p, chunk.voxel_meters()) == Some(BlockId::Crystal))
                                .map(|h| {
                                    use engine_content::mana_sources::{Essence, TABLE};
                                    match TABLE.essences[h.row].element {
                                        Essence::Fire => 3, Essence::Frost => 4, Essence::Shock => 5,
                                        Essence::Toxic => 6, Essence::Wet => 7,
                                    }
                                }).unwrap_or(8),
                            BlockId::Ice => 2u32,
                            BlockId::Air => 0u32,
                            block => if block.is_opaque() { 8u32 } else { 0u32 },
                        };
                        let d = p - origin;
                        let index = (d.x + DIM * (d.z + DIM * d.y)) as usize;
                        let distance = hedron.filter(|h| {
                            let reach = engine_worldgen::hedrons::Hedron::radius(chunk.voxel_meters()) / chunk.voxel_meters() + 2.0;
                            ((p.as_vec3() + Vec3::splat(0.5)) - h.centre(chunk.voxel_meters()) / chunk.voxel_meters()).abs().max_element() <= reach
                        }).map(|h| h.surface_distance(p, chunk.voxel_meters(), chunk.get_world(p) == BlockId::Crystal)).unwrap_or(31.0);
                        // 1/1024 voxel precision; 32767 remains the missing-data sentinel.
                        let packed = (distance.mul_add(1024.0, 0.0).round().clamp(-32766.0, 32766.0) as i16) as u16 as u32;
                        let color = if material == 8 { chunk.get_world(p).color(p) } else { [0.0; 3] };
                        let rgb = ((color[0].clamp(0.0, 1.0) * 31.0).round() as u32) << 11
                            | ((color[1].clamp(0.0, 1.0) * 63.0).round() as u32) << 5
                            | (color[2].clamp(0.0, 1.0) * 31.0).round() as u32;
                        field[index] = packed | (rgb << 16);
                        let shift = (index % 8) * 4;
                        words[index / 8] = (words[index / 8] & !(15u32 << shift)) | (material << shift);
                    }
                }
            }
        }
        let offset = super::far::BUFFER_SIZE as u64;
        queue.write_buffer(
            buffer,
            offset,
            bytemuck::cast_slice(&[origin.x, origin.y, origin.z, DIM]),
        );
        use crate::world::adventure::{PALETTE_COPPER, PALETTE_MANA, PALETTE_MANA_LIT, PALETTE_OLIVE, PALETTE_WATER};
        let mut palette = [
            [0.0; 3],
            BlockId::Crystal.color(IVec3::ZERO),
            BlockId::Ice.color(IVec3::ZERO),
            PALETTE_COPPER,
            PALETTE_MANA,
            PALETTE_MANA_LIT,
            PALETTE_OLIVE,
            PALETTE_WATER,
        ]
        .map(|c| [c[0], c[1], c[2], 0.0]);
        palette[0][3] = centres.len() as f32;
        centres.resize(CENTRES, [0.0; 4]);
        queue.write_buffer(buffer, offset + 16, bytemuck::cast_slice(&palette));
        queue.write_buffer(buffer, offset + 144, bytemuck::cast_slice(&centres));
        queue.write_buffer(buffer, offset + HEADER_BYTES as u64, bytemuck::cast_slice(&words));
        queue.write_buffer(buffer, offset + HEADER_BYTES as u64 + (WORDS * 4) as u64, bytemuck::cast_slice(&field));
        self.origin = Some(origin);
        self.sources = sources;
        if std::env::var_os("VOXEL_CRYSTAL_REVIEW").is_some() && started.elapsed().as_secs_f32() > 0.005 {
            println!("[crystal-optics] upload_ms={:.3} bytes={BYTES} sources={}", started.elapsed().as_secs_f64() * 1000.0, self.sources.len());
        }
    }
}
