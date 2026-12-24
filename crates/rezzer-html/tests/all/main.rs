// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The integration tests of this crate as one program: a file directly in `tests/` is a program
//! of its own and links the whole crate again. A new test file goes into this folder and gets
//! its `mod` line below; `scripts/ci/check-test-modules.sh` finds a missing one.
//!
//! A test file with its own `#[global_allocator]` stays a program of its own in `tests/`, as
//! the allocator would hold for every test here.

mod address_total;
mod assets;
mod body;
mod chrome;
mod codes;
mod entities;
mod forms;
mod link_facts;
mod link_time;
mod links;
mod listed;
mod media;
mod notes;
mod pictures;
mod raw_text;
mod styles;
mod svg_clean;
