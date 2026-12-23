//! A terminal pane's connection to its program, kept on a thread of its own so a fast program never holds the window.

use std::time::Duration;

use casterm_proto::client::Connection;
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::{PaneId, paths};

/// Frames that may wait for the window. Past this the daemon waits, and past its own limit it skips to the present.
const WAITING: usize = 64;
const RETRY: Duration = Duration::from_millis(200);

pub struct Stream {
    pub frames: flume::Receiver<Frame>,
    pub to_program: flume::Sender<Frame>,
}

impl Stream {
    pub fn open(pane: PaneId) -> Self {
        let (deliver, frames) = flume::bounded(WAITING);
        let (to_program, typed) = flume::unbounded();
        std::thread::Builder::new()
            .name(format!("pane-{pane}"))
            .spawn(move || run(pane, &deliver, &typed))
            .expect("a thread for a pane's stream");
        Self { frames, to_program }
    }
}

/// Watches the terminal until the window drops it, attaching again when the daemon restarts.
fn run(pane: PaneId, deliver: &flume::Sender<Frame>, typed: &flume::Receiver<Frame>) {
    let mut size = None;
    while !deliver.is_disconnected() && !typed.is_disconnected() {
        let attached = Connection::open(&paths::socket())
            .and_then(|connection| connection.attach(pane, SnapshotFormat::Native));
        let Ok((mut read, mut write)) = attached else {
            std::thread::sleep(RETRY);
            continue;
        };
        if let Some(Frame::Size { .. }) = &size {
            let _ = size.as_ref().map(|size: &Frame| size.write(&mut write));
        }
        let (ended, end) = flume::bounded::<()>(0);
        let last_size = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut size = None;
                loop {
                    let next = flume::Selector::new().recv(typed, Result::ok).recv(&end, |_| None).wait();
                    let Some(frame) = next else { break };
                    if frame.write(&mut write).is_err() {
                        break;
                    }
                    if matches!(frame, Frame::Size { .. }) {
                        size = Some(frame);
                    }
                }
                // Ends the reader too, when it is the window that is done.
                let _ = write.shutdown(std::net::Shutdown::Both);
                size
            });
            while let Ok(Some(frame)) = Frame::read(&mut read) {
                if deliver.send(frame).is_err() {
                    break;
                }
            }
            drop(ended);
            writer.join().unwrap_or(None)
        });
        size = last_size.or(size);
    }
}
