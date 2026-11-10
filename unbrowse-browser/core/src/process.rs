//! Telling one process from another that later gets its number. A pid names whatever has that number now: a process
//! that isn't this one's child (a daemon it found, a browser it reattached to) is signalled only while its number and
//! the moment it started both still match what was recorded of it, so a number the system has given to someone else
//! never receives a signal meant for the process that had it.

/// When the process `pid` started, as the system keeps it. None for a process that isn't there, or where the system
/// can't say.
pub fn started(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: proc_pidinfo writes at most `size` bytes into the zeroed struct it is given.
        let n = unsafe { libc::proc_pidinfo(i32::try_from(pid).ok()?, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) };
        (n == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
    }
    #[cfg(target_os = "linux")]
    {
        // Field 22 of /proc/<pid>/stat, counted after the command's closing parenthesis (a command may hold spaces).
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
        use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: a handle opened for querying only, closed before returning; the times are plain data.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
            CloseHandle(handle);
            (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = pid;
        None
    }
}

/// Whether the live process `pid` is still the one that started at `when`: a record that says nothing proves nothing.
pub fn is_still(pid: u32, when: Option<u64>) -> bool {
    when.is_some() && started(pid) == when
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process is told from a later one by when it started: this process is itself, and a process that has gone is
    /// nobody, whatever comes to have its number.
    #[test]
    fn a_process_is_known_by_its_number_and_its_start() {
        let me = std::process::id();
        let mine = started(me);
        assert!(mine.is_some(), "the system says when this process started");
        assert!(is_still(me, mine));
        assert!(!is_still(me, mine.map(|t| t + 1)), "another start is another process");
        assert!(!is_still(me, None), "no record proves nothing");
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        let theirs = started(pid);
        child.wait().unwrap();
        assert!(!is_still(pid, theirs), "a process that has gone is nobody");
    }
}
