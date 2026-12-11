// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The three Windows calls the router needs. On other systems they do nothing.

pub use imp::{cpu_sets, pin, set_eco};

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    type Handle = *mut c_void;

    /// `ThreadPowerThrottling` in Windows' `THREAD_INFORMATION_CLASS`.
    const THREAD_POWER_THROTTLING: i32 = 3;
    /// `THREAD_POWER_THROTTLING_EXECUTION_SPEED`: the EcoQoS switch.
    const EXECUTION_SPEED: u32 = 1;

    /// Windows' `THREAD_POWER_THROTTLING_STATE`.
    #[repr(C)]
    struct Throttling {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemCpuSetInformation(
            info: *mut c_void,
            len: u32,
            out: *mut u32,
            process: Handle,
            flags: u32,
        ) -> i32;
        fn GetCurrentThread() -> Handle;
        fn SetThreadSelectedCpuSets(thread: Handle, ids: *const u32, count: u32) -> i32;
        fn SetThreadInformation(thread: Handle, class: i32, info: *const c_void, size: u32) -> i32;
    }

    /// The raw CPU set list, parsed by `topology`.
    pub fn cpu_sets() -> Vec<u8> {
        let mut len = 0;
        // SAFETY: with no buffer, Windows only writes the needed length to `len`.
        unsafe { GetSystemCpuSetInformation(null_mut(), 0, &mut len, null_mut(), 0) };
        // u64 words give the 8-byte alignment the entries need.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` is at least `len` bytes, and Windows writes at most `len`.
        let ok = unsafe {
            GetSystemCpuSetInformation(buf.as_mut_ptr().cast(), len, &mut len, null_mut(), 0)
        };
        if ok == 0 {
            return Vec::new();
        }
        buf.iter()
            .flat_map(|w| w.to_le_bytes())
            .take(len as usize)
            .collect()
    }

    /// Keeps the calling thread on these cores. Windows picks among them,
    /// so a lane is never stuck behind one busy core.
    pub fn pin(cpu_sets: &[u32]) {
        // SAFETY: the pseudo handle always means this thread, and the
        // pointer and count describe a live slice for the whole call.
        unsafe {
            SetThreadSelectedCpuSets(GetCurrentThread(), cpu_sets.as_ptr(), cpu_sets.len() as u32)
        };
    }

    /// Turns EcoQoS on or off for the calling thread. With EcoQoS on,
    /// Windows runs the thread slower and prefers E-cores, saving power.
    pub fn set_eco(on: bool) {
        let state = Throttling {
            version: 1,
            control_mask: EXECUTION_SPEED,
            state_mask: EXECUTION_SPEED * u32::from(on),
        };
        let size = size_of::<Throttling>() as u32;
        // SAFETY: `state` is a valid THREAD_POWER_THROTTLING_STATE of `size`
        // bytes that lives until the call returns.
        unsafe {
            SetThreadInformation(
                GetCurrentThread(),
                THREAD_POWER_THROTTLING,
                (&raw const state).cast(),
                size,
            )
        };
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn cpu_sets() -> Vec<u8> {
        Vec::new()
    }

    pub fn pin(_cpu_sets: &[u32]) {}

    pub fn set_eco(_on: bool) {}
}
