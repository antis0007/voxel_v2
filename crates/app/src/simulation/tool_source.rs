//! One independent cold-source lane for player strokes; never waits on I/O.
use crate::world::{World,WorldSampleConfig,chunk_coord_from_world_block,regions::{DiskChunk,RegionView}};
use glam::IVec3;
use std::sync::{Arc,mpsc};
const MAX_BYTES:usize=4*1024*1024;
mod review;
pub(crate) use review::run as review_backlog;
struct Job { coord:IVec3, version:Option<u64>, generation:u64, cfg:WorldSampleConfig, view:RegionView }
struct Done { coord:IVec3, version:Option<u64>, generation:u64, data:Result<DiskChunk,String> }
pub(super) enum Admission { Ready, Waiting, Failed(String) }
pub(super) struct Source {
    tx:Option<mpsc::SyncSender<Job>>, rx:mpsc::Receiver<Done>,
    pending:Option<IVec3>, completed:Option<Done>, generation:u64, pub waiting:bool,
    /// Tick-clocked release queue; only used while `tick_clocked_edits()` is on.
    pub clock:EditQueue,
}
/// One queued tool edit, ordered by (priority, enqueue tick, cell).
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub(super) struct EditTicket { pub priority:u8, pub enqueue_tick:u64, pub cell:[i32;3] }
/// Edits per 120 Hz tick and the ticks a ticket waits before it can be released.
pub(super) const EDITS_PER_TICK:usize=8;
pub(super) const RELEASE_DELAY_TICKS:u64=2;
/// Ticket priorities (lower releases first): a direct player edit, then follow-on cells of one action.
pub(super) const PRIORITY_DIRECT:u8=0;
pub(super) const PRIORITY_FOLLOW_ON:u8=1;
/// Bound on queued plus released tickets; further edits wait at the caller.
const MAX_TICKETS:usize=4096;
/// Fixed-step release queue: no wall time is read here.
#[derive(Default)]
pub(super) struct EditQueue {
    pub tick:u64,
    tickets:std::collections::BTreeSet<EditTicket>,
    queued:std::collections::HashSet<[i32;3]>,
    released:std::collections::HashSet<[i32;3]>,
}
impl EditQueue {
    pub fn reset(&mut self) {self.tick=0;self.tickets.clear();self.queued.clear();self.released.clear();}
    /// True once `p` has been released; otherwise queues it (once) and returns false.
    pub fn admit(&mut self,p:IVec3,priority:u8)->bool {
        let cell=p.to_array();
        if self.released.contains(&cell) {return true;}
        if !self.queued.contains(&cell) && self.queued.len()+self.released.len()<MAX_TICKETS {
            self.queued.insert(cell);
            self.tickets.insert(EditTicket{priority,enqueue_tick:self.tick,cell});
        }
        false
    }
    /// The released edit at `p` was applied; drop its ticket.
    pub fn consume(&mut self,p:IVec3) {self.released.remove(&p.to_array());}
    /// Advance by `ticks` whole fixed steps, releasing up to `quota` tickets per step
    /// in ticket order; unused quota is dropped. Returns the number released.
    pub fn advance(&mut self,ticks:u64,quota:usize)->usize {
        let mut total=0;
        for _ in 0..ticks.min(64) {
            self.tick=self.tick.wrapping_add(1);
            total+=self.release_for_tick(self.tick,quota);
        }
        total
    }
    pub fn release_for_tick(&mut self,tick:u64,quota:usize)->usize {
        let mut n=0;
        while n<quota {
            let Some(first)=self.tickets.first().copied() else {break};
            if first.enqueue_tick.saturating_add(RELEASE_DELAY_TICKS)>tick {
                // Ordered by priority first, so a later priority-0 ticket may still be due.
                let Some(due)=self.tickets.iter().find(|t|t.enqueue_tick.saturating_add(RELEASE_DELAY_TICKS)<=tick).copied() else {break};
                self.take(due);
            } else {self.take(first);}
            n+=1;
        }
        n
    }
    fn take(&mut self,t:EditTicket) {self.tickets.remove(&t);self.queued.remove(&t.cell);self.released.insert(t.cell);}
    pub fn queued(&self)->usize {self.tickets.len()}
    pub fn released(&self)->usize {self.released.len()}
}
impl Default for Source {
    fn default()->Self {let (_,rx)=mpsc::sync_channel(1);Self{tx:None,rx,pending:None,completed:None,generation:0,waiting:false,clock:EditQueue::default()}}
}
impl Source {
    pub fn reset(&mut self) {self.generation=self.generation.wrapping_add(1);self.waiting=false;self.completed=None;self.clock.reset();}
    fn start(&mut self)->Result<(),String> {
        let (tx,jobs)=mpsc::sync_channel::<Job>(1);let (done,rx)=mpsc::sync_channel(1);
        std::thread::Builder::new().name("player-edit-source".into()).spawn(move|| {
            while let Ok(job)=jobs.recv() {
                let data=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    job.view.load(job.coord).map(|data|data.unwrap_or_else(||DiskChunk{
                        chunk:Arc::new(engine_worldgen::generate(&job.cfg,job.coord)),water:Arc::default(),
                    })).map_err(|e|format!("Player edit source: {e:#}"))
                })).unwrap_or_else(|_|Err("Player edit source panicked".into()));
                if done.send(Done{coord:job.coord,version:job.version,generation:job.generation,data}).is_err(){break;}
            }
        }).map_err(|e|format!("Player edit worker: {e}"))?;
        self.tx=Some(tx);self.rx=rx;self.pending=None;Ok(())
    }
    /// Like `prepare`, but a job already in flight is waited on (blocking) so
    /// worker timing cannot move the tick an edit lands on. Tick-clocked mode only.
    pub fn prepare_settled(&mut self,world:&mut World,p:IVec3)->Admission {
        let first=self.prepare(world,p);
        if !matches!(first,Admission::Waiting) || self.pending.is_none() || self.completed.is_some() {return first;}
        match self.rx.recv() {
            Ok(done)=>{self.pending=None;self.completed=Some(done);}
            Err(_)=>{self.tx=None;self.pending=None;}
        }
        self.prepare(world,p)
    }
    pub fn prepare(&mut self,world:&mut World,p:IVec3)->Admission {
        self.waiting=false;let coord=chunk_coord_from_world_block(p);
        let version=|w:&World,c:&IVec3|w.regions.view.records.get(c).map(|r|r.version);
        if self.completed.is_none() {
            match self.rx.try_recv() {
                Ok(done)=>{self.pending=None;self.completed=Some(done);}
                Err(mpsc::TryRecvError::Disconnected)=>{self.tx=None;self.pending=None;}
                Err(mpsc::TryRecvError::Empty)=>{}
            }
        }
        if let Some(done)=self.completed.take() {
            if done.generation==self.generation && !world.chunks.contains_key(&done.coord)
                && done.version==version(world,&done.coord) {
                match done.data {
                    Ok(data)=>{
                        let bytes=data.chunk.blocks.len()*2+data.chunk.torches.capacity()*32+data.water.capacity()*32;
                        if bytes>MAX_BYTES {return Admission::Failed("Player edit source exceeded reservation".into());}
                        if world.regions.backlog_full() {
                            self.completed=Some(Done{data:Ok(data),..done});
                        }else{world.install_simulation_chunk(done.coord,data);}
                    }
                    Err(error)=>return Admission::Failed(error),
                }
            }
        }
        if world.chunks.contains_key(&coord){return Admission::Ready;}
        self.waiting=true;
        world.request_simulation_writeback();
        if world.regions.backlog_full() || self.pending.is_some() || self.completed.is_some(){return Admission::Waiting;}
        if self.tx.is_none() {if let Err(error)=self.start(){self.waiting=false;return Admission::Failed(error);}}
        let job=Job{coord,version:version(world,&coord),generation:self.generation,cfg:world.sample_config(),view:world.regions.view.clone()};
        let Some(tx)=self.tx.as_ref() else {self.waiting=false;return Admission::Failed("Player edit worker stopped".into())};
        match tx.try_send(job) {
            Ok(())=>{self.pending=Some(coord);Admission::Waiting}
            Err(mpsc::TrySendError::Full(_))=>Admission::Waiting,
            Err(mpsc::TrySendError::Disconnected(_))=>{self.tx=None;self.waiting=false;Admission::Failed("Player edit worker stopped".into())}
        }
    }
}
