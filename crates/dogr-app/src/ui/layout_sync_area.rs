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
        let Some(core) = self.core.clone() else {
            return;
        };
        for job in self.store.layout_jobs() {
            if !self.layout_writes.insert(job.source.id.clone()) {
                continue;
            }
            let background = job.clone();
            let core = core.clone();
            let work = cx.background_spawn(async move { background.save(&core) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |app, cx| {
                    app.layout_writes.remove(&job.source.id);
                    if let Some(doc) = result {
                        app.store.acknowledge_layout(&job, &doc);
                        // Read the merged view even if the change event was missed (or a retry was a no-op).
                        if let Some(watch) = &app.watch {
                            watch.refresh();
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
                    .update(cx, |app, cx| app.flush_shared_layout(cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}
