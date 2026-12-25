// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one place that decodes raster pictures of web pages, mail and other files and reads the
//! codes in them ([`codes`]). The pictures come from strangers: every bound is checked from
//! the picture's own header before a pixel buffer is made, and no panic of a decoder leaves
//! the crate.

#![forbid(unsafe_code)]

pub mod codes;
mod formats;
mod work;

pub use work::work_steps;
