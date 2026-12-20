//! Shares which terminals this window showed with the other windows of the same core (the records of `seen_share.rs`; the
//! rules of what counts as seen are in `unseen.rs`).

use super::*;
use crate::identity::machine_key;
use crate::seen_share;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The least time between two rounds of writes, so that a core that does not answer is not asked at every frame.
const MIN_GAP: Duration = Duration::from_secs(1);
/// The longest the window waits when it quits for the records that still wait to be written. A core that answers writes in
/// a few milliseconds; one that does not must not hold the quit for the three seconds a document call may take.
const QUIT_WAIT: Duration = Duration::from_millis(1500);

/// One write made at quit: it gives back its job when the document took it.
type SaveCall = Box<dyn FnOnce() -> Option<seen_share::Job> + Send>;

/// Runs blocking calls on threads of their own and waits for them, but no longer than `wait` in all.
///
/// # Parameters
/// - `calls`: the calls to run.
/// - `wait`: the longest time to wait for all of them together.
///
/// # Returns
/// The results of the calls that ended in time, in the order they ended. A call that did not end goes on in the
/// background and its result is dropped.
// TEST:ui::seen_area::tests[the_quit_waits_only_so_long]
fn run_within<R: Send + 'static>(
    calls: Vec<Box<dyn FnOnce() -> R + Send>>,
    wait: Duration,
) -> Vec<R> {
    let (send, receive) = mpsc::channel();
    let count = calls.len();
    for call in calls {
        let send = send.clone();
        std::thread::spawn(move || {
            // The window may have stopped waiting already: a result nobody reads is dropped.
            let _ = send.send(call());
        });
    }
    let deadline = Instant::now() + wait;
    let mut results = Vec::with_capacity(count);
    while results.len() < count {
        let left = deadline.saturating_duration_since(Instant::now());
        match receive.recv_timeout(left) {
            Ok(result) => results.push(result),
            Err(_) => break,
        }
    }
    results
}

impl DogrApp {
    /// Takes in what the machines' `dogr-seen` documents say, so that the marks of the next world follow it.
    ///
    /// Call it before `Unseen::update` with every watch step; the documents are the ones of the last feed update.
    // TEST:unseen[a_record_of_another_window_clears_the_mark]
    pub(super) fn take_in_seen(&mut self) {
        self.unseen
            .set_shared(seen_share::read(&self.all_documents()));
    }

    /// Writes the records of what this window showed, one background write per machine, when there are any.
    ///
    /// It is cheap to call: it does nothing without a pending record, and at most one round is made per second (the
    /// retry timer of `ui/layout_sync_area.rs` calls it too, so a failed write is tried again).
    ///
    /// # Parameters
    /// - `cx`: the window context that schedules the background work and receives its completion.
    pub(super) fn flush_seen(&mut self, cx: &mut Context<Self>) {
        if !self.unseen.has_pending() {
            return;
        }
        if self
            .seen_flushed_at
            .is_some_and(|at| at.elapsed() < MIN_GAP)
        {
            return;
        }
        self.seen_flushed_at = Some(Instant::now());
        for (job, handle) in self.seen_jobs() {
            // One write per machine at a time, so two of ours never race each other for the same document.
            let owner_key = machine_key(&job.owner);
            if !self.seen_writes.insert(owner_key.clone()) {
                continue;
            }
            let background = job.clone();
            let work = cx.background_spawn(async move { background.save(handle.as_ref()) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |app, cx| {
                    app.seen_writes.remove(&owner_key);
                    // A failed write leaves the records pending; the next round tries again.
                    if result.is_some() {
                        app.unseen.acknowledge(&job);
                        // The other windows learn it from the watch; this one reads the document now rather than at the
                        // next change.
                        app.refresh_feed_of(&job.owner);
                        // A record noted while this write ran waits for no timer: send it now (only after a success, so
                        // a machine that fails is not asked again in a tight loop; the throttle is lifted for it).
                        if app.unseen.has_pending() {
                            app.seen_flushed_at = None;
                            app.flush_seen(cx);
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// The writes to make now, each with the connection that answers it.
    ///
    /// # Returns
    /// One job per machine with records waiting whose document can be written and whose connection is open (a record of
    /// a machine with no open connection stays pending).
    fn seen_jobs(&self) -> Vec<(seen_share::Job, crate::backend::Handle)> {
        // The writer's cut for old records is made from this computer's wall clock; the statuses it is compared with are the
        // core's own unix milliseconds. This is the only place where a clock decides anything: a core whose clock is far
        // off only makes the cut drop too much or too little of the records of gone terminals, never a wrong dot.
        let now_ms = crate::store::now_secs().saturating_mul(1000);
        self.unseen
            .jobs(&self.model.world.machines, now_ms)
            .into_iter()
            .filter_map(|job| {
                let handle = self.handles.of_machine(&job.owner)?;
                Some((job, handle))
            })
            .collect()
    }

    /// Registers the last write of the records when the app quits: a look that was noted in the last second (the throttle
    /// of [`Self::flush_seen`]) or whose write had not come back would otherwise be lost, and the next start would show
    /// that agent as finished and unseen again.
    ///
    /// The write is made in the hook itself, not in the future it returns, because the app waits only a fraction of a
    /// second for those futures. It must be registered before the hooks that close the connections (`start_dgrn`), which
    /// run in the order they were registered.
    ///
    /// # Parameters
    /// - `cx`: the view context (the hook belongs to this window).
    // TEST:ui::seen_area::tests[the_quit_waits_only_so_long]
    pub(super) fn flush_seen_on_quit(cx: &mut Context<Self>) {
        cx.on_app_quit(|this, _| {
            if this.unseen.has_pending() {
                // No throttle and no wait for a write in progress: the document's compare-and-set keeps two writes of
                // ours from losing each other's records.
                let calls: Vec<SaveCall> = this
                    .seen_jobs()
                    .into_iter()
                    .map(|(job, handle)| -> SaveCall {
                        Box::new(move || job.save(handle.as_ref()).map(|_| job))
                    })
                    .collect();
                for job in run_within(calls, QUIT_WAIT).into_iter().flatten() {
                    this.unseen.acknowledge(&job);
                }
            }
            async {}
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::run_within;
    use std::time::{Duration, Instant};

    #[test]
    fn the_quit_waits_only_so_long() {
        let fast: Box<dyn FnOnce() -> u32 + Send> = Box::new(|| 1);
        let slow: Box<dyn FnOnce() -> u32 + Send> = Box::new(|| {
            std::thread::sleep(Duration::from_secs(5));
            2
        });
        let started = Instant::now();
        let results = run_within(vec![fast, slow], Duration::from_millis(200));
        // The call that ended is there; the one that hangs is given up after the wait.
        assert_eq!(results, vec![1]);
        assert!(started.elapsed() < Duration::from_secs(2));
        // With nothing to run nothing is waited for.
        let none: Vec<Box<dyn FnOnce() -> u32 + Send>> = Vec::new();
        let started = Instant::now();
        assert!(run_within(none, Duration::from_secs(5)).is_empty());
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
