//! Moves what an attachment says from the library's blocking stream into the window's async world, and tells what an end
//! of a stream means for the pane.
//!
//! The library's [`Attachment`] is read with a blocking `recv`. The window reads on its own executor, so one small thread
//! per attachment forwards each item into an `async_channel`, and the pane's reader task awaits that. The forwarder does
//! NOT acknowledge anything: credit goes back to the core only after the view has fed the bytes to its screen
//! ([`crate::core_io::CoreIo`]'s `credit`), so a slow screen holds the output back and the queue between the thread and
//! the task is bounded by the library's in-flight budget.
// TEST:pump::tests (this file)
use dogr_shell::{Attachment, EndReason, LimitKind, StreamItem};

/// One thing the forwarder passes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pumped {
    /// An item of the stream that is not the last one (output, a resize, an exit, a failed input).
    Item(StreamItem),
    /// The stream is over, with what the library knows about why. Nothing follows.
    End {
        /// Why it ended; whether attaching again can help depends on it ([`problem_text`]).
        reason: EndReason,
        /// The core's own words about the end, when it gave some (data from the core, not a translated text).
        note: Option<String>,
    },
}

/// Starts the thread that forwards one attachment's stream and returns where it arrives.
///
/// The thread ends after the last item (`End`), or when nobody reads any more (the pane was closed): then it detaches so
/// that the core hears that this viewer is gone. Dropping the pane's handle side first (`detach` on the handle) makes the
/// stream end with `Detached`, which also ends the thread.
///
/// # Parameters
/// - `attachment`: the attachment; the thread owns it from now on, because the library detaches when it is dropped.
///
/// # Returns
/// The receiving side. It closes without an `End` only when the thread could not be started or died.
// TEST:tests/live.rs (an attached terminal's output arrives and ends in an `End`)
pub fn forward(mut attachment: Attachment) -> async_channel::Receiver<Pumped> {
    let (out, items) = async_channel::unbounded();
    let spawned = std::thread::Builder::new()
        .name("dogr-attach".into())
        .spawn(move || {
            while let Some(item) = attachment.recv() {
                let last = matches!(item, StreamItem::Ended(_));
                let pumped = match item {
                    StreamItem::Ended(reason) => Pumped::End {
                        reason,
                        note: attachment.end_note(),
                    },
                    item => Pumped::Item(item),
                };
                // Nobody reads any more: the pane is gone, so the viewer leaves.
                if out.send_blocking(pumped).is_err() {
                    attachment.handle().detach();
                    return;
                }
                if last {
                    return;
                }
            }
        });
    // A thread that could not start drops the sender with its closure: the receiver closes at once, and the pane says
    // that the connection was lost.
    drop(spawned);
    items
}

/// What a pane says over its screen when its stream is over.
///
/// A terminal that is gone for good and a connection that is lost are told apart, as before the library: the first says
/// the terminal closed (do not attach again), the second that the core was lost (the person can attach again by choosing
/// the pane after the core is back).
///
/// # Parameters
/// - `reason`: why the stream ended.
/// - `note`: the core's own words, when it gave some.
///
/// # Returns
/// The words to show, or `None` when the window itself detached (nobody needs to be told).
// TEST:pump::tests[a_closed_terminal_and_a_lost_connection_are_told_apart, our_own_detach_says_nothing, the_cores_words_follow_a_closed_terminal]
pub fn problem_text(reason: &EndReason, note: Option<&str>) -> Option<String> {
    Some(match reason {
        EndReason::Detached => return None,
        EndReason::Closed => match note.filter(|n| !n.is_empty()) {
            Some(why) => format!("terminal closed: {why}"),
            None => "terminal closed".to_owned(),
        },
        EndReason::StreamEnded => "terminal closed: the stream ended".to_owned(),
        EndReason::Overrun => {
            "the terminal sent more than the window could take; choose the pane again".to_owned()
        }
        EndReason::LimitExceeded(kind) => format!("terminal stopped: {}", limit_words(*kind)),
        EndReason::Protocol(why) => format!("the core broke the protocol: {why}"),
        // `Lost` and every reason the library adds later: the connection is the likeliest thing that went wrong.
        _ => "connection to the core lost".to_owned(),
    })
}

/// The words for a limit that was exceeded.
///
/// # Parameters
/// - `kind`: the limit.
fn limit_words(kind: LimitKind) -> &'static str {
    match kind {
        LimitKind::InFlightBytes => "too much output was waiting to be drawn",
        LimitKind::FramePayload | LimitKind::Line => "the core sent something too large",
        _ => "a limit of the connection was exceeded",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_terminal_and_a_lost_connection_are_told_apart() {
        let closed = problem_text(&EndReason::Closed, None).unwrap();
        let lost = problem_text(&EndReason::Lost, None).unwrap();
        assert_eq!(closed, "terminal closed");
        assert_eq!(lost, "connection to the core lost");
        assert_ne!(closed, lost);
    }

    #[test]
    fn our_own_detach_says_nothing() {
        assert_eq!(problem_text(&EndReason::Detached, Some("bye")), None);
    }

    #[test]
    fn the_cores_words_follow_a_closed_terminal() {
        assert_eq!(
            problem_text(&EndReason::Closed, Some("exited with 3")).as_deref(),
            Some("terminal closed: exited with 3")
        );
        // An empty note is no words.
        assert_eq!(
            problem_text(&EndReason::Closed, Some("")).as_deref(),
            Some("terminal closed")
        );
    }

    #[test]
    fn a_reason_the_window_does_not_know_still_says_something() {
        assert!(
            problem_text(&EndReason::Protocol("bad frame".into()), None)
                .unwrap()
                .contains("bad frame")
        );
        assert!(
            problem_text(&EndReason::LimitExceeded(LimitKind::InFlightBytes), None)
                .unwrap()
                .contains("waiting")
        );
        assert!(problem_text(&EndReason::Overrun, None).is_some());
    }
}
