//! Persistent worker threads for the kernel (ENG-SIM-07): no thread is spawned per tick.
//! `run` always receives one message per task before returning, so borrowed data outlives the tasks.
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

type Task = Box<dyn FnOnce() + Send + 'static>;

struct Pool {
    tx: Sender<Task>,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::<Task>();
        let rx: Arc<Mutex<Receiver<Task>>> = Arc::new(Mutex::new(rx));
        let size = std::thread::available_parallelism().map_or(1, |n| n.get()).max(1);
        for _ in 0..size {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new().name("sim-kernel".into()).spawn(move || loop {
                let task = match rx.lock() {
                    Ok(guard) => guard.recv(),
                    Err(_) => return,
                };
                match task {
                    Ok(task) => task(),
                    Err(_) => return,
                }
            });
        }
        Pool { tx }
    })
}

/// `VOXEL_SIM_POOL=scoped` keeps the per-tick scoped threads for A/B timing. Read once.
pub(crate) fn use_pool() -> bool {
    static POOL_ON: OnceLock<bool> = OnceLock::new();
    *POOL_ON.get_or_init(|| !std::env::var("VOXEL_SIM_POOL").is_ok_and(|v| v == "scoped"))
}

/// Read-only: (pool in use, worker thread count the pool uses or would use).
pub fn state() -> (bool, usize) {
    (use_pool(), std::thread::available_parallelism().map_or(1, |n| n.get()).max(1))
}

/// Read-only self-check: 16 squares return in task order, and a panicking task yields `None`.
pub fn selftest() -> (bool, bool) {
    let mut tasks: Vec<Box<dyn FnOnce() -> u32 + Send>> = (0..16u32).map(|i| Box::new(move || i * i) as _).collect();
    tasks.push(Box::new(|| -> u32 { panic!("kernel pool selftest") }));
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let out = run(tasks);
    std::panic::set_hook(prev);
    let ordered = out.len() == 17 && (0..16u32).all(|i| out[i as usize] == Some(i * i));
    (ordered, out.get(16).is_some_and(|o| o.is_none()))
}

/// Run every task on the pool and return results in task order (`None` for a panicked task).
pub(crate) fn run<'a, R: Send + 'a>(tasks: Vec<Box<dyn FnOnce() -> R + Send + 'a>>) -> Vec<Option<R>> {
    let count = tasks.len();
    let (rtx, rrx) = channel::<(usize, Option<R>)>();
    let mut sent = 0;
    for (i, task) in tasks.into_iter().enumerate() {
        let rtx = rtx.clone();
        let job: Box<dyn FnOnce() + Send + 'a> = Box::new(move || {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)).ok();
            let _ = rtx.send((i, out));
        });
        // SAFETY: the receive loop below waits until every job has sent or been dropped
        // (all `rtx` clones gone), so no job or its borrows outlive this call.
        let job: Task = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'a>, Task>(job) };
        if pool().tx.send(job).is_ok() {
            sent += 1;
        }
    }
    drop(rtx);
    let mut out: Vec<Option<R>> = (0..count).map(|_| None).collect();
    let _ = sent;
    while let Ok((i, r)) = rrx.recv() {
        out[i] = r;
    }
    out
}
