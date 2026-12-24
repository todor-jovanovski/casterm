//! A program on a pseudo-terminal: starting it, reading and writing it, and asking the system what runs in it.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use casterm_proto::terminal::Size;

pub struct Pty {
    master: OwnedFd,
    pub pid: i32,
    input: flume::Sender<Vec<u8>>,
}

pub enum FromProgram {
    Output(Vec<u8>),
    Exited(i32),
}

pub struct Program {
    pub command: Command,
    pub cwd: PathBuf,
}

impl Pty {
    pub fn start(mut program: Program, size: Size, deliver: impl Fn(FromProgram) + Send + 'static) -> io::Result<Self> {
        let (master, slave) = open(size)?;
        let stdio = || slave.try_clone().map(Stdio::from);
        program.command.stdin(stdio()?).stdout(stdio()?).stderr(stdio()?);
        program.command.current_dir(if program.cwd.is_dir() { &program.cwd } else { Path::new("/") });
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            program.command.pre_exec(|| {
                libc::setsid();
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                // The daemon ignores these, which its children must not inherit.
                for signal in [libc::SIGPIPE, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let pid = program.command.spawn()?.id() as i32;
        Self::adopt(master, pid, deliver)
    }

    /// Takes over a program that runs already, as after the daemon replaced itself.
    pub fn adopt(master: OwnedFd, pid: i32, deliver: impl Fn(FromProgram) + Send + 'static) -> io::Result<Self> {
        let mut reader = File::from(master.try_clone()?);
        let mut writer = File::from(master.try_clone()?);
        std::thread::Builder::new().name(format!("pty-read-{pid}")).spawn(move || {
            let mut buffer = vec![0; 64 << 10];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => deliver(FromProgram::Output(buffer[..read].to_vec())),
                }
            }
            deliver(FromProgram::Exited(wait(pid)));
        })?;
        // A program that does not read holds up only its own writer.
        let (input, typed) = flume::unbounded::<Vec<u8>>();
        std::thread::Builder::new().name(format!("pty-write-{pid}")).spawn(move || {
            for bytes in typed {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { master, pid, input })
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
    }

    /// For clients that type without going through the daemon's core.
    pub fn input(&self) -> flume::Sender<Vec<u8>> {
        self.input.clone()
    }

    pub fn resize(&self, size: Size) {
        // SAFETY: the descriptor is open and the size outlives the call.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &winsize(size)) };
    }

    /// Ends the program and everything it runs, as closing a terminal does.
    pub fn hang_up(&self) {
        // SAFETY: plain signals to the program's own process groups.
        unsafe {
            if let Some(group) = self.foreground() {
                libc::kill(-group, libc::SIGHUP);
            }
            libc::kill(-self.pid, libc::SIGHUP);
        }
    }

    /// What the terminal's program runs, or that program itself, as a shell at its prompt is.
    pub fn running(&self) -> Running {
        let foreground = self.foreground().unwrap_or(self.pid);
        Running {
            arguments: system::arguments(foreground).unwrap_or_default(),
            folder: system::folder(foreground).or_else(|| system::folder(self.pid)),
            is_first: foreground == self.pid,
        }
    }

    /// The program a shell runs, in the foreground or else behind its prompt; none while it only waits for a command.
    pub fn job(&self) -> Option<String> {
        let running = self.running();
        if !running.is_first {
            return Some(running.name().to_owned());
        }
        let behind = system::children(self.pid).into_iter().find_map(system::arguments);
        behind.map(|arguments| Running { arguments, ..running }.name().to_owned())
    }

    fn foreground(&self) -> Option<i32> {
        // SAFETY: the descriptor is open.
        let group = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        (group > 0).then_some(group)
    }

    /// The terminal's descriptor, for the daemon that takes over.
    pub fn descriptor(&self) -> RawFd {
        self.master.as_raw_fd()
    }
}

/// A program in the foreground of a terminal.
pub struct Running {
    /// The program and what it was started with.
    pub arguments: Vec<String>,
    pub folder: Option<PathBuf>,
    /// Whether it is the one the terminal was started with.
    pub is_first: bool,
}

impl Running {
    /// The program's name, without its folder and the dash that marks a login shell.
    pub fn name(&self) -> &str {
        let program = self.arguments.first().map(|program| program.trim_start_matches('-'));
        program.and_then(|program| program.rsplit('/').next()).unwrap_or("terminal")
    }
}

/// Keeps a descriptor open across an exec, for the daemon that takes over.
pub fn hand_over(descriptor: RawFd) -> io::Result<RawFd> {
    // SAFETY: the descriptor is open; clearing its flags only keeps it open across exec.
    match unsafe { libc::fcntl(descriptor, libc::F_SETFD, 0) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(descriptor),
    }
}

/// Takes a descriptor the daemon before this one kept open.
pub fn inherited(descriptor: RawFd) -> io::Result<OwnedFd> {
    close_on_exec(descriptor)?;
    // SAFETY: the daemon before this one handed the descriptor over and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}

fn winsize(size: Size) -> libc::winsize {
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.cols.saturating_mul(size.cell.0),
        ws_ypixel: size.rows.saturating_mul(size.cell.1),
    }
}

fn open(size: Size) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (-1, -1);
    let mut window = winsize(size);
    // SAFETY: the pointers are valid for the call, and the descriptors it returns are owned here.
    let opened =
        unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut window) };
    if opened == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty just returned both.
    let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    close_on_exec(master)?;
    close_on_exec(slave)?;
    Ok(pair)
}

fn close_on_exec(descriptor: RawFd) -> io::Result<()> {
    // SAFETY: setting a flag on an open descriptor.
    match unsafe { libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn wait(pid: i32) -> i32 {
    let mut status = 0;
    // SAFETY: waits for this daemon's own child.
    while unsafe { libc::waitpid(pid, &mut status, 0) } == -1 {
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return 0;
        }
    }
    if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{CStr, OsStr};
    use std::mem::{MaybeUninit, size_of, size_of_val};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    /// A process's arguments, the program first.
    pub fn arguments(pid: i32) -> Option<Vec<String>> {
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut buffer = vec![0u8; 256 << 10];
        let mut size = buffer.len();
        // SAFETY: the buffer holds `size` bytes, which the call lowers to what it wrote.
        let read = unsafe {
            libc::sysctl(name.as_mut_ptr(), 3, buffer.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0)
        };
        if read != 0 || size < 4 {
            return None;
        }
        // The count of arguments, the program's path, padding, and then each argument.
        let count = i32::from_ne_bytes(*buffer.first_chunk::<4>()?) as usize;
        let rest = &buffer[4..size];
        let path_end = rest.iter().position(|byte| *byte == 0)?;
        let start = path_end + rest[path_end..].iter().position(|byte| *byte != 0)?;
        Some(rest[start..].split(|byte| *byte == 0).take(count).map(|a| String::from_utf8_lossy(a).into()).collect())
    }

    pub fn children(pid: i32) -> Vec<i32> {
        let mut children = vec![0; 256];
        let size = size_of_val(children.as_slice()) as i32;
        // SAFETY: the buffer is as large as the call is told.
        unsafe { libc::proc_listchildpids(pid, children.as_mut_ptr().cast(), size) };
        // Places it did not fill are zero.
        children.retain(|child| *child > 0);
        children
    }

    pub fn folder(pid: i32) -> Option<PathBuf> {
        let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
        let size = size_of::<libc::proc_vnodepathinfo>() as i32;
        // SAFETY: the structure is as large as the call is told.
        let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr().cast(), size) };
        if read != size {
            return None;
        }
        // SAFETY: the call filled the structure, whose path ends with a zero.
        let path = unsafe { CStr::from_ptr(info.assume_init_ref().pvi_cdir.vip_path.as_ptr().cast()) };
        (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(path.to_bytes())))
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::path::PathBuf;

    pub fn arguments(pid: i32) -> Option<Vec<String>> {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(
            line.split(|byte| *byte == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into())
                .collect(),
        )
    }

    pub fn children(pid: i32) -> Vec<i32> {
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
        children.split_whitespace().filter_map(|child| child.parse().ok()).collect()
    }

    pub fn folder(pid: i32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{Program, Pty};
    use crate::terminals::DEFAULT_SIZE;

    #[test]
    fn a_shell_runs_something_until_it_is_at_its_prompt_with_nothing_behind_it() {
        let mut command = Command::new("/bin/sh");
        command.arg("-i").env("PS1", "> ");
        let shell = Pty::start(Program { command, cwd: "/".into() }, DEFAULT_SIZE, |_| ()).unwrap();
        let becomes = |job: Option<&str>| {
            let since = Instant::now();
            while shell.job().as_deref() != job {
                assert!(since.elapsed() < Duration::from_secs(10), "{:?} is not {job:?}", shell.job());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        becomes(None);
        shell.write(*b"sleep 600\n");
        becomes(Some("sleep"));
        shell.write(*b"\x03");
        becomes(None);
        shell.write(*b"sleep 600 &\n");
        becomes(Some("sleep"));
        shell.write(*b"kill $!\n");
        becomes(None);
        shell.hang_up();
    }
}
