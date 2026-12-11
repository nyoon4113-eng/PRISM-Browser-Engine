// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM engine core. The Beam Router will live here (Stage 1).

/// Where a beam of work can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Skip,
    Delay,
    Merge,
    Cpu,
    Gpu,
}

#[cfg(test)]
mod tests {
    use super::Route;

    #[test]
    fn routes_are_distinct() {
        assert_ne!(Route::Cpu, Route::Gpu);
    }
}
