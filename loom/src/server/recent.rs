//! CER-574: one answer shared by the requests that ask for it at about the same moment. A page opens several reads that
//! each need the session cards (the board's who-works-on-what, the Room's cards); the first computes them, the others
//! wait for it and take the same answer. The machine's processes and ports are probed at most every few seconds.

use std::sync::{Arc, Mutex};

use crate::error::Result;

/// An answer computed once for the requests that ask while it is being computed, and reused for `every` after: the
/// session cards a page's reads share (`every` zero: only those that waited), and the machine's processes and ports
/// (the probe runs `ps` and `lsof`, slower than every database read of its page).
pub struct Every<T> {
    /// When the newest answer was computed, how many computations finished before it, and the answer.
    last: Mutex<(Option<std::time::Instant>, u64, Option<Arc<T>>)>,
    flight: tokio::sync::Mutex<()>,
}

impl<T> Default for Every<T> {
    fn default() -> Self {
        Every { last: Mutex::new((None, 0, None)), flight: tokio::sync::Mutex::new(()) }
    }
}

impl<T> Every<T> {
    /// The newest answer when it is younger than `every`, or when it finished after `since` (the computations done
    /// when the caller began waiting): a request that waited on a computation takes its answer.
    fn fresh(&self, every: std::time::Duration, since: Option<u64>) -> Option<Arc<T>> {
        let last = self.last.lock().ok()?;
        let young = last.0.is_some_and(|at| at.elapsed() < every);
        let finished_while_waiting = since.is_some_and(|n| last.1 > n);
        (young || finished_while_waiting).then(|| last.2.clone()).flatten()
    }

    fn done(&self) -> u64 {
        self.last.lock().map(|l| l.1).unwrap_or_default()
    }

    pub async fn once<F, Fut>(&self, every: std::time::Duration, compute: F) -> Result<Arc<T>>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        if let Some(v) = self.fresh(every, None) {
            return Ok(v);
        }
        let before = self.done();
        let _flight = self.flight.lock().await;
        if let Some(v) = self.fresh(every, Some(before)) {
            return Ok(v);
        }
        let v = Arc::new(compute().await?);
        if let Ok(mut last) = self.last.lock() {
            *last = (Some(std::time::Instant::now()), last.1 + 1, Some(v.clone()));
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn requests_together_share_one_answer_and_a_later_one_computes_again() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let every: Arc<Every<usize>> = Arc::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let ask = |within: Duration| {
            let (every, runs) = (every.clone(), runs.clone());
            async move {
                every
                    .once(within, || async move {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok(runs.fetch_add(1, Ordering::SeqCst))
                    })
                    .await
                    .map(|v| *v)
            }
        };
        let now = Duration::ZERO;
        let (a, b) = rt.block_on(async { tokio::join!(tokio::spawn(ask(now)), tokio::spawn(ask(now))) });
        assert_eq!((a.unwrap().unwrap(), b.unwrap().unwrap()), (0, 0), "the one that waited takes the answer");
        assert_eq!(rt.block_on(ask(now)).unwrap(), 1, "a request after it computes again");
        assert_eq!(rt.block_on(ask(Duration::from_secs(60))).unwrap(), 1, "within a window: the same answer");
    }
}
