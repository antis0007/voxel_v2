//! Terrain material table: one row per block key, read by the terrain vertex
//! stage (shaders/terrain_material_table.wgsl).
//!
//! First step of the packed terrain quad: a quad will carry a 16-bit row index
//! where a vertex carries colour and finish today. The rows are built from the
//! mesher's own face values, so table and stream cannot drift apart.

mod layout;

use std::sync::OnceLock;

use bytemuck::Zeroable;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Row {
    color: [f32; 3],
    roughness: f32,
    specular: f32,
    detail: f32,
    ao_strength: f32,
    shader_key: u32,
}

// Host half of the layout contract; build.rs checks the WGSL half.
const _: () = {
    use std::mem::offset_of;
    const fn at(field: usize) -> usize {
        layout::ROW_FIELDS[field].1 as usize
    }
    assert!(std::mem::size_of::<Row>() == layout::ROW_BYTES as usize);
    assert!(offset_of!(Row, color) == at(0));
    assert!(offset_of!(Row, roughness) == at(1));
    assert!(offset_of!(Row, specular) == at(2));
    assert!(offset_of!(Row, detail) == at(3));
    assert!(offset_of!(Row, ao_strength) == at(4));
    assert!(offset_of!(Row, shader_key) == at(5));
};

/// `VOXEL_TERRAIN_MATERIAL_TABLE`: unset keeps per-vertex values, `1` makes
/// plain terrain read the table, `check` also paints block faces the table did
/// not supply. Development switch; read once.
fn mode() -> u32 {
    static MODE: OnceLock<u32> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VOXEL_TERRAIN_MATERIAL_TABLE").as_deref() {
        Ok("1") => 1,
        Ok("check") => 2,
        _ => 0,
    })
}

/// Vertex-stage pipeline constant for the terrain pipeline.
pub(super) fn override_constant() -> (&'static str, f64) {
    (layout::SWITCH_OVERRIDE, f64::from(mode()))
}

pub(super) fn layout_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: layout::BINDING,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(u64::from(layout::ROW_BYTES)),
        },
        count: None,
    }
}

pub(super) fn bind_entry(buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding: layout::BINDING, resource: buffer.as_entire_binding() }
}

pub(super) struct Table {
    pub buffer: wgpu::Buffer,
    /// `engine_content::material_table_revision` the buffer was last built from.
    revision: u64,
    /// Frames since the last `materials.ron` stamp check (live reload only).
    polls: u32,
}

/// Frames between `materials.ron` stamp checks while live reload is on.
const POLL_FRAMES: u32 = 30;

impl Table {
    /// Rewrite the buffer in place when `materials.ron` was reloaded
    /// (`VOXEL_RON_LIVE_RELOAD=1`). Revision 0 never uploads, so the default
    /// path keeps the table built at startup.
    pub fn sync(&mut self, queue: &wgpu::Queue) {
        // Saving materials.ron recolours without a command; off by default.
        if engine_content::material_live_reload_on() {
            self.polls += 1;
            if self.polls >= POLL_FRAMES {
                self.polls = 0;
                match engine_content::poll_material_reload() {
                    engine_content::MaterialReload::Rejected(error) => {
                        eprintln!("[terrain-material-table] materials.ron rejected, keeping revision {}: {error}", self.revision);
                    }
                    // A saved file also refreshes the lock-free heat slots in place, so the
                    // next fixed step melts with the new rows, as the reload command does.
                    engine_content::MaterialReload::Swapped => {
                        match crate::simulation::heat::reload_from_defs(&engine_content::material_table_live()) {
                            Ok(n) => eprintln!("[terrain-material-table] thermal_slots_changed={n} thermal_generation={}",
                                crate::simulation::heat::table_generation()),
                            Err(error) => eprintln!("[terrain-material-table] heat slots kept: {error}"),
                        }
                    }
                    engine_content::MaterialReload::Unchanged => {}
                }
            }
        }
        let revision = engine_content::material_table_revision();
        if revision == self.revision {
            return;
        }
        self.revision = revision;
        let started = std::time::Instant::now();
        let rows = live_rows();
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&rows));
        let upload_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        crate::dev_panel::engine::note_material_upload(revision, upload_us);
        eprintln!("[terrain-material-table] revision={revision} rows={} upload_us={upload_us}", rows.len());
    }

    /// Built once at startup from the compiled-in materials.
    pub fn new(device: &wgpu::Device) -> Self {
        let rows = rows();
        if mode() != 0 {
            eprintln!("[terrain-material-table] mode={} rows={}", mode(), rows.len());
        }
        let buffer = wgpu::util::DeviceExt::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("terrain material table"),
                contents: bytemuck::cast_slice(&rows),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            },
        );
        Self { buffer, revision: 0, polls: 0 }
    }
}

/// Startup rows with each finish value replaced by the live table's value
/// wherever the live row differs from the compiled one, so mesher-side
/// overrides (gas, families) survive and an unchanged file uploads the same
/// bytes. Colours follow the same rule, scaled from the startup face colour.
fn live_rows() -> Vec<Row> {
    let mut rows = rows();
    let live = engine_content::material_table_live();
    for (index, (old, new)) in engine_content::MATERIAL_TABLE.iter().zip(live.iter()).enumerate() {
        let Some(row) = rows.get_mut(index + 1) else { continue };
        // Colour: only a changed colour model touches the row; scale the
        // mesher's face colour by new/old so face-specific shading survives.
        if old.render.color != new.render.color {
            let (before, after) = (old.render.color.sample(Default::default()), new.render.color.sample(Default::default()));
            for ((c, b), a) in row.color.iter_mut().zip(before).zip(after) {
                *c = if b > 1e-6 { (*c * a / b).clamp(0.0, 4.0) } else { a.clamp(0.0, 4.0) };
            }
        }
        let (old, new) = (old.render.surface, new.render.surface);
        let pick = |current: f32, before: f32, after: f32| if before == after { current } else { after };
        row.roughness = pick(row.roughness, old.roughness, new.roughness);
        row.specular = pick(row.specular, old.specular, new.specular);
        row.detail = pick(row.detail, old.detail_strength, new.detail_strength);
        row.ao_strength = pick(row.ao_strength, old.ao_strength, new.ao_strength);
    }
    rows
}

/// Row index is the block key (`SurfaceDetail::material_id`, block + 1); row 0
/// stays zero for vertices without one.
fn rows() -> Vec<Row> {
    let blocks = crate::material::ALL_BLOCK_IDS;
    let mut rows = vec![Row::zeroed(); blocks.len() + 1];
    for &block in blocks {
        let (color, surface) = crate::mesh::table_face(block);
        if let Some(row) = rows.get_mut(surface.material_id as usize) {
            *row = Row {
                color,
                roughness: surface.roughness,
                specular: surface.specular,
                detail: surface.detail_strength,
                ao_strength: surface.ao_strength,
                shader_key: surface.texture_kind + surface.material_id * 64,
            };
        }
    }
    rows
}
