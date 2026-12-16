// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What differs between operating systems: which graphics API to use.

use vello::wgpu::Backends;

/// Direct3D 12 on Windows, where it is the native API and has a software
/// fallback, WARP, on computers without a graphics card.
#[cfg(windows)]
pub fn backends() -> Backends {
    Backends::DX12
}

/// Vulkan on Linux and Metal on macOS.
#[cfg(not(windows))]
pub fn backends() -> Backends {
    Backends::PRIMARY
}

/// Whether vello should run its first stages, which sort the scene into
/// tiles, on the processor. WARP crashes running them as compute shaders,
/// so on Windows they run on the processor when there is no graphics card.
#[cfg(windows)]
pub fn vello_on_cpu(software: bool) -> bool {
    software
}

#[cfg(not(windows))]
pub fn vello_on_cpu(_: bool) -> bool {
    false
}

/// Whether a software GPU gets helper GPUs to draw tiles at the same time
/// (see `helper`). WARP already draws on every core.
#[cfg(windows)]
pub fn helpers() -> bool {
    false
}

#[cfg(not(windows))]
pub fn helpers() -> bool {
    true
}
