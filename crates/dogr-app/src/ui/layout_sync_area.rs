//! Drives durable workspace edits to the owning core without blocking the window.

use super::*;
use std::time::Duration;

/// Retry lost writes even when the watch has nothing new to deliver.
const RETRY: Duration = Duration::from_secs(3);

impl DogrApp {
    /// Saves the local edit and starts one background write per owning session, when reachable.
    ///
    /// # Parameters
    /// - `cx`: the window context that schedules background work and receives its completion.
    pub(super) fn flush_shared_layout(&mut self, cx: &mut Context<Self>) {
        self.flush_store();
        for job in self.store.layout_jobs() {
            // The connection that owns the document answers the write; none open, nothing is written (the outbox stays).
            let Some(handle) = self.handles.of_machine(&job.owner) else {
                continue;
            };
            // One write per owning machine at a time; the machine's key names it.
            let owner_key = identity::machine_key(&job.owner);
            if !self.layout_writes.insert(owner_key.clone()) {
                continue;
            }
            let background = job.clone();
            let work = cx.background_spawn(async move { background.save(handle.as_ref()) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |app, cx| {
                    app.layout_writes.remove(&owner_key);
                    if let Some(doc) = result {
                        app.store.acknowledge_layout(&job, &doc);
                        // Read the merged view even if the change event was missed (or a retry was a no-op).
                        if let Some(feed) = &app.feed {
                            feed.refresh();
                        }
                        app.flush_shared_layout(cx);
                    }
                    // A failed write leaves the outbox intact. The retry timer will try again.
                });
            })
            .detach();
        }
    }

    /// Starts the retry timer; the observed core document still decides which sessions are writable.
    ///
    /// # Parameters
    /// - `cx`: the window context that owns the timer.
    pub(super) fn start_layout_retry(&mut self, cx: &mut Context<Self>) {
        self._layout_retry = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RETRY).await;
                if this
                    .update(cx, |app, cx| {
                        app.flush_shared_layout(cx);
                        // The records of what this window showed ride the same timer (`ui/seen_area.rs`).
                        app.flush_seen(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}
