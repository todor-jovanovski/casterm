//! Reaching Casterm from a phone or another computer's browser: a page and two kinds of WebSocket, which carry what
//! the daemon's own socket does.
//!
//! It is off until the user turns it on. Whoever has the key can type into every terminal, so the key is long, comes
//! in the link's fragment, which browsers do not send, and is asked for by every connection. The connection itself is
//! not encrypted, so a Tailscale address is preferred over the local network's.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use casterm_proto::event::Envelope;
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::{PaneId, Reply, Request, paths};
use flume::Sender;
use qrcode::{Color, QrCode};
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::watch;

use crate::core::{Core, Message};
use crate::pty;
use crate::socket::{Client, View};

const PORT: u16 = 7717;
/// Tells the page its key is wrong, so it does not try again.
const WRONG_KEY: u16 = 4001;

/// Remote control, which is on as long as this is there: without it, the page and every connection end.
pub(crate) struct Remote {
    /// The socket, for a daemon that takes over.
    listener: TcpListener,
    /// Whether the user gave its address. One that was found is good until this computer is on another network.
    given: bool,
    url: String,
    _on: watch::Sender<()>,
}

impl Remote {
    /// Keeps it open for the daemon that takes over: whoever uses it may be far from the window that turns it on.
    pub fn hand_over(&self) -> io::Result<(RawFd, bool)> {
        Ok((pty::hand_over(self.listener.as_raw_fd())?, self.given))
    }

    /// Whether it is where it should be: at the address that is asked for, or without one where the user wanted it, or
    /// else where this computer is reached now, which is `own`.
    fn stays(&self, bind: Option<&str>, own: Option<IpAddr>) -> bool {
        let Ok(at) = self.listener.local_addr() else { return false };
        match bind {
            Some(bind) => read_address(bind).is_ok_and(|address| address == at),
            None => self.given || own.is_none_or(|own| own == at.ip()),
        }
    }
}

#[derive(Clone)]
struct Shared {
    core: Sender<Message>,
    key: Arc<str>,
    on: watch::Receiver<()>,
}

impl Shared {
    async fn turned_off(mut self) {
        while self.on.changed().await.is_ok() {}
    }
}

impl Core {
    /// Whether other devices can reach Casterm, and how.
    pub(crate) fn remote(&self) -> Value {
        self.remote.as_ref().map_or_else(|| json!({ "on": false }), |remote| describe(&remote.url))
    }

    /// Turns it on, or says how it is reached when it is on where it should be.
    pub(crate) fn remote_on(&mut self, bind: Option<String>) -> Result<Value> {
        let own = own_address();
        if !self.remote.as_ref().is_some_and(|remote| remote.stays(bind.as_deref(), own)) {
            let bind = bind.or_else(|| self.config.remote.bind.clone());
            let address = match &bind {
                Some(bind) => read_address(bind)?,
                None => (own.unwrap_or(Ipv4Addr::LOCALHOST.into()), PORT).into(),
            };
            let listener = TcpListener::bind(address).with_context(|| format!("cannot listen on {address}"))?;
            self.remote = Some(self.serve_remote(listener, bind.is_some())?);
        }
        Ok(self.remote())
    }

    /// Goes on with what the daemon before this one kept open.
    pub(crate) fn take_over_remote(&mut self, (descriptor, given): (RawFd, bool)) -> Result<()> {
        self.remote = Some(self.serve_remote(pty::inherited(descriptor)?.into(), given)?);
        Ok(())
    }

    fn serve_remote(&self, listener: TcpListener, given: bool) -> Result<Remote> {
        let key = key()?;
        let url = format!("http://{}/#{key}", listener.local_addr()?);
        listener.set_nonblocking(true)?;
        let _in_runtime = self.runtime.enter();
        let accepting = tokio::net::TcpListener::from_std(listener.try_clone()?)?;
        let (on, still_on) = watch::channel(());
        let shared = Shared { core: self.messages.clone(), key: key.into(), on: still_on };
        let asset =
            |kind: &'static str, text: &'static str| get(move || async move { ([(header::CONTENT_TYPE, kind)], text) });
        let app = Router::new()
            .route("/", get(|| async { Html(include_str!("../web/index.html")) }))
            .route("/xterm.js", asset("text/javascript", include_str!("../web/xterm.js")))
            .route("/xterm.css", asset("text/css", include_str!("../web/xterm.css")))
            .route("/control", get(control))
            .route("/pane/{id}", get(pane))
            .with_state(shared.clone());
        tokio::spawn(async move {
            if let Err(error) = axum::serve(accepting, app).with_graceful_shutdown(shared.turned_off()).await {
                eprintln!("remote control ended: {error}");
            }
        });
        Ok(Remote { listener, given, url, _on: on })
    }

    pub(crate) fn remote_off(&mut self) {
        self.remote = None;
    }
}

/// The link, and a code of it to point a phone at, as rows of dark and light.
fn describe(url: &str) -> Value {
    let code = QrCode::new(url).map(|code| {
        let width = code.width();
        let row =
            |row: &[Color]| row.iter().map(|color| if *color == Color::Dark { '1' } else { '0' }).collect::<String>();
        code.to_colors().chunks(width).map(row).collect::<Vec<_>>()
    });
    json!({ "on": true, "url": url, "code": code.unwrap_or_default() })
}

/// An address as the user gives it, with its port or without.
fn read_address(bind: &str) -> Result<SocketAddr> {
    let address = bind.parse().or_else(|_| bind.parse::<IpAddr>().map(|ip| (ip, PORT).into()));
    address.with_context(|| format!("{bind} is no address"))
}

/// The address other devices reach this computer by: Tailscale's where there is one, or else the local network's. There
/// is none without a network.
fn own_address() -> Option<IpAddr> {
    let toward = |target: &str| {
        // Nothing is sent; the system only says which of its addresses it would send from.
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect(target).ok()?;
        socket.local_addr().ok().map(|address| address.ip())
    };
    let tailscale =
        |ip: &IpAddr| matches!(ip, IpAddr::V4(ip) if ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]));
    toward("100.100.100.100:53").filter(tailscale).or_else(|| toward("1.1.1.1:53"))
}

/// The key every link holds, made the first time and kept, so a phone stays paired.
fn key() -> Result<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = paths::home().join("remote-key");
    if let Ok(key) = std::fs::read_to_string(&file)
        && key.len() == 64
    {
        return Ok(key);
    }
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut options = std::fs::OpenOptions::new();
    std::io::Write::write_all(
        &mut options.write(true).create(true).truncate(true).mode(0o600).open(&file)?,
        key.as_bytes(),
    )?;
    Ok(key)
}

/// Whether a connection brings the key, as the second of the protocols it asks for: a browser lets a page set no
/// other header.
fn has_key(headers: &HeaderMap, key: &str) -> bool {
    let given = headers.get(header::SEC_WEBSOCKET_PROTOCOL).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let given = given.split(',').nth(1).unwrap_or_default().trim().as_bytes();
    // Every byte is looked at, so the time it takes says nothing about how much was right.
    given.len() == key.len() && given.iter().zip(key.as_bytes()).fold(0, |wrong, (a, b)| wrong | (a ^ b)) == 0
}

fn accept<F: Future<Output = ()> + Send + 'static>(
    upgrade: WebSocketUpgrade,
    headers: &HeaderMap,
    shared: &Shared,
    serve: impl FnOnce(WebSocket) -> F + Send + 'static,
) -> Response {
    let upgrade = upgrade.protocols(["casterm"]);
    if has_key(headers, &shared.key) {
        let off = shared.clone().turned_off();
        let serve = |socket| async move {
            tokio::select! {
                () = serve(socket) => {}
                () = off => {}
            }
        };
        return upgrade.on_upgrade(serve).into_response();
    }
    upgrade
        .on_upgrade(|mut socket| async move {
            let _ =
                socket.send(WsMessage::Close(Some(CloseFrame { code: WRONG_KEY, reason: "wrong key".into() }))).await;
        })
        .into_response()
}

async fn control(upgrade: WebSocketUpgrade, headers: HeaderMap, State(shared): State<Shared>) -> Response {
    let core = shared.core.clone();
    accept(upgrade, &headers, &shared, move |socket| serve_control(socket, core))
}

async fn serve_control(mut socket: WebSocket, core: Sender<Message>) {
    let (replies, mut to_write) = unbounded_channel::<Reply>();
    let client = Client::new(core, replies);
    loop {
        tokio::select! {
            reply = to_write.recv() => {
                let Some(text) = reply.and_then(|reply| serde_json::to_string(&reply).ok()) else { break };
                if socket.send(WsMessage::Text(text.into())).await.is_err() {
                    break;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(WsMessage::Text(text))) => {
                    // A terminal's stream has a socket of its own, and the daemon is ended or replaced only from its own
                    // computer.
                    let allowed = |request: &Request| {
                        !matches!(request, Request::Attach { .. } | Request::Shutdown | Request::Upgrade { .. })
                    };
                    if let Ok(envelope) = Envelope::read(&text)
                        && allowed(&envelope.request)
                        && client.take(envelope).await.is_err()
                    {
                        break;
                    }
                }
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Binary(_))) => {}
                _ => break,
            },
        }
    }
}

async fn pane(
    upgrade: WebSocketUpgrade,
    headers: HeaderMap,
    Path(id): Path<PaneId>,
    State(shared): State<Shared>,
) -> Response {
    let core = shared.core.clone();
    accept(upgrade, &headers, &shared, move |socket| serve_pane(socket, id, core))
}

async fn serve_pane(mut socket: WebSocket, id: PaneId, core: Sender<Message>) {
    let Ok(mut view) = View::open(id, SnapshotFormat::Vt, core).await else { return };
    loop {
        tokio::select! {
            frame = view.frames.recv() => {
                let Some(frame) = frame else { break };
                let length = frame.len();
                if socket.send(WsMessage::Binary(frame.into())).await.is_err() {
                    break;
                }
                view.taken(length);
            }
            message = socket.recv() => match message {
                Some(Ok(WsMessage::Binary(bytes))) => {
                    let frame = bytes.split_first_chunk::<5>().map(|(header, body)| Frame::decode(header[0], body.to_vec()));
                    if let Some(Ok(frame)) = frame
                        && view.receive(frame).await.is_err()
                    {
                        break;
                    }
                }
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Text(_))) => {}
                _ => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_key_opens() {
        let with = |protocols: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::SEC_WEBSOCKET_PROTOCOL, protocols.parse().unwrap());
            has_key(&headers, "abcd")
        };
        assert!(with("casterm, abcd"));
        assert!(!with("casterm, abc"));
        assert!(!with("casterm, abcx"));
        assert!(!with("casterm"));
        assert!(!has_key(&HeaderMap::new(), "abcd"));
    }

    #[test]
    fn it_follows_this_computer_to_another_network_unless_the_user_gave_its_address() {
        let remote = |given| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            Remote { listener, given, url: String::new(), _on: watch::channel(()).0 }
        };
        let (here, elsewhere) = (Some(Ipv4Addr::LOCALHOST.into()), Some(Ipv4Addr::new(192, 0, 2, 7).into()));
        let found = remote(false);
        assert!(found.stays(None, here));
        assert!(!found.stays(None, elsewhere));
        assert!(found.stays(None, None), "without a network there is no better address");
        assert!(remote(true).stays(None, elsewhere));

        let its_own = found.listener.local_addr().unwrap().to_string();
        assert!(found.stays(Some(&its_own), elsewhere));
        assert!(!found.stays(Some("127.0.0.1"), here), "another port was asked for");
    }
}
