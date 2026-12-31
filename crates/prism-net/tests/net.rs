// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fetching from a small server on this computer, and which addresses a
//! page may ask for.

use prism_net::{Fetcher, Form, Rank, Route, Rules, Url, Visit, resolve, typed};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

/// A server that answers each path with what `reply` gives, a whole HTTP
/// answer. It runs until the tests end.
fn serve(reply: fn(&str) -> String) -> Url {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut read = BufReader::new(stream.try_clone().expect("a stream"));
                let mut first = String::new();
                let _ = read.read_line(&mut first);
                let mut line = String::new();
                while read.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let path = first.split(' ').nth(1).unwrap_or("/");
                let _ = (&stream).write_all(reply(path).as_bytes());
            });
        }
    });
    Url::parse(&format!("http://{at}/")).expect("reads")
}

fn page(kind: &str, body: &str) -> String {
    let len = body.len();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\n\
         Connection: close\r\n\r\n{body}"
    )
}

#[test]
fn files_arrive_with_their_type_and_final_address() {
    let base = serve(|path| match path {
        "/old" => "HTTP/1.1 302 Found\r\nLocation: /new?x=1\r\nContent-Length: 0\r\n\
                   Connection: close\r\n\r\n"
            .into(),
        "/round" => "HTTP/1.1 301 Moved\r\nLocation: /round\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n"
            .into(),
        "/disk" => "HTTP/1.1 301 Moved\r\nLocation: file:///etc/hosts\r\nContent-Length: 0\r\n\
                    Connection: close\r\n\r\n"
            .into(),
        "/new?x=1" => page("Text/HTML; Charset=\"utf-8\"", "hi"),
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone".into(),
    });
    let net = Fetcher::new();
    let got = net
        .get(&base.join("/old#part").expect("reads"))
        .expect("arrives");
    assert_eq!(got.url.path(), "/new");
    assert_eq!(
        (got.mime.as_str(), got.charset.as_deref()),
        ("text/html", Some("utf-8"))
    );
    assert_eq!((got.status, got.bytes.as_slice()), (200, &b"hi"[..]));
    let gone = net
        .get(&base.join("/none").expect("reads"))
        .expect("arrives");
    assert_eq!((gone.status, gone.ok()), (404, false));
    for bad in ["/round", "/disk"] {
        assert!(net.get(&base.join(bad).expect("reads")).is_err(), "{bad}");
    }
    let all: Vec<Url> = ["/new?x=1", "/none", "/old"]
        .map(|p| base.join(p).expect("reads"))
        .into();
    let found: Vec<bool> = net
        .get_all(&all, Rank::Rest)
        .iter()
        .map(Option::is_some)
        .collect();
    assert_eq!(found, [true, false, true]);
}

#[test]
fn a_page_may_only_ask_for_what_it_should() {
    let web = Url::parse("https://example.com/a/b.html").expect("reads");
    let ask = |base: &Url, link| resolve(base, link).map(|u| u.to_string());
    assert_eq!(
        ask(&web, " ../c.css ").as_deref(),
        Some("https://example.com/c.css")
    );
    assert_eq!(
        ask(&web, "//other.org/x").as_deref(),
        Some("https://other.org/x")
    );
    for link in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "http://localhost:8080/",
        "http://127.0.0.1/",
        "http://192.168.1.1/",
        "http://[::1]/",
        "http://[::ffff:10.0.0.1]/",
        "http://printer.local/",
    ] {
        assert_eq!(ask(&web, link), None, "{link}");
    }
    let near = Url::parse("http://localhost:8080/").expect("reads");
    assert!(ask(&near, "http://127.0.0.1/x").is_some());
    assert!(ask(&near, "file:///etc/passwd").is_none());
    let disk = Url::parse("file:///home/n/page.html").expect("reads");
    assert_eq!(ask(&disk, "p.css").as_deref(), Some("file:///home/n/p.css"));
}

#[test]
fn typed_addresses() {
    let read = |text| typed(text).map(|u| u.to_string());
    assert_eq!(
        read("example.com/x").as_deref(),
        Some("https://example.com/x")
    );
    assert_eq!(read("http://a.org").as_deref(), Some("http://a.org/"));
    assert_eq!(
        read("localhost:8000").as_deref(),
        Some("http://localhost:8000/")
    );
    assert_eq!(read(" "), None);
    assert!(read("Cargo.toml").is_some_and(|u| u.starts_with("file://")));
}

#[test]
fn a_file_is_fetched_once_while_it_is_good() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let base = serve(|path| {
        let n = ASKED.fetch_add(1, SeqCst);
        let control = match path {
            "/good" => "max-age=60",
            "/secret" => "no-store, max-age=60",
            _ => "no-cache",
        };
        if path == "/slow" {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        page("text/css", &n.to_string()).replacen(
            "\r\n",
            &format!("\r\nCache-Control: {control}\r\n"),
            1,
        )
    });
    let net = Fetcher::new();
    let at = |path: &str| base.join(path).expect("reads");
    let get = |path: &str| net.get(&at(path)).expect("arrives").bytes;
    let new = |path: &str| get(path) != get(path);
    assert!(!new("/good") && !new("/good#part"));
    assert!(new("/checked") && new("/secret"));
    let old = get("/good");
    net.forget(&at("/good"));
    assert_ne!(get("/good"), old);

    // The files of one page come once even if they are asked for twice,
    // unless their server forbids keeping them at all.
    let files = |path: &str| {
        net.get_all(&[at(path)], Rank::Sheet)[0]
            .clone()
            .expect("arrives")
            .bytes
    };
    assert_eq!(files("/sheet"), files("/sheet"));
    assert_ne!(files("/secret"), files("/secret"));

    // Two who ask at the same moment get the same answer.
    let before = ASKED.load(SeqCst);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| get("/slow"));
        }
    });
    assert_eq!(ASKED.load(SeqCst), before + 1);
}

/// A proxy that writes down whom it is asked for, and answers for them.
#[test]
fn a_private_way_is_the_only_one_taken() {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = format!("http://{}", server.local_addr().expect("an address"));
    let (tx, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut read = BufReader::new(stream.try_clone().expect("a stream"));
            let mut head = || {
                let mut all = String::new();
                while read.read_line(&mut all).is_ok_and(|n| n > 2) {}
                all
            };
            let _ = tx.send(head());
            let _ = (&stream).write_all(b"HTTP/1.1 200 OK\r\n\r\n");
            let _ = tx.send(head());
            let _ = (&stream).write_all(page("text/plain", "hidden").as_bytes());
        }
    });
    let net = Fetcher::new();
    let copy = net.clone();
    let rules = |route| Rules {
        route,
        masked: true,
        ..Rules::default()
    };
    // While the way is closed nothing goes out.
    net.follow(rules(Route::Closed("not yet".into())))
        .expect("rules");
    // No such name exists, so whoever looked it up here would fail.
    let url = Url::parse("http://nobody.invalid/x?utm_source=me").expect("reads");
    assert_eq!(copy.get(&url).err().as_deref(), Some("not yet"));
    assert!(asked.try_recv().is_err());
    net.follow(rules(Route::Through(at))).expect("rules");
    let got = copy.get(&url).expect("arrives");
    assert_eq!(got.bytes, b"hidden");
    let connect = asked.recv().expect("a line");
    assert!(
        connect.starts_with("CONNECT nobody.invalid:80 "),
        "{connect}"
    );
    let request = asked.recv().expect("a line").to_lowercase();
    assert!(request.starts_with("get /x http/1.1"), "{request}");
    assert!(request.contains("sec-gpc: 1"), "{request}");
    assert!(!request.contains("prism") && !connect.to_lowercase().contains("prism"));
}

#[test]
fn barred_files_are_not_asked_for() {
    let net = Fetcher::new();
    let rules = Rules {
        no_trackers: true,
        ..Rules::default()
    };
    net.follow(rules).expect("rules");
    let url = Url::parse("https://www.google-analytics.com/a.js").expect("reads");
    assert!(net.get_for_page(&url).is_none());
    assert_eq!(net.barred(), 1);
}

/// A site one can sign in to. It answers with what it was asked.
fn club() -> Url {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut read = BufReader::new(stream.try_clone().expect("a stream"));
            let mut head = String::new();
            while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
            let head = head.to_lowercase();
            let long = |h: &str| h.strip_prefix("content-length: ")?.trim().parse().ok();
            let mut body = vec![0; head.lines().find_map(long).unwrap_or(0)];
            let _ = read.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).into_owned();
            let answer = if head.starts_with("post /in") && body == "name=jay&word=seed" {
                "HTTP/1.1 302 Found\r\nLocation: /home\r\nSet-Cookie: who=jay; Path=/; HttpOnly\r\n\
                 Set-Cookie: wide=1; Domain=com\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                page("text/plain", &format!("{head}{body}"))
            };
            let _ = (&stream).write_all(answer.as_bytes());
        }
    });
    Url::parse(&format!("http://{at}/")).expect("reads")
}

#[test]
fn a_person_can_sign_in() {
    let (net, club) = (Fetcher::new(), club());
    let to = |path: &str| club.join(path).expect("reads");
    let said = |v: Visit| {
        let got = net.visit(&v).expect("arrives");
        String::from_utf8(got.bytes).expect("text")
    };
    let form = |path: &str, from: &str| Visit {
        url: to(path),
        form: Some(Form {
            kind: "application/x-www-form-urlencoded".into(),
            body: b"name=jay&word=seed".to_vec(),
        }),
        from: Some(Url::parse(from).expect("reads")),
    };
    assert!(!said(to("/home").into()).contains("cookie"));
    // The cookie set on the way is there at the end of it, and the form
    // is not sent along.
    let home = said(form("/in", club.as_str()));
    assert!(home.starts_with("get /home "), "{home}");
    assert!(home.contains("cookie: who=jay\r"), "{home}");
    assert!(said(to("/more").into()).contains("cookie: who=jay\r"));
    // The files of a page never carry it, nor do other sites' forms.
    let part = net.get_for_page(&to("/part")).expect("arrives");
    assert!(!String::from_utf8_lossy(&part.bytes).contains("cookie"));
    let forged = said(form("/pay", "https://evil.example/"));
    assert!(!forged.contains("cookie"), "{forged}");
    assert!(
        forged.contains("origin: https://evil.example\r"),
        "{forged}"
    );
    assert!(said(form("/pay", club.as_str())).contains("cookie: who=jay"));
    net.sign_out();
    assert!(!said(to("/home").into()).contains("cookie"));
}

#[test]
fn a_page_is_read_while_it_comes() {
    use std::io::{BufRead, BufReader, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let read = |stream: &std::net::TcpStream| {
            let mut lines = BufReader::new(stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            let _ = lines.find(|l| l.is_empty());
            first
        };
        let (mut page, _) = server.accept().expect("a caller");
        read(&page);
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n";
        let start = "<!doctype html><link rel=stylesheet href='/a.css?x=1&amp;y'><p>";
        page.write_all((head.to_owned() + start).as_bytes())
            .expect("sends");
        // The rest is sent once the sheet was asked for.
        let (mut sheet, _) = server.accept().expect("another");
        tell.send(read(&sheet)).expect("a listener");
        let css = "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nContent-Length: 0\r\n\r\n";
        sheet.write_all(css.as_bytes()).expect("sends");
        page.write_all(b"the end").expect("sends");
    });
    let url = Url::parse(&format!("http://{at}/")).expect("reads");
    let visit = Visit {
        url,
        form: None,
        from: None,
    };
    let page = Fetcher::new().visit(&visit).expect("arrives");
    assert!(page.bytes.ends_with(b"the end"));
    let asked = told.recv().expect("a line");
    assert!(asked.starts_with("GET /a.css?x=1&y "), "{asked}");
}

#[test]
fn an_address_can_hold_the_file_itself() {
    let get = |url: &str| Fetcher::new().get_for_page(&Url::parse(url).expect("reads"));
    let font = get("data:font/woff2;base64,AAEC/w==").expect("is there");
    assert_eq!(
        (&*font.mime, &font.bytes[..]),
        ("font/woff2", &[0, 1, 2, 255][..])
    );
    let sheet = get("data:text/css;charset=utf-8,p%7Bcolor:red%7D").expect("is there");
    assert_eq!(
        (&*sheet.mime, &sheet.bytes[..]),
        ("text/css", &b"p{color:red}"[..])
    );
}

#[test]
fn servers_hear_the_name_of_the_site_that_asks_and_no_more() {
    // Each file says who it was asked for by.
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut read = BufReader::new(stream.try_clone().expect("a stream"));
            let mut head = String::new();
            while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
            let quiet = match head.starts_with("GET /quiet") {
                true => "Referrer-Policy: no-referrer\r\n",
                false => "",
            };
            let lower = head.to_lowercase();
            let by = (lower.lines()).find_map(|l| l.strip_prefix("referer: "));
            let answer = page("text/plain", by.unwrap_or("nobody").trim());
            let answer = answer.replacen("\r\n", &format!("\r\n{quiet}"), 1);
            let _ = (&stream).write_all(answer.as_bytes());
        }
    });
    let base = Url::parse(&format!("http://{at}/")).expect("reads");
    let net = Fetcher::new();
    let get = |net: &Fetcher, path: &str| {
        let file = net.get_for_page(&base.join(path).expect("reads"));
        String::from_utf8(file.expect("comes").bytes).expect("text")
    };
    let open = net
        .get(&base.join("secret?key=1").expect("reads"))
        .expect("comes");
    assert_eq!(open.bytes, b"nobody");
    assert_eq!(get(&net.for_page(&open), "a"), base.as_str());
    assert_eq!(get(&net.for_page(&open).unnamed(), "b"), "nobody");
    let quiet = net.get(&base.join("quiet").expect("reads")).expect("comes");
    assert_eq!(get(&net.for_page(&quiet), "c"), "nobody");
}

/// A site whose server counts what it is asked, and says of its files that
/// they did not change.
fn careful() -> (Url, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    let asked = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
    let notes = asked.clone();
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut read = BufReader::new(stream.try_clone().expect("a stream"));
            let mut head = String::new();
            while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
            let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
            let knows = head.to_lowercase().contains("if-none-match: \"one\"");
            let more = match path.as_str() {
                "/mine" => "Set-Cookie: a=1\r\nETag: \"one\"\r\n",
                "/never" => "Cache-Control: no-store\r\nETag: \"one\"\r\n",
                "/long" => "Cache-Control: max-age=600\r\n",
                _ => "Cache-Control: no-cache\r\nETag: \"one\"\r\n",
            };
            let same = knows && !matches!(path.as_str(), "/mine" | "/never");
            let answer = match same {
                true => format!("HTTP/1.1 304 Same\r\n{more}Connection: close\r\n\r\n"),
                false => page("text/css", "p{}").replacen("\r\n", &format!("\r\n{more}"), 1),
            };
            notes.lock().expect("notes").push(format!("{path} {same}"));
            let _ = (&stream).write_all(answer.as_bytes());
        }
    });
    (Url::parse(&format!("http://{at}/")).expect("reads"), asked)
}

#[test]
fn what_did_not_change_is_not_sent_again() {
    let (base, asked) = careful();
    let folder = std::env::temp_dir().join(format!("prism-kept-{}", std::process::id()));
    let paths = ["file", "long", "mine", "never"];
    let round = |hidden: bool| {
        let net = Fetcher::new();
        let rules = prism_net::Rules {
            masked: hidden,
            ..Default::default()
        };
        net.follow(rules).expect("goes");
        net.use_folder(folder.clone());
        for path in paths {
            let url = base.join(path).expect("reads");
            assert_eq!(
                net.visit(&url.into()).expect("comes").bytes,
                b"p{}",
                "{path}"
            );
        }
        // The disk is written by a thread of its own.
        std::thread::sleep(std::time::Duration::from_millis(300));
        (net, std::mem::take(&mut *asked.lock().expect("notes")))
    };
    let all_new = ["/file false", "/long false", "/mine false", "/never false"];
    // Nobody who hides leaves anything.
    assert_eq!(round(true).1, all_new);
    assert_eq!(round(false).1, all_new);
    // As if PRISM was closed, and opened again a minute later.
    for file in std::fs::read_dir(&folder).expect("a folder").flatten() {
        let all = String::from_utf8(std::fs::read(file.path()).expect("reads")).expect("text");
        let mut lines: Vec<String> = all.split('\n').map(str::to_owned).collect();
        let came: u64 = lines[7].parse().expect("a time");
        lines[7] = (came - 60).to_string();
        std::fs::write(file.path(), lines.join("\n")).expect("writes");
    }
    let (net, second) = round(false);
    assert_eq!(second, ["/file true", "/mine false", "/never false"]);
    // Nor does he show that he was here.
    assert_eq!(round(true).1, all_new);
    net.sign_out();
    assert_eq!(std::fs::read_dir(&folder).expect("a folder").count(), 0);
    assert_eq!(round(false).1, all_new);
    std::fs::remove_dir_all(&folder).expect("it can go");
}
