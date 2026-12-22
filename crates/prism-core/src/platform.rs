// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Windows calls the router and Calibrate need. On other systems, or
//! without the `windows-tuning` feature, the router's calls do nothing,
//! and [`power`] reads what Linux offers.

pub use imp::{cpu_sets, pin, power, set_eco};

/// Whether the computer is plugged in, and how long since the last key
/// press or mouse move. `None` where the system does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    pub plugged_in: Option<bool>,
    pub idle: Option<std::time::Duration>,
}

#[cfg(all(windows, feature = "windows-tuning"))]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    type Handle = *mut c_void;

    /// Windows' `SYSTEM_POWER_STATUS`.
    #[repr(C)]
    #[derive(Default)]
    struct PowerStatus {
        ac_line: u8,
        battery_flag: u8,
        battery_percent: u8,
        saver: u8,
        battery_seconds: u32,
        full_battery_seconds: u32,
    }

    /// Windows' `LASTINPUTINFO`.
    #[repr(C)]
    struct LastInput {
        size: u32,
        tick: u32,
    }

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
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
        fn GetTickCount() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInput) -> i32;
    }

    /// Mains power from `GetSystemPowerStatus` (1 means plugged in, 255
    /// unknown), idle time from the tick of the last input.
    pub fn power() -> super::Power {
        let mut status = PowerStatus::default();
        // SAFETY: `status` is a writable SYSTEM_POWER_STATUS.
        let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
        let plugged_in = (ok && status.ac_line != 255).then_some(status.ac_line == 1);
        let mut last = LastInput {
            size: size_of::<LastInput>() as u32,
            tick: 0,
        };
        // SAFETY: `last` is a LASTINPUTINFO with its size filled in.
        let idle = (unsafe { GetLastInputInfo(&mut last) } != 0).then(|| {
            // SAFETY: GetTickCount takes nothing and cannot fail.
            let now = unsafe { GetTickCount() };
            std::time::Duration::from_millis(u64::from(now.wrapping_sub(last.tick)))
        });
        super::Power { plugged_in, idle }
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

#[cfg(not(all(windows, feature = "windows-tuning")))]
mod imp {
    pub fn cpu_sets() -> Vec<u8> {
        Vec::new()
    }

    pub fn pin(_cpu_sets: &[u32]) {}

    pub fn set_eco(_on: bool) {}

    /// Plugged in when some mains supply in `/sys/class/power_supply` is
    /// online; unknown without one. Idle time is not known.
    pub fn power() -> super::Power {
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap_or_default();
        let mains: Vec<bool> = std::fs::read_dir("/sys/class/power_supply")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| read(e.path().join("type")).trim() == "Mains")
            .map(|e| read(e.path().join("online")).trim() == "1")
            .collect();
        super::Power {
            plugged_in: (!mains.is_empty()).then(|| mains.contains(&true)),
            idle: None,
        }
    }
}
