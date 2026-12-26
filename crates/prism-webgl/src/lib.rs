// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! WebGL. A page's calls come here by number with their numbers, text and
//! bytes ([`Gl::call`]), and go to OpenGL ES. On Windows that is ANGLE,
//! which knows the rules of WebGL, checks each call by them and has
//! Direct3D do the work. Elsewhere it is the system's own, with the checks
//! that keep a page from reading what is not its own done here.
//!
//! What a page draws goes on a framebuffer made here, which [`Gl::shown`]
//! reads when the page is shown.

mod calls;
mod egl;
mod gl;
mod pixels;

pub use gl::{Gl, Wishes, names};

/// The numbers that WebGL's names stand for: a line with those of version 1,
/// one with those that version 2 adds, and one for each extension: its
/// name, the versions it is for (1, 2, or 3 for both), what OpenGL calls it
/// (`|` is or, `+` is and), and its names.
pub const NAMES: &str = include_str!("names.txt");

/// What a call gives back.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Nothing,
    Number(f64),
    Numbers(Vec<f64>),
    Text(String),
    Bytes(Vec<u8>),
}
