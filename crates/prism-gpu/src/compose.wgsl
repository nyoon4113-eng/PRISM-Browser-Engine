// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Copies rectangles of pixels to the screen: each kept tile at the scroll
// position, and the layer of fixed boxes on top. Pixels are copied one to
// one, never stretched, so text stays sharp.

struct Screen {
    size: vec2<f32>,
}

@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var pixels: texture_2d_array<f32>;

struct Quad {
    // Where on the screen: x, y, width, height in pixels.
    @location(0) dst: vec4<f32>,
    // Where in the texture: x, y and layer.
    @location(1) src: vec4<f32>,
}

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) shift: vec2<f32>,
    @location(1) @interpolate(flat) layer: i32,
}

@vertex
fn vertex(@builtin(vertex_index) corner: u32, quad: Quad) -> Varying {
    let at = quad.dst.xy + vec2<f32>(f32(corner & 1u), f32(corner >> 1u)) * quad.dst.zw;
    var out: Varying;
    out.position = vec4<f32>(at.x / screen.size.x * 2.0 - 1.0, 1.0 - at.y / screen.size.y * 2.0, 0.0, 1.0);
    out.shift = quad.src.xy - quad.dst.xy;
    out.layer = i32(quad.src.z);
    return out;
}

@fragment
fn fragment(in: Varying) -> @location(0) vec4<f32> {
    return textureLoad(pixels, vec2<i32>(floor(in.position.xy + in.shift)), in.layer, 0);
}
