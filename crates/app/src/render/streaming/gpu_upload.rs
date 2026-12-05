//! Unmapped GPU-local destinations and fallible queue staging. Never map an
//! invalid destination buffer after an allocation/validation failure.
use super::arena::{ArenaLease, MeshArena};
use super::{ChunkGpuMesh, ChunkKey};
use crate::mesh::{ChunkMesh, Vertex3};
use engine_core::CHUNK_SIZE;
use glam::IVec3;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
    sync::OnceLock,
    time::Instant,
};
pub(super) type Check = Pin<Box<dyn Future<Output = Option<String>>>>;
pub(super) fn poll(check: &mut Check) -> Poll<Option<String>> {
    check.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}
pub(super) fn supported(device: &wgpu::Device, mesh: &ChunkMesh) -> Result<(), String> {
    let vertex = std::mem::size_of_val(mesh.vertices.as_slice()) as u64;
    let index = std::mem::size_of_val(mesh.indices.as_slice()) as u64;
    let limit = device.limits().max_buffer_size;
    if vertex > limit || index > limit {
        return Err(format!(
            "Chunk mesh exceeds the device buffer limit ({vertex} vertex bytes, {index} index bytes, limit {limit})"
        ));
    }
    if mesh.indices.len() > u32::MAX as usize
        || (!mesh.indices.is_empty() && mesh.vertices.is_empty())
    {
        return Err("Invalid chunk mesh indices".into());
    }
    Ok(())
}
/// Writes `vertices` as bytes, positions relative to `chunk`'s minimum corner.
///
/// Mesh positions lie within a chunk of `chunk * CHUNK_SIZE`, so the f32
/// subtraction is exact and the GPU never stores an absolute coordinate.
pub(super) fn localize_into(mut dst: wgpu::WriteOnly<'_, [u8]>, vertices: &[Vertex3], chunk: IVec3) -> bool {
    debug_assert_eq!(dst.len(), std::mem::size_of_val(vertices));
    let mut sways = false;
    let base = (chunk * CHUNK_SIZE).as_vec3();
    let (now, frame) = crate::mesh::water_motion::upload_clock();
    let stride = std::mem::size_of::<Vertex3>();
    // Asked by the first animated water vertex, so still meshes take no lock.
    let mut pace = None;
    let mut pace = || *pace.get_or_insert_with(|| crate::mesh::water_motion::upload_pace(chunk, now));
    for (index, vertex) in vertices.iter().enumerate() {
        let mut local = Vertex3 {
            pos: [vertex.pos[0] - base.x, vertex.pos[1] - base.y, vertex.pos[2] - base.z],
            ..*vertex
        };
        // Same family test as shadow_shader.wgsl, folded into the copy pass.
        sways |= vertex.surface[2].max(0.0).round() as u32 % 64 == 34;
        crate::mesh::water_motion::stamp(&mut local, now, frame, &mut pace);
        dst.slice(index * stride..(index + 1) * stride).copy_from_slice(bytemuck::bytes_of(&local));
    }
    sways
}
/// Opt-in (`VOXEL_UPLOAD_BATCH_SCOPES=1`): one error-scope set per upload
/// batch. A batch error fails every chunk in that batch; retries then use
/// per-chunk scopes (see `BATCH_FAILED`). Default stays per-chunk scopes.
pub(super) fn batch_scopes_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VOXEL_UPLOAD_BATCH_SCOPES").as_deref() == Ok("1"))
        && !BATCH_FAILED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Set once a batch scope reports an error: later (retry) uploads use per-chunk
/// scopes so the bad chunk is isolated. Sticky for the session.
static BATCH_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct BatchShared {
    fut: Option<Check>,
    done: Option<Option<String>>,
}
#[derive(Default)]
pub(super) struct BatchScopes {
    shared: std::rc::Rc<std::cell::RefCell<BatchShared>>,
    finish: Option<Box<dyn FnOnce() -> Check>>,
}
impl Default for BatchShared {
    fn default() -> Self { Self { fut: None, done: None } }
}
impl BatchScopes {
    fn begin(&mut self, device: &wgpu::Device) {
        if self.finish.is_some() { return; }
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.finish = Some(Box::new(move || {
            let memory = memory_scope.pop();
            let validation = validation_scope.pop();
            let internal = internal_scope.pop();
            Box::pin(async move {
                let messages: Vec<_> = [memory.await, validation.await, internal.await]
                    .into_iter().flatten().map(|e| e.to_string()).collect();
                (!messages.is_empty()).then(|| messages.join("; "))
            })
        }));
    }
    /// Pop the batch scopes on the creating frame; waiting chunk checks resolve afterwards.
    pub(super) fn finish(&mut self) {
        if let Some(f) = self.finish.take() {
            self.shared.borrow_mut().fut = Some(f());
        }
    }
}
/// Upload one chunk inside a batch; scopes are pushed once per batch.
pub(super) fn start_in_batch(
    batch: &mut BatchScopes,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &ChunkMesh,
    key: ChunkKey,
    lod_invariant: bool,
    arena: &MeshArena,
    alloc: Option<ArenaLease>,
) -> (Result<ChunkGpuMesh, String>, Check) {
    batch.begin(device);
    let (result, _) = start_inner(device, queue, mesh, key, lod_invariant, arena, alloc, false);
    let shared = batch.shared.clone();
    let check: Check = Box::pin(std::future::poll_fn(move |cx| {
        let mut s = shared.borrow_mut();
        if let Some(done) = &s.done { return Poll::Ready(done.clone()); }
        let polled = match s.fut.as_mut() { Some(f) => f.as_mut().poll(cx), None => return Poll::Pending };
        if let Poll::Ready(r) = polled {
            if r.is_some() { BATCH_FAILED.store(true, std::sync::atomic::Ordering::Relaxed); }
            s.done = Some(r.clone()); Poll::Ready(r)
        } else { Poll::Pending }
    }));
    (result, check)
}
pub(super) fn start(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &ChunkMesh,
    key: ChunkKey,
    lod_invariant: bool,
    arena: &MeshArena,
    alloc: Option<ArenaLease>,
) -> (Result<ChunkGpuMesh, String>, Check) {
    start_inner(device, queue, mesh, key, lod_invariant, arena, alloc, true)
}
fn start_inner(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mesh: &ChunkMesh,
    key: ChunkKey,
    lod_invariant: bool,
    arena: &MeshArena,
    alloc: Option<ArenaLease>,
    scoped: bool,
) -> (Result<ChunkGpuMesh, String>, Check) {
    // Diagnostic only: keep allocation, staging and error-scope wall time
    // distinct. A slow upload is not itself proof of a driver/allocator cause.
    static TRACE: OnceLock<bool> = OnceLock::new();
    let trace = *TRACE.get_or_init(|| std::env::var("VOXEL_RENDER_TIMING").as_deref() == Ok("1"));
    let started = trace.then(Instant::now);
    let internal_scope = scoped.then(|| device.push_error_scope(wgpu::ErrorFilter::Internal));
    let validation_scope = scoped.then(|| device.push_error_scope(wgpu::ErrorFilter::Validation));
    let memory_scope = scoped.then(|| device.push_error_scope(wgpu::ErrorFilter::OutOfMemory));
    let push_ms = started.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
    let mut phases = [[0.0f64; 4]; 2];
    let mut write = |slot: usize, label: &str, buffer: &wgpu::Buffer, offset: u64, len: usize,
                     fill: &mut dyn FnMut(wgpu::WriteOnly<'_, [u8]>)|
     -> Result<(), String> {
        let Some(size) = wgpu::BufferSize::new(len as u64) else {
            return Ok(());
        };
        let phase = trace.then(Instant::now);
        let staging = queue.write_buffer_with(buffer, offset, size);
        if let Some(t) = phase { phases[slot][1] += t.elapsed().as_secs_f64() * 1000.0; }
        let Some(mut staging) = staging else {
            return Err(format!(
                "Could not stage {label} ({} bytes at {offset})",
                size.get()
            ));
        };
        let phase = trace.then(Instant::now);
        // Fill the staging view in place: no intermediate copy of the mesh.
        fill(staging.slice(..));
        if let Some(t) = phase { phases[slot][2] += t.elapsed().as_secs_f64() * 1000.0; }
        let phase = trace.then(Instant::now);
        drop(staging);
        if let Some(t) = phase { phases[slot][3] += t.elapsed().as_secs_f64() * 1000.0; }
        Ok(())
    };
    let mut sways = false;
    let mut faces = super::face_buckets::Faces::default();
    let result = (|| {
        match &alloc {
            Some(lease) => {
                let range = *lease.range();
                let (vertices, indices) = arena
                    .buffers(range.page)
                    .ok_or_else(|| format!("Chunk mesh arena page {} is missing", range.page))?;
                write(0, "chunk vertex upload", vertices, range.vertex_offset,
                    std::mem::size_of_val(mesh.vertices.as_slice()),
                    &mut |dst| { sways = localize_into(dst, &mesh.vertices, key.coord); })?;
                write(1, "chunk index upload", indices, range.index_offset,
                    std::mem::size_of_val(mesh.indices.as_slice()),
                    &mut |dst| { faces = super::face_buckets::write_grouped(dst, mesh, key.coord); })?;
            }
            // A published mesh with indices but no storage would draw nothing: a hole.
            None if !mesh.indices.is_empty() => return Err("Chunk mesh has no arena range".into()),
            None => {}
        }
        Ok(ChunkGpuMesh { boundary_profile:None,
            observation_source: Default::default(),
            alloc,
            index_count: mesh.indices.len() as u32,
            faces,
            // shadow_shader.wgsl decodes the family the same way.
            sways,
            source_revision: 0,
            lod: key.lod,
            lod_invariant,
            outgoing_lod: None,
            bytes: std::mem::size_of_val(mesh.vertices.as_slice())
                + std::mem::size_of_val(mesh.indices.as_slice()),
            connectivity: None,
            // Recorded under the launch flag, or while the live override is on so a
            // session started without the flag still gains ranges as chunks re-upload.
            y_range: if super::gpu_cull::shadow_far_subsurface_ranges_wanted() {
                super::gpu_cull::note_far_subsurface_range_recorded();
                let base = (key.coord.y * CHUNK_SIZE) as f32;
                mesh.vertices.iter().fold(None, |acc: Option<[f32; 2]>, v| {
                    let y = v.pos[1] - base;
                    Some(acc.map_or([y, y], |[lo, hi]| [lo.min(y), hi.max(y)]))
                })
            } else {
                None
            },
        })
    })();
    // Pop immediately, on the creating thread. Only polling the returned
    // futures is deferred; error scopes never leak across render passes.
    let phase = trace.then(Instant::now);
    let memory = memory_scope.map(|s| s.pop());
    let validation = validation_scope.map(|s| s.pop());
    let internal = internal_scope.map(|s| s.pop());
    let pop_ms = phase.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
    let check = Box::pin(async move {
        let mut errors = Vec::new();
        if let Some(f) = memory { errors.push(f.await); }
        if let Some(f) = validation { errors.push(f.await); }
        if let Some(f) = internal { errors.push(f.await); }
        let messages: Vec<_> = errors
            .into_iter()
            .flatten()
            .map(|e| e.to_string())
            .collect();
        (!messages.is_empty()).then(|| messages.join("; "))
    });
    if let Some(started) = started {
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        if total_ms > 25.0 {
            let accounted = push_ms + pop_ms + phases.iter().flatten().sum::<f64>();
            println!("[resident-upload-gpu] key={key:?} vertex_bytes={} index_bytes={} total_ms={total_ms:.4} scope_push_ms={push_ms:.4} vertex_stage_ms={:.4} vertex_copy_ms={:.4} vertex_stage_drop_ms={:.4} index_stage_ms={:.4} index_copy_ms={:.4} index_stage_drop_ms={:.4} scope_pop_ms={pop_ms:.4} residual_ms={:.4}",
                std::mem::size_of_val(mesh.vertices.as_slice()), std::mem::size_of_val(mesh.indices.as_slice()),
                phases[0][1], phases[0][2], phases[0][3],
                phases[1][1], phases[1][2], phases[1][3], (total_ms-accounted).max(0.0));
        }
    }
    (result, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localize_into_subtracts_chunk_origin_exactly() {
        let v = |p: [f32; 3]| Vertex3 { pos: p, color: [0.1; 3], normal: [0.0, 1.0, 0.0], surface: [1.0, 2.0, 3.0, 4.0], ao_strength: 0.5 };
        let src = [v([-96.0, 0.5, 1_000_032.0]), v([-64.0, 33.0, 1_000_000.25])];
        let mut dst = vec![0u8; std::mem::size_of_val(&src)];
        localize_into(wgpu::WriteOnly::from_mut(dst.as_mut_slice()), &src, IVec3::new(-3, 0, 31_250));
        let out: &[Vertex3] = bytemuck::cast_slice(&dst);
        assert_eq!(out[0].pos, [0.0, 0.5, 32.0]);
        assert_eq!(out[1].pos, [32.0, 33.0, 0.25]);
        assert_eq!(out[1].surface, src[1].surface);
    }
}
