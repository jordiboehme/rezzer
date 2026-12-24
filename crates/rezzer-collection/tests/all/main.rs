// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The integration tests of this crate as one program: a file directly in `tests/` is a program
//! of its own and links the whole crate again. A new test file goes into this folder and gets
//! its `mod` line below; `scripts/ci/check-test-modules.sh` finds a missing one.

#[path = "../common/mod.rs"]
mod common;

mod engine;
mod journal;
mod mail_run;
mod mail_units;
mod mailbox;
mod names;
mod nav;
mod nav_run;
mod overview;
mod password;
mod progress;
mod rerun;
mod state;
mod stop;
mod walk;
mod zip;
