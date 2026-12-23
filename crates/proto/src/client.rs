//! A connection to the daemon: requests with their answers, events, and terminals' streams.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::event::{Envelope, Reply};
use crate::request::SnapshotFormat;
use crate::{PaneId, Request, paths};

pub struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

impl Connection {
    pub fn open(socket: &Path) -> Result<Self> {
        let writer = UnixStream::connect(socket)
            .with_context(|| format!("Casterm's daemon does not answer on {}", socket.display()))?;
        Ok(Self { reader: BufReader::new(writer.try_clone()?), writer, next_id: 1 })
    }

    /// Connects, starting the daemon first when none runs.
    pub fn open_or_start(socket: &Path) -> Result<Self> {
        if let Ok(connection) = Self::open(socket) {
            return Ok(connection);
        }
        start_daemon()?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Self::open(socket) {
                Err(error) if Instant::now() > deadline => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
                connection => return connection,
            }
        }
    }

    pub fn send(&mut self, request: Request) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        write_line(&mut self.writer, &Envelope { id, request })?;
        Ok(id)
    }

    /// Sends a request and waits for its answer, for a connection without events.
    pub fn ask(&mut self, request: Request) -> Result<Value> {
        let sent = self.send(request)?;
        loop {
            match self.read()? {
                Some(Reply::Result { id, result }) if id == sent => return Ok(result),
                Some(Reply::Error { id, error }) if id == sent => bail!(error),
                Some(_) => {}
                None => bail!("Casterm's daemon closed the connection"),
            }
        }
    }

    pub fn read(&mut self) -> Result<Option<Reply>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&line)?))
    }

    /// The halves of the connection, for a client that reads events on one thread and asks from another.
    pub fn split(self) -> (BufReader<UnixStream>, UnixStream) {
        (self.reader, self.writer)
    }

    /// Turns the connection into a terminal's stream.
    pub fn attach(mut self, pane: PaneId, format: SnapshotFormat) -> Result<(BufReader<UnixStream>, UnixStream)> {
        self.ask(Request::Attach { pane, format })?;
        Ok(self.split())
    }
}

/// Uses both directions of a connection until either end is done with it: `receive` reads it here, while a thread sends
/// what comes through `outgoing` with `send`, which says whether to go on.
pub fn exchange<T: Send>(
    mut write: UnixStream,
    outgoing: &flume::Receiver<T>,
    mut send: impl FnMut(&mut UnixStream, T) -> bool + Send,
    receive: impl FnOnce(),
) {
    let (received_all, end) = flume::bounded::<()>(0);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Some(next) = flume::Selector::new().recv(outgoing, Result::ok).recv(&end, |_| None).wait() {
                if !send(&mut write, next) {
                    break;
                }
            }
            // Ends `receive` too, when it is this side that is done.
            let _ = write.shutdown(Shutdown::Both);
        });
        receive();
        drop(received_all);
    });
}

pub fn write_line(to: &mut impl Write, value: &impl serde::Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(to.write_all(&line)?)
}

/// Starts this program's daemon in a session of its own, so it outlives whatever started it.
fn start_daemon() -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    std::fs::create_dir_all(paths::home())?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(paths::log())?;
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("serve").current_dir(paths::user_home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    // A daemon started from a pane is not that pane's.
    command.env_remove(paths::PANE_VAR);
    // SAFETY: setsid is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn().context("Casterm's daemon does not start")?;
    Ok(())
}
