//! File dialogs on their own thread. The HUD, overlay, shortcuts and capture
//! keep running while one is open.
use crate::widgets::Context;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

static OPEN: AtomicUsize = AtomicUsize::new(0);

/// How many dialogs are on screen, for every page together.
pub(super) fn open_dialogs() -> usize {
    OPEN.load(Ordering::Relaxed)
}

/// Counts a dialog until its thread ends, also after a panic.
struct Counted;

impl Counted {
    fn new() -> Self {
        OPEN.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
}

/// At most one open dialog. Keep it in the state of the page that opens it.
pub(super) struct Picker<T = PathBuf>(Option<Receiver<Option<T>>>);

impl<T> Default for Picker<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> Picker<T> {
    /// `dialog` builds, shows and waits for the dialog, for example
    /// `|| rfd::FileDialog::new().pick_file()`. Ignored while one is open.
    pub(super) fn open(
        &mut self,
        ctx: &Context,
        dialog: impl FnOnce() -> Option<T> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let counted = Counted::new();
        let spawned = std::thread::Builder::new()
            .name("file-dialog".into())
            .spawn(move || {
                let _ = tx.send(dialog());
                drop(counted);
                ctx.request_repaint();
            });
        self.0 = spawned.is_ok().then_some(rx);
    }

    /// A dialog is open. Disable the button that opens it.
    pub(super) fn busy(&self) -> bool {
        self.0.is_some()
    }

    /// The choice, once. Call it every frame the page is drawn, or from
    /// `App::update` when the choice starts or writes something. `None` while
    /// the dialog is open, after a cancel and when nothing was asked.
    pub(super) fn take(&mut self) -> Option<T> {
        match self.0.as_ref()?.try_recv() {
            Ok(choice) => {
                self.0 = None;
                choice
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.0 = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T: Send + 'static>(picker: &mut Picker<T>) -> Option<T> {
        let start = Instant::now();
        while picker.busy() && start.elapsed() < Duration::from_secs(5) {
            if let Some(choice) = picker.take() {
                return Some(choice);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn returns_one_choice_and_ignores_a_second_dialog() {
        let ctx = Context::default();
        let mut picker = Picker::default();
        assert!(!picker.busy() && picker.take().is_none());
        picker.open(&ctx, || Some(1));
        picker.open(&ctx, || Some(2));
        assert_eq!(wait(&mut picker), Some(1));
        assert!(!picker.busy() && picker.take().is_none());
        picker.open(&ctx, || None::<i32>);
        assert_eq!(wait(&mut picker), None);
        assert!(!picker.busy());
    }
}
