// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a page's scripts ask of the browser besides the page itself: where
//! they are, how large the window is, what was kept from last time. They
//! ask by name (`Ask::More`), and what is not known gets no answer.

#[cfg(feature = "js")]
use crate::Doc;
use prism_dom::NodeId;
#[cfg(feature = "js")]
use prism_dom::{Dom, Namespace, NodeKind};
#[cfg(feature = "js")]
use prism_js::Answer;

/// Something a script wants that is for the browser around the engine to
/// do: see [`crate::Engine::take_wants`].
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// Open this address, as if a link to it was clicked.
    Go(String),
    /// Open it in place of this page, so "back" does not lead here.
    Replace(String),
    Reload,
    /// Open it in a tab of its own.
    Open(String),
    /// So many pages back, or on if it is more than 0.
    Back(i32),
    /// Show the page from this far down.
    Scroll(f32),
    /// Tell the person something.
    Say(String),
    /// Put this in the clipboard.
    Copy(String),
    /// Keys go to this box now, or to none.
    Focus(Option<u32>),
    /// The page has another address now, though it is the same page. If
    /// `true`, "back" leads to the one before.
    Moved(bool),
}

#[cfg(all(feature = "js", feature = "net"))]
/// The most a page may keep between visits.
const MOST_KEPT: usize = 6 << 20;

/// What the engine keeps for the answers, besides the page.
#[derive(Default)]
pub(crate) struct Around {
    pub wants: Vec<Want>,
    /// How far down the page is shown from.
    pub scroll: f32,
    /// How many of the screen's pixels are in one of CSS.
    pub ratio: f32,
    /// The scripts wait to hear when the page was laid out again.
    pub looks: bool,
    /// Scripts that came as HTML from a script, which do not run.
    pub still: std::collections::HashSet<NodeId>,
    /// Forms a script sends, with what sends them.
    pub sending: Vec<(NodeId, Option<NodeId>)>,
    /// Pictures wanted that are not on the page.
    pub loose: Vec<String>,
    /// What `sessionStorage` of each site holds. It stays from page to page.
    pub session: std::collections::HashMap<String, String>,
    /// The page that led here.
    #[cfg(feature = "net")]
    pub from: Option<prism_net::Url>,
}

impl Around {
    /// For the next page of the same tab.
    pub fn next(&mut self) {
        let session = std::mem::take(&mut self.session);
        let ratio = self.ratio;
        *self = Around {
            session,
            ratio,
            ..Around::default()
        };
    }
}

#[cfg(all(feature = "js", feature = "net"))]
fn hex(bytes: &[u8]) -> String {
    let digit = |d: u8| char::from_digit(d.into(), 16).expect("below 16");
    bytes
        .iter()
        .flat_map(|b| [digit(b >> 4), digit(b & 15)])
        .collect()
}

#[cfg(feature = "js")]
fn unhex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    Some(
        digits?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[a, b]| a << 4 | b)
            .collect(),
    )
}

#[cfg(feature = "js")]
/// Marks the scripts in `from` as ones that do not run.
pub(crate) fn keep_still(doc: &mut Doc, from: NodeId) {
    let is_script = |&n: &NodeId| doc.dom.name(n) == "script";
    let scripts: Vec<NodeId> = doc.dom.descendants(from).filter(is_script).collect();
    doc.around.still.extend(scripts);
}

#[cfg(feature = "js")]
pub(crate) fn more(doc: &mut Doc, what: &str, n: u32, text: &str) -> Option<Answer> {
    let node = doc.dom.node_at(n)?;
    let is = |n: NodeId| Answer::Node(n.index() as u32);
    let yes = |b: bool| b.then(|| Answer::Text("1".into()));
    let element = |dom: &Dom, n: NodeId| dom.kind(n) == NodeKind::Element;
    let dom = &mut doc.dom;
    let around = &mut doc.around;
    let mut want = |w: Want| {
        around.wants.push(w);
        None
    };
    match what {
        "class" => {
            let name = dom.name(node);
            Some(Answer::Text(match (dom.kind(node), dom.namespace(node)) {
                (NodeKind::Element, Namespace::Html) => name.into(),
                (NodeKind::Element, Namespace::Svg) => format!("svg:{name}"),
                (NodeKind::Element, _) => "#math".into(),
                (NodeKind::Text, _) => "#text".into(),
                (NodeKind::Comment, _) => "#comment".into(),
                (NodeKind::Document, _) => "#document".into(),
                (NodeKind::Doctype, _) => "#doctype".into(),
                (NodeKind::Fragment, _) => "#document-fragment".into(),
                (NodeKind::ProcessingInstruction, _) => "#pi".into(),
            }))
        }
        "loads" => {
            let loads = |&n: &NodeId| matches!(dom.name(n), "script" | "link") && element(dom, n);
            let any = loads(&node) || dom.descendants(node).any(|n| loads(&n));
            any.then_some(Answer::Number(1))
        }
        "customs" => {
            let custom = |&n: &NodeId| {
                element(dom, n) && (dom.name(n).contains('-') || dom.attr(n, "is").is_some())
            };
            let list = dom.descendants(node).filter(custom);
            let list: Vec<u32> = list.map(|n| n.index() as u32).collect();
            (!list.is_empty()).then_some(Answer::Nodes(list))
        }
        "inert" => yes(around.still.contains(&node)),
        "wake" => {
            let inside: Vec<NodeId> = dom.descendants(node).collect();
            inside.iter().for_each(|n| {
                around.still.remove(n);
            });
            None
        }
        "attrnames" => {
            let names: Vec<&str> = dom.attrs(node).map(|a| a.0).collect();
            Some(Answer::Text(names.join("\n")))
        }
        "space" => Some(Answer::Text(
            match dom.namespace(node) {
                Namespace::Html => "html",
                Namespace::Svg => "svg",
                _ => "math",
            }
            .into(),
        )),
        "make" => {
            let (space, tag) = text.split_once(' ')?;
            Some(is(match (space, tag) {
                ("html", "template") => dom.create_template(Namespace::Html),
                ("html", tag) => dom.create_element(tag),
                ("svg", tag) => dom.create_element_ns(tag, Namespace::Svg),
                (_, tag) => dom.create_element_ns(tag, Namespace::MathMl),
            }))
        }
        "shadow" => Some(is(dom.create_fragment())),
        "content" => {
            let there = dom.template_content(node);
            Some(is(there.unwrap_or_else(|| dom.create_fragment())))
        }
        "html" => Some(Answer::Text(dom.inner_html(node))),
        "read" | "parse" => {
            let made = match what {
                "read" => dom.fragment_from_html(text, node),
                _ => dom.page_from_html(text),
            };
            keep_still(doc, made);
            Some(is(made))
        }
        "source" => prism_paint::image_source(dom, node, doc.viewport).map(Answer::Text),
        "picture" => {
            // Nothing until it came, and no size if it is broken.
            doc.pictures.knows(text).then(|| {
                let [w, h] = doc.pictures.size(text).unwrap_or_default();
                Answer::Text(format!("{w} {h}"))
            })
        }
        "wantpicture" => {
            let name = prism_paint::image_source(dom, node, doc.viewport)?;
            if !doc.pictures.knows(&name) {
                around.loose.push(name);
            }
            None
        }
        "css" => {
            let loaded = dom.loaded(node).map(str::to_owned);
            Some(Answer::Text(loaded.unwrap_or_else(|| {
                match dom.name(node) == "style" {
                    true => dom.text_content(node),
                    false => String::new(),
                }
            })))
        }
        "rules" => {
            dom.set_loaded(node, text);
            None
        }
        "size" => {
            let [w, h] = doc.viewport;
            Some(Answer::Text(format!("{w} {h}")))
        }
        "ratio" => Some(Answer::Text(around.ratio.max(1.0).to_string())),
        "looks" => {
            around.looks = text == "1";
            None
        }
        "scrolled" => Some(Answer::Text(around.scroll.to_string())),
        "scroll" => {
            let y = text.parse::<f32>().ok().filter(|y| y.is_finite())?;
            let height = doc.page.as_ref().map_or(f32::MAX, |p| p.height());
            let y = y.clamp(0.0, (height - doc.viewport[1]).max(0.0));
            if y != around.scroll {
                around.scroll = y;
                around.wants.push(Want::Scroll(y));
            }
            None
        }
        "focus" => {
            around.wants.push(Want::Focus(Some(n)));
            doc.focus = Some(node);
            doc.set_states();
            None
        }
        "blur" => {
            around.wants.push(Want::Focus(None));
            doc.focus = None;
            doc.set_states();
            None
        }
        "submit" => {
            let by = text.parse().ok().filter(|&n| n != 0);
            let by = by.and_then(|n| dom.node_at(n));
            around.sending.push((node, by));
            None
        }
        "media" => yes(prism_css::media_query_holds(text, doc.viewport)),
        "supports" => yes(prism_css::supports_holds(text)),
        "quirks" => yes(dom.quirks()),
        "shown" => {
            doc.lay_out();
            yes(doc.page.as_ref()?.out_of(node).is_some())
        }
        "at" => {
            let (x, y) = text.split_once(' ')?;
            let (x, y) = (x.parse().ok()?, y.parse::<f32>().ok()?);
            let scroll = doc.around.scroll;
            doc.lay_out();
            let hit = prism_paint::node_at(doc.page.as_ref()?, x, y + scroll, scroll)?;
            std::iter::successors(Some(hit), |&n| doc.dom.parent(n))
                .find(|&n| element(&doc.dom, n))
                .map(is)
        }
        "color" | "font" | "measure" => doc.canvases.say(what, text).map(Answer::Text),
        "reload" => want(Want::Reload),
        "back" => want(Want::Back(text.parse().ok()?)),
        "alert" => want(Want::Say(text.into())),
        "copy" => want(Want::Copy(text.into())),
        #[cfg(feature = "net")]
        _ => web(doc, what, node, text).map(Answer::Text),
        #[cfg(not(feature = "net"))]
        _ => None,
    }
}

/// An address as `lib/page/net.js` takes it: all its parts, on a line each.
#[cfg(all(feature = "js", feature = "net"))]
fn parts(url: &prism_net::Url) -> String {
    let port = url.port().map(|p| p.to_string()).unwrap_or_default();
    let name = url.host_str().unwrap_or("");
    let host = match port.is_empty() {
        true => name.to_owned(),
        false => format!("{name}:{port}"),
    };
    let after = |mark: char, part: Option<&str>| match part {
        Some(p) if !p.is_empty() => format!("{mark}{p}"),
        _ => String::new(),
    };
    [
        url.as_str(),
        &format!("{}:", url.scheme()),
        url.username(),
        url.password().unwrap_or(""),
        &host,
        name,
        &port,
        url.path(),
        &after('?', url.query()),
        &after('#', url.fragment()),
        &url.origin().ascii_serialization(),
    ]
    .join("\n")
}

/// Sets one part of an address, if the part can be that.
#[cfg(all(feature = "js", feature = "net"))]
fn set_part(url: &mut prism_net::Url, part: &str, value: &str) -> Option<()> {
    let some = |mark: char| Some(value.trim_start_matches(mark)).filter(|v| !v.is_empty());
    match part {
        "protocol" => url.set_scheme(value.trim_end_matches(':')).ok()?,
        "username" => url.set_username(value).ok()?,
        "password" => url.set_password(some('\0')).ok()?,
        "host" => {
            let (name, port) = value.split_once(':').unwrap_or((value, ""));
            url.set_host(Some(name)).ok()?;
            if let Ok(port) = port.parse() {
                url.set_port(Some(port)).ok()?;
            }
        }
        "hostname" => url.set_host(Some(value)).ok()?,
        "port" => url.set_port(value.parse().ok()).ok()?,
        "pathname" => url.set_path(value),
        "search" => url.set_query(some('?')),
        "hash" => url.set_fragment(some('#')),
        _ => return None,
    }
    Some(())
}

/// The questions about the web whose answers are alike in a page and in a
/// worker. The outer `None` is for one that is not among them.
#[cfg(all(feature = "js", feature = "net"))]
pub(crate) fn known(
    net: Option<&prism_net::Fetcher>,
    here: &str,
    base: Option<&prism_net::Url>,
    what: &str,
    text: &str,
) -> Option<Option<String>> {
    use prism_net::Url;
    Some(match what {
        "url" => text.split_once('\n').and_then(|(base, link)| {
            let url = match base {
                "" => Url::parse(link.trim()),
                base => Url::parse(base).and_then(|b| b.join(link.trim())),
            };
            Some(parts(&url.ok()?))
        }),
        "urlset" => {
            let changed = || {
                let mut lines = text.splitn(3, '\n');
                let mut url = Url::parse(lines.next()?).ok()?;
                set_part(&mut url, lines.next()?, lines.next()?)?;
                Some(parts(&url))
            };
            changed()
        }
        "address" => Some(here.into()),
        "base" => Some(base.map_or("about:blank", |u| u.as_str()).into()),
        "agent" => net.map(|n| n.agent_name().to_owned()),
        "random" => text.parse::<usize>().ok().map(|n| {
            let mut bytes = vec![0; n.min(1 << 16)];
            prism_net::random(&mut bytes);
            hex(&bytes)
        }),
        "digest" => text
            .split_once('\n')
            .and_then(|(name, data)| prism_net::digest(name, &unhex(data)?).map(|d| hex(&d))),
        "pack" | "unpack" => text.split_once('\n').and_then(|(how, data)| {
            prism_net::squeeze(how, what == "pack", &unhex(data)?).map(|d| hex(&d))
        }),
        _ => return None,
    })
}

/// The questions that have to do with the web.
#[cfg(all(feature = "js", feature = "net"))]
fn web(doc: &mut Doc, what: &str, node: NodeId, text: &str) -> Option<String> {
    use prism_net::Url;
    let net = doc.web.as_ref().map(|w| &w.net);
    let here = doc.url.as_ref();
    let address = here.map_or("about:blank", |u| u.as_str());
    if let Some(known) = known(net, address, doc.base.as_ref(), what, text) {
        return known;
    }
    let site = here.map(|u| u.origin().ascii_serialization());
    let wants = &mut doc.around.wants;
    match what {
        // Another site does not learn what was read before it.
        "referrer" => {
            let from = doc.around.from.as_ref()?;
            return (from.origin() == here?.origin()).then(|| from.to_string());
        }
        "cookie" => return Some(net?.cookies(here?)),
        "setcookie" => net?.set_cookie(text, here?),
        "storage" => {
            let site = site?;
            return match text {
                "local" => net?.kept(&site),
                _ => doc.around.session.get(&site).cloned(),
            };
        }
        "keep" => {
            let (which, all) = text.split_once('\n')?;
            let site = site.filter(|_| all.len() <= MOST_KEPT)?;
            match which {
                "local" => net?.keep_for(&site, all),
                _ => {
                    doc.around.session.insert(site, all.into());
                }
            }
        }
        "sheet" => {
            let (from, css) = text.split_once('\n')?;
            let from = Url::parse(from).ok()?;
            let whole = crate::load::sheet(&doc.web.as_ref()?.net, &from, css);
            doc.dom.set_loaded(node, &whole);
        }
        // A page may lead anywhere a link on it may.
        "go" | "replace" | "open" => {
            let to = prism_net::resolve(here?, text)?.into();
            wants.push(match what {
                "go" => Want::Go(to),
                "replace" => Want::Replace(to),
                _ => Want::Open(to),
            });
        }
        "push" | "rename" => {
            // Only the script's own site can be written there.
            let to = Url::parse(text).ok()?;
            if to.origin() != here?.origin() {
                return None;
            }
            if doc.base == doc.url {
                doc.base = Some(to.clone());
            }
            doc.url = Some(to);
            wants.push(Want::Moved(what == "push"));
        }
        "part" => {
            let name = percent_encoding::percent_decode_str(text).decode_utf8_lossy();
            let y = match doc.dom.element_by_id(&name) {
                Some(n) => {
                    doc.lay_out();
                    doc.page.as_ref()?.rect(n)?[1]
                }
                None if name.is_empty() || name == "top" => 0.0,
                None => return None,
            };
            doc.around.scroll = y;
            doc.around.wants.push(Want::Scroll(y));
        }
        _ => {}
    }
    None
}
