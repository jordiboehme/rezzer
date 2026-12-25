// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one place that decodes raster pictures of web pages, mail and other files and reads the
//! codes in them: [`read_picture`] for the facts of a picture and its codes, [`codes`] for the
//! codes alone. The pictures come from strangers: every bound is checked from
//! the picture's own header before a pixel buffer is made, and no panic of a decoder leaves
//! the crate.

#![forbid(unsafe_code)]

pub mod codes;
mod formats;
mod read;
mod work;

pub use codes::{barcode, code_cover};
pub use read::{PictureRead, ScanLimits, read_picture};
pub use work::work_steps;
