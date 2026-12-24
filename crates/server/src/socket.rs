//! The daemon's socket: one task per client, which turns lines into requests and terminals into streams.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener as StdListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use casterm_proto::event::{Envelope, protocol};
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::{PaneId, Reply, Request};
use flume::Sender;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use crate::core::{Listener, Message, Speaks, Subscriber};
use crate::terminals::Viewer;

static CLIENTS: AtomicU64 = AtomicU64::new(1);

/// Takes the socket, unless another daemon answers on it.
pub(crate) fn listen(path: &Path) -> Result<StdListener> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
        // Whoever can reach the socket can type into every terminal.
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    // One at a time: of two daemons that start at once, each would take the socket from the other.
    let starting = std::fs::File::create(path.with_extension("lock"))?;
    starting.lock()?;
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        bail!("a Casterm daemon already runs");
    }
    let _ = std::fs::remove_file(path);
    let listener = StdListener::bind(path).with_context(|| format!("cannot listen on {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub(crate) async fn accept(listener: UnixListener, core: Sender<Message>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let core = core.clone();
                tokio::spawn(async move {
                    if let Err(error) = serve(stream, core).await {
                        eprintln!("a client left: {error:#}");
                    }
                });
            }
            Err(error) => {
                eprintln!("a client could not connect: {error}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// A client of any transport: its requests, whose answers and events come back as replies.
pub(crate) struct Client {
    id: u64,
    core: Sender<Message>,
    replies: UnboundedSender<Reply>,
}

impl Client {
    pub fn new(core: Sender<Message>, replies: UnboundedSender<Reply>) -> Self {
        Self { id: CLIENTS.fetch_add(1, Ordering::Relaxed), core, replies }
    }

    pub async fn take(&self, Envelope { id, request }: Envelope) -> Result<()> {
        let replies = self.replies.clone();
        if let Request::Subscribe { window, pane, protocol: speaks } = request {
            let (events, mut told) = unbounded_channel();
            let agent = pane.map(|pane| Listener { pane, told: None });
            let window = window.then(|| Speaks { ours: speaks == Some(protocol()) });
            to_core(&self.core, Message::Subscribe(Subscriber { id: self.id, events, window, agent })).await?;
            let _ = replies.send(Reply::Result { id, result: Value::Null });
            tokio::spawn(async move {
                while let Some(event) = told.recv().await {
                    if replies.send(Reply::Event { event: Box::new(event) }).is_err() {
                        break;
                    }
                }
            });
            return Ok(());
        }
        let (answer, answered) = oneshot::channel();
        to_core(&self.core, Message::Request(request, answer)).await?;
        tokio::spawn(async move {
            tokio::select! {
                answer = answered => drop(replies.send(reply(id, answer))),
                // Whoever works on the answer learns that nobody waits for it.
                () = replies.closed() => {}
            }
        });
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The core reads its messages on a thread of its own, so this waits for no task.
        let _ = self.core.send(Message::Unsubscribe(self.id));
    }
}

async fn serve(stream: UnixStream, core: Sender<Message>) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let (replies, mut to_write) = unbounded_channel::<Reply>();
    let client = Client::new(core.clone(), replies);
    let mut line = String::new();
    loop {
        tokio::select! {
            reply = to_write.recv() => {
                let Some(reply) = reply else { break };
                write_line(&mut write, &reply).await?;
            }
            length = read.read_line(&mut line) => {
                if length? == 0 {
                    break;
                }
                let request = std::mem::take(&mut line);
                let envelope = match Envelope::read(&request) {
                    Ok(envelope) => envelope,
                    Err(error) => {
                        let id = serde_json::from_str::<Value>(&request).ok().and_then(|it| it["id"].as_u64());
                        write_line(&mut write, &Reply::Error { id: id.unwrap_or(0), error: error.to_string() }).await?;
                        continue;
                    }
                };
                if let Request::Attach { pane, format } = envelope.request {
                    return attach(pane, format, envelope.id, read, write, core).await;
                }
                client.take(envelope).await?;
            }
        }
    }
    Ok(())
}

async fn to_core(core: &Sender<Message>, message: Message) -> Result<()> {
    core.send_async(message).await.map_err(|_| anyhow!("the daemon is ending"))
}

fn reply(id: u64, answer: Result<Result<Value, String>, oneshot::error::RecvError>) -> Reply {
    match answer {
        Ok(Ok(result)) => Reply::Result { id, result },
        Ok(Err(error)) => Reply::Error { id, error },
        Err(_) => Reply::Error { id, error: "the daemon dropped the request".into() },
    }
}

async fn write_line(write: &mut OwnedWriteHalf, reply: &Reply) -> Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    Ok(write.write_all(&line).await?)
}

/// A terminal a client watches and types into, for any transport that carries frames.
pub(crate) struct View {
    pane: PaneId,
    id: u64,
    pub frames: UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    input: Sender<Vec<u8>>,
    core: Sender<Message>,
}

impl View {
    pub async fn open(pane: PaneId, format: SnapshotFormat, core: Sender<Message>) -> Result<Self, String> {
        let id = CLIENTS.fetch_add(1, Ordering::Relaxed);
        let (frames, to_client): (UnboundedSender<Vec<u8>>, _) = unbounded_channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let (answer, answered) = oneshot::channel();
        let viewer = Viewer { id, frames, queued: queued.clone(), format, behind: false, focused: false };
        to_core(&core, Message::View(pane, viewer, answer)).await.map_err(|error| error.to_string())?;
        let input = answered.await.map_err(|_| "the daemon is ending")??;
        Ok(Self { pane, id, frames: to_client, queued, input, core })
    }

    /// Counts bytes the client has taken, so the daemon knows how far behind it is.
    pub fn taken(&self, bytes: usize) {
        self.queued.fetch_sub(bytes, Ordering::Relaxed);
    }

    pub async fn receive(&self, frame: Frame) -> Result<()> {
        match frame {
            // Straight to the program, not through the core, so typing never waits behind output.
            Frame::Input(bytes) => self.input.send_async(bytes).await?,
            Frame::Size(size) => to_core(&self.core, Message::Resize(self.pane, size)).await?,
            Frame::Focus(focused) => to_core(&self.core, Message::Focus(self.pane, self.id, focused)).await?,
            Frame::Snapshot(_) | Frame::Output(_) => {}
        }
        Ok(())
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let _ = self.core.send(Message::Unview(self.pane, self.id));
    }
}

async fn attach(
    pane: PaneId,
    format: SnapshotFormat,
    request: u64,
    mut read: BufReader<OwnedReadHalf>,
    mut write: OwnedWriteHalf,
    core: Sender<Message>,
) -> Result<()> {
    let mut view = match View::open(pane, format, core).await {
        Ok(view) => view,
        Err(error) => return write_line(&mut write, &Reply::Error { id: request, error }).await,
    };
    write_line(&mut write, &Reply::Result { id: request, result: Value::Null }).await?;
    let (from_client, mut received) = unbounded_channel();
    let reading = tokio::spawn(async move {
        while let Ok(frame) = read_frame(&mut read).await {
            if from_client.send(frame).is_err() {
                break;
            }
        }
    });
    loop {
        tokio::select! {
            frame = view.frames.recv() => {
                let Some(frame) = frame else { break };
                write.write_all(&frame).await?;
                view.taken(frame.len());
            }
            frame = received.recv() => {
                let Some(frame) = frame else { break };
                view.receive(frame).await?;
            }
        }
    }
    reading.abort();
    Ok(())
}

async fn read_frame(read: &mut BufReader<OwnedReadHalf>) -> std::io::Result<Frame> {
    let mut header = [0; 5];
    read.read_exact(&mut header).await?;
    let mut body = vec![0; Frame::body_length(header)?];
    read.read_exact(&mut body).await?;
    Frame::decode(header[0], body)
}
