//! When to tell the person that an agent needs them or has finished: the rules, and the clock that applies them.
//!
//! The rules are the ones of the iOS app's notification page (`NotifyRules.swift`), judged here on the computer itself
//! because the desktop app sees the agents' states directly: a message goes out when an agent has needed the person (or
//! has been finished) for a set number of seconds without a change, and nobody is looking at its pane. It can be
//! repeated a few times, and quiet hours keep it silent at night. The pure part (this file) decides; the window sends
//! the system notifications and keeps the clock ticking (see `ui/notify_area.rs`).
//!
//! What the desktop does not do (yet): the per-pane "notify for this pane" choice of the iOS app, and the check that
//! the agent's screen has also stopped changing (the app has no screen of a pane it is not attached to).
// TEST:notify::tests (this file)

use std::collections::{HashMap, HashSet};

use dogr_hc::facts::AgentStatus;
use serde::{Deserialize, Serialize};

/// The longest wait before a message, in seconds (the iOS limit).
pub const STILL_MAX: u32 = 60;
/// The step of the wait, in seconds.
pub const STILL_STEP: u32 = 5;
/// The wait a new setup starts with, in seconds.
pub const DEFAULT_STILL: u32 = 40;
/// The shortest and the longest time between two reminders, in minutes.
pub const EVERY_MIN: u32 = 5;
/// See [`EVERY_MIN`].
pub const EVERY_MAX: u32 = 120;
/// The step of the time between reminders, in minutes.
pub const EVERY_STEP: u32 = 5;
/// The time between reminders a new setup starts with, in minutes.
pub const DEFAULT_EVERY: u32 = 10;
/// The fewest and the most reminders after the first message.
pub const COUNT_MIN: u32 = 1;
/// See [`COUNT_MIN`].
pub const COUNT_MAX: u32 = 5;
/// The number of reminders a new setup starts with.
pub const DEFAULT_COUNT: u32 = 3;
/// The step of the quiet hours' ends, in minutes.
pub const MINUTE_STEP: u32 = 30;
/// Minutes in a day.
pub const DAY: u32 = 24 * 60;

/// The rule of one kind of message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Whether this kind of message is sent at all.
    pub on: bool,
    /// How long the state must have stayed the same before the message goes out, in seconds; 0 sends it at once.
    #[serde(rename = "stillSec")]
    pub still_sec: u32,
}

impl Default for Event {
    fn default() -> Self {
        Event {
            on: true,
            still_sec: DEFAULT_STILL,
        }
    }
}

/// The reminder rule: the same message again while nothing has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Repeat {
    /// Whether reminders are sent.
    pub on: bool,
    /// The time between two messages, in minutes.
    #[serde(rename = "everyMin")]
    pub every_min: u32,
    /// How many reminders follow the first message.
    pub count: u32,
}

impl Default for Repeat {
    fn default() -> Self {
        Repeat {
            on: false,
            every_min: DEFAULT_EVERY,
            count: DEFAULT_COUNT,
        }
    }
}

/// The quiet hours: no message goes out between `from_min` and `to_min` (the window may wrap past midnight).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Quiet {
    /// Whether the quiet hours are kept.
    pub on: bool,
    /// The start, in minutes after midnight (local time).
    #[serde(rename = "fromMin")]
    pub from_min: u32,
    /// The end, in minutes after midnight (local time).
    #[serde(rename = "toMin")]
    pub to_min: u32,
}

impl Default for Quiet {
    fn default() -> Self {
        Quiet {
            on: false,
            from_min: 23 * 60,
            to_min: 7 * 60,
        }
    }
}

/// All the rules, as they are saved in the settings file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// The main switch: off means no message at all (a new setup starts with it off, so the first message is the
    /// person's own choice and the system's permission question comes when they asked for it).
    pub on: bool,
    /// The agent needs the person (a question, a permission, an error).
    pub blocked: Event,
    /// The agent finished its turn.
    pub done: Event,
    /// The reminders.
    pub repeat: Repeat,
    /// The quiet hours.
    pub quiet: Quiet,
}

/// One number of the rules that the settings page changes with a minus and a plus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The wait before the "needs you" message.
    BlockedStill,
    /// The wait before the "finished" message.
    DoneStill,
    /// The time between reminders.
    RepeatEvery,
    /// The number of reminders.
    RepeatCount,
    /// The start of the quiet hours.
    QuietFrom,
    /// The end of the quiet hours.
    QuietTo,
}

/// Brings a number onto the nearest step inside a range.
///
/// # Parameters
/// - `value`: the number.
/// - `min`: the smallest allowed.
/// - `max`: the largest allowed.
/// - `step`: the distance between allowed numbers, counted from zero.
///
/// # Returns
/// The allowed number nearest to `value` (halves go up), never outside `min..=max`.
fn on_step(value: u32, min: u32, max: u32, step: u32) -> u32 {
    let rounded = (value.saturating_add(step / 2) / step) * step;
    rounded.clamp(min, max)
}

impl Rules {
    /// The same rules with every number brought into its range and onto its step (a hand-edited file may hold anything).
    // TEST:notify[a_hand_edited_file_is_brought_onto_the_steps]
    pub fn valid(mut self) -> Rules {
        self.blocked.still_sec = on_step(self.blocked.still_sec, 0, STILL_MAX, STILL_STEP);
        self.done.still_sec = on_step(self.done.still_sec, 0, STILL_MAX, STILL_STEP);
        self.repeat.every_min = on_step(self.repeat.every_min, EVERY_MIN, EVERY_MAX, EVERY_STEP);
        self.repeat.count = self.repeat.count.clamp(COUNT_MIN, COUNT_MAX);
        // A time of day wraps: 24:00 is 00:00.
        self.quiet.from_min = on_step(self.quiet.from_min, 0, DAY, MINUTE_STEP) % DAY;
        self.quiet.to_min = on_step(self.quiet.to_min, 0, DAY, MINUTE_STEP) % DAY;
        self
    }

    /// The rules after one step of one number.
    ///
    /// # Parameters
    /// - `field`: which number.
    /// - `up`: `true` for the plus, `false` for the minus.
    ///
    /// # Returns
    /// The new rules, or `None` when the number is already at its limit. The times of the quiet hours never stop: they
    /// go round the clock.
    // TEST:notify[a_step_stops_at_the_limit_and_the_clock_goes_round]
    pub fn step(&self, field: Field, up: bool) -> Option<Rules> {
        let mut next = *self;
        // A number with limits: one step, or nothing at the limit.
        let limited = |value: u32, min: u32, max: u32, step: u32| -> Option<u32> {
            if up {
                (value + step <= max).then_some(value + step)
            } else {
                value.checked_sub(step).filter(|v| *v >= min)
            }
        };
        // A time of day: one step round the clock.
        let round = |value: u32| -> u32 {
            if up {
                (value + MINUTE_STEP) % DAY
            } else {
                (value + DAY - MINUTE_STEP) % DAY
            }
        };
        match field {
            Field::BlockedStill => {
                next.blocked.still_sec = limited(self.blocked.still_sec, 0, STILL_MAX, STILL_STEP)?
            }
            Field::DoneStill => {
                next.done.still_sec = limited(self.done.still_sec, 0, STILL_MAX, STILL_STEP)?
            }
            Field::RepeatEvery => {
                next.repeat.every_min =
                    limited(self.repeat.every_min, EVERY_MIN, EVERY_MAX, EVERY_STEP)?
            }
            Field::RepeatCount => {
                next.repeat.count = limited(self.repeat.count, COUNT_MIN, COUNT_MAX, 1)?
            }
            Field::QuietFrom => next.quiet.from_min = round(self.quiet.from_min),
            Field::QuietTo => next.quiet.to_min = round(self.quiet.to_min),
        }
        Some(next)
    }
}

/// Whether a minute of the day falls in the quiet hours.
///
/// # Parameters
/// - `quiet`: the quiet hours.
/// - `minute`: the minute of the day, from 0 to 1439.
///
/// # Returns
/// `true` when the quiet hours are on and the minute is from their start up to (not including) their end. A window
/// whose end is before its start wraps past midnight; one whose two ends are equal is empty.
// TEST:notify[quiet_hours_wrap_past_midnight]
pub fn in_quiet(quiet: &Quiet, minute: u32) -> bool {
    if !quiet.on || quiet.from_min == quiet.to_min {
        return false;
    }
    if quiet.from_min < quiet.to_min {
        minute >= quiet.from_min && minute < quiet.to_min
    } else {
        minute >= quiet.from_min || minute < quiet.to_min
    }
}

/// The text of a time of day, `07:30`.
///
/// # Parameters
/// - `minute`: minutes after midnight.
// TEST:notify[a_time_of_day_is_shown_as_hours_and_minutes]
pub fn clock_text(minute: u32) -> String {
    let minute = minute % DAY;
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What a message is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The agent needs the person.
    Blocked,
    /// The agent finished its turn.
    Done,
}

/// A message to send now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// The pane's key, kept under the old field name (also the tag of the system notification, so a reminder replaces the
    /// earlier message).
    pub address: String,
    /// What it is about.
    pub kind: Kind,
    /// 0 for the first message, then 1, 2, ... for the reminders.
    pub reminder: u32,
}

/// What one look at the world decided.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The messages to send now.
    pub alerts: Vec<Alert>,
    /// The panes whose earlier message is out of date (the agent moved on, the person looked, the pane is gone): the
    /// message should be taken back from the notification centre.
    pub cleared: Vec<String>,
}

/// One agent pane as the tracker sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen<'a> {
    /// The pane's key, kept under the old field name.
    pub address: &'a str,
    /// What the program says it does.
    pub status: AgentStatus,
}

/// What is known about one pane.
#[derive(Clone, Copy, Debug)]
struct Track {
    /// The status at the last look, to see a turn that just ended.
    last: AgentStatus,
    /// The state that may be worth a message (the "episode"), or none.
    kind: Option<Kind>,
    /// When the episode began, in milliseconds on the caller's clock.
    since: u64,
    /// The person looked at the pane during this episode: it says nothing more.
    looked: bool,
    /// Messages decided for this episode: 0 before the first one; a dropped one (switched off, quiet hours) counts too.
    sent: u32,
    /// Whether a message actually went out (so there is one to take back).
    told: bool,
    /// When the next reminder is due; `u64::MAX` for never.
    next_at: u64,
}

impl Track {
    /// A pane seen for the first time. Its status counts as new: a question already waiting begins an episode now, a
    /// finished turn does not (nobody saw it end).
    fn new() -> Track {
        Track {
            last: AgentStatus::Unknown,
            kind: None,
            since: 0,
            looked: false,
            sent: 0,
            told: false,
            next_at: u64::MAX,
        }
    }
}

/// The memory of the rules' clock: which panes have been in a state worth a message, for how long, and what was said.
#[derive(Debug, Default)]
pub struct Tracker {
    /// Every agent pane seen, by pane key.
    panes: HashMap<String, Track>,
}

impl Tracker {
    /// An empty memory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in a new look at the agent panes and says what to send.
    ///
    /// An episode begins when a pane turns blocked, or when its turn ends (working to done or idle); it ends when the
    /// status leaves it. The first message goes out once the episode has lasted the event's wait, unless the main switch
    /// or the event is off, the pane is the one being looked at (before or after), or it is quiet hours; a message that
    /// is not sent for one of those reasons is not made up for later, and neither are its reminders. Reminders follow
    /// every `every_min` minutes, up to `count` of them; one that falls in quiet hours waits for the next due time.
    ///
    /// # Parameters
    /// - `now_ms`: the clock, in milliseconds (any origin, it only has to go forward).
    /// - `rules`: the rules now.
    /// - `minute`: the minute of the day on the wall clock (for the quiet hours).
    /// - `panes`: every agent pane (plain shells are left out by the caller).
    /// - `looking`: the key of the pane the person is looking at right now (the chosen pane of a window that is in
    ///   front), if any.
    ///
    /// # Returns
    /// The messages to send and the ones to take back.
    // TEST:notify[a_question_is_told_once_after_the_wait, a_short_question_is_never_told, a_finished_turn_is_told_but_a_finished_pane_found_later_is_not, looking_at_the_pane_says_nothing_and_takes_the_message_back, reminders_follow_until_the_count_is_used, quiet_hours_drop_the_message, a_switched_off_event_says_nothing_even_when_switched_on_later, a_pane_that_is_gone_takes_its_message_back]
    pub fn update(
        &mut self,
        now_ms: u64,
        rules: &Rules,
        minute: u32,
        panes: &[Seen<'_>],
        looking: Option<&str>,
    ) -> Outcome {
        let mut out = Outcome::default();
        let quiet = in_quiet(&rules.quiet, minute);
        for pane in panes {
            let track = self
                .panes
                .entry(pane.address.to_owned())
                .or_insert_with(Track::new);
            // What this look says about the episode.
            let want = match pane.status {
                AgentStatus::Blocked => Some(Kind::Blocked),
                // A turn that ended (it was working), or a finished one already counted.
                AgentStatus::Done | AgentStatus::Idle
                    if track.last == AgentStatus::Working || track.kind == Some(Kind::Done) =>
                {
                    Some(Kind::Done)
                }
                _ => None,
            };
            if want != track.kind {
                // The state moved on: an earlier message is old news, and the clock starts again.
                if track.told {
                    out.cleared.push(pane.address.to_owned());
                }
                *track = Track::new();
                track.kind = want;
                track.since = now_ms;
            }
            track.last = pane.status;
            if looking == Some(pane.address) && !track.looked {
                track.looked = true;
                if track.told {
                    track.told = false;
                    out.cleared.push(pane.address.to_owned());
                }
            }
            let Some(kind) = track.kind else { continue };
            if track.looked {
                continue;
            }
            let event = match kind {
                Kind::Blocked => &rules.blocked,
                Kind::Done => &rules.done,
            };
            let allowed = rules.on && event.on;
            if track.sent == 0 {
                if now_ms.saturating_sub(track.since) < u64::from(event.still_sec) * 1000 {
                    continue;
                }
                track.sent = 1;
                if !allowed || quiet {
                    // Dropped for good: nothing now, and no reminders of it.
                    track.next_at = u64::MAX;
                    continue;
                }
                out.alerts.push(Alert {
                    address: pane.address.to_owned(),
                    kind,
                    reminder: 0,
                });
                track.told = true;
                track.next_at = if rules.repeat.on {
                    now_ms + u64::from(rules.repeat.every_min) * 60_000
                } else {
                    u64::MAX
                };
            } else if now_ms >= track.next_at {
                // Reminders: `sent - 1` have gone out, up to `count` follow.
                if !allowed || !rules.repeat.on || track.sent > rules.repeat.count {
                    track.next_at = u64::MAX;
                    continue;
                }
                if !quiet {
                    out.alerts.push(Alert {
                        address: pane.address.to_owned(),
                        kind,
                        reminder: track.sent,
                    });
                    track.sent += 1;
                    track.told = true;
                }
                // Inside quiet hours the reminder is skipped, not used up: it is tried again one period later.
                track.next_at = now_ms + u64::from(rules.repeat.every_min) * 60_000;
            }
        }
        // Panes that are gone take their record, and their message, with them.
        let present: HashSet<&str> = panes.iter().map(|p| p.address).collect();
        self.panes.retain(|address, track| {
            let keep = present.contains(address.as_str());
            if !keep && track.told {
                out.cleared.push(address.clone());
            }
            keep
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Alert, DAY, Field, Kind, Outcome, Quiet, Rules, Seen, Tracker, clock_text, in_quiet,
    };
    use dogr_hc::facts::AgentStatus;

    /// Rules that are on, with a 10 s wait for both events.
    fn rules() -> Rules {
        let mut rules = Rules {
            on: true,
            ..Rules::default()
        };
        rules.blocked.still_sec = 10;
        rules.done.still_sec = 10;
        rules
    }

    /// One look at a single pane, at `at_s` seconds, in the middle of the day, nobody looking.
    fn look(tracker: &mut Tracker, rules: &Rules, at_s: u64, status: AgentStatus) -> Outcome {
        tracker.update(
            at_s * 1000,
            rules,
            12 * 60,
            &[Seen {
                address: "t1",
                status,
            }],
            None,
        )
    }

    /// The message a look produced, when it produced exactly one.
    fn one(outcome: &Outcome) -> Option<&Alert> {
        (outcome.alerts.len() == 1).then(|| &outcome.alerts[0])
    }

    #[test]
    fn a_question_is_told_once_after_the_wait() {
        let rules = rules();
        let mut tracker = Tracker::new();
        assert!(
            look(&mut tracker, &rules, 0, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        assert!(
            look(&mut tracker, &rules, 9, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        let told = look(&mut tracker, &rules, 10, AgentStatus::Blocked);
        assert_eq!(
            one(&told).map(|a| (a.kind, a.reminder)),
            Some((Kind::Blocked, 0))
        );
        // Only once, however long it lasts (reminders are off).
        assert!(
            look(&mut tracker, &rules, 11, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        assert!(
            look(&mut tracker, &rules, 4000, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
    }

    #[test]
    fn a_short_question_is_never_told() {
        let rules = rules();
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        look(&mut tracker, &rules, 5, AgentStatus::Working);
        // The next question starts the count again.
        look(&mut tracker, &rules, 8, AgentStatus::Blocked);
        assert!(
            look(&mut tracker, &rules, 17, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        assert_eq!(
            look(&mut tracker, &rules, 18, AgentStatus::Blocked)
                .alerts
                .len(),
            1
        );
    }

    #[test]
    fn a_finished_turn_is_told_but_a_finished_pane_found_later_is_not() {
        let rules = rules();
        let mut found = Tracker::new();
        // A pane first seen as done: nobody saw the turn end here.
        look(&mut found, &rules, 0, AgentStatus::Done);
        assert!(
            look(&mut found, &rules, 100, AgentStatus::Done)
                .alerts
                .is_empty()
        );
        // A turn that was seen working and then ended.
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Working);
        look(&mut tracker, &rules, 5, AgentStatus::Done);
        let told = look(&mut tracker, &rules, 15, AgentStatus::Done);
        assert_eq!(one(&told).map(|a| a.kind), Some(Kind::Done));
        // Done turning idle is the same episode: nothing more.
        assert!(
            look(&mut tracker, &rules, 30, AgentStatus::Idle)
                .alerts
                .is_empty()
        );
    }

    #[test]
    fn looking_at_the_pane_says_nothing_and_takes_the_message_back() {
        let rules = rules();
        let mut tracker = Tracker::new();
        let watch = |tracker: &mut Tracker, at_s: u64, looking: Option<&str>| {
            tracker.update(
                at_s * 1000,
                &rules,
                12 * 60,
                &[Seen {
                    address: "t1",
                    status: AgentStatus::Blocked,
                }],
                looking,
            )
        };
        // Looked at from the start: never told.
        assert!(watch(&mut tracker, 0, Some("t1")).alerts.is_empty());
        assert!(watch(&mut tracker, 20, Some("t1")).alerts.is_empty());
        // Now the person looks away: still this episode, so still nothing.
        assert!(watch(&mut tracker, 40, None).alerts.is_empty());
        // A new question tells, and a look afterwards takes the message back.
        let mut tracker = Tracker::new();
        watch(&mut tracker, 0, None);
        assert_eq!(watch(&mut tracker, 10, None).alerts.len(), 1);
        assert_eq!(
            watch(&mut tracker, 11, Some("t1")).cleared,
            vec!["t1".to_owned()]
        );
    }

    #[test]
    fn reminders_follow_until_the_count_is_used() {
        let mut rules = rules();
        rules.repeat.on = true;
        rules.repeat.every_min = 5;
        rules.repeat.count = 2;
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        assert_eq!(
            one(&look(&mut tracker, &rules, 10, AgentStatus::Blocked)).map(|a| a.reminder),
            Some(0)
        );
        // Not yet: the period counts from the first message.
        assert!(
            look(&mut tracker, &rules, 10 + 299, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        assert_eq!(
            one(&look(&mut tracker, &rules, 10 + 300, AgentStatus::Blocked)).map(|a| a.reminder),
            Some(1)
        );
        assert_eq!(
            one(&look(&mut tracker, &rules, 10 + 600, AgentStatus::Blocked)).map(|a| a.reminder),
            Some(2)
        );
        // Two reminders were the most.
        assert!(
            look(&mut tracker, &rules, 10 + 900, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        assert!(
            look(&mut tracker, &rules, 10 + 5000, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
    }

    #[test]
    fn a_reminder_in_quiet_hours_waits_for_the_next_period() {
        let mut rules = rules();
        rules.repeat.on = true;
        rules.repeat.every_min = 5;
        rules.repeat.count = 3;
        rules.quiet = Quiet {
            on: true,
            from_min: 12 * 60,
            to_min: 13 * 60,
        };
        let mut tracker = Tracker::new();
        let pane = [Seen {
            address: "t1",
            status: AgentStatus::Blocked,
        }];
        // The first message at 11:00, outside the quiet hours.
        tracker.update(0, &rules, 11 * 60, &pane, None);
        assert_eq!(
            tracker
                .update(10_000, &rules, 11 * 60, &pane, None)
                .alerts
                .len(),
            1
        );
        // The reminder falls inside the quiet hours: skipped, not used up.
        assert!(
            tracker
                .update(10_000 + 300_000, &rules, 12 * 60 + 5, &pane, None)
                .alerts
                .is_empty()
        );
        // One period later it is outside again and goes out as the first reminder.
        let again = tracker.update(10_000 + 600_000, &rules, 13 * 60 + 5, &pane, None);
        assert_eq!(one(&again).map(|a| a.reminder), Some(1));
    }

    #[test]
    fn quiet_hours_drop_the_message() {
        let mut rules = rules();
        rules.quiet = Quiet {
            on: true,
            from_min: 23 * 60,
            to_min: 7 * 60,
        };
        let mut tracker = Tracker::new();
        let pane = [Seen {
            address: "t1",
            status: AgentStatus::Blocked,
        }];
        tracker.update(0, &rules, 23 * 60 + 30, &pane, None);
        // The wait is over inside the quiet hours: dropped, and not made up when the morning comes.
        assert!(
            tracker
                .update(20_000, &rules, 23 * 60 + 30, &pane, None)
                .alerts
                .is_empty()
        );
        assert!(
            tracker
                .update(30_000, &rules, 8 * 60, &pane, None)
                .alerts
                .is_empty()
        );
    }

    #[test]
    fn quiet_hours_wrap_past_midnight() {
        let night = Quiet {
            on: true,
            from_min: 23 * 60,
            to_min: 7 * 60,
        };
        assert!(in_quiet(&night, 23 * 60));
        assert!(in_quiet(&night, 0));
        assert!(in_quiet(&night, 6 * 60 + 59));
        assert!(!in_quiet(&night, 7 * 60));
        assert!(!in_quiet(&night, 12 * 60));
        let lunch = Quiet {
            on: true,
            from_min: 12 * 60,
            to_min: 13 * 60,
        };
        assert!(in_quiet(&lunch, 12 * 60 + 30));
        assert!(!in_quiet(&lunch, 13 * 60));
        // Off, or an empty window, is never quiet.
        assert!(!in_quiet(&Quiet { on: false, ..night }, 0));
        assert!(!in_quiet(
            &Quiet {
                from_min: 60,
                to_min: 60,
                ..night
            },
            60
        ));
    }

    #[test]
    fn a_switched_off_event_says_nothing_even_when_switched_on_later() {
        let mut rules = rules();
        rules.blocked.on = false;
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        assert!(
            look(&mut tracker, &rules, 20, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        // Switched on while the same question waits: this episode stays silent (no flood on switching on).
        rules.blocked.on = true;
        assert!(
            look(&mut tracker, &rules, 60, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
        // The next question is told.
        look(&mut tracker, &rules, 70, AgentStatus::Working);
        look(&mut tracker, &rules, 80, AgentStatus::Blocked);
        assert_eq!(
            look(&mut tracker, &rules, 90, AgentStatus::Blocked)
                .alerts
                .len(),
            1
        );
    }

    #[test]
    fn the_main_switch_off_says_nothing() {
        let mut rules = rules();
        rules.on = false;
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        assert!(
            look(&mut tracker, &rules, 50, AgentStatus::Blocked)
                .alerts
                .is_empty()
        );
    }

    #[test]
    fn a_pane_that_is_gone_takes_its_message_back() {
        let rules = rules();
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        assert_eq!(
            look(&mut tracker, &rules, 10, AgentStatus::Blocked)
                .alerts
                .len(),
            1
        );
        let gone = tracker.update(11_000, &rules, 12 * 60, &[], None);
        assert_eq!(gone.cleared, vec!["t1".to_owned()]);
        // The agent moving on takes it back too.
        let mut tracker = Tracker::new();
        look(&mut tracker, &rules, 0, AgentStatus::Blocked);
        look(&mut tracker, &rules, 10, AgentStatus::Blocked);
        assert_eq!(
            look(&mut tracker, &rules, 12, AgentStatus::Working).cleared,
            vec!["t1".to_owned()]
        );
    }

    #[test]
    fn a_hand_edited_file_is_brought_onto_the_steps() {
        let mut rules = Rules::default();
        rules.blocked.still_sec = 999;
        rules.done.still_sec = 7;
        rules.repeat.every_min = 0;
        rules.repeat.count = 99;
        rules.quiet.from_min = 1439;
        rules.quiet.to_min = 100;
        let rules = rules.valid();
        assert_eq!(rules.blocked.still_sec, 60);
        assert_eq!(rules.done.still_sec, 5);
        assert_eq!(rules.repeat.every_min, 5);
        assert_eq!(rules.repeat.count, 5);
        // 23:59 rounds up to 24:00, which is the start of the day.
        assert_eq!(rules.quiet.from_min, 0);
        assert_eq!(rules.quiet.to_min, 90);
    }

    #[test]
    fn a_step_stops_at_the_limit_and_the_clock_goes_round() {
        let rules = Rules::default();
        assert_eq!(
            rules
                .step(Field::BlockedStill, false)
                .map(|r| r.blocked.still_sec),
            Some(35)
        );
        assert_eq!(
            rules
                .step(Field::BlockedStill, true)
                .map(|r| r.blocked.still_sec),
            Some(45)
        );
        let mut edge = rules;
        edge.blocked.still_sec = 60;
        assert_eq!(edge.step(Field::BlockedStill, true), None);
        edge.blocked.still_sec = 0;
        assert_eq!(edge.step(Field::BlockedStill, false), None);
        edge.repeat.count = 5;
        assert_eq!(edge.step(Field::RepeatCount, true), None);
        edge.repeat.every_min = 5;
        assert_eq!(edge.step(Field::RepeatEvery, false), None);
        // The quiet hours' ends go round the clock without a stop.
        edge.quiet.from_min = 0;
        assert_eq!(
            edge.step(Field::QuietFrom, false).map(|r| r.quiet.from_min),
            Some(DAY - 30)
        );
        edge.quiet.to_min = DAY - 30;
        assert_eq!(
            edge.step(Field::QuietTo, true).map(|r| r.quiet.to_min),
            Some(0)
        );
    }

    #[test]
    fn a_time_of_day_is_shown_as_hours_and_minutes() {
        assert_eq!(clock_text(0), "00:00");
        assert_eq!(clock_text(7 * 60 + 30), "07:30");
        assert_eq!(clock_text(23 * 60), "23:00");
        assert_eq!(clock_text(DAY), "00:00");
    }

    #[test]
    fn the_rules_survive_a_round_trip_and_a_partial_file() {
        let mut rules = Rules {
            on: true,
            ..Rules::default()
        };
        rules.repeat.on = true;
        let json = serde_json::to_string(&rules).expect("serialises");
        assert_eq!(
            serde_json::from_str::<Rules>(&json).expect("reads back"),
            rules
        );
        // A file that names only one number keeps the defaults for the rest.
        let partial: Rules =
            serde_json::from_str(r#"{"on":true,"blocked":{"stillSec":15}}"#).expect("reads");
        assert!(partial.on);
        assert_eq!(partial.blocked.still_sec, 15);
        assert!(partial.blocked.on);
        assert_eq!(partial.done, Rules::default().done);
    }
}
