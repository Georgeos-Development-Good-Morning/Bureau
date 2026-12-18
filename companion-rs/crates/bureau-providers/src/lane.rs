//! One blocking worker per lane, with a time limit: what every action handler uses to carry an
//! action out on the OS (a launch, a window, a light, a browser).
//!
//! Like the feeds' pollers: a call that hangs is given up on (the board hears "timed out") but
//! its thread cannot be stopped, so the next call in that lane is refused until it ends, instead
//! of leaving one more thread stuck for every tap. Which lanes there are (one for every
//! shortcut, one per light) and what is checked before one is entered (a rate limit) are each
//! handler's own business.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bureau_core::actions::ActionError;
use bureau_core::throttle::WarnBudget;

/// How long an action may take before the board hears "timed out".
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(10);

/// A lane; its clones are the same lane.
#[derive(Clone, Default)]
pub struct Lane(Arc<AtomicBool>);

/// The right to start the lane's one worker; held by the worker until its work really ends.
pub struct Permit(Arc<AtomicBool>);

impl Lane {
    /// The permit, or "timed out" while an earlier call in this lane is still stuck. Taken
    /// before anything is recorded against the caller, so a refused call costs no allowance.
    pub fn enter(&self, warnings: &WarnBudget) -> Result<Permit, ActionError> {
        if self.0.swap(true, Ordering::AcqRel) {
            warnings.warn(format_args!(
                "an earlier action is still running: not starting another"
            ));
            return Err(ActionError::new("timed out"));
        }
        Ok(Permit(self.0.clone()))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Permit {
    /// Runs blocking OS work on its own thread, waiting up to `limit`; the thread is left to
    /// finish and the lane stays taken until it does. A panic in the work is "failed".
    pub async fn run<T: Send + 'static>(
        self,
        limit: Duration,
        work: impl FnOnce() -> Result<T, ActionError> + Send + 'static,
    ) -> Result<T, ActionError> {
        let work = move || {
            let _permit = self; // freed when the work really ends, not when we stop waiting
            work()
        };
        match tokio::time::timeout(limit, tokio::task::spawn_blocking(work)).await {
            Err(_) => Err(ActionError::new("timed out")),
            Ok(Err(_)) => Err(ActionError::new("failed")),
            Ok(Ok(result)) => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stuck_worker_holds_its_lane_until_it_ends() {
        let (lane, warnings) = (Lane::default(), WarnBudget::default());
        let permit = lane.enter(&warnings).unwrap();
        let r = permit
            .run(Duration::from_millis(50), || {
                std::thread::sleep(Duration::from_millis(300));
                Ok(())
            })
            .await;
        assert_eq!(r, Err(ActionError::new("timed out")));
        assert_eq!(
            lane.enter(&warnings).err(),
            Some(ActionError::new("timed out")),
            "still stuck: nothing new is started"
        );
        assert!(
            Lane::default().enter(&warnings).is_ok(),
            "another lane is free"
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(lane.enter(&warnings).is_ok(), "the work ended: free again");
    }

    #[tokio::test]
    async fn the_works_answer_or_its_panic_is_the_result() {
        let warnings = WarnBudget::default();
        let lane = Lane::default();
        let ok = lane.enter(&warnings).unwrap().run(ACTION_TIMEOUT, || Ok(7));
        assert_eq!(ok.await, Ok(7));
        let refused = lane.enter(&warnings).unwrap().run(ACTION_TIMEOUT, || {
            Err::<(), _>(ActionError::new("not found"))
        });
        assert_eq!(refused.await, Err(ActionError::new("not found")));
        let panicked = lane
            .enter(&warnings)
            .unwrap()
            .run(ACTION_TIMEOUT, || -> Result<(), ActionError> {
                panic!("boom")
            });
        assert_eq!(panicked.await, Err(ActionError::new("failed")));
        assert!(lane.enter(&warnings).is_ok(), "a panic frees the lane too");
    }
}
