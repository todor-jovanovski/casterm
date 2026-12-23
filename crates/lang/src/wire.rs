//! JSON messages with a length before each, as language servers and debug adapters both speak them.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Reads and writes messages on tasks of their own, and gives the ends to talk through. The receiver ends with the
/// program.
pub fn connect(
    read: impl AsyncRead + Unpin + Send + 'static,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
) -> (UnboundedSender<Value>, UnboundedReceiver<Value>) {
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
    (send, received)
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
