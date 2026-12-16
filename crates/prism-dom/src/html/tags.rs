// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML tags the tree builder has rules for, as small numbers, with
//! a table of what each one is (special, formatting, where scopes stop).
//! Comparing numbers and testing bits is much quicker than comparing
//! names, and the tree builder asks these questions for every tag.

/// A tag the tree builder knows, or [`OTHER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag(pub u8);

/// What a tag is: bits for [`Tag::is`].
pub const SPECIAL: u16 = 1;
pub const FORMATTING: u16 = 2;
/// Closed by "generate implied end tags": `<p>`, `<li>`, `<option>`...
pub const IMPLIED: u16 = 4;
/// Closed by the thorough version, which adds table parts.
pub const IMPLIED_ALL: u16 = 8;
/// Where an "in scope" search stops (also `<ol>`, `<ul>` for list
/// scope and `<button>` for button scope, tested by tag).
pub const SCOPE: u16 = 16;
pub const HEADING: u16 = 32;
/// Elements with no end tag and no children.
pub const VOID: u16 = 64;

macro_rules! tags {
    ($($id:ident $name:literal $flags:expr;)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms, dead_code)]
        #[repr(u8)]
        enum Index { Other_, $($id),* }
        $(pub const $id: Tag = Tag(Index::$id as u8);)*
        static NAMES: &[&str] = &["", $($name),*];
        static FLAGS: &[u16] = &[0, $($flags),*];
        /// The tag with this lowercase name, or [`OTHER`].
        pub fn lookup(name: &str) -> Tag {
            match name {
                $($name => $id,)*
                _ => OTHER,
            }
        }
    };
}

/// Any tag without rules of its own.
pub const OTHER: Tag = Tag(0);

const S: u16 = SPECIAL;
const SS: u16 = SPECIAL | SCOPE;
const F: u16 = FORMATTING;
const SV: u16 = SPECIAL | VOID;
const H: u16 = SPECIAL | HEADING;
const I: u16 = IMPLIED | IMPLIED_ALL;
const SI: u16 = SPECIAL | IMPLIED | IMPLIED_ALL;
const ST: u16 = SPECIAL | IMPLIED_ALL;

tags! {
    A "a" F; ADDRESS "address" S; APPLET "applet" SS; AREA "area" SV; ARTICLE "article" S;
    ASIDE "aside" S; B "b" F; BASE "base" SV; BASEFONT "basefont" SV; BGSOUND "bgsound" SV;
    BIG "big" F; BLOCKQUOTE "blockquote" S; BODY "body" S; BR "br" SV; BUTTON "button" S;
    CAPTION "caption" SS | IMPLIED_ALL; CENTER "center" S; CODE "code" F; COL "col" SV;
    COLGROUP "colgroup" ST; DD "dd" SI; DETAILS "details" S; DIALOG "dialog" 0; DIR "dir" S;
    DIV "div" S; DL "dl" S; DT "dt" SI; EM "em" F; EMBED "embed" SV; FIELDSET "fieldset" S;
    FIGCAPTION "figcaption" S; FIGURE "figure" S; FONT "font" F; FOOTER "footer" S;
    FORM "form" S; FRAME "frame" SV; FRAMESET "frameset" S; H1 "h1" H; H2 "h2" H; H3 "h3" H;
    H4 "h4" H; H5 "h5" H; H6 "h6" H; HEAD "head" S; HEADER "header" S; HGROUP "hgroup" S;
    HR "hr" SV; HTML "html" SS; I_ "i" F; IFRAME "iframe" S; IMAGE "image" 0; IMG "img" SV;
    INPUT "input" SV; KEYGEN "keygen" SV; LI "li" SI; LINK "link" SV; LISTING "listing" S;
    MAIN "main" S; MARQUEE "marquee" SS; MATH "math" 0; MENU "menu" S; META "meta" SV;
    NAV "nav" S; NOBR "nobr" F; NOEMBED "noembed" S; NOFRAMES "noframes" S;
    NOSCRIPT "noscript" S; OBJECT "object" SS; OL "ol" S; OPTGROUP "optgroup" I;
    OPTION "option" I; P "p" SI; PARAM "param" SV; PLAINTEXT "plaintext" S; PRE "pre" S;
    RB "rb" I; RP "rp" I; RT "rt" I; RTC "rtc" I; RUBY "ruby" 0; S_ "s" F; SCRIPT "script" S;
    SEARCH "search" S; SECTION "section" S; SELECT "select" SS; SMALL "small" F;
    SOURCE "source" SV; SPAN "span" 0; STRIKE "strike" F; STRONG "strong" F;
    STYLE "style" S; SUB "sub" 0; SUMMARY "summary" S; SUP "sup" 0; SVG "svg" 0;
    TABLE "table" SS; TBODY "tbody" ST; TD "td" SS | IMPLIED_ALL; TEMPLATE "template" SS;
    TEXTAREA "textarea" S; TFOOT "tfoot" ST; TH "th" SS | IMPLIED_ALL; THEAD "thead" ST;
    TITLE "title" S; TR "tr" ST; TRACK "track" SV; TT "tt" F; U "u" F; UL "ul" S; VAR "var" 0;
    WBR "wbr" SV; XMP "xmp" S;
}

impl Tag {
    pub fn is(self, flag: u16) -> bool {
        FLAGS[self.0 as usize] & flag != 0
    }

    pub fn name(self) -> &'static str {
        NAMES[self.0 as usize]
    }

    pub fn any(self, tags: &[Tag]) -> bool {
        tags.contains(&self)
    }
}
