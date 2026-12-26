// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Connections that stay open (`WebSocket`), each on a thread of its own.
//! They follow the same rules as every other request: the way the person
//! chose, the shield, and no page asking the computer it is shown on.

use crate::{Fetcher, Route, Rules, TIMEOUT, Url, is_private, visit};
use rustls::pki_types::ServerName;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};
use tungstenite::protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode};
use tungstenite::{Message, WebSocket, client::IntoClientRequest, client::client_with_config};

/// The longest message.
const LONGEST: usize = 64 << 20;

/// What one hears of a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Word {
    /// It is there, with this protocol of those asked for.
    Open(String),
    Text(String),
    Bytes(Vec<u8>),
    /// It is over: the code and reason, and whether both sides ended it.
    Closed(u16, String, bool),
}

enum Say {
    Text(String),
    Bytes(Vec<u8>),
    Close(u16, String),
}

/// An open connection, or one that is being opened. It closes when this is
/// dropped.
pub struct Socket(Sender<Say>);

impl Socket {
    pub fn text(&self, s: String) {
        // One that is over hears nothing.
        let _ = self.0.send(Say::Text(s));
    }
    pub fn bytes(&self, b: Vec<u8>) {
        let _ = self.0.send(Say::Bytes(b));
    }
    pub fn close(&self, code: u16, why: &str) {
        let _ = self.0.send(Say::Close(code, why.into()));
    }
}

enum Line {
    Plain(TcpStream),
    Safe(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Line {
    fn tcp(&self) -> &TcpStream {
        match self {
            Line::Plain(s) => s,
            Line::Safe(s) => &s.sock,
        }
    }
}

impl Read for Line {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Line::Plain(s) => s.read(to),
            Line::Safe(s) => s.read(to),
        }
    }
}

impl Write for Line {
    fn write(&mut self, from: &[u8]) -> std::io::Result<usize> {
        match self {
            Line::Plain(s) => s.write(from),
            Line::Safe(s) => s.write(from),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Line::Plain(s) => s.flush(),
            Line::Safe(s) => s.flush(),
        }
    }
}

impl Fetcher {
    /// Opens a connection to `url` for the page at `from`. `hear` is told
    /// everything that comes, on the connection's thread; its last word is
    /// [`Word::Closed`].
    pub fn socket(
        &self,
        from: &Url,
        url: &Url,
        protocols: &[String],
        hear: impl Fn(Word) + Send + 'static,
    ) -> Socket {
        let (tx, rx) = channel();
        let (net, from, url) = (self.clone(), from.clone(), url.clone());
        let protocols = protocols.join(", ");
        let run = move || {
            let end = match net.connect(&from, &url, &protocols) {
                Ok((mut line, protocol)) => {
                    hear(Word::Open(protocol));
                    talk(&mut line, &rx, &hear)
                }
                Err(_) => Word::Closed(1006, String::new(), false),
            };
            hear(end);
        };
        // Without a thread the sender is alone, and says nothing.
        let _ = std::thread::Builder::new().name("socket".into()).spawn(run);
        Socket(tx)
    }

    fn connect(
        &self,
        from: &Url,
        url: &Url,
        protocols: &str,
    ) -> Result<(WebSocket<Line>, String), String> {
        let rules = self.way().rules.clone();
        if let Route::Closed(why) = &rules.route {
            return Err(why.clone());
        }
        // The same address, as other requests write it.
        let mut web = url.clone();
        let safe = url.scheme() == "wss";
        let plain = url.as_str().split_once(':').map_or("", |p| p.1);
        if let Ok(as_web) = Url::parse(&format!("{}:{plain}", if safe { "https" } else { "http" }))
        {
            web = as_web;
        }
        if is_private(&web) && !is_private(from) && from.scheme() != "file" {
            return Err("a page may not ask the computer it is shown on".into());
        }
        if from.scheme() == "https" && !safe && !is_private(&web) {
            return Err("a safe page may not use an unsafe connection".into());
        }
        if rules.bars(&web) {
            self.barred.fetch_add(1, Ordering::Relaxed);
            return Err("the shield is up against this address".into());
        }
        let host = web.host_str().ok_or("no server")?.to_owned();
        let port = web.port_or_known_default().ok_or("no port")?;
        let tcp = dial(&rules, &web, &host, port)?;
        let text = |e: std::io::Error| e.to_string();
        tcp.set_nodelay(true).map_err(text)?;
        tcp.set_read_timeout(Some(TIMEOUT)).map_err(text)?;
        tcp.set_write_timeout(Some(TIMEOUT)).map_err(text)?;
        let line = match safe {
            false => Line::Plain(tcp),
            true => {
                let name = ServerName::try_from(host.trim_matches(['[', ']']).to_owned());
                let name = name.map_err(|e| e.to_string())?;
                let talk =
                    rustls::ClientConnection::new(tls()?, name).map_err(|e| e.to_string())?;
                Line::Safe(Box::new(rustls::StreamOwned::new(talk, tcp)))
            }
        };
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|e| e.to_string())?;
        let mut set = |name: &'static str, value: &str| {
            if let Ok(value) = value.parse() {
                request.headers_mut().insert(name, value);
            }
        };
        set("origin", &from.origin().ascii_serialization());
        set("user-agent", self.agent_name());
        if !protocols.is_empty() {
            set("sec-websocket-protocol", protocols);
        }
        if visit::same_site(from, &web)
            && let Some(cookies) = self.jar.header(&web)
        {
            set("cookie", &cookies);
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(LONGEST))
            .max_frame_size(Some(LONGEST));
        let (socket, answer) =
            client_with_config(request, line, Some(config)).map_err(|e| e.to_string())?;
        let chosen = answer.headers().get("sec-websocket-protocol");
        let chosen = chosen.and_then(|v| v.to_str().ok()).unwrap_or("");
        Ok((socket, chosen.to_owned()))
    }
}

/// A connection to the server, or through what is on the way to it.
fn dial(rules: &Rules, url: &Url, host: &str, port: u16) -> Result<TcpStream, String> {
    let open = |host: &str, port: u16| {
        let all = (host.trim_matches(['[', ']']), port).to_socket_addrs();
        let all = all.map_err(|e| e.to_string())?;
        let mut why = "no such server".to_owned();
        for at in all {
            match TcpStream::connect_timeout(&at, TIMEOUT) {
                Ok(s) => return Ok(s),
                Err(e) => why = e.to_string(),
            }
        }
        Err(why)
    };
    let proxy = match &rules.route {
        Route::Through(at) => Some(ureq::Proxy::new(at).map_err(|e| e.to_string())?),
        _ if is_private(url) => None,
        _ => ureq::Proxy::try_from_env(),
    };
    let Some(proxy) = proxy else {
        return open(host, port);
    };
    let mut s = open(proxy.host(), proxy.port())?;
    s.set_read_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    let ask = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n");
    s.write_all(ask.as_bytes()).map_err(|e| e.to_string())?;
    let (mut head, mut one) = (Vec::new(), [0]);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16_384 || s.read(&mut one).map_err(|e| e.to_string())? == 0 {
            return Err("the way there is closed".into());
        }
        head.push(one[0]);
    }
    let first = String::from_utf8_lossy(&head);
    match first.split(' ').nth(1) {
        Some("200") => Ok(s),
        _ => Err("the way there is closed".into()),
    }
}

/// How safe connections are made: servers prove who they are to whom the
/// computer trusts, as for every other request.
fn tls() -> Result<Arc<rustls::ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let check = rustls_platform_verifier::Verifier::new(provider.clone());
    let check = check.map_err(|e| e.to_string())?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(check))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Passes on what both sides say, until one ends it. Gives the last word.
fn talk(line: &mut WebSocket<Line>, rx: &Receiver<Say>, hear: &impl Fn(Word)) -> Word {
    let lost = || Word::Closed(1006, String::new(), false);
    let mut ended: Option<Instant> = None;
    let mut busy = Instant::now();
    let mut gone = false;
    loop {
        // Reading waits a little each time, so what is to be sent goes out
        // soon; a quiet connection looks less often.
        let wait = match busy.elapsed() < Duration::from_secs(2) {
            true => Duration::from_millis(4),
            false => Duration::from_millis(25),
        };
        if line.get_ref().tcp().set_read_timeout(Some(wait)).is_err() {
            return lost();
        }
        loop {
            let say = match rx.try_recv() {
                Ok(say) => say,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) if gone => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    Say::Close(1001, String::new())
                }
            };
            busy = Instant::now();
            let sent = match say {
                Say::Text(s) => line.send(Message::text(s)),
                Say::Bytes(b) => line.send(Message::binary(b)),
                Say::Close(code, why) => {
                    ended = ended.or(Some(Instant::now()));
                    let frame = CloseFrame {
                        code: CloseCode::from(code),
                        reason: why.into(),
                    };
                    line.close((code != 0).then_some(frame))
                }
            };
            if sent.is_err() && ended.is_none() {
                return lost();
            }
        }
        // A server that does not say goodbye is left.
        if ended.is_some_and(|e| e.elapsed() > Duration::from_secs(5)) {
            return lost();
        }
        match line.read() {
            Ok(Message::Text(s)) => hear(Word::Text(s.as_str().into())),
            Ok(Message::Binary(b)) => hear(Word::Bytes(b.to_vec())),
            Ok(Message::Close(frame)) => {
                // The answer to it still has to go out.
                while line.flush().is_ok() && line.read().is_ok() {}
                return match frame {
                    Some(f) => Word::Closed(f.code.into(), f.reason.as_str().into(), true),
                    None => Word::Closed(1005, String::new(), true),
                };
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(_) => return lost(),
        }
        busy = Instant::now();
    }
}
