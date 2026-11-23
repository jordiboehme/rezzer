// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded reading of the parts of MIME messages and web archives, for untrusted files.

#![forbid(unsafe_code)]

mod work;

pub use work::work_steps;
