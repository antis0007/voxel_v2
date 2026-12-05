
#[cfg(test)]
mod fifo_regression {
    use super::*;
    use std::{sync::mpsc, thread, time::Instant};

    #[test]
    fn growth_can_finish_when_fifo_head_cannot_fit() {
        let mib = 1024 * 1024;
        let cap = mesh_budget_mib() * mib;
        let budget = Arc::new(MeshBudget::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let occupied = budget.acquire(cap - 40 * mib, &cancel).unwrap();
        let mut planning = budget.acquire(24 * mib, &cancel).unwrap();
        let queue_budget = budget.clone();
        let queue_cancel = cancel.clone();
        let (head_tx, head_rx) = mpsc::channel();
        let head = thread::spawn(move || {
            head_tx.send(queue_budget.acquire(24 * mib, &queue_cancel).is_some()).unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while budget.state.lock().unwrap().waiters.is_empty() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(budget.state.lock().unwrap().waiters.len(), 1, "head must be waiting first");
        let grow_cancel = cancel.clone();
        let (grow_tx, grow_rx) = mpsc::channel();
        let grow = thread::spawn(move || {
            grow_tx.send(planning.grow_to(32 * mib, &grow_cancel).is_some()).unwrap();
        });
        let grew = grow_rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
        let admitted = grew && head_rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
        cancel.store(true, Ordering::Relaxed);
        grow.join().unwrap();
        head.join().unwrap();
        assert_eq!(budget.used(), cap - 40 * mib);
        assert!(budget.state.lock().unwrap().waiters.is_empty());
        drop(occupied);
        assert_eq!(budget.used(), 0);
        assert!(grew, "FIFO blocked the only request that could release planning bytes");
        assert!(admitted, "ordinary waiter did not advance after the planning lease dropped");
    }
}
