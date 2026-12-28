//! Threads that make generated ground ahead of the world threads.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Bound;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;

use libretrv_content::share::{cpu_threads, share_out_over};
use tracing::{error, warn};

type Job = Box<dyn FnOnce() + Send>;

/// How much nicer than trvd's other threads the ground threads run: a world thread that
/// wants a core gets it about three times as often as a ground thread.
pub const GROUND_NICE: i32 = 5;

/// The log of a job that panicked.
const PANICKED: &str = "a ground thread's job panicked; what it was to make is made when asked for";

/// When a job is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Now: someone waits for it.
    Now,
    /// Ahead of the stream of the world `world` (any number that tells the worlds apart), `rank`
    /// its place among that world's jobs, the lowest first.
    Ahead {
        world: usize,
        /// Its place.
        rank: u64,
    },
    /// Someone waits for it, but behind all that any world's stream needs.
    Far,
    /// Whenever no other job waits, and one at a time.
    Idle,
}

/// The ground threads. Cheap to share as `Arc<GroundPool>`.
pub struct GroundPool {
    shared: Arc<Shared>,
    threads: usize,
}

struct Shared {
    queue: Mutex<Queue>,
    more: Condvar,
}

/// The jobs waiting for a thread.
#[derive(Default)]
struct Queue {
    now: VecDeque<Job>,
    /// Per world, its jobs by rank, then by arrival.
    ahead: BTreeMap<usize, BTreeMap<(u64, u64), Job>>,
    far: VecDeque<Job>,
    idle: VecDeque<Job>,
    /// Whether a job of `idle` runs.
    idling: bool,
    /// The world whose job ran last.
    turn: Option<usize>,
    arrivals: u64,
    len: usize,
    closed: bool,
}

impl Queue {
    fn push(&mut self, need: Need, job: Job) {
        match need {
            Need::Now => self.now.push_back(job),
            Need::Ahead { world, rank } => {
                self.arrivals += 1;
                let jobs = self.ahead.entry(world).or_default();
                jobs.insert((rank, self.arrivals), job);
            }
            Need::Far => self.far.push_back(job),
            Need::Idle => self.idle.push_back(job),
        }
        self.len += 1;
    }

    /// The next job needed now.
    fn pop_now(&mut self) -> Option<Job> {
        let job = self.now.pop_front()?;
        self.len -= 1;
        Some(job)
    }

    /// The next job: one needed now, else the first of the next world after the last served, else
    /// a far one, else an idle one.
    fn pop(&mut self) -> Option<Job> {
        let job = self
            .now
            .pop_front()
            .or_else(|| self.pop_ahead())
            .or_else(|| self.far.pop_front())
            .or_else(|| {
                let job = (!self.idling).then(|| self.idle.pop_front()).flatten()?;
                self.idling = true;
                Some(job)
            })?;
        self.len -= 1;
        Some(job)
    }

    fn pop_ahead(&mut self) -> Option<Job> {
        {
            let after = self.turn.map_or(Bound::Unbounded, Bound::Excluded);
            let next = (self.ahead.range((after, Bound::Unbounded)).next())
                .or_else(|| self.ahead.iter().next())
                .map(|(&world, _)| world)?;
            let jobs = self.ahead.get_mut(&next)?;
            let (_, job) = jobs.pop_first()?;
            if jobs.is_empty() {
                self.ahead.remove(&next);
            }
            self.turn = Some(next);
            Some(job)
        }
    }
}

impl std::fmt::Debug for GroundPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroundPool")
            .field("threads", &self.threads)
            .field("queued", &self.queued())
            .finish()
    }
}

impl GroundPool {
    /// A pool of `threads` threads (at least one), named `trvd-ground-<n>`.
    pub fn new(threads: usize) -> std::io::Result<Arc<Self>> {
        let threads = threads.max(1);
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            more: Condvar::new(),
        });
        for n in 0..threads {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name(format!("trvd-ground-{n}"))
                .spawn(move || {
                    lower_priority();
                    while let Some(job) = shared.next() {
                        if catch_unwind(AssertUnwindSafe(job)).is_err() {
                            error!("{PANICKED}");
                        }
                    }
                })?;
        }
        Ok(Arc::new(Self { shared, threads }))
    }

    /// Queues `job`, needed now.
    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.queue(Need::Now, job);
    }

    /// Queues `job`, needed as `need` says.
    pub fn queue(&self, need: Need, job: impl FnOnce() + Send + 'static) {
        let job: Job = match need {
            Need::Idle => {
                let idling = Idling(Arc::downgrade(&self.shared));
                Box::new(move || {
                    let _idling = idling;
                    job();
                })
            }
            Need::Now | Need::Ahead { .. } | Need::Far => Box::new(job),
        };
        self.shared.lock().push(need, job);
        self.shared.more.notify_one();
    }

    /// Runs the jobs needed now on the calling thread too, until none waits.
    pub fn help(&self) {
        loop {
            let job = self.shared.lock().pop_now();
            let Some(job) = job else {
                return;
            };
            if catch_unwind(AssertUnwindSafe(job)).is_err() {
                error!("{PANICKED}");
            }
        }
    }

    /// The jobs waiting for a thread that someone needs: not the idle ones.
    pub fn queued(&self) -> usize {
        let queue = self.shared.lock();
        queue.len - queue.idle.len()
    }

    /// How many threads it has.
    pub fn threads(&self) -> usize {
        self.threads
    }
}

/// Lets the next idle job run when one ends, panic or not.
struct Idling(Weak<Shared>);

impl Drop for Idling {
    fn drop(&mut self) {
        if let Some(shared) = self.0.upgrade() {
            shared.lock().idling = false;
            shared.more.notify_one();
        }
    }
}

impl Drop for GroundPool {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.more.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job, waiting for one; `None` once the pool is gone and the queue empty.
    fn next(&self) -> Option<Job> {
        let mut queue = self.lock();
        loop {
            if let Some(job) = queue.pop() {
                return Some(job);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .more
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// What `work` gives for each of `items`, in their order. The calling thread and others at the
/// ground threads' priority share them out, as many as the machine has CPU threads.
pub(crate) fn share_out<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    share_out_over(cpu_threads(), lower_priority, items, work)
}

/// Puts the calling thread [`GROUND_NICE`] below its priority, as far as the system allows.
fn lower_priority() {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{getpriority_process, setpriority_process};
        // On Linux a thread's id names it alone to the priority calls.
        let me = Some(rustix::thread::gettid());
        let lowered = getpriority_process(me)
            .and_then(|nice| setpriority_process(me, (nice + GROUND_NICE).min(19)));
        if let Err(why) = lowered {
            warn!(%why, "a ground thread keeps the priority of the world threads");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_sorted_by_need_first() {
        let mut queue = Queue::default();
        let order = Arc::new(Mutex::new(Vec::new()));
        let job = |name: &'static str| -> Job {
            let order = Arc::clone(&order);
            Box::new(move || order.lock().unwrap().push(name))
        };
        let ahead = |world, rank| Need::Ahead { world, rank };
        queue.push(Need::Idle, job("idle"));
        queue.push(Need::Far, job("outline"));
        queue.push(ahead(1, 5), job("a far"));
        queue.push(ahead(1, 0), job("a near"));
        queue.push(ahead(2, 3), job("b"));
        queue.push(Need::Now, job("entry"));
        queue.push(ahead(1, 1), job("a next"));
        assert_eq!(queue.len, 7);
        while let Some(job) = queue.pop() {
            job();
        }
        let order = order.lock().unwrap().clone();
        let far = ["outline", "idle"];
        assert_eq!(order[..5], ["entry", "a near", "b", "a next", "a far"]);
        assert_eq!(order[5..], far);
        assert_eq!(queue.len, 0);
        // The first still runs.
        queue.push(Need::Idle, job("another"));
        assert!(queue.pop().is_none());
    }

    #[test]
    fn idle_jobs_run_one_after_another() {
        let pool = GroundPool::new(3).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..20 {
            let (tx, running) = (tx.clone(), Arc::clone(&running));
            pool.queue(Need::Idle, move || {
                use std::sync::atomic::Ordering::SeqCst;
                let others = running.fetch_add(1, SeqCst);
                thread::sleep(std::time::Duration::from_millis(1));
                running.fetch_sub(1, SeqCst);
                tx.send(others).unwrap();
                assert!(others > 0, "a panic lets the next run");
            });
        }
        drop(tx);
        assert_eq!(rx.iter().collect::<Vec<_>>(), [0; 20]);
    }
}
