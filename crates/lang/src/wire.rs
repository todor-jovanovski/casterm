//! Talking to a program in JSON messages with a length before each, as language servers and debug adapters both do.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program at the other end: messages to it, and the questions it has not answered yet.
pub struct Peer {
    send: UnboundedSender<Value>,
    last_id: AtomicI64,
    /// Nothing once the program has ended, so that no question waits for it.
    asked: Mutex<Option<HashMap<i64, oneshot::Sender<Result<Value>>>>>,
}

impl Peer {
    pub fn tell(&self, message: Value) {
        let _ = self.send.send(message);
    }

    /// Asks what `question` makes of the next number, and waits for whoever hears the answer to pass it on.
    pub async fn ask(&self, question: impl FnOnce(i64) -> Value) -> Result<Value> {
        let id = self.next_id();
        let (answer, answered) = oneshot::channel();
        lock(&self.asked).as_mut().context("the program ended")?.insert(id, answer);
        self.send.send(question(id))?;
        answered.await.map_err(|_| anyhow!("the program ended"))?
    }

    pub fn answered(&self, id: Option<i64>, answer: Result<Value>) {
        if let Some(asked) = id.and_then(|id| lock(&self.asked).as_mut()?.remove(&id)) {
            let _ = asked.send(answer);
        }
    }

    /// Lets go of every question, once the program has ended.
    pub fn ended(&self) {
        lock(&self.asked).take();
    }

    pub fn next_id(&self) -> i64 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// Reads and writes messages on tasks of their own. The receiver ends with the program.
pub fn connect(
    read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
) -> (Peer, UnboundedReceiver<Value>) {
    let (send, mut to_write) = unbounded_channel::<Value>();
    let (deliver, received) = unbounded_channel();
    tokio::spawn(async move {
        while let Some(message) = to_write.recv().await {
            let body = message.to_string();
            let whole = format!("Content-Length: {}\r\n\r\n{body}", body.len());
            if write.write_all(whole.as_bytes()).await.is_err() || write.flush().await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut read = BufReader::new(read);
        while let Ok(message) = read_message(&mut read).await {
            if deliver.send(message).is_err() {
                break;
            }
        }
    });
    (Peer { send, last_id: AtomicI64::new(0), asked: Mutex::new(Some(HashMap::new())) }, received)
}

async fn read_message(read: &mut (impl AsyncBufReadExt + Unpin)) -> Result<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if read.read_line(&mut line).await? == 0 {
            bail!("the program ended");
        }
        let line = line.trim_end();
        if line.is_empty() && length.is_some() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let mut body = vec![0; length.context("a message without a length")?];
    read.read_exact(&mut body).await?;
    Ok(serde_json::from_slice(&body)?)
}
