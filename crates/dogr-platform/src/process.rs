//! Questions about other processes of this computer.
//!
//! One question lives here: is a process with this number still running? The app asks it to tell a floating terminal that an
//! earlier run of the app left behind (the terminal's label holds the number of the app that made it).

/// Whether a process with this number still runs.
///
/// # Parameters
/// - `pid`: the process number.
///
/// # Returns
/// `false` only when the system says there is no such process. When the answer is not known (a system that is not
/// checked yet, or a process of another user that may not be asked about) it is `true`: the caller then leaves things as
/// they are, and nothing is ended by mistake.
// TEST:process::tests[this_process_is_alive_and_a_huge_number_is_not]
pub fn alive(pid: u32) -> bool {
    imp::alive(pid)
}

/// macOS and Linux: signal 0 asks the system whether the process exists without sending anything.
#[cfg(unix)]
mod imp {
    /// See [`super::alive`].
    pub(super) fn alive(pid: u32) -> bool {
        let Ok(pid) = i32::try_from(pid) else {
            // A number that no process can have.
            return false;
        };
        if pid <= 0 {
            return false;
        }
        // SAFETY: `kill` with signal 0 only checks the process; it sends nothing and touches no memory of ours.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return true;
        }
        // EPERM: it exists but belongs to someone else. Anything else (ESRCH): it is gone.
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// Windows: not answered yet (checked on that system when it is built, see AGENTS.md rule 6).
#[cfg(not(unix))]
mod imp {
    /// See [`super::alive`].
    pub(super) fn alive(_pid: u32) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::alive;

    // TEST:process[this_process_is_alive_and_a_huge_number_is_not]
    #[test]
    fn this_process_is_alive_and_a_huge_number_is_not() {
        assert!(alive(std::process::id()));
        #[cfg(unix)]
        {
            assert!(!alive(u32::MAX));
            assert!(!alive(0));
        }
    }
}
