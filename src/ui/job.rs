//! Driver work on its own thread. Queries may wait for the driver settings lock.
use crate::widgets::Context;
use anyhow::{Result, anyhow};
use std::{
    thread::{self, JoinHandle},
    time::Duration,
};

/// At most one piece of work. Starting another forgets the earlier result.
pub(super) struct Job<T> {
    handle: Option<JoinHandle<Result<T>>>,
    must_finish: bool,
}

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self {
            handle: None,
            must_finish: false,
        }
    }
}

impl<T: Send + 'static> Job<T> {
    pub(super) fn read(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        Self {
            handle: Some(thread::spawn(work)),
            must_finish: false,
        }
    }

    /// Dropping this waits for the work, so closing the app can't cut a save short.
    pub(super) fn write(work: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let mut job = Self::read(work);
        job.must_finish = true;
        job
    }

    pub(super) fn busy(&self) -> bool {
        self.handle.is_some()
    }

    /// The result, once. Call it every frame while the result is wanted.
    pub(super) fn take(&mut self, ctx: &Context) -> Option<Result<T>> {
        if !self.handle.as_ref()?.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(50));
            return None;
        }
        ctx.request_repaint();
        let result = self.handle.take()?.join();
        Some(result.unwrap_or_else(|_| Err(anyhow!("The driver task stopped."))))
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        if self.must_finish
            && let Some(handle) = self.handle.take()
        {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Instant,
    };

    fn wait<T: Send + 'static>(job: &mut Job<T>) -> Option<Result<T>> {
        let (ctx, start) = (Context::default(), Instant::now());
        while start.elapsed() < Duration::from_secs(5) {
            if let Some(result) = job.take(&ctx) {
                return Some(result);
            }
            thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn gives_each_result_once_and_reports_a_panic() {
        let mut job = Job::read(|| Ok(1));
        assert!(job.busy());
        assert_eq!(wait(&mut job).unwrap().unwrap(), 1);
        assert!(!job.busy() && job.take(&Context::default()).is_none());
        let mut job = Job::<()>::read(|| panic!("expected by this test"));
        assert!(wait(&mut job).unwrap().is_err());
    }

    #[test]
    fn a_read_does_not_delay_shutdown() {
        let (release, gate) = std::sync::mpsc::channel();
        let job = Job::read(move || {
            gate.recv_timeout(Duration::from_secs(5))?;
            Ok(())
        });
        drop(job);
        release.send(()).unwrap();
    }

    #[test]
    fn a_save_finishes_before_it_is_dropped() {
        static DONE: AtomicBool = AtomicBool::new(false);
        drop(Job::write(|| {
            thread::sleep(Duration::from_millis(50));
            DONE.store(true, Ordering::SeqCst);
            Ok(())
        }));
        assert!(DONE.load(Ordering::SeqCst));
    }
}
