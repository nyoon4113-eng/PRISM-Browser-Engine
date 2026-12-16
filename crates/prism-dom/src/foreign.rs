// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SVG and MathML inside HTML: the spelling fixes and rules the HTML
//! spec gives for them. The HTML reader lowercases every tag, but SVG
//! names like `clipPath` keep their capitals, so they are put back here.

use crate::dom::Namespace;

/// SVG tag names with capitals, by their lowercase spelling.
#[rustfmt::skip]
const SVG_TAGS: [&str; 37] = [
    "altGlyph", "altGlyphDef", "altGlyphItem", "animateColor", "animateMotion",
    "animateTransform", "clipPath", "feBlend", "feColorMatrix", "feComponentTransfer",
    "feComposite", "feConvolveMatrix", "feDiffuseLighting", "feDisplacementMap",
    "feDistantLight", "feDropShadow", "feFlood", "feFuncA", "feFuncB", "feFuncG", "feFuncR",
    "feGaussianBlur", "feImage", "feMerge", "feMergeNode", "feMorphology", "feOffset",
    "fePointLight", "feSpecularLighting", "feSpotLight", "feTile", "feTurbulence",
    "foreignObject", "glyphRef", "linearGradient", "radialGradient", "textPath",
];

/// SVG attribute names with capitals.
#[rustfmt::skip]
const SVG_ATTRS: [&str; 58] = [
    "attributeName", "attributeType", "baseFrequency", "baseProfile", "calcMode",
    "clipPathUnits", "diffuseConstant", "edgeMode", "filterUnits", "glyphRef",
    "gradientTransform", "gradientUnits", "kernelMatrix", "kernelUnitLength", "keyPoints",
    "keySplines", "keyTimes", "lengthAdjust", "limitingConeAngle", "markerHeight",
    "markerUnits", "markerWidth", "maskContentUnits", "maskUnits", "numOctaves", "pathLength",
    "patternContentUnits", "patternTransform", "patternUnits", "pointsAtX", "pointsAtY",
    "pointsAtZ", "preserveAlpha", "preserveAspectRatio", "primitiveUnits", "refX", "refY",
    "repeatCount", "repeatDur", "requiredExtensions", "requiredFeatures", "specularConstant",
    "specularExponent", "spreadMethod", "startOffset", "stdDeviation", "stitchTiles",
    "surfaceScale", "systemLanguage", "tableValues", "targetX", "targetY", "textLength",
    "viewBox", "viewTarget", "xChannelSelector", "yChannelSelector", "zoomAndPan",
];

/// HTML start tags that end SVG or MathML content, like `<p>` inside
/// `<svg>`. `<font>` does too, but only with `color`, `face` or `size`.
#[rustfmt::skip]
pub(crate) const BREAKOUT: [&str; 44] = [
    "b", "big", "blockquote", "body", "br", "center", "code", "dd", "div", "dl", "dt", "em",
    "embed", "h1", "h2", "h3", "h4", "h5", "h6", "head", "hr", "i", "img", "li", "listing",
    "menu", "meta", "nobr", "ol", "p", "pre", "ruby", "s", "small", "span", "strong", "strike",
    "sub", "sup", "table", "tt", "u", "ul", "var",
];

/// A tag's proper spelling in its namespace.
pub(crate) fn tag(name: &str, ns: Namespace) -> &str {
    match ns {
        Namespace::Svg => fix_case(name, &SVG_TAGS),
        _ => name,
    }
}

/// An attribute's proper spelling on an element of `ns`. Attributes from
/// the XLink, XML and XMLNS namespaces keep their prefix, as `xlink:href`.
pub(crate) fn attr(name: &str, ns: Namespace) -> &str {
    match (ns, name) {
        (Namespace::Svg, _) => fix_case(name, &SVG_ATTRS),
        (Namespace::MathMl, "definitionurl") => "definitionURL",
        _ => name,
    }
}

fn fix_case<'a>(name: &'a str, table: &[&'static str]) -> &'a str {
    table
        .iter()
        .find(|t| t.eq_ignore_ascii_case(name))
        .copied()
        .unwrap_or(name)
}

/// Whether the children of this SVG or MathML element are HTML again:
/// `<foreignObject>`, `<desc>` and `<title>` in SVG, and MathML's text
/// elements and `<annotation-xml>` holding HTML.
pub(crate) fn holds_html(name: &str, ns: Namespace, encoding: Option<&str>) -> bool {
    match ns {
        Namespace::Svg => matches!(name, "foreignObject" | "desc" | "title"),
        Namespace::MathMl => {
            matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext")
                || name == "annotation-xml"
                    && encoding.is_some_and(|e| {
                        e.eq_ignore_ascii_case("text/html")
                            || e.eq_ignore_ascii_case("application/xhtml+xml")
                    })
        }
        Namespace::Html => true,
    }
}
