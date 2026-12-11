//! Shares which terminals this window showed with the other windows of the same core (the records of `seen_share.rs`; the
//! rules of what counts as seen are in `unseen.rs`).

use super::*;
use crate::identity::machine_key;
use crate::seen_share;
use std::time::{Duration, Instant};

/// The least time between two rounds of writes, so that a core that does not answer is not asked at every frame.
const MIN_GAP: Duration = Duration::from_secs(1);

impl DogrApp {
    /// Takes in what the machines' `dogr-seen` documents say, so that the marks of the next world follow it.
    ///
    /// Call it before `Unseen::update` with every watch step; the documents are the ones of the last feed update.
    // TEST:unseen[a_record_of_another_window_clears_the_mark]
    pub(super) fn take_in_seen(&mut self) {
        self.unseen.set_shared(seen_share::read(&self.documents));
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
        // The writer's cut for old records is made from this computer's wall clock; the statuses it is compared with are the
        // core's own unix milliseconds. This is the only place where a clock decides anything: a core whose clock is far
        // off only makes the cut drop too much or too little of the records of gone terminals, never a wrong dot.
        let now_ms = crate::store::now_secs().saturating_mul(1000);
        for job in self.unseen.jobs(&self.model.world.machines, now_ms) {
            // The connection that owns the document answers the write; none open, nothing is written (it stays pending).
            let Some(handle) = self.handles.of_machine(&job.owner) else {
                continue;
            };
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
                        if let Some(feed) = &app.feed {
                            feed.refresh();
                        }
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
}
