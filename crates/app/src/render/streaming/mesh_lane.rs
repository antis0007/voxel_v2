//! Where a mesh job is sent: the dedicated mesh threads, or the shared job
//! pool when `VOXEL_JOB_POOL=1` (ENG-JOB-10, slice 1).
use super::*;
use crate::job_pool::{Class, Pool, Refused, Worker};

pub(super) enum MeshLane {
    Dedicated(mpsc::SyncSender<MeshJob>),
    Pooled {
        pool: Arc<Pool>,
        class: Class,
        budget: Arc<MeshBudget>,
        results: mpsc::SyncSender<CpuChunkMesh>,
    },
}

impl MeshLane {
    /// The shared pool behind this lane, so terrain generation can join it.
    pub(super) fn pool(&self) -> Option<Arc<Pool>> {
        match self {
            Self::Dedicated(_) => None,
            Self::Pooled { pool, .. } => Some(Arc::clone(pool)),
        }
    }

    /// Same contract as `SyncSender::try_send`: never blocks, and hands the
    /// job back when the lane is full or its workers are gone.
    pub(super) fn try_send(&self, job: MeshJob) -> Result<(), mpsc::TrySendError<MeshJob>> {
        match self {
            Self::Dedicated(sender) => sender.try_send(job),
            Self::Pooled { pool, class, budget, results } => {
                let slot = match pool.try_reserve(*class) {
                    Ok(slot) => slot,
                    Err(Refused::Full) => return Err(mpsc::TrySendError::Full(job)),
                    Err(Refused::Closed) => return Err(mpsc::TrySendError::Disconnected(job)),
                };
                let (budget, results) = (Arc::clone(budget), results.clone());
                slot.submit(Box::new(move |_: &Worker<'_>| {
                    // A cancelled job has no output. A failed one still sends
                    // its marker so the collector releases the request.
                    if let Some(output) = run_mesh_job(job, &budget) {
                        // The receiver is gone only after a streamer restart.
                        let _ = results.send(output);
                    }
                }));
                Ok(())
            }
        }
    }
}

/// Pool-backed stand-in for `spawn_mesh_workers`. Thread count and limits
/// match the dedicated path: `worker_count` slots mesh streaming chunks, and
/// the edit lane keeps as many reserved workers as its queue is deep.
pub(super) fn spawn_pooled(
    worker_count: usize,
    budget: &Arc<MeshBudget>,
) -> anyhow::Result<(MeshLane, MeshLane, mpsc::Receiver<CpuChunkMesh>)> {
    // Generation runs on this pool too, so it brings its worker count along:
    // the total matches the dedicated pools, and either class may borrow the
    // other's idle slots.
    let general = worker_count.max(1) + terrain::planned_workers(worker_count);
    let pool = Arc::new(Pool::start(general, player_edits::QUEUE_CAPACITY)?);
    // Far terrain finds the pool here; a replacement pool republishes itself.
    crate::job_pool::publish(&pool);
    let (results, result_rx) = mpsc::sync_channel::<CpuChunkMesh>(MAX_READY_MESHES);
    let lane = |class| MeshLane::Pooled {
        pool: Arc::clone(&pool),
        class,
        budget: Arc::clone(budget),
        results: results.clone(),
    };
    Ok((lane(Class::NearMesh), lane(Class::EditUrgent), result_rx))
}
