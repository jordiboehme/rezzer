// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The integration tests of this crate as one program: a file directly in `tests/` is a program
//! of its own and links the whole crate again. A new test file goes into this folder and gets
//! its `mod` line below; `scripts/ci/check-test-modules.sh` finds a missing one.
//!
//! A test file with its own `#[global_allocator]` stays a program of its own in `tests/`, as
//! the allocator would hold for every test here.

mod cli;
mod codes;
mod convert;
mod derez;
mod greetings;
mod html_deps;
mod mail;
mod nav;
mod no_mail;
mod overview;
mod prolog_agreement;
