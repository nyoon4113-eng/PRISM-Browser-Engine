// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's Tiny DOM: how a page is stored in memory.
//!
//! Usual engines keep every element as its own object, linked to the
//! others by pointers, so the CPU jumps around memory. The Tiny DOM packs
//! the page into a few tables instead, the way game engines store their
//! worlds:
//!
//! - **Every node is a number.** A [`NodeId`] is a 32-bit row number, and
//!   parent, child and sibling links are row numbers too.
//! - **One column per job.** Kind, tree links, name, attributes and change
//!   flags each live in their own table. A pass that only needs the tree
//!   reads only the tree column, so the CPU cache holds only what it needs.
//!   The style column holds each node's style record number, written by
//!   `prism-css`; layout and paint columns join with their stages.
//! - **Words stored once.** Tag names, attribute names and values, and short
//!   text live once in [`Words`] and are referred to by an [`Atom`].
//! - **One owner per page.** A [`Dom`] owns every table, so closing a page
//!   frees it all in one step.
//! - **Safe sharing.** A `&Dom` can be read by many beams at once; Rust
//!   checks at compile time that nobody writes while they read.
//!
//! **Change tracking** marks what each edit makes stale (style, layout or
//! paint) and flags the ancestors above it, so later stages redo only the
//! parts of the page that changed. See [`Dom::take_changes`].

mod dom;
mod edit;
mod foreign;
mod html;
mod phf;
mod refs;
mod words;

pub use dom::{BELOW, Dom, LAYOUT, Namespace, NodeId, NodeKind, PAINT, STYLE};
pub use words::{Atom, Words};
