// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer overview`, `rezzer list` and `rezzer read <DIR> <ADDRESS>`: thin commands over
//! [`rezzer_collection::Nav`]. They read what `rezzer convert` wrote, also while a run is
//! stopped. Output goes to stdout; an error is one line from the navigation core.

use std::path::Path;
use std::process::ExitCode;

use rezzer_collection::{Nav, Paged, journal_cut_note};
use rezzer_pipeline::Config;

use crate::print;

/// The form of the navigation read, named in the usage error.
pub(crate) const READ_FORM: &str = "rezzer read <DIR> <ADDRESS> [--page N]";

fn open(config: &Config, dir: &Path) -> Result<Nav, String> {
    Nav::open(dir, &config.limits).map_err(|e| e.to_string())
}

/// `rezzer overview <DIR> [ADDRESS] [--page N]`.
pub(crate) fn overview(
    config: &Config,
    dir: &Path,
    address: Option<&str>,
    page: usize,
) -> Result<ExitCode, String> {
    let paged = open(config, dir)?
        .overview(address, page)
        .map_err(|e| e.to_string())?;
    show(&paged)
}

/// `rezzer list <DIR> [ADDRESS] [--page N]`.
pub(crate) fn list(
    config: &Config,
    dir: &Path,
    address: Option<&str>,
    page: usize,
) -> Result<ExitCode, String> {
    let listed = open(config, dir)?
        .list(address, page)
        .map_err(|e| e.to_string())?;
    print(&listed.to_markdown())?;
    Ok(ExitCode::SUCCESS)
}

/// `rezzer read <DIR> <ADDRESS> [--page N]`.
pub(crate) fn read(
    config: &Config,
    dir: &Path,
    address: &str,
    page: usize,
) -> Result<ExitCode, String> {
    let paged = open(config, dir)?
        .read(address, page)
        .map_err(|e| e.to_string())?;
    show(&paged)
}

/// Prints the page. When the text has more than one page, a plain `Page N of M` line follows
/// it on stdout (as the footer of `rezzer list`), so a caller that reads only stdout sees that
/// the page is cut; `page N of M` also goes to stderr, as `rezzer read` does for a file. A page
/// found or counted in a journal that was not read to its end says so last, as a list does.
fn show(paged: &Paged) -> Result<ExitCode, String> {
    print(&paged.markdown)?;
    if paged.pages > 1 {
        print(&format!("\nPage {} of {}\n", paged.page, paged.pages))?;
        eprintln!("page {} of {}", paged.page, paged.pages);
    }
    if paged.journal_cut {
        print(&journal_cut_note())?;
    }
    Ok(ExitCode::SUCCESS)
}
