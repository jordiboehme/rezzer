// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The integration tests of this crate as one program. A new test file goes into this folder
//! and gets its `mod` line below; `scripts/ci/check-test-modules.sh` finds a missing one.

mod codes;
mod formats;
#[path = "../support/pictures.rs"]
mod pictures;
mod read;
