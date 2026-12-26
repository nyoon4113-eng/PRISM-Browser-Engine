// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The connections. Each server has few, which stay open and carry many
//! requests at once where it speaks HTTP/2. Whoever asks waits on a thread
//! of its own; the sending and receiving is done on two for all.

use crate::{Route, Rules, TIMEOUT, Url, is_private};
use bytes::Bytes;
use flate2::write;
use http::header::{self, HeaderMap, HeaderValue};
use http::{Request, Uri};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use rustls::pki_types::ServerName;
use std::future::Future;
use std::io::Write as _;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio_rustls::{TlsConnector, client::TlsStream};

static THREADS: LazyLock<Runtime> = LazyLock::new(|| {
    let threads = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("net")
        .enable_io()
        .enable_time()
        .build();
    threads.expect("the computer has threads")
});

/// How long one address of a server has before the next is tried too.
const HEAD_START: Duration = Duration::from_millis(250);
/// How much a server may send ahead on one request, and on a connection.
const AHEAD: u32 = 6 << 20;

/// A way to servers.
#[derive(Clone)]
pub(crate) struct Wire {
    client: Client<Dial, Full<Bytes>>,
    agent: &'static str,
}

/// What a server answers, before the rest of it is read.
pub(crate) struct Answer {
    status: u16,
    pub headers: HeaderMap,
    body: Incoming,
}

impl Wire {
    pub fn new(rules: &Rules, agent: &'static str) -> Result<Wire, String> {
        let through = match &rules.route {
            Route::Through(at) => Some(Proxy::read(at).ok_or("the way there cannot be read")?),
            _ => None,
        };
        let mut tls = safe_connections()?;
        tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let dial = Dial {
            through: through.map(Arc::new),
            tls: Arc::new(tls),
        };
        let client = Client::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .timer(TokioTimer::new())
            .pool_idle_timeout(Duration::from_secs(60))
            .http2_initial_stream_window_size(AHEAD)
            .http2_initial_connection_window_size(AHEAD * 3)
            .build(dial);
        Ok(Wire { client, agent })
    }

    /// Asks a server and waits for the head of its answer.
    pub fn run(&self, mut request: Request<Vec<u8>>) -> Result<Answer, String> {
        let headers = request.headers_mut();
        headers.insert(header::USER_AGENT, HeaderValue::from_static(self.agent));
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, deflate, br"),
        );
        if !headers.contains_key(header::ACCEPT) {
            headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
        }
        let request = request.map(|b| Full::new(Bytes::from(b)));
        let asked = self.client.request(request);
        let answer = THREADS
            .block_on(async { tokio::time::timeout(TIMEOUT, asked).await })
            .map_err(|_| "the server took too long".to_owned())?
            .map_err(|e| reason(&e))?;
        let (head, body) = answer.into_parts();
        Ok(Answer {
            status: head.status.as_u16(),
            headers: head.headers,
            body,
        })
    }
}

/// An error with what caused it.
fn reason(e: &dyn std::error::Error) -> String {
    let causes = std::iter::successors(Some(e), |e| e.source());
    causes.map(|e| e.to_string()).collect::<Vec<_>>().join(": ")
}

impl Answer {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn header(&self, name: &str) -> &str {
        let value = self.headers.get(name);
        value.and_then(|v| v.to_str().ok()).unwrap_or("").trim()
    }

    /// The rest of the answer, unpacked, if it is no longer than `most`.
    /// `seen` is shown all that is there each time more has come.
    pub fn read(mut self, most: u64, seen: &mut dyn FnMut(&[u8])) -> Result<Vec<u8>, String> {
        let packed = self.header("content-encoding").to_ascii_lowercase();
        let mut hows: Vec<&str> = packed.split(',').map(str::trim).collect();
        let last = hows.pop().unwrap_or("");
        let mut unpack = Unpack::new(last);
        let long = || Err("the file is too long".to_owned());
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            // Unpacking is done here, and not on the threads of the net.
            let next = async { tokio::time::timeout_at(deadline, self.body.frame()).await };
            let next = THREADS.block_on(next);
            let Some(part) = next.map_err(|_| "the server took too long".to_owned())? else {
                break;
            };
            let Ok(part) = part.map_err(|e| reason(&e))?.into_data() else {
                continue;
            };
            unpack.add(&part).map_err(|e| e.to_string())?;
            if unpack.there().len() as u64 > most {
                return long();
            }
            if hows.is_empty() {
                seen(unpack.there());
            }
        }
        let mut bytes = unpack.end().map_err(|e| e.to_string())?;
        while let Some(how) = hows.pop() {
            let mut unpack = Unpack::new(how);
            unpack.add(&bytes).map_err(|e| e.to_string())?;
            bytes = unpack.end().map_err(|e| e.to_string())?;
        }
        if bytes.len() as u64 > most {
            return long();
        }
        Ok(bytes)
    }
}

/// Unpacks a file as it comes.
enum Unpack {
    Plain(Vec<u8>),
    Gzip(Box<write::MultiGzDecoder<Vec<u8>>>),
    /// With zlib around it or without, which its first byte tells.
    Deflate,
    Zlib(Box<write::ZlibDecoder<Vec<u8>>>),
    Bare(Box<write::DeflateDecoder<Vec<u8>>>),
    Brotli(Box<brotli_decompressor::DecompressorWriter<Vec<u8>>>),
}

impl Unpack {
    fn new(how: &str) -> Unpack {
        let to = Vec::new();
        match how {
            "gzip" | "x-gzip" => Unpack::Gzip(Box::new(write::MultiGzDecoder::new(to))),
            "deflate" => Unpack::Deflate,
            "br" => {
                let to = brotli_decompressor::DecompressorWriter::new(to, 1 << 16);
                Unpack::Brotli(Box::new(to))
            }
            _ => Unpack::Plain(to),
        }
    }

    fn add(&mut self, part: &[u8]) -> std::io::Result<()> {
        if let (Unpack::Deflate, Some(first)) = (&*self, part.first()) {
            *self = match first & 15 {
                8 => Unpack::Zlib(Box::new(write::ZlibDecoder::new(Vec::new()))),
                _ => Unpack::Bare(Box::new(write::DeflateDecoder::new(Vec::new()))),
            };
        }
        match self {
            Unpack::Plain(to) => to.extend_from_slice(part),
            Unpack::Gzip(to) => to.write_all(part)?,
            Unpack::Deflate => {}
            Unpack::Zlib(to) => to.write_all(part)?,
            Unpack::Bare(to) => to.write_all(part)?,
            Unpack::Brotli(to) => to.write_all(part)?,
        }
        Ok(())
    }

    fn there(&self) -> &[u8] {
        match self {
            Unpack::Plain(to) => to,
            Unpack::Gzip(to) => to.get_ref(),
            Unpack::Deflate => &[],
            Unpack::Zlib(to) => to.get_ref(),
            Unpack::Bare(to) => to.get_ref(),
            Unpack::Brotli(to) => to.get_ref(),
        }
    }

    fn end(self) -> std::io::Result<Vec<u8>> {
        match self {
            // An empty answer is not packed, whatever it says.
            Unpack::Gzip(to) if to.get_ref().is_empty() => Ok(to.finish().unwrap_or_default()),
            Unpack::Gzip(to) => to.finish(),
            Unpack::Plain(to) => Ok(to),
            Unpack::Deflate => Ok(Vec::new()),
            Unpack::Zlib(to) => to.finish(),
            Unpack::Bare(to) => to.finish(),
            Unpack::Brotli(mut to) => {
                to.flush()?;
                Ok(std::mem::take(to.get_mut()))
            }
        }
    }
}

/// How safe connections are made: servers prove who they are to whom the
/// computer trusts.
pub(crate) fn safe_connections() -> Result<rustls::ClientConfig, String> {
    // Reading whom the computer trusts takes a while.
    static KEPT: LazyLock<Result<rustls::ClientConfig, String>> = LazyLock::new(how_to_be_safe);
    KEPT.clone()
}

fn how_to_be_safe() -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let check = rustls_platform_verifier::Verifier::new(provider.clone());
    let check = check.map_err(|e| e.to_string())?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(check))
        .with_no_client_auth();
    Ok(config)
}

/// A server that passes connections on.
pub(crate) struct Proxy {
    pub host: String,
    pub port: u16,
    /// What lets one use it, if it asks.
    leave: Option<String>,
}

impl Proxy {
    pub fn read(at: &str) -> Option<Proxy> {
        let at = match at.contains("://") {
            true => at.to_owned(),
            false => format!("http://{at}"),
        };
        let url = Url::parse(&at).ok().filter(|u| u.scheme() == "http")?;
        let plain = |s: &str| {
            let bytes: Vec<u8> = percent_encoding::percent_decode_str(s).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let (name, word) = (plain(url.username()), plain(url.password().unwrap_or("")));
        let leave = !name.is_empty() || !word.is_empty();
        Some(Proxy {
            host: url.host_str()?.trim_matches(['[', ']']).to_owned(),
            port: url.port_or_known_default()?,
            leave: leave.then(|| base64(format!("{name}:{word}").as_bytes())),
        })
    }

    /// The one the computer is set up with, for this server.
    pub fn of_computer(host: &str, safe: bool) -> Option<Proxy> {
        let named = |names: &[&str]| {
            let mut found = names.iter().filter_map(|n| std::env::var(n).ok());
            found.find(|v| !v.is_empty())
        };
        let not = named(&["NO_PROXY", "no_proxy"]).unwrap_or_default();
        let host = host.trim_matches(['[', ']']);
        let left_out = not.split(',').map(str::trim).any(|n| {
            let n = n.trim_start_matches('*').trim_start_matches('.');
            let inside = |h: &str| h.ends_with(n) && h[..h.len() - n.len()].ends_with('.');
            not.trim() == "*" || !n.is_empty() && (host == n || inside(host))
        });
        if left_out {
            return None;
        }
        let names: &[&str] = match safe {
            true => &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"],
            // `HTTP_PROXY` can come from a request where programs answer
            // some, so only the other spelling counts.
            false => &["http_proxy", "ALL_PROXY", "all_proxy"],
        };
        Proxy::read(&named(names)?)
    }

    /// What to say to it for a connection to a server.
    pub fn ask(&self, host: &str, port: u16) -> String {
        let leave = match &self.leave {
            Some(leave) => format!("Proxy-Authorization: Basic {leave}\r\n"),
            None => String::new(),
        };
        format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n{leave}\r\n")
    }

    /// Whether its answer, or as much as is there, says that it is made.
    /// `None` if there is more to come.
    pub fn made(head: &[u8]) -> Option<bool> {
        if !head.ends_with(b"\r\n\r\n") {
            return (head.len() > 16_384).then_some(false);
        }
        let first = String::from_utf8_lossy(head);
        Some(first.split(' ').nth(1) == Some("200"))
    }
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let n = (0..3).fold(0, |n, i| n << 8 | u32::from(*part.get(i).unwrap_or(&0)));
        for i in 0..4 {
            let sign = SIGNS[(n >> (18 - 6 * i) & 63) as usize];
            out.push(if i <= part.len() { sign.into() } else { '=' });
        }
    }
    out
}

/// Makes connections for the client.
#[derive(Clone)]
pub(crate) struct Dial {
    through: Option<Arc<Proxy>>,
    tls: Arc<rustls::ClientConfig>,
}

impl Dial {
    async fn connect(self, to: Uri) -> std::io::Result<Line> {
        let bad = |why: &str| std::io::Error::other(why.to_owned());
        let host = to.host().ok_or_else(|| bad("no server"))?.to_owned();
        let safe = to.scheme_str() == Some("https");
        let port = to.port_u16().unwrap_or(if safe { 443 } else { 80 });
        let of_computer;
        let proxy = match &self.through {
            Some(through) => Some(&**through),
            None => {
                let private = Url::parse(&to.to_string()).is_ok_and(|u| is_private(&u));
                let asked = !private;
                of_computer = asked.then(|| Proxy::of_computer(&host, safe)).flatten();
                of_computer.as_ref()
            }
        };
        let tcp = match proxy {
            None => race(host.trim_matches(['[', ']']), port).await?,
            Some(proxy) => {
                let mut tcp = race(&proxy.host, proxy.port).await?;
                tcp.write_all(proxy.ask(&host, port).as_bytes()).await?;
                let mut head = Vec::new();
                while Proxy::made(&head).is_none() {
                    // Nobody says more before we do.
                    if tcp.read_buf(&mut head).await? == 0 {
                        break;
                    }
                }
                if Proxy::made(&head) != Some(true) {
                    return Err(bad("the way there is closed"));
                }
                tcp
            }
        };
        if !safe {
            return Ok(Line::Plain(TokioIo::new(tcp)));
        }
        let name = ServerName::try_from(host.trim_matches(['[', ']']).to_owned());
        let name = name.map_err(|e| bad(&e.to_string()))?;
        let line = TlsConnector::from(self.tls).connect(name, tcp).await?;
        Ok(Line::Safe(Box::new(TokioIo::new(line))))
    }
}

/// Connects to whichever address of a server answers first; each has a head
/// start before the next.
async fn race(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let all: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    // The two kinds of addresses take turns.
    let (six, four): (Vec<_>, Vec<_>) = all.into_iter().partition(SocketAddr::is_ipv6);
    let mut tries = tokio::task::JoinSet::new();
    let turns = six.len().max(four.len());
    let order = (0..turns).flat_map(|i| [six.get(i), four.get(i)]).flatten();
    for (i, &at) in order.enumerate() {
        tries.spawn(async move {
            tokio::time::sleep(HEAD_START * i as u32).await;
            TcpStream::connect(at).await
        });
    }
    let mut last = std::io::Error::other("no such server");
    while let Some(tried) = tries.join_next().await {
        match tried {
            Ok(Ok(tcp)) => {
                tcp.set_nodelay(true)?;
                return Ok(tcp);
            }
            Ok(Err(e)) => last = e,
            Err(_) => {}
        }
    }
    Err(last)
}

impl tower_service::Service<Uri> for Dial {
    type Response = Line;
    type Error = std::io::Error;
    type Future = Pin<Box<dyn Future<Output = std::io::Result<Line>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        Box::pin(self.clone().connect(to))
    }
}

/// An open connection.
pub(crate) enum Line {
    Plain(TokioIo<TcpStream>),
    Safe(Box<TokioIo<TlsStream<TcpStream>>>),
}

impl Connection for Line {
    fn connected(&self) -> Connected {
        let two = match self {
            Line::Plain(_) => false,
            Line::Safe(s) => s.inner().get_ref().1.alpn_protocol() == Some(b"h2"),
        };
        match two {
            true => Connected::new().negotiated_h2(),
            false => Connected::new(),
        }
    }
}

impl Read for Line {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Line::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Line::Safe(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl Write for Line {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Line::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Line::Safe(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Line::Plain(s) => Pin::new(s).poll_flush(cx),
            Line::Safe(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Line::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Line::Safe(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_is_read_and_asked() {
        let p = Proxy::read("http://me:s%40y@way.example:3128").expect("reads");
        assert_eq!((p.host.as_str(), p.port), ("way.example", 3128));
        let ask = p.ask("a.example", 443);
        assert!(
            ask.starts_with("CONNECT a.example:443 HTTP/1.1\r\n"),
            "{ask}"
        );
        assert!(ask.contains("Basic bWU6c0B5\r\n"), "{ask}");
        assert_eq!(Proxy::made(b"HTTP/1.1 200 OK\r\n"), None);
        assert_eq!(Proxy::made(b"HTTP/1.1 407 No\r\n\r\n"), Some(false));
        assert!(Proxy::read("socks5://a:1").is_none());
    }

    #[test]
    fn files_are_unpacked_as_they_come() {
        let mut z = write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(b"some words, some words").expect("packs");
        let packed = z.finish().expect("packs");
        let mut to = Unpack::new("gzip");
        for part in packed.chunks(5) {
            to.add(part).expect("unpacks");
        }
        assert_eq!(to.end().expect("ends"), b"some words, some words");
        let mut to = Unpack::new("br");
        to.add(&[11, 2, 128, 104, 101, 108, 108, 111, 3])
            .expect("unpacks");
        assert_eq!(to.there(), b"hello");
        assert_eq!(to.end().expect("ends"), b"hello");
        assert_eq!(Unpack::new("gzip").end().expect("ends"), b"");
    }
}
