// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

mod greetings;

use rezzer_model::Registry;

/// The system allocator with large blocks moved by hand outside Linux, and on glibc every
/// block from 1 MiB on in its own mapping (see `rezzer_limits::Allocator`): on macOS the
/// system's realloc of large blocks leaves memory resident that nothing holds.
#[global_allocator]
static ALLOCATOR: rezzer_limits::Allocator = rezzer_limits::Allocator;

fn main() -> std::process::ExitCode {
    // The vision engine of this build: the real one with the `vision` feature, none without.
    #[cfg(feature = "vision")]
    let vision = Some(rezzer_vision::load_engine as rezzer_vision::EngineLoader);
    #[cfg(not(feature = "vision"))]
    let vision = None;
    rezzer_cli::main_with(registry(), greetings::after_read, vision)
}

/// The readers of this build, chosen by the `fmt-*` cargo features.
fn registry() -> Registry {
    #[allow(unused_mut)]
    let mut registry = Registry::new();
    #[cfg(feature = "fmt-text")]
    registry.register(Box::new(rezzer_read_text::TextReader));
    #[cfg(feature = "fmt-markdown")]
    registry.register(Box::new(rezzer_read_markdown::MarkdownReader));
    #[cfg(feature = "fmt-csv")]
    registry.register(Box::new(rezzer_read_csv::CsvReader));
    #[cfg(any(feature = "fmt-xlsx", feature = "fmt-ods"))]
    registry.register(Box::new(rezzer_read_sheet::SheetReader));
    #[cfg(feature = "fmt-pdf")]
    registry.register(Box::new(rezzer_read_pdf::PdfReader));
    #[cfg(feature = "fmt-html")]
    registry.register(Box::new(rezzer_read_html::HtmlReader));
    #[cfg(feature = "fmt-mail")]
    registry.register(Box::new(rezzer_read_mail::MailReader));
    registry
}
