// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for animations and transforms: reading `@keyframes`, the
//! `animation` properties, `transform`, and easing.

use prism_css::{Declarations, Easing, Func, Jump, Styler, Value};
use prism_dom::{Dom, NodeKind};

fn styled(html: &str) -> (Dom, Styler) {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.style_page(&mut dom);
    (dom, styler)
}

fn style_of(dom: &Dom, styler: &Styler, id: &str) -> std::sync::Arc<prism_css::ComputedStyle> {
    let el = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some(id))
        .expect("element");
    styler.style_of(dom, el).expect("styled").clone()
}

#[test]
fn transforms_read_and_compute() {
    let (dom, styler) = styled(
        "<style>#a { font-size: 10px; transform: translate(2em, 50%) rotate(0.25turn) scale(2) }
         #b { transform: none } #c { transform: translateX(5px) skewY(10deg) matrix(1,0,0,1,3,4) }
         #d { transform: rotate(45) } #e { transform: translate3d(1px, 2px, 3px) }</style>
         <div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div>",
    );
    let a = style_of(&dom, &styler, "a");
    assert_eq!(
        a.transform_funcs(),
        [
            Func::Translate(Value::Px(20.0), Value::Percent(50.0)),
            Func::Rotate(90.0),
            Func::Scale(2.0, 2.0),
        ]
    );
    assert_eq!(
        a.value("transform").unwrap(),
        "translate(20px, 50%) rotate(90deg) scale(2, 2)"
    );
    assert!(style_of(&dom, &styler, "b").transform_funcs().is_empty());
    assert_eq!(
        style_of(&dom, &styler, "c").transform_funcs(),
        [
            Func::Translate(Value::Px(5.0), Value::Px(0.0)),
            Func::Skew(0.0, 10.0),
            Func::Matrix([1.0, 0.0, 0.0, 1.0, 3.0, 4.0]),
        ]
    );
    // An angle needs a unit. 3D functions are read flat, as Chrome draws
    // them with no perspective: depth goes, a turn about y squeezes.
    assert!(style_of(&dom, &styler, "d").transform_funcs().is_empty());
    assert_eq!(
        style_of(&dom, &styler, "e").transform_funcs(),
        [Func::Translate(Value::Px(1.0), Value::Px(2.0))]
    );
}

#[test]
fn three_d_transforms_are_read_flat() {
    let (dom, styler) = styled(
        "<style>#a { transform: translateZ(9px) scale3d(2, 3, 4) rotateZ(90deg) }
         #b { transform: rotateY(60deg) } #c { transform: matrix3d(1,0,0,0, 0,1,0,0, 0,0,1,0, 5,6,7,1) }</style>
         <div id=a></div><div id=b></div><div id=c></div>",
    );
    assert_eq!(
        style_of(&dom, &styler, "a").transform_funcs(),
        [
            Func::Translate(Value::Px(0.0), Value::Px(0.0)),
            Func::Scale(2.0, 3.0),
            Func::Rotate(90.0),
        ]
    );
    let Func::Scale(x, y) = style_of(&dom, &styler, "b").transform_funcs()[0] else {
        panic!("a squeeze");
    };
    assert!((x - 0.5).abs() < 1e-6 && y == 1.0);
    assert_eq!(
        style_of(&dom, &styler, "c").transform_funcs(),
        [Func::Matrix([1.0, 0.0, 0.0, 1.0, 5.0, 6.0])]
    );
}

#[test]
fn transform_origin_takes_words_in_either_order() {
    let cases = [
        ("left", "left center"),
        ("top", "center top"),
        ("top left", "left top"),
        ("right 10px", "right 10px"),
        ("10px bottom 2px", "10px bottom 2px"),
    ];
    for (css, want) in cases {
        let decls = Declarations::parse(&format!("transform-origin: {css}"));
        assert_eq!(decls.value("transform-origin"), want, "{css}");
    }
    // Two words of one axis, or a length before an x word.
    for css in ["left right", "1px left", "top 1px"] {
        let decls = Declarations::parse(&format!("transform-origin: {css}"));
        assert_eq!(decls.value("transform-origin"), "", "{css}");
    }
}

#[test]
fn the_animation_shorthand_splits_into_lists() {
    let decls =
        Declarations::parse("animation: spin 2s linear infinite, fade 300ms ease-in 1s backwards");
    let cases = [
        ("animation-name", "spin, fade"),
        ("animation-duration", "2s, 0.3s"),
        ("animation-timing-function", "linear, ease-in"),
        ("animation-delay", "0s, 1s"),
        ("animation-iteration-count", "infinite, 1"),
        ("animation-fill-mode", "none, backwards"),
        ("animation-direction", "normal, normal"),
    ];
    for (prop, want) in cases {
        assert_eq!(decls.value(prop), want, "{prop}");
    }
    assert_eq!(
        decls.value("animation"),
        "2s linear infinite spin, 0.3s ease-in 1s backwards fade"
    );
    let easings = Declarations::parse(
        "animation-timing-function: cubic-bezier(0.1, 2, 0.3, 1), steps(4, jump-none), steps(2)",
    );
    assert_eq!(
        easings.value("animation-timing-function"),
        "cubic-bezier(0.1, 2, 0.3, 1), steps(4, jump-none), steps(2)"
    );
    // An x outside 0 to 1, and one step with no jump at either end, are
    // not curves.
    for bad in [
        "cubic-bezier(2, 0, 0, 1)",
        "steps(1, jump-none)",
        "steps(0)",
    ] {
        let d = Declarations::parse(&format!("animation-timing-function: {bad}"));
        assert_eq!(d.value("animation-timing-function"), "", "{bad}");
    }
}

#[test]
fn keyframes_are_found_by_name_and_worked_out_per_element() {
    let (dom, styler) = styled(
        "<style>
         @keyframes slide { from { transform: translateX(-1em); opacity: 0 }
                            50%, 75% { opacity: 0.5; animation-timing-function: steps(2) }
                            to { transform: none } }
         @media (min-width: 1px) { @keyframes pulse { to { opacity: 0.2 } } }
         #a { font-size: 20px; animation: slide 1s infinite alternate, pulse 2s, missing 3s }
         </style><div id=a></div>",
    );
    let a = style_of(&dom, &styler, "a");
    let anims = a.animations();
    let names: Vec<&str> = anims.iter().map(|a| &*a.name).collect();
    assert_eq!(names, ["slide", "pulse"]);
    let slide = &anims[0];
    assert_eq!((slide.duration, slide.iterations), (1.0, f32::INFINITY));
    assert_eq!(
        slide.direction,
        prism_css::kw::animation_direction::ALTERNATE
    );
    let at: Vec<f32> = slide.keyframes.iter().map(|k| k.at).collect();
    assert_eq!(at, [0.0, 0.5, 0.75, 1.0]);
    assert_eq!(
        slide.keyframes[0].transform,
        Some(Value::Transform(
            [Func::Translate(Value::Px(-20.0), Value::Px(0.0))].into()
        ))
    );
    assert_eq!(slide.keyframes[1].easing, Some(Easing::Steps(2, Jump::End)));
    assert_eq!(slide.keyframes[3].transform, Some(Value::Keyword(0)));
    assert_eq!(anims[1].keyframes[0].opacity, Some(0.2));
    assert_eq!(a.value("animation-name").unwrap(), "slide, pulse, missing");
}

#[test]
fn easing_curves_and_steps() {
    let linear = Easing::LINEAR;
    assert_eq!(linear.at(0.3), 0.3);
    let ease = Easing::Bezier([0.25, 0.1, 0.25, 1.0]);
    assert!((ease.at(0.5) - 0.8024).abs() < 1e-3, "{}", ease.at(0.5));
    assert_eq!((ease.at(0.0), ease.at(1.0)), (0.0, 1.0));
    let ease_in = Easing::Bezier([0.42, 0.0, 1.0, 1.0]);
    assert!(ease_in.at(0.25) < 0.25);
    let steps = |n, jump| Easing::Steps(n, jump);
    assert_eq!(steps(4, Jump::End).at(0.3), 0.25);
    assert_eq!(steps(4, Jump::Start).at(0.3), 0.5);
    assert_eq!(steps(3, Jump::None).at(0.5), 0.5);
    assert_eq!(steps(3, Jump::Both).at(0.0), 0.25);
    assert_eq!(steps(3, Jump::End).at(1.0), 1.0);
}

#[test]
fn translate_rotate_and_scale_come_before_transform() {
    let (dom, styler) = styled(
        "<style>#a { translate: 0 -50%; rotate: 90deg; scale: 2 1.5; transform: translateX(3px) }
         #b { rotate: z 45deg } #c { scale: none }</style>
         <div id=a></div><div id=b></div><div id=c></div>",
    );
    assert_eq!(
        &*style_of(&dom, &styler, "a").all_transform_funcs(),
        [
            Func::Translate(Value::Px(0.0), Value::Percent(-50.0)),
            Func::Rotate(90.0),
            Func::Scale(2.0, 1.5),
            Func::Translate(Value::Px(3.0), Value::Px(0.0)),
        ]
    );
    assert_eq!(
        &*style_of(&dom, &styler, "b").all_transform_funcs(),
        [Func::Rotate(45.0)]
    );
    assert!(
        style_of(&dom, &styler, "c")
            .all_transform_funcs()
            .is_empty()
    );
}
