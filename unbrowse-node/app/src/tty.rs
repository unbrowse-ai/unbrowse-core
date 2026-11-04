//! The terminal this process was started from, read directly: `/dev/tty` on macOS and Linux, the console (`CONIN$`,
//! `CONOUT$`) on Windows. Never stdin, so what the owner types there is never something a script pipes in, and a
//! process with no terminal (a service, an agent's tool) reads nothing.

use zeroize::Zeroizing;

/// Shows `prompt` on the terminal, then reads one line from it with echo off: a passphrase.
pub fn read_secret(prompt: &str) -> Result<Zeroizing<String>, String> {
    #[cfg(test)]
    {
        say(prompt)?;
        test::next().ok_or_else(|| no_terminal("a test has no terminal"))
    }
    #[cfg(not(test))]
    {
        imp::read_secret(prompt).map_err(|e| no_terminal(&e.to_string()))
    }
}

/// Shows `prompt` on the terminal, then reads one line from it, echoed as it is typed: a yes or a no.
pub fn read_line(prompt: &str) -> Result<String, String> {
    #[cfg(test)]
    {
        say(prompt)?;
        test::next().map(|l| l.to_string()).ok_or_else(|| no_terminal("a test has no terminal"))
    }
    #[cfg(not(test))]
    {
        imp::read_line(prompt).map_err(|e| no_terminal(&e.to_string()))
    }
}

/// Writes `text` on the terminal.
pub fn say(text: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        test::SAID.with(|s| s.borrow_mut().push(text.to_string()));
        Ok(())
    }
    #[cfg(not(test))]
    {
        imp::say(text).map_err(|e| no_terminal(&e.to_string()))
    }
}

fn no_terminal(why: &str) -> String {
    format!("this needs a terminal to type the owner passphrase on, and there is none ({why})")
}

#[cfg(test)]
pub mod test {
    use std::cell::RefCell;
    use zeroize::Zeroizing;

    thread_local! {
        static LINES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        pub(super) static SAID: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// What the owner types on this thread's terminal, line by line; with none left, there is no terminal.
    pub fn type_in(lines: &[&str]) {
        LINES.with(|l| *l.borrow_mut() = lines.iter().rev().map(|s| s.to_string()).collect());
    }

    /// What was written on this thread's terminal so far.
    pub fn said() -> Vec<String> {
        SAID.with(|s| s.borrow().clone())
    }

    pub(super) fn next() -> Option<Zeroizing<String>> {
        LINES.with(|l| l.borrow_mut().pop()).map(Zeroizing::new)
    }
}

#[cfg(all(unix, not(test)))]
mod imp {
    use std::io::{BufRead, Write};
    use std::os::fd::AsRawFd;
    use zeroize::Zeroizing;

    fn open() -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty")
    }

    pub fn say(text: &str) -> std::io::Result<()> {
        let mut t = open()?;
        t.write_all(text.as_bytes())?;
        t.flush()
    }

    pub fn read_line(prompt: &str) -> std::io::Result<String> {
        let mut t = open()?;
        t.write_all(prompt.as_bytes())?;
        t.flush()?;
        let mut line = String::new();
        std::io::BufReader::new(&t).read_line(&mut line)?;
        Ok(line.trim_end_matches(['\n', '\r']).to_string())
    }

    pub fn read_secret(prompt: &str) -> std::io::Result<Zeroizing<String>> {
        let mut t = open()?;
        let fd = t.as_raw_fd();
        // SAFETY: `fd` is the open terminal; termios is plain data, filled by tcgetattr before it is read.
        let mut was: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut was) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut quiet = was;
        quiet.c_lflag &= !libc::ECHO;
        quiet.c_lflag |= libc::ICANON;
        t.write_all(prompt.as_bytes())?;
        t.flush()?;
        // SAFETY: as above; the old settings are put back whatever the read does.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut line = Zeroizing::new(String::new());
        let read = std::io::BufReader::new(&t).read_line(&mut line);
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &was) };
        let _ = t.write_all(b"\n");
        read?;
        let end = line.trim_end_matches(['\n', '\r']).len();
        line.truncate(end);
        Ok(line)
    }
}

#[cfg(all(windows, not(test)))]
mod imp {
    use std::io::{BufRead, Write};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{GetConsoleMode, SetConsoleMode, ENABLE_ECHO_INPUT};
    use zeroize::Zeroizing;

    pub fn say(text: &str) -> std::io::Result<()> {
        let mut out = std::fs::OpenOptions::new().write(true).open("CONOUT$")?;
        out.write_all(text.as_bytes())?;
        out.flush()
    }

    pub fn read_line(prompt: &str) -> std::io::Result<String> {
        let input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$")?;
        say(prompt)?;
        let mut line = String::new();
        std::io::BufReader::new(&input).read_line(&mut line)?;
        Ok(line.trim_end_matches(['\n', '\r']).to_string())
    }

    pub fn read_secret(prompt: &str) -> std::io::Result<Zeroizing<String>> {
        let input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$")?;
        let handle = input.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
        let mut was = 0u32;
        // SAFETY: `handle` is the open console input; the old mode is put back whatever the read does.
        if unsafe { GetConsoleMode(handle, &mut was) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        say(prompt)?;
        if unsafe { SetConsoleMode(handle, was & !ENABLE_ECHO_INPUT) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut line = Zeroizing::new(String::new());
        let read = std::io::BufReader::new(&input).read_line(&mut line);
        unsafe { SetConsoleMode(handle, was) };
        let _ = say("\r\n");
        read?;
        let end = line.trim_end_matches(['\n', '\r']).len();
        line.truncate(end);
        Ok(line)
    }
}
