//! Saves that wait until a drag or a burst of changes has settled, instead of
//! writing the file for every step.
use crate::widgets::Context;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Pending(Option<Instant>);

impl Pending {
    /// Something changed. Save once nothing has changed for half a second.
    pub(super) fn mark(&mut self, ctx: &Context) {
        self.0 = Some(Instant::now() + DELAY);
        ctx.request_repaint_after(DELAY);
    }

    /// True once when the save is due. Call it every frame, also while hidden.
    pub(super) fn due(&mut self, ctx: &Context) -> bool {
        let Some(at) = self.0 else { return false };
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.0 = None;
            return true;
        }
        ctx.request_repaint_after(left);
        false
    }

    /// True once if a save is still waiting. For closing the app and for
    /// actions that must be on disk at once.
    pub(super) fn flush(&mut self) -> bool {
        self.0.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_once_after_the_last_change() {
        let ctx = Context::default();
        let mut pending = Pending::default();
        assert!(!pending.due(&ctx) && !pending.flush());
        pending.mark(&ctx);
        assert!(!pending.due(&ctx));
        pending.0 = Some(Instant::now());
        assert!(pending.due(&ctx) && !pending.due(&ctx));
        pending.mark(&ctx);
        assert!(pending.flush() && !pending.flush());
    }
}
