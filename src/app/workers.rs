//! Bounded background task scheduler for image decoding.
//!
//! Each background lane owns a fixed number of worker threads and a bounded queue.
//! When the queue is full, an older queued task is replaced by the newer one, so
//! clicking through a large folder keeps only the freshest decode work instead of
//! spawning one OS thread per click.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    Enqueued,
    DroppedOldest,
    Closed,
}

struct Task {
    run: Box<dyn FnOnce() + Send + 'static>,
    cancel: Option<Box<dyn FnOnce() + Send + 'static>>,
}

struct Queue {
    tasks: VecDeque<Task>,
    closed: bool,
}

/// A fixed-size worker pool with a bounded LIFO-replacing queue.
pub struct TaskScheduler {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    capacity: usize,
}

impl TaskScheduler {
    /// Creates `workers` threads (at least 1) and a queue that holds at most
    /// `capacity` waiting tasks (at least 1). Running tasks are bounded by the
    /// worker count.
    pub fn new(workers: usize, capacity: usize) -> Self {
        let workers = workers.max(1);
        let capacity = capacity.max(1);
        let shared = Arc::new((
            Mutex::new(Queue {
                tasks: VecDeque::with_capacity(capacity),
                closed: false,
            }),
            Condvar::new(),
        ));
        for index in 0..workers {
            let shared = Arc::clone(&shared);
            let _ = thread::Builder::new()
                .name(format!("glassview-worker-{index}"))
                .spawn(move || worker_loop(shared));
        }
        Self { shared, capacity }
    }

    /// Submits a task. If the queue is already full, the oldest waiting task is
    /// discarded and replaced by this newer task.
    pub fn submit<F>(&self, task: F) -> SubmitOutcome
    where
        F: FnOnce() + Send + 'static,
    {
        self.submit_inner(Box::new(task), None)
    }

    /// Submits a task with a cancellation hook. If the bounded queue is full, the
    /// oldest waiting task is evicted and its hook runs immediately so callers can
    /// release any pending-state bookkeeping for that work.
    pub fn submit_with_cancel<F, C>(&self, task: F, on_cancel: C) -> SubmitOutcome
    where
        F: FnOnce() + Send + 'static,
        C: FnOnce() + Send + 'static,
    {
        self.submit_inner(Box::new(task), Some(Box::new(on_cancel)))
    }

    fn submit_inner(
        &self,
        run: Box<dyn FnOnce() + Send + 'static>,
        cancel: Option<Box<dyn FnOnce() + Send + 'static>>,
    ) -> SubmitOutcome {
        let (lock, ready) = &*self.shared;
        let (outcome, dropped_cancel) = {
            let Ok(mut queue) = lock.lock() else {
                return SubmitOutcome::Closed;
            };
            if queue.closed {
                return SubmitOutcome::Closed;
            }
            let (outcome, dropped_cancel) = if queue.tasks.len() >= self.capacity {
                let dropped = queue.tasks.pop_front().and_then(|task| task.cancel);
                (SubmitOutcome::DroppedOldest, dropped)
            } else {
                (SubmitOutcome::Enqueued, None)
            };
            queue.tasks.push_back(Task { run, cancel });
            (outcome, dropped_cancel)
        };
        if let Some(cancel) = dropped_cancel {
            cancel();
        }
        ready.notify_one();
        outcome
    }

    /// Returns the number of waiting tasks. Exposed for deterministic tests.
    #[cfg(test)]
    pub fn queued_len(&self) -> usize {
        let (lock, _) = &*self.shared;
        lock.lock().map(|queue| queue.tasks.len()).unwrap_or(0)
    }

    /// Number of waiting tasks this scheduler can hold.
    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

impl Drop for TaskScheduler {
    fn drop(&mut self) {
        let (lock, ready) = &*self.shared;
        if let Ok(mut queue) = lock.lock() {
            queue.closed = true;
            queue.tasks.clear();
            ready.notify_all();
        }
    }
}

fn worker_loop(shared: Arc<(Mutex<Queue>, Condvar)>) {
    let (lock, ready) = &*shared;
    loop {
        let task = {
            let Ok(mut queue) = lock.lock() else {
                return;
            };
            while queue.tasks.is_empty() && !queue.closed {
                queue = match ready.wait(queue) {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
            }
            if queue.closed {
                return;
            }
            queue.tasks.pop_front()
        };
        if let Some(task) = task {
            // A panic in a decoder must not kill the lane and strand every later task.
            let _ = catch_unwind(AssertUnwindSafe(task.run));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn full_queue_drops_oldest_waiting_task_and_keeps_newest() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_worker = Arc::clone(&gate);
        let scheduler = TaskScheduler::new(1, 2);
        let (tx, rx) = mpsc::channel();

        // Occupy the only worker so the next submissions wait in the bounded queue.
        scheduler.submit(move || {
            let (lock, cv) = &*gate_worker;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        });
        wait_until(|| scheduler.queued_len() == 0);

        for id in 0..3 {
            let tx = tx.clone();
            let outcome = scheduler.submit(move || {
                let _ = tx.send(id);
            });
            if id == 0 || id == 1 {
                assert_eq!(outcome, SubmitOutcome::Enqueued);
            } else {
                assert_eq!(outcome, SubmitOutcome::DroppedOldest);
            }
        }
        assert_eq!(scheduler.queued_len(), 2);
        assert_eq!(scheduler.capacity(), 2);

        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }

        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let second = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!((first, second), (1, 2));
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    }

    #[test]
    fn panicking_task_does_not_poison_worker() {
        let scheduler = TaskScheduler::new(1, 1);
        let (tx, rx) = mpsc::channel();
        scheduler.submit(|| panic!("simulated decoder panic"));
        scheduler.submit(move || {
            let _ = tx.send("alive");
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "alive");
    }

    #[test]
    fn evicted_task_runs_cancel_hook_once() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_worker = Arc::clone(&gate);
        let scheduler = TaskScheduler::new(1, 1);
        let (tx, rx) = mpsc::channel();
        scheduler.submit(move || {
            let (lock, cv) = &*gate_worker;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        });
        wait_until(|| scheduler.queued_len() == 0);
        scheduler.submit_with_cancel(|| {}, {
            let tx = tx.clone();
            move || {
                let _ = tx.send("old-cancelled");
            }
        });
        let outcome = scheduler.submit_with_cancel(
            || {},
            move || {
                let _ = tx.send("new-cancelled");
            },
        );
        assert_eq!(outcome, SubmitOutcome::DroppedOldest);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            "old-cancelled"
        );
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("condition did not become true");
    }
}
