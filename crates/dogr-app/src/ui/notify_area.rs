//! Local system notifications: the once-a-second look at the agent panes that feeds [`notify::Tracker`] and posts what
//! the rules decide to the system's notification centre; a click on a message brings the app to the front on that pane.
//!
//! The rules (what counts, how long to wait, reminders, quiet hours) are in `crate::notify` and are pure; this module
//! only gathers the facts (the agent panes, the chosen pane while the window is in front, the clock) and does the
//! posting. Only the installed app bundle can post: a binary run from `cargo run` has no bundle, and the platform layer
//! then ignores the calls.

use super::*;
use crate::notify::{Alert, Kind, Seen};
use dogr_hc::facts::SHELL_AGENT;
use std::time::Duration;

/// How often the panes are looked at. The shortest wait the rules know is 0 s, and the steps are 5 s, so one second is
/// plenty; the look costs a walk over the panes of the world.
const NOTIFY_TICK: Duration = Duration::from_secs(1);

/// What a pane is called in a message: the program's name, else the agent key.
///
/// # Parameters
/// - `agent`: the pane's agent key.
fn program_name(agent: &str) -> String {
    dogr_hc::programs::program_for(agent)
        .map(|program| program.name.to_owned())
        .unwrap_or_else(|| agent.to_owned())
}

/// The title of a message.
///
/// # Parameters
/// - `kind`: what the message is about.
/// - `agent`: the pane's agent key.
// TEST:notify_area[the_title_names_the_program]
fn title_of(kind: Kind, agent: &str) -> SharedString {
    let key = match kind {
        Kind::Blocked => "desktop.notify.agentBlocked",
        Kind::Done => "desktop.notify.agentDone",
    };
    tf(key, &[&program_name(agent)])
}

/// The agent panes of the machines, each with its key and what its program says it does.
///
/// The key is the pane's full key ([`PaneView::key`]: connection, machine and terminal), NOT the terminal's own address
/// (`t7`): addresses repeat from machine to machine, and the chosen pane, a message's tag and the lookup of a message's
/// pane are all keys, so the tracker must be given keys too.
///
/// # Parameters
/// - `machines`: the machines of the world.
/// - `quiet`: whether a commander speaks for the agent in a pane.
///
/// # Returns
/// One `(pane key, status)` pair for every pane that runs an agent (a plain shell is left out). An agent that a commander
/// speaks for says nothing (`Unknown`), so its message is taken back and none is made up for later; only a question in its
/// own terminal still counts, because nobody but the person can answer it there. An error is the commander's business.
// TEST:notify_area[the_tracker_is_given_the_panes_keys, an_agent_of_a_commander_only_tells_of_its_questions]
fn agent_panes(
    machines: &[Machine],
    quiet: impl Fn(&Machine, &Pane) -> bool,
) -> Vec<(String, AgentStatus)> {
    let mut found = Vec::new();
    for machine in machines {
        for pane in machine.workspaces.iter().flat_map(WorkspaceView::panes) {
            let facts = pane.facts();
            if facts.agent == SHELL_AGENT {
                continue;
            }
            let asks = facts.status == AgentStatus::Blocked && !facts.failed;
            let status = if !asks && quiet(machine, pane) {
                AgentStatus::Unknown
            } else {
                facts.status
            };
            found.push((pane.key(), status));
        }
    }
    found
}

impl DogrApp {
    /// Starts the clock of the notifications. It runs for as long as the window lives, whether or not the person has
    /// switched notifications on (the rules decide; the memory of what each pane did must not have gaps).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_notify_timer(&mut self, cx: &mut Context<Self>) {
        self._notify_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(NOTIFY_TICK).await;
                if this.update(cx, |app, cx| app.notify_tick(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// Registers the handler of a click on a message: the app comes to the front on the pane the message was about.
    /// Called once when the window is built.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn listen_to_notifications(cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.on_system_notification_response(move |response, app| {
            app.activate(true);
            let address = response.tag.to_string();
            this.update(app, |app, cx| app.show_notified_pane(&address, cx))
                .ok();
        });
    }

    /// Chooses the pane a message was about, if it still exists, and gives it the keyboard.
    ///
    /// # Parameters
    /// - `address`: the pane's key (the message's tag).
    /// - `cx`: the view context.
    fn show_notified_pane(&mut self, address: &str, cx: &mut Context<Self>) {
        let machine = self.model.world.machines.iter().find_map(|m| {
            m.workspaces
                .iter()
                .flat_map(WorkspaceView::panes)
                .any(|p| p.key_is(address))
                .then(|| machine_key(m))
        });
        let Some(machine) = machine else {
            return;
        };
        self.model.reach_machine(&machine);
        self.model.select_pane(address);
        self.focus_pending = true;
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Whether only the commander of a space sends messages, not the agents it directs: the switch "Notify only for the
    /// Commander" in its details. A look at such a commander counts as a look at its finished agents, too.
    ///
    /// # Parameters
    /// - `machine`: the machine of the space.
    /// - `home`: the id of the commander's space.
    // TEST:store::tests[the_agents_of_a_commander_are_quiet_until_the_person_wants_them]
    pub(super) fn commander_tells_alone(&self, machine: &Machine, home: &str) -> bool {
        !self.store.agents_notify(&machine_key(machine), home)
    }

    /// One look: gathers the agent panes, asks the rules what to send and takes back what is out of date.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:notify[a_question_is_told_once_after_the_wait]
    fn notify_tick(&mut self, cx: &mut Context<Self>) {
        let now_ms = self.clock.elapsed().as_millis() as u64;
        let minute = dogr_platform::clock::local_minute_of_day();
        // The person is looking at the chosen pane only while the window is the one in front.
        let looking = if self.window_active {
            self.model.selection.pane.clone()
        } else {
            None
        };
        // The keys are built here and lent to the tracker, which keeps them as text (see `agent_panes`).
        let agents = agent_panes(&self.model.world.machines, |machine, pane| {
            self.commanders
                .speaks_for(machine, pane)
                .is_some_and(|home| self.commander_tells_alone(machine, home))
        });
        let panes: Vec<Seen<'_>> = agents
            .iter()
            .map(|(key, status)| Seen {
                address: key,
                status: *status,
            })
            .collect();
        let outcome = self.tracker.update(
            now_ms,
            &self.settings.notify,
            minute,
            &panes,
            looking.as_deref(),
        );
        drop(panes);
        drop(agents);
        for address in &outcome.cleared {
            cx.dismiss_system_notification(address).detach();
        }
        for alert in &outcome.alerts {
            self.post(alert, cx);
        }
    }

    /// Posts one message.
    ///
    /// # Parameters
    /// - `alert`: what to say and about which pane.
    /// - `cx`: the view context.
    fn post(&self, alert: &Alert, cx: &mut Context<Self>) {
        let found = self.model.world.machines.iter().find_map(|m| {
            m.workspaces.iter().find_map(|s| {
                s.panes()
                    .find(|p| p.key_is(&alert.address))
                    .map(|p| (machine_key(m), s, p))
            })
        });
        let Some((machine, space, pane)) = found else {
            return;
        };
        // The tag is the address: a reminder replaces the message before it, and a click names the pane.
        cx.show_system_notification(SystemNotification {
            tag: alert.address.clone().into(),
            title: title_of(alert.kind, pane.facts().agent),
            // The place is named the way its card is (the person's name, else the first name it had).
            body: tf(
                "desktop.notify.place",
                &[&self.store.space_title(&machine, space)],
            ),
            actions: Vec::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would pull in the toolkit's `test` attribute and break `#[test]`.
    use super::{Kind, agent_panes, title_of};
    use crate::testing as t;
    use crate::world_view::{MachineView, PaneView, WorkspaceView};
    use dogr_hc::facts::AgentStatus;

    /// The title names the program with its proper name and the kind of message picks the wording.
    // TEST:notify_area[the_title_names_the_program]
    #[test]
    fn the_title_names_the_program() {
        crate::i18n::set_from_setting("en");
        assert_eq!(title_of(Kind::Blocked, "pi"), "Pi needs you");
        assert_eq!(title_of(Kind::Done, "pi"), "Pi is done");
        assert_eq!(title_of(Kind::Blocked, "dgrm"), "Commander needs you");
        // An agent that has no entry in the program table is named by its key.
        assert_eq!(title_of(Kind::Done, "nosuch"), "nosuch is done");
    }

    /// The tracker is given the panes' full keys: the same terminal number on two machines is two panes, a plain shell is
    /// left out, and every key finds its pane again the way a message's posting and a click on it do.
    // TEST:notify_area[the_tracker_is_given_the_panes_keys]
    #[test]
    fn the_tracker_is_given_the_panes_keys() {
        let machines = vec![
            t::machine(
                "this",
                vec![t::space(
                    "sp1",
                    "/work",
                    vec![t::tab(
                        "tb1",
                        vec![
                            t::pane("this", "t7", "pi", AgentStatus::Blocked, "/work"),
                            t::pane("this", "t8", "shell", AgentStatus::Unknown, "/work"),
                        ],
                    )],
                )],
            ),
            t::machine_on(
                "box",
                vec![t::space(
                    "sp1",
                    "/srv",
                    vec![t::tab(
                        "tb1",
                        vec![t::pane("box", "t7", "pi", AgentStatus::Done, "/srv")],
                    )],
                )],
            ),
        ];
        let seen = agent_panes(&machines, |_, _| false);
        assert_eq!(
            seen,
            vec![
                (t::pane_key("this", "t7"), AgentStatus::Blocked),
                (t::pane_key("box", "t7"), AgentStatus::Done),
            ]
        );
        for (key, _) in &seen {
            // The lookup of `post` and of a click on a message.
            let found = machines
                .iter()
                .flat_map(|m| m.workspaces.iter())
                .flat_map(WorkspaceView::panes)
                .filter(|p| p.key_is(key))
                .count();
            assert_eq!(found, 1, "{key} must name exactly one pane");
        }
        // `MachineView` is used by the builders' machines above.
        assert!(machines[0].is_this_computer());
    }

    /// An agent a commander speaks for is silent about its work, its end and its errors, but not about a question in its own
    /// terminal; the other agents tell everything.
    // TEST:notify_area[an_agent_of_a_commander_only_tells_of_its_questions]
    #[test]
    fn an_agent_of_a_commander_only_tells_of_its_questions() {
        use AgentStatus::{Blocked, Done, Unknown, Working};
        let mut failed = t::pane("this", "t4", "pi", Blocked, "/w");
        failed.activity.failed = true;
        let panes = vec![
            t::pane("this", "t1", "pi", Working, "/w"),
            t::pane("this", "t2", "pi", Done, "/w"),
            t::pane("this", "t3", "pi", Blocked, "/w"),
            failed,
            t::pane("this", "t5", "pi", Done, "/w"),
        ];
        let machines = vec![t::machine(
            "this",
            vec![t::space("sp1", "/w", vec![t::tab("tb1", panes)])],
        )];
        let own = t::pane_key("this", "t5");
        let seen = agent_panes(&machines, |_, pane| pane.key() != own);
        let told: Vec<AgentStatus> = seen.into_iter().map(|(_, status)| status).collect();
        assert_eq!(told, [Unknown, Unknown, Blocked, Unknown, Done]);
    }
}
