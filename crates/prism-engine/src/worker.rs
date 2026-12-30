// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Workers: scripts beside the page's, each on a thread and with a Glow
//! engine of its own. They have the network and canvases as the page has,
//! but no page, and share nothing with it: what they say to each other goes
//! as bytes.

use crate::canvas::Canvases;
use crate::web::{self, News, Post, Web};
use prism_js::{Answer, Ask, Engine as Js, Host, Layout as Question, NodeId, Options, Rect};
use prism_layout::Shaper;
use prism_net::{Fetcher, Url};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// As much as the first thread of a program has: Glow counts on it.
const STACK: usize = 16 << 20;

/// What a worker is to do.
pub(crate) struct Job {
    /// Its number, for the page.
    pub id: u32,
    pub url: String,
    pub module: bool,
    pub name: String,
    pub source: String,
    /// The page it is of.
    pub site: Url,
    /// Where its links start from: its own address, or if that is no place,
    /// where those of the page do.
    pub base: Option<Url>,
    pub from: Url,
    pub net: Fetcher,
    /// Shapes the text it draws.
    pub shaper: Arc<dyn Shaper>,
    /// Where to tell the page something.
    pub post: Post,
}

/// Starts one. `None` if the computer has no thread for it.
pub(crate) fn start(job: Job) -> Option<Post> {
    let (tell, told) = std::sync::mpsc::channel();
    let run = move || {
        let (id, post) = (job.id, job.post.clone());
        let web = Web::new(job.net.clone(), None, job.shaper.clone());
        if tell.send(web.post()).is_ok() {
            work(job, web);
        }
        let text = "over".into();
        let body = Vec::new();
        post.send(News::Heard {
            what: "worker",
            id,
            text,
            body,
        });
    };
    let thread = std::thread::Builder::new().name("worker".into());
    thread.stack_size(STACK).spawn(run).ok()?;
    told.recv().ok()
}

/// What a worker's engine and its loop both use.
struct Crewman {
    job: Job,
    web: Web,
    canvases: Canvases,
    /// It closed itself.
    over: bool,
}

fn work(job: Job, web: Web) {
    let (source, module) = (job.source.clone(), job.module);
    let canvases = Canvases::new(job.shaper.for_page().unwrap_or(job.shaper.clone()));
    let me = Rc::new(RefCell::new(Crewman {
        job,
        web,
        canvases,
        over: false,
    }));
    let opts = Options {
        fuel: 1 << 32,
        memory_limit: 256 << 20,
        lazy: true,
        ..Options::default()
    };
    let start = Instant::now();
    let now = || start.elapsed().as_secs_f64() * 1000.0;
    let mut js = Js::new(Box::new(Hand(me.clone())), opts);
    js.open_worker(&source, module);
    loop {
        for e in js.run_timers(now()) {
            me.borrow_mut().print(e.to_string());
        }
        me.borrow_mut().show();
        if me.borrow().over {
            return;
        }
        // Rests until a timer is due or something comes; then takes what is
        // there, but not so long that timers are late.
        let due = js.next_timer().map(|at| (at - now()).max(0.0));
        let mut wait = Duration::from_secs_f64(due.unwrap_or(60_000.0).min(60_000.0) / 1000.0);
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_millis(8) || !wait.is_zero() {
            let news = me.borrow_mut().web.news(Some(wait));
            wait = Duration::ZERO;
            match news {
                None => break,
                Some(News::Over) => return,
                Some(News::Answer((id, about, body))) => js.arrived(id, &about, body),
                Some(News::Heard {
                    what,
                    id,
                    text,
                    body,
                }) => js.heard(what, id, &text, body),
                Some(News::Frame(node, picture)) => {
                    me.borrow_mut().canvases.put_picture(node, &picture)
                }
                Some(News::Print(line)) => me.borrow_mut().print(line),
            }
        }
    }
}

impl Crewman {
    fn print(&mut self, line: String) {
        self.job.post.send(News::Print(line));
    }

    /// Sends the page what was drawn for it.
    fn show(&mut self) {
        for node in std::mem::take(&mut self.canvases.drawn) {
            if let Some(picture) = self.canvases.picture(node) {
                self.job.post.send(News::Frame(node, picture));
            }
        }
    }

    fn base(&self) -> &Url {
        self.job.base.as_ref().unwrap_or(&self.job.from)
    }

    fn work(&mut self, what: &str, text: &str, body: Vec<u8>) -> Option<(String, Vec<u8>)> {
        let id = self.job.id;
        let tell = |text: String, body| {
            let what = "worker";
            self.job.post.send(News::Heard {
                what,
                id,
                text,
                body,
            });
            Some(Default::default())
        };
        match what {
            "reply" => return tell(format!("message {text}"), body),
            "error" => return tell("error".into(), body),
            "close" => {
                self.over = true;
                return None;
            }
            _ => {}
        }
        if web::WORK.contains(&what) {
            let base = self.job.base.as_ref().unwrap_or(&self.job.from);
            let from = web::From {
                url: &self.job.site,
                base,
            };
            return self.web.work(&from, what, text, body);
        }
        self.canvases.work(what, text, &body)
    }
}

/// The host of a worker's engine.
struct Hand(Rc<RefCell<Crewman>>);

impl Host for Hand {
    fn print(&mut self, line: &str) {
        self.0.borrow_mut().print(line.into());
    }

    /// Work that takes long is what a worker is for.
    fn may_go_on(&mut self, _ran: Duration) -> bool {
        !self.0.borrow().web.is_over()
    }

    fn refract(&mut self, _node: NodeId, _q: Question) -> Rect {
        Rect::default()
    }

    fn page(&mut self, ask: Ask) -> Answer {
        let Ask::More { what, text, .. } = ask else {
            return Answer::Nothing;
        };
        let mut me = self.0.borrow_mut();
        let answer = match what {
            "color" | "font" | "measure" => me.canvases.say(what, text),
            "workername" => Some(me.job.name.clone()),
            _ => {
                let known =
                    crate::more::known(Some(&me.job.net), &me.job.url, Some(me.base()), what, text);
                known.flatten()
            }
        };
        answer.map_or(Answer::Nothing, Answer::Text)
    }

    fn send(&mut self, about: &str, body: Vec<u8>) {
        let mut me = self.0.borrow_mut();
        let base = me.base().clone();
        me.web.send(&base, about, body);
    }

    fn send_now(&mut self, about: &str, body: Vec<u8>) -> (String, Vec<u8>) {
        let me = self.0.borrow();
        me.web.send_now(me.base(), about, body)
    }

    fn work(&mut self, what: &str, text: &str, body: Vec<u8>) -> Option<(String, Vec<u8>)> {
        self.0.borrow_mut().work(what, text, body)
    }

    fn draw(&mut self, id: u32, ops: &[f64], texts: &[String]) {
        self.0.borrow_mut().canvases.draw(id, ops, texts, None);
    }

    #[cfg(feature = "webgl")]
    fn gl(&mut self, id: u32, op: u32, n: &[f64], text: &str, data: &[u8]) -> prism_js::Given {
        let mut me = self.0.borrow_mut();
        me.canvases.gl(id, op, n, text, data, None)
    }
}
