//! Work on many files at once.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Result;

const WORKERS: usize = 8;

/// `job`'s answer for each of `items`, in their order; the first error stops the rest.
pub(crate) fn map<T: Sync, R: Send>(
    items: &[T],
    job: impl Fn(&T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Ok(Vec::with_capacity(items.len())));
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(items.len()) {
            scope.spawn(|| {
                while let Some((at, item)) = {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    items.get(at).map(|item| (at, item))
                } {
                    let answer = job(item);
                    let mut done = done.lock().unwrap_or_else(|gone| gone.into_inner());
                    match (answer, done.as_mut()) {
                        (Ok(answer), Ok(all)) => all.push((at, answer)),
                        (Err(error), Ok(_)) => {
                            next.store(items.len(), Ordering::Relaxed);
                            *done = Err(error);
                        }
                        (_, Err(_)) => return,
                    }
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|gone| gone.into_inner())?;
    done.sort_unstable_by_key(|(at, _)| *at);
    Ok(done.into_iter().map(|(_, answer)| answer).collect())
}
