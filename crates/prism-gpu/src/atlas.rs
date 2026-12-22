// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The atlas: one texture of square slots where drawn tiles are kept.
//! When it is full, the tile shown longest ago makes room.

use std::collections::HashMap;
use vello::wgpu::{self, Device, Texture, TextureView};

/// How wide and tall each layer of the atlas is, in pixels.
pub const LAYER: u32 = 2048;

const EMPTY: u32 = u32::MAX;

pub struct Atlas {
    pub texture: Texture,
    /// The texture as layers, for the compositor to read.
    pub view: TextureView,
    /// How wide and tall a tile is, in pixels.
    pub tile: u32,
    per_row: u32,
    /// The tile in each slot, or `EMPTY`.
    owner: Vec<u32>,
    /// The frame each slot was last used in.
    used: Vec<u64>,
    slot_of: HashMap<u32, u32>,
}

impl Atlas {
    /// An atlas of at least `slots` tiles of `tile` pixels.
    pub fn new(device: &Device, tile: u32, slots: u32) -> Atlas {
        let per_row = (LAYER / tile).max(1);
        let per_layer = per_row * per_row;
        let layers = slots.div_ceil(per_layer).max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: per_row * tile,
                height: per_row * tile,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let n = (per_layer * layers) as usize;
        Atlas {
            texture,
            view,
            tile,
            per_row,
            owner: vec![EMPTY; n],
            used: vec![0; n],
            slot_of: HashMap::new(),
        }
    }

    pub fn slots(&self) -> u32 {
        self.owner.len() as u32
    }

    /// The slot tile `t` is kept in, marked as used in frame `now`.
    pub fn find(&mut self, t: u32, now: u64) -> Option<u32> {
        let s = *self.slot_of.get(&t)?;
        self.used[s as usize] = now;
        Some(s)
    }

    /// A slot for tile `t` in frame `now`: its own, or else the one used
    /// longest ago. Gives the slot and the tile it held before.
    pub fn place(&mut self, t: u32, now: u64) -> (u32, Option<u32>) {
        if let Some(s) = self.find(t, now) {
            return (s, None);
        }
        let s = (0..self.owner.len())
            .min_by_key(|&s| self.used[s])
            .expect("an atlas has slots");
        debug_assert!(self.used[s] < now, "the atlas is too small for a frame");
        let old = std::mem::replace(&mut self.owner[s], t);
        self.used[s] = now;
        self.slot_of.insert(t, s as u32);
        if old != EMPTY {
            self.slot_of.remove(&old);
        }
        (s as u32, (old != EMPTY).then_some(old))
    }

    /// Lets go of tile `t`'s slot, if it has one, so its old pixels are
    /// no longer shown.
    pub fn release(&mut self, t: u32) {
        if let Some(s) = self.slot_of.remove(&t) {
            self.owner[s as usize] = EMPTY;
            self.used[s as usize] = 0;
        }
    }

    /// Where slot `s` is: x and y in pixels, and its layer.
    pub fn origin(&self, s: u32) -> [u32; 3] {
        let per_layer = self.per_row * self.per_row;
        let i = s % per_layer;
        [
            i % self.per_row * self.tile,
            i / self.per_row * self.tile,
            s / per_layer,
        ]
    }
}
