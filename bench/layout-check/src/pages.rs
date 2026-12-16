// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Makes random pages of boxes: blocks, flex boxes, grids, tables and
//! positioned boxes, nested up to three deep, with random sizes,
//! margins, padding, borders and alignment.
//!
//! The pages hold no text, so the two browsers' fonts can't make them
//! differ: every box is sized by its style or by the boxes inside it.
//! Every box has an `id`, so both browsers can list them in page order.

/// A small, fast random number maker (xorshift). The same seed always
/// gives the same numbers, so every run checks the same pages.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number from 0 up to, but not including, `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len() as u64) as usize]
    }

    fn px(&mut self, most: u64) -> String {
        format!("{}px", self.below(most + 1))
    }
}

/// What kind of box holds the one being made, which decides the
/// properties worth giving it.
#[derive(Clone, Copy, PartialEq)]
enum Parent {
    Block,
    Flex,
    Grid,
}

/// The kinds of page the checker makes, named by their outermost box.
pub const KINDS: [&str; 5] = ["block", "flex", "grid", "table", "position"];

/// Makes one page. Its outermost box is of kind `KINDS[kind]`.
pub fn page(rng: &mut Rng, kind: usize) -> String {
    let mut g = Gen {
        rng,
        html: String::from(
            "<!DOCTYPE html><html><head><style>body{font-size:0;line-height:0}</style>\
             </head><body>",
        ),
        ids: 0,
    };
    match KINDS[kind] {
        "table" => g.table(1),
        "position" => {
            g.open(
                "div",
                vec!["position:relative".into(), "width:600px".into()],
            );
            for _ in 0..1 + g.rng.below(4) {
                g.boxed(1, Parent::Block, Some("absolute"));
            }
            g.html.push_str("</div>");
        }
        root => {
            let decls = g.container(root);
            g.open("div", decls);
            g.children(1, root);
            g.html.push_str("</div>");
        }
    }
    g.html.push_str("</body></html>");
    g.html
}

struct Gen<'a> {
    rng: &'a mut Rng,
    html: String,
    ids: u32,
}

impl Gen<'_> {
    /// Writes a start tag with the next `id` and the given declarations.
    fn open(&mut self, tag: &str, decls: Vec<String>) {
        self.ids += 1;
        self.html.push_str(&format!("<{tag} id=b{}", self.ids));
        if !decls.is_empty() {
            self.html
                .push_str(&format!(" style=\"{}\"", decls.join(";")));
        }
        self.html.push('>');
    }

    /// One box inside a parent of kind `parent`: a leaf, or (above the
    /// third level) a container with boxes of its own.
    fn boxed(&mut self, depth: u32, parent: Parent, position: Option<&str>) {
        let r = self.rng.below(100);
        let kind = if depth >= 3 || r < 45 {
            "leaf"
        } else if r < 60 {
            "block"
        } else if r < 75 {
            "flex"
        } else if r < 88 {
            "grid"
        } else if r < 94 {
            "table"
        } else {
            "inline-block"
        };
        if kind == "table" {
            return self.table(depth);
        }
        let mut decls = if kind == "leaf" {
            self.leaf()
        } else {
            self.container(kind)
        };
        self.sizes(&mut decls, kind == "leaf");
        self.as_item(&mut decls, parent);
        self.positioned(&mut decls, parent, position);
        self.open("div", decls);
        if kind != "leaf" {
            self.children(depth + 1, kind);
        }
        self.html.push_str("</div>");
    }

    /// The boxes inside a container of kind `kind`.
    fn children(&mut self, depth: u32, kind: &str) {
        let parent = match kind {
            "flex" => Parent::Flex,
            "grid" => Parent::Grid,
            _ => Parent::Block,
        };
        for _ in 0..1 + self.rng.below(4) {
            self.boxed(depth, parent, None);
        }
    }

    /// A box with no children, sized by its style alone.
    fn leaf(&mut self) -> Vec<String> {
        let mut decls = Vec::new();
        if self.rng.chance(80) {
            decls.push(format!("width:{}", self.rng.px(200)));
        }
        if self.rng.chance(80) {
            decls.push(format!("height:{}", self.rng.px(120)));
        }
        decls
    }

    /// The display and the container properties of a block, flex box or
    /// grid.
    fn container(&mut self, kind: &str) -> Vec<String> {
        let mut d = vec![format!("display:{kind}")];
        let rng = &mut *self.rng;
        match kind {
            "flex" => {
                let dirs = ["row", "column", "row-reverse", "column-reverse"];
                d.push(format!("flex-direction:{}", rng.pick(&dirs)));
                if rng.chance(40) {
                    d.push(format!("flex-wrap:{}", rng.pick(&["wrap", "wrap-reverse"])));
                }
            }
            "grid" => {
                let n = 1 + rng.below(4);
                d.push(format!("grid-template-columns:{}", tracks(rng, n)));
                if rng.chance(50) {
                    let n = 1 + rng.below(3);
                    d.push(format!("grid-template-rows:{}", tracks(rng, n)));
                }
                if rng.chance(30) {
                    let flows = ["row", "column", "row dense", "column dense"];
                    d.push(format!("grid-auto-flow:{}", rng.pick(&flows)));
                }
                if rng.chance(30) {
                    let n = 1 + rng.below(2);
                    d.push(format!("grid-auto-rows:{}", tracks(rng, n)));
                }
                if rng.chance(20) {
                    d.push(format!("grid-auto-columns:{}", tracks(rng, 1)));
                }
                if rng.chance(30) {
                    let items = ["start", "end", "center", "stretch", "normal"];
                    d.push(format!("justify-items:{}", rng.pick(&items)));
                }
            }
            _ => return d,
        }
        if rng.chance(40) {
            let content = [
                "start",
                "end",
                "center",
                "flex-start",
                "flex-end",
                "space-between",
                "space-around",
                "space-evenly",
                "normal",
            ];
            d.push(format!("justify-content:{}", rng.pick(&content)));
        }
        if rng.chance(40) {
            let items = [
                "start",
                "end",
                "center",
                "flex-start",
                "flex-end",
                "stretch",
                "normal",
            ];
            d.push(format!("align-items:{}", rng.pick(&items)));
        }
        if rng.chance(30) {
            let content = [
                "start",
                "end",
                "center",
                "flex-start",
                "flex-end",
                "space-between",
                "space-around",
                "space-evenly",
                "stretch",
                "normal",
            ];
            d.push(format!("align-content:{}", rng.pick(&content)));
        }
        if rng.chance(30) {
            d.push(format!("gap:{} {}", rng.px(20), rng.px(20)));
        }
        d
    }

    /// Width, height, their limits, margins, padding, borders and the box
    /// model, each only some of the time.
    fn sizes(&mut self, d: &mut Vec<String>, leaf: bool) {
        let rng = &mut *self.rng;
        let length = |rng: &mut Rng, most: u64| match rng.below(10) {
            0..=5 => rng.px(most),
            6 | 7 => format!("{}%", 10 * (1 + rng.below(10))),
            _ => rng
                .pick(&["auto", "min-content", "max-content", "fit-content"])
                .into(),
        };
        if !leaf && rng.chance(35) {
            d.push(format!("width:{}", length(rng, 400)));
        }
        if !leaf && rng.chance(25) {
            d.push(format!("height:{}", length(rng, 250)));
        }
        for (name, most) in [("min-width", 150), ("max-width", 300), ("min-height", 100)] {
            if rng.chance(8) {
                d.push(format!("{name}:{}", rng.px(most)));
            }
        }
        if rng.chance(8) {
            d.push(format!("max-height:{}", rng.px(200)));
        }
        if rng.chance(40) {
            let mut sides = Vec::new();
            for _ in 0..4 {
                sides.push(match rng.below(8) {
                    0 => "auto".into(),
                    1 => format!("-{}", rng.px(10)),
                    _ => rng.px(25),
                });
            }
            d.push(format!("margin:{}", sides.join(" ")));
        }
        if rng.chance(35) {
            let sides: Vec<String> = (0..4).map(|_| rng.px(15)).collect();
            d.push(format!("padding:{}", sides.join(" ")));
        }
        if rng.chance(30) {
            let sides: Vec<String> = (0..4).map(|_| rng.px(8)).collect();
            d.push(format!(
                "border-style:solid;border-width:{}",
                sides.join(" ")
            ));
        }
        if rng.chance(25) {
            d.push("box-sizing:border-box".into());
        }
        if rng.chance(5) {
            d.push(format!(
                "aspect-ratio:{} / {}",
                1 + rng.below(4),
                1 + rng.below(4)
            ));
        }
    }

    /// The properties a flex item or grid item takes from its place.
    fn as_item(&mut self, d: &mut Vec<String>, parent: Parent) {
        let rng = &mut *self.rng;
        let selfs = [
            "start",
            "end",
            "center",
            "stretch",
            "auto",
            "flex-start",
            "flex-end",
        ];
        match parent {
            Parent::Block => {
                if rng.chance(6) {
                    d.push(format!("float:{}", rng.pick(&["left", "right"])));
                }
            }
            Parent::Flex => {
                if rng.chance(60) {
                    let basis = rng.pick(&["auto", "0", "50px", "100px", "30%", "content"]);
                    d.push(format!("flex:{} {} {basis}", rng.below(4), rng.below(4)));
                }
                if rng.chance(25) {
                    d.push(format!("align-self:{}", rng.pick(&selfs)));
                }
                if rng.chance(15) {
                    d.push(format!("order:{}", rng.below(5) as i64 - 2));
                }
            }
            Parent::Grid => {
                for axis in ["column", "row"] {
                    if rng.chance(50) {
                        let n = 1 + rng.below(3);
                        let m = 1 + rng.below(3);
                        let place = match rng.below(6) {
                            0 => format!("span {n}"),
                            1 => format!("{n}"),
                            2 => format!("{n} / span {m}"),
                            3 => format!("{n} / {}", n + m),
                            4 => format!("-{n}"),
                            _ => "auto".into(),
                        };
                        d.push(format!("grid-{axis}:{place}"));
                    }
                }
                if rng.chance(25) {
                    d.push(format!("justify-self:{}", rng.pick(&selfs)));
                }
                if rng.chance(25) {
                    d.push(format!("align-self:{}", rng.pick(&selfs)));
                }
            }
        }
    }

    /// Sometimes moves the box with `position`: always `absolute` when
    /// `position` says so.
    fn positioned(&mut self, d: &mut Vec<String>, parent: Parent, position: Option<&str>) {
        let rng = &mut *self.rng;
        let how = match position {
            Some(how) => how,
            None if rng.chance(6) => "relative",
            None if rng.chance(5) && parent != Parent::Grid => "absolute",
            None => return,
        };
        d.push(format!("position:{how}"));
        for side in ["top", "left", "right", "bottom"] {
            if rng.chance(40) {
                d.push(format!("{side}:{}", rng.px(60)));
            }
        }
    }

    /// A table of one to three rows of one to three cells.
    fn table(&mut self, depth: u32) {
        let rng = &mut *self.rng;
        let mut d = Vec::new();
        if rng.chance(40) {
            d.push(format!("width:{}", rng.px(500)));
        }
        if rng.chance(30) {
            d.push("border-collapse:collapse".into());
        } else if rng.chance(50) {
            d.push(format!("border-spacing:{}", rng.px(10)));
        }
        if rng.chance(20) {
            d.push("table-layout:fixed".into());
        }
        if rng.chance(30) {
            d.push(format!("border:{} solid", rng.px(6)));
        }
        self.open("table", d);
        for _ in 0..1 + self.rng.below(3) {
            self.open("tr", vec![]);
            for _ in 0..1 + self.rng.below(3) {
                let rng = &mut *self.rng;
                let mut d = vec![format!("padding:{}", rng.px(6))];
                if rng.chance(40) {
                    d.push(format!("width:{}", rng.px(150)));
                }
                if rng.chance(30) {
                    d.push(format!("height:{}", rng.px(80)));
                }
                if rng.chance(20) {
                    d.push(format!("border:{} solid", rng.px(4)));
                }
                if rng.chance(15) {
                    d.push(format!(
                        "vertical-align:{}",
                        rng.pick(&["top", "middle", "bottom"])
                    ));
                }
                let span = if rng.chance(15) { " colspan=2" } else { "" };
                self.ids += 1;
                let id = self.ids;
                self.html
                    .push_str(&format!("<td id=b{id}{span} style=\"{}\">", d.join(";")));
                if self.rng.chance(80) {
                    self.boxed(depth + 1, Parent::Block, None);
                }
                self.html.push_str("</td>");
            }
            self.html.push_str("</tr>");
        }
        self.html.push_str("</table>");
    }
}

/// A list of `n` grid track sizes.
fn tracks(rng: &mut Rng, n: u64) -> String {
    let one = |rng: &mut Rng| match rng.below(10) {
        0..=2 => rng.px(150),
        3 | 4 => format!("{}fr", 1 + rng.below(3)),
        5 => "auto".into(),
        6 => format!("minmax({}, {}fr)", rng.px(80), 1 + rng.below(2)),
        7 => format!("{}%", 10 * (1 + rng.below(5))),
        8 => rng.pick(&["min-content", "max-content"]).into(),
        _ => format!("fit-content({})", rng.px(120)),
    };
    (0..n).map(|_| one(rng)).collect::<Vec<_>>().join(" ")
}
