// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer read <PATH>`.

use std::io::{BufRead, IsTerminal};
use std::process::ExitCode;
use std::sync::Arc;

use rezzer_model::{Completeness, Registry};
use rezzer_pipeline::{
    Config, OutputKind, Pipeline, ProgressFn, Request, RunResult, VisionService,
};
use rezzer_vision::{EngineLoader, NO_VISION_BUILD, VisionClock};

use crate::{ReadArgs, print};

/// `rezzer read <DIR> <ADDRESS>`: the options of the file read are refused, `--page` stays.
pub(crate) fn navigate(config: &Config, args: &ReadArgs, address: &str) -> Result<(), String> {
    let mut given = Vec::new();
    for (name, set) in [
        ("--output-dir", args.output_dir.is_some()),
        ("--part-size", args.part_size.is_some()),
        ("--password-stdin", args.password_stdin),
        ("--json", args.json),
        ("--sections", args.sections.is_some()),
        ("--no-cache", args.no_cache),
        ("--no-math", args.no_math),
        ("--table-style", args.table_style.is_some()),
        ("--notes", args.notes.is_some()),
        ("--sheet", !args.sheets.is_empty()),
        ("--account-address", !args.account_addresses.is_empty()),
        ("--vision", args.vision.is_some()),
    ] {
        if set {
            given.push(name);
        }
    }
    if !given.is_empty() {
        return Err(format!(
            "{} cannot be used with an address. Reading from a converted folder is {}.",
            given.join(", "),
            crate::nav::READ_FORM
        ));
    }
    crate::nav::read(config, &args.path, address, args.page.unwrap_or(1)).map(|_| ())
}

pub(crate) fn run(
    config: Config,
    registry: Registry,
    args: &ReadArgs,
    vision: Option<EngineLoader>,
) -> Result<ExitCode, String> {
    // Never a request: the page is given as a file. Checked first, before a password is read,
    // with leading white space trimmed as MCP does.
    let path = args.path.as_os_str().as_encoded_bytes();
    let lead =
        std::str::from_utf8(path).map_or(path.trim_ascii_start(), |p| p.trim_start().as_bytes());
    if rezzer_pipeline::is_web_address(lead) {
        return Err(rezzer_pipeline::NO_FETCH_TEXT.to_string());
    }
    if args.path.is_dir() {
        let dir = args.path.display();
        return Err(format!(
            "{dir} is a folder: give an address to read (rezzer list {dir}), or convert it with rezzer convert"
        ));
    }
    let mut pipeline = Pipeline::new(config.clone(), registry);
    if args.vision.is_some() {
        // A build without vision fails at once, before the file is read.
        let Some(loader) = vision else {
            return Err(NO_VISION_BUILD.to_string());
        };
        let service = VisionService::new(Some(loader), config.vision, VisionClock::real());
        // The install is checked before the file is read, as over MCP: a missing model fails
        // at once, not after the whole file was read and rendered.
        service.check().map_err(|e| e.to_string())?;
        pipeline = pipeline.with_vision(Arc::new(service));
    }
    let password = if args.password_stdin {
        if args.path.as_os_str() == "-" {
            return Err("--password-stdin needs a file path".to_string());
        }
        Some(read_password()?)
    } else {
        None
    };
    let req = Request {
        output: if args.json {
            OutputKind::Json
        } else {
            OutputKind::Markdown
        },
        sections: args.sections.clone(),
        math: !args.no_math,
        password,
        output_dir: args.output_dir.clone(),
        part_size: args.part_size,
        table_style: args.table_style,
        notes: args.notes,
        sheets: args.sheets.clone(),
        account_addresses: crate::account_addresses(&args.account_addresses),
        vision: args.vision.clone(),
        progress: progress_to_stderr(),
        ..Request::default()
    };
    #[cfg(feature = "mail")]
    if args.path.as_os_str() != "-" && rezzer_mail::is_mail_file(&pipeline, &args.path) {
        return read_mail(&pipeline, args, &req);
    }
    let result = pipeline.run_path(&args.path, &req);
    if result.document.is_none() {
        return Err(result
            .message
            .unwrap_or_else(|| "the file could not be read".to_string()));
    }
    // With -o the pipeline wrote the files, and nothing is printed.
    if args.output_dir.is_none() {
        print_output(&result, args.page)?;
    }
    if let Some(message) = &result.message {
        eprintln!("rezzer: {message}");
    }
    Ok(exit_code(result.completeness))
}

/// A mail file (.eml, .emlx, mbox) given by path. With -o it is written into the mail layout
/// (`mail/<key>.md`, `attachment/<key>.md`) and the answer names each mail file; without -o
/// it is printed with its attachments as sections, or as the mail's own model with --json.
#[cfg(feature = "mail")]
fn read_mail(pipeline: &Pipeline, args: &ReadArgs, req: &Request) -> Result<ExitCode, String> {
    if let Some(output) = &args.output_dir {
        if args.json {
            eprintln!(
                "rezzer: --json does not apply to a mail written with -o: the mail layout is Markdown"
            );
        }
        let report = rezzer_mail::convert_file(pipeline, &args.path, req, output)
            .map_err(|e| e.to_string())?;
        let mut lines = String::new();
        for key in &report.mails {
            lines.push_str(&format!("mail/{key}.md\n"));
        }
        print(&lines)?;
        if let Some(message) = &report.message {
            eprintln!("rezzer: {message}");
        }
        return Ok(exit_code(report.completeness));
    }
    let result = rezzer_mail::read_inline(pipeline, &args.path, req, !args.json);
    if result.document.is_none() {
        return Err(result
            .message
            .unwrap_or_else(|| "the file could not be read".to_string()));
    }
    print_output(&result, args.page)?;
    if let Some(message) = &result.message {
        eprintln!("rezzer: {message}");
    }
    Ok(exit_code(result.completeness))
}

/// Prints each progress message on stderr, only when stderr is a terminal: never in a pipe.
fn progress_to_stderr() -> Option<ProgressFn> {
    if !std::io::stderr().is_terminal() {
        return None;
    }
    Some(Arc::new(|p| eprintln!("{}", p.message)))
}

/// Prints the JSON, one page with its count on stderr, or the whole Markdown.
fn print_output(result: &RunResult, page: Option<usize>) -> Result<(), String> {
    if let Some(json) = &result.json {
        return print(&with_newline(json));
    }
    let Some(n) = page else {
        return print(&result.markdown_pages.concat());
    };
    let total = result.markdown_pages.len();
    let text = n
        .checked_sub(1)
        .and_then(|i| result.markdown_pages.get(i))
        .ok_or_else(|| {
            let pages = if total == 1 { "page" } else { "pages" };
            format!("page {n} does not exist: the output has {total} {pages}")
        })?;
    print(text)?;
    eprintln!("page {n} of {total}");
    Ok(())
}

/// The first line of stdin without its line ending. Never printed or logged.
fn read_password() -> Result<String, String> {
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("cannot read the password from stdin: {e}"))?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

fn exit_code(completeness: Completeness) -> ExitCode {
    match completeness {
        Completeness::Complete => ExitCode::SUCCESS,
        Completeness::Partial => ExitCode::from(2),
        Completeness::Failed => ExitCode::FAILURE,
    }
}

fn with_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}
