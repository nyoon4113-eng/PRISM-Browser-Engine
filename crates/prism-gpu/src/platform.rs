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
