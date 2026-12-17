// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `rezzer` command line: `read` (alias `rez`), `convert`, `overview`, `list`, `inspect`,
//! `formats`, `model`, `mcp` and `skill`.
//!
//! `convert` turns a folder, a ZIP archive or an mbox file into a collection in an output
//! folder: one Markdown file per source file (per mail for a mailbox), an overview per folder
//! and a journal. It shows how far it
//! is on stderr and prints one summary line on stdout at the end. Ctrl-C stops it after the
//! files in work; the same command then goes on where it stopped. A second Ctrl-C ends it at
//! once, which is safe too: the journal and the temporary files keep the output whole.
//!
//! Exit codes: 0 complete, 2 partial, 1 failed or any error (usage errors too, so 2 always
//! means a partial result). For `convert`, 2 means a file was read only in part or not at
//! all, and 1 also means the run was stopped. Errors go to stderr as one line
//! `rezzer: <message>`.

#![forbid(unsafe_code)]

mod convert;
mod derez;
mod formats;
mod inspect;
mod model;
mod nav;
mod read;
mod skill;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory, Parser, Subcommand};
use rezzer_model::{Registry, VisionSelection};
use rezzer_pipeline::{Config, NoteLevel, OutputSection, TableStyle};
use rezzer_vision::EngineLoader;

/// What `-V` and `--version` print: the version, the copyright with the license and the
/// source link, in the same three lines as Crystalline. clap puts the program name in front
/// of the first line itself. Read from Cargo.toml, so the version, license and repository
/// never drift from the manifest.
const VERSION_BLOCK: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "\nCopyright (C) 2026 Jordi Böhme - ",
    env!("CARGO_PKG_LICENSE"),
    "\n",
    env!("CARGO_PKG_REPOSITORY"),
);

#[derive(Debug, Parser)]
#[command(
    name = "rezzer",
    version = VERSION_BLOCK,
    about = "Turns files into knowledge for AI agents: Markdown with frontmatter, tables and diagrams."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Read a file and print it as Markdown.
    #[command(alias = "rez")]
    Read(ReadArgs),
    /// Convert a folder, a ZIP archive or an mbox file into a collection of Markdown files
    /// with overviews. Stop it with Ctrl-C and run the same command again to resume.
    Convert(ConvertArgs),
    /// Show the overview of a converted collection: its runs, or one folder or file in it.
    /// Works while a run is still going or was stopped.
    Overview(NavArgs),
    /// List the children of a converted collection or of a folder in it, with their
    /// addresses.
    List(NavArgs),
    /// Show the detected format of a file, its size and hash, without reading it.
    Inspect {
        /// The file to inspect.
        path: PathBuf,
    },
    /// List the formats this build can read.
    Formats,
    /// Show or manage the vision model files.
    Model {
        #[command(subcommand)]
        command: Option<ModelCommand>,
    },
    /// Run the MCP server on stdio. A file sent inline as a data: URI may be up to
    /// limits.max_inline_bytes (32 MiB by default); give a larger file by path.
    Mcp,
    /// Print the skill for AI agents: how to read Rezzer's output and when vision is worth it.
    Skill,
    // A hidden command that runs programs on the grid of a read file.
    // Hidden on purpose (Jordi, 2026-10-27): it stays out of help, docs and release notes.
    #[command(hide = true)]
    Derez(DerezArgs),
}

#[derive(Debug, Clone, Copy, Subcommand)]
enum ModelCommand {
    /// Say whether the model is installed and verified (the default).
    Status,
    /// Download the model files (about 3.6 GB) after you accept their licences.
    Pull {
        /// Accept the licences without the question. The list is still printed.
        #[arg(long)]
        yes: bool,
    },
    /// Check all model files against their SHA-256 sums.
    Verify,
    /// Print the model folder.
    Path,
    /// Delete the model files.
    Remove,
}

#[derive(Debug, Args)]
struct DerezArgs {
    path: Option<PathBuf>,
    #[arg(long, hide = true)]
    seed: Option<u64>,
}

#[derive(Debug, Args)]
struct NavArgs {
    /// The output folder of `rezzer convert`.
    dir: PathBuf,
    /// An address from a list, for example docs/sub. Without one: the runs in the folder.
    address: Option<String>,
    /// The page to show (1-based).
    #[arg(long, value_name = "N", default_value_t = 1, value_parser = page_number)]
    page: usize,
}

/// A `--page` value of a navigation command: a whole number from 1 on.
fn page_number(text: &str) -> Result<usize, String> {
    match text.trim().parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(format!("{text:?} is not a page number: pages start at 1")),
    }
}

#[derive(Debug, Args)]
struct ReadArgs {
    /// The file to read. With a second argument, the output folder of `rezzer convert`:
    /// `rezzer read <DIR> <ADDRESS> [--page N]` then prints the converted file at ADDRESS,
    /// and takes no other option.
    path: PathBuf,
    /// An address from `rezzer list`. Needs the output folder of `rezzer convert` as the
    /// first argument.
    address: Option<String>,
    // The angle brackets are help text for clap, not HTML.
    #[allow(rustdoc::invalid_html_tags)]
    /// A mail file (.eml, .emlx, mbox) is written as mail/<key>.md and attachment/<key>.md in
    /// <DIR>, and the answer lists the mail files. --json does not apply to it.
    /// Write <DIR>/<file name>.md (and <file name>.json with --json) instead of printing,
    /// for example budget.xlsx.md. Some names get a short hash added. A document over the
    /// part size is written as <file name>.md plus parts in a folder next to it,
    /// <file name>.parts. Pictures go to a folder next to it, <file name>.assets. In these
    /// folder names every character other than A to Z, a to z, 0 to 9, '.', '_' and '-'
    /// becomes '_', and the name then gets a short hash: 'Q3 report.pdf' gives
    /// Q3_report.pdf-6f38fa03.parts. On Windows a character that Windows does not allow in a
    /// file name becomes '_' in all these names, and so does a device name like CON. The dots
    /// and spaces at the end of a name become '_' too. Such a name also gets a short hash.
    /// Older files that Rezzer wrote there and this read does not write are removed. Rezzer
    /// only replaces or removes files it wrote for the same source. Anything else in the way
    /// stops the read. This includes the output of another file with the same name and other
    /// content. It also includes a name that differs only in case, on a file system that
    /// ignores case (the macOS default, and Windows).
    #[arg(short = 'o', long = "output-dir", value_name = "DIR")]
    output_dir: Option<PathBuf>,
    /// Largest part in tokens when writing with -o. A larger document is written as a main
    /// document plus parts in a folder next to it. 0 writes one file. Default 10000.
    #[arg(long, value_name = "TOKENS", requires = "output_dir", value_parser = part_size)]
    part_size: Option<usize>,
    /// Read the password of an encrypted file from the first line of stdin. Needs a file path.
    #[arg(long)]
    password_stdin: bool,
    /// Print the document model as JSON instead of Markdown. For a mail file it is the mail
    /// alone, without its attachments.
    #[arg(long)]
    json: bool,
    /// Print only this page (1-based); the page count goes to stderr.
    #[arg(long, value_name = "N", conflicts_with_all = ["json", "output_dir"])]
    page: Option<usize>,
    /// Only these sections, comma-separated: overview, properties, content, logic,
    /// annotations, changes, embedded, not_read.
    #[arg(long, value_name = "LIST", value_delimiter = ',')]
    sections: Option<Vec<OutputSection>>,
    /// Do not use the result cache.
    #[arg(long)]
    no_cache: bool,
    /// Do not show formulas as LaTeX math in the Logic section.
    #[arg(long)]
    no_math: bool,
    /// How sheet tables are written: table (Markdown tables) or records (one list item per
    /// row with the column header of each value). Default from the config file, else table.
    /// It changes only the Markdown: --json prints the full model.
    #[arg(long, value_name = "table|records")]
    table_style: Option<TableStyle>,
    /// Which notes the Markdown shows. Notes cost tokens, and many only say how something
    /// was read. full shows all notes. brief leaves those out and keeps the notes that touch
    /// a value or say that something is missing. Where it leaves out rows of "Not read", one
    /// line there says how many. none shows no notes and says so in one line where it leaves
    /// something out. Default from the config file, else brief. It changes only the
    /// Markdown: --json prints the full model.
    #[arg(long, value_name = "full|brief|none")]
    notes: Option<NoteLevel>,
    /// Only this sheet, by name or by position as #1, #2 and so on. Give it more than once
    /// for more sheets. It changes only the Markdown: --json prints all sheets.
    #[arg(long = "sheet", value_name = "SELECTOR")]
    sheets: Vec<String>,
    /// An address of your own mailbox, to tell sent mail from received mail. Give it more than
    /// once for more addresses. Used for a mail file (.eml, .emlx, mbox); with it the config
    /// key mail.account_addresses is not used.
    #[arg(long = "account-address", value_name = "ADDR")]
    account_addresses: Vec<Address>,
    /// Let the local vision model read scans, pictures, charts and tables. Without a value
    /// it reads what Rezzer cannot read itself (needs). all reads every part. A list of IDs
    /// such as page-3,page-7-pic-2 reads only those parts. Put the file path first, or write
    /// --vision=needs, so the path is not taken as the value. The model is not installed by
    /// this flag: run `rezzer model pull` once in a terminal.
    #[arg(
        long,
        value_name = "needs|all|IDS",
        num_args = 0..=1,
        default_missing_value = "needs",
        value_parser = VisionSelection::parse
    )]
    vision: Option<VisionSelection>,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Exit codes: 0 when every file was read in full, 2 when a file was read \
only in part or not at all, 1 when the run failed or was stopped. Ctrl-C stops the run after \
the files in work. Run the same command again to resume. A second Ctrl-C stops at once. The \
output stays whole either way."
)]
struct ConvertArgs {
    // The angle brackets are help text for clap, not HTML.
    #[allow(rustdoc::invalid_html_tags)]
    /// The folder, ZIP archive or mbox file to convert. A folder may hold mail: a Maildir or
    /// Apple Mail store and mbox files are read as mailboxes, one Markdown file per mail in
    /// <DIR>/mail and per attachment in <DIR>/attachment.
    source: PathBuf,
    // The angle brackets are help text for clap, not HTML.
    #[allow(rustdoc::invalid_html_tags)]
    /// The output folder. The collection goes into a folder in it named after the source,
    /// for example <DIR>/docs for the folder docs. Its run state is in <DIR>/docs/.rezzer. A
    /// second run with the same source and output reads only new and changed files.
    #[arg(short = 'o', long = "output-dir", value_name = "DIR")]
    output_dir: PathBuf,
    /// How many files are read at once. Default: one less than the number of CPU threads,
    /// at least 1. At most 256.
    #[arg(long, value_name = "N", value_parser = jobs)]
    jobs: Option<usize>,
    /// Show no progress on stderr. Errors and the summary on stdout are still shown.
    #[arg(long)]
    quiet: bool,
    /// Also convert files and folders whose name starts with a dot. Without it they are
    /// listed as not read.
    #[arg(long)]
    include_hidden: bool,
    /// Largest part in tokens. A larger document is written as a main document plus parts
    /// in a folder next to it. 0 writes one file. Default 10000.
    #[arg(long, value_name = "TOKENS", value_parser = part_size)]
    part_size: Option<usize>,
    /// How sheet tables are written: table (Markdown tables) or records (one list item per
    /// row with the column header of each value). Default from the config file, else table.
    #[arg(long, value_name = "table|records")]
    table_style: Option<TableStyle>,
    /// Which notes the Markdown shows: full, brief or none. Default from the config file,
    /// else brief. See rezzer read --help.
    #[arg(long, value_name = "full|brief|none")]
    notes: Option<NoteLevel>,
    /// An address of your own mailbox, to tell sent mail from received mail. Give it more than
    /// once for more addresses. With it the config key mail.account_addresses is not used.
    #[arg(long = "account-address", value_name = "ADDR")]
    account_addresses: Vec<Address>,
}

/// One `--account-address` value. Its Debug never shows the address, so no log line or panic
/// message that prints the arguments can leak it.
#[derive(Clone)]
struct Address(String);

impl std::str::FromStr for Address {
    type Err = std::convert::Infallible;

    fn from_str(text: &str) -> Result<Address, Self::Err> {
        Ok(Address(text.to_string()))
    }
}

impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<address>")
    }
}

/// The `--account-address` values as a request field: `None` without a flag (the config
/// decides), else the list given.
fn account_addresses(given: &[Address]) -> Option<Vec<String>> {
    (!given.is_empty()).then(|| given.iter().map(|a| a.0.clone()).collect())
}

/// The most workers `--jobs` takes. Each worker is a thread and may hold an archive member
/// of up to 64 MiB in memory (see the rezzer-collection crate docs), so a typo like
/// `--jobs 10000` would ask for hundreds of GiB. 256 is more than the threads of any machine
/// Rezzer runs on today.
const MAX_JOBS: usize = 256;

/// A `--jobs` value: a whole number from 1 to [`MAX_JOBS`].
fn jobs(text: &str) -> Result<usize, String> {
    let n: usize = text
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a whole number"))?;
    if !(1..=MAX_JOBS).contains(&n) {
        return Err(format!("give a number from 1 to {MAX_JOBS}"));
    }
    Ok(n)
}

/// A `--part-size` value: a whole number, 0 or at least 2500.
fn part_size(text: &str) -> Result<usize, String> {
    let n: usize = text
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a whole number"))?;
    rezzer_limits::check_part_size(n)?;
    Ok(n)
}

/// Runs the command line with the readers of this build.
pub fn main(registry: Registry) -> ExitCode {
    main_with(registry, |_| {}, None)
}

/// Like [`main`], and `after_read` gets the path of a file once `rezzer read` has finished
/// with it, as the last thing the command does. `vision` loads the vision engine; a build
/// without vision gives `None`.
pub fn main_with(
    registry: Registry,
    after_read: fn(&std::path::Path),
    vision: Option<EngineLoader>,
) -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let e = hide_suggestion(e);
            let _ = e.print();
            return if e.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    // A panic outside the pipeline's contained stages goes through the normal panic hook,
    // then ends as one `rezzer: internal error` line and exit 1.
    match rezzer_limits::contain(std::panic::AssertUnwindSafe(|| {
        run(cli, registry, after_read, vision)
    })) {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => fail(&message),
        Err(panic) => fail(&format!("internal error: {panic}")),
    }
}

/// `e` without `derez` among its suggested subcommands, since clap suggests hidden
/// subcommands too. With other suggestions left, they stay; with none, the error reads as
/// clap's own for a subcommand that resembles nothing. Any other error is returned unchanged.
fn hide_suggestion(e: clap::Error) -> clap::Error {
    if e.kind() != ErrorKind::InvalidSubcommand {
        return e;
    }
    let Some(ContextValue::Strings(suggested)) = e.get(ContextKind::SuggestedSubcommand) else {
        return e;
    };
    if !suggested.iter().any(|s| s == "derez") {
        return e;
    }
    let others: Vec<String> = suggested
        .iter()
        .filter(|s| *s != "derez")
        .cloned()
        .collect();
    let mut out = clap::Error::new(ErrorKind::InvalidSubcommand).with_cmd(&Cli::command());
    if others.is_empty() {
        // As clap builds it when nothing is similar: the subcommand and the usage only.
        for kind in [ContextKind::InvalidSubcommand, ContextKind::Usage] {
            if let Some(value) = e.get(kind) {
                out.insert(kind, value.clone());
            }
        }
    } else {
        for (kind, value) in e.context() {
            let value = if kind == ContextKind::SuggestedSubcommand {
                ContextValue::Strings(others.clone())
            } else {
                value.clone()
            };
            out.insert(kind, value);
        }
    }
    out
}

fn run(
    cli: Cli,
    registry: Registry,
    after_read: fn(&std::path::Path),
    vision: Option<EngineLoader>,
) -> Result<ExitCode, String> {
    match cli.command {
        Command::Read(args) => {
            let mut config = load_config()?;
            if args.no_cache {
                config.cache = false;
            }
            if let Some(address) = &args.address {
                return read::navigate(&config, &args, address).map(|()| ExitCode::SUCCESS);
            }
            let code = read::run(config, registry, &args, vision)?;
            after_read(&args.path);
            Ok(code)
        }
        Command::Convert(args) => convert::run(load_config()?, registry, &args),
        Command::Overview(args) => {
            let config = load_config()?;
            nav::overview(&config, &args.dir, args.address.as_deref(), args.page)
        }
        Command::List(args) => {
            let config = load_config()?;
            nav::list(&config, &args.dir, args.address.as_deref(), args.page)
        }
        Command::Inspect { path } => inspect::run(load_config()?, registry, &path),
        Command::Formats => formats::run(&registry),
        Command::Model { command } => model::run(command, &load_config()?, vision.is_some()),
        Command::Mcp => mcp(load_config()?, registry, vision),
        Command::Skill => skill::run(),
        Command::Derez(args) => {
            derez::check(&args)?;
            derez::run(load_config()?, registry, &args)
        }
    }
}

/// How long `rezzer mcp` waits at exit for blocking work that is still running.
const MCP_SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Serves MCP on stdio until the client closes stdin. Errors go to stderr; stdout carries
/// only the protocol. One vision service serves the whole process: it loads the model on the
/// first vision call (a build without vision has no loader, and the option is never listed).
fn mcp(
    config: Config,
    registry: Registry,
    vision: Option<EngineLoader>,
) -> Result<ExitCode, String> {
    let service = std::sync::Arc::new(rezzer_pipeline::VisionService::new(
        vision,
        config.vision.clone(),
        rezzer_vision::VisionClock::real(),
    ));
    let pipeline = std::sync::Arc::new(
        rezzer_pipeline::Pipeline::new(config, registry).with_vision(service.clone()),
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the MCP server: {e}"))?;
    let served = runtime.block_on(rezzer_mcp::serve_stdio(pipeline, service));
    // Reads still running were told to stop; give them a short time, then exit anyway.
    runtime.shutdown_timeout(MCP_SHUTDOWN_WAIT);
    served.map_err(|e| format!("MCP server: {e}"))?;
    Ok(ExitCode::SUCCESS)
}

fn load_config() -> Result<Config, String> {
    Config::load().map_err(|e| e.to_string())
}

/// Prints `rezzer: <message>` as one line on stderr and returns exit code 1.
fn fail(message: &str) -> ExitCode {
    let line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let _ = writeln!(std::io::stderr(), "rezzer: {line}");
    ExitCode::FAILURE
}

/// Writes to stdout. A closed pipe (`rezzer read x | head`) is not an error worth a message.
fn print(text: &str) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(format!("cannot write to stdout: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggested(e: &clap::Error) -> Vec<String> {
        match e.get(ContextKind::SuggestedSubcommand) {
            Some(ContextValue::Strings(s)) => s.clone(),
            _ => Vec::new(),
        }
    }

    /// clap itself suggests `derez`; only `hide_suggestion` takes it out.
    #[test]
    fn clap_suggests_derez_and_hide_suggestion_drops_it() {
        let e = Cli::try_parse_from(["rezzer", "eread"]).unwrap_err();
        let before = suggested(&e);
        assert!(before.contains(&"derez".to_string()), "{before:?}");
        assert!(before.contains(&"read".to_string()), "{before:?}");
        assert_eq!(suggested(&hide_suggestion(e)), ["read"]);

        // `dere` is also close to the visible `overview`: that tip stays, `derez` goes. The
        // control is `overveiw`, for which clap itself suggests only `overview` (no
        // `hide_suggestion` involved), so the comparison does not depend on the function it
        // tests.
        let e = Cli::try_parse_from(["rezzer", "dere"]).unwrap_err();
        let before = suggested(&e);
        assert!(before.contains(&"derez".to_string()), "{before:?}");
        let e = hide_suggestion(e);
        assert_eq!(e.kind(), ErrorKind::InvalidSubcommand);
        assert_eq!(suggested(&e), ["overview"]);
        let control = Cli::try_parse_from(["rezzer", "overveiw"]).unwrap_err();
        assert_eq!(suggested(&control), ["overview"]);
        assert_eq!(
            e.render().to_string().replace("dere", "overveiw"),
            control.render().to_string()
        );

        // `deres` is close to `derez` only: clap suggests exactly that, and after the strip
        // the error must read as the one for a word of the same length that resembles nothing.
        let e = Cli::try_parse_from(["rezzer", "deres"]).unwrap_err();
        assert_eq!(suggested(&e), ["derez"]);
        let e = hide_suggestion(e);
        assert!(suggested(&e).is_empty());
        let none = Cli::try_parse_from(["rezzer", "zzzzz"]).unwrap_err();
        assert!(suggested(&none).is_empty());
        assert_eq!(
            e.render().to_string().replace("deres", "zzzzz"),
            none.render().to_string()
        );
    }

    #[test]
    fn debug_of_the_args_shows_no_account_address() {
        for args in [
            vec![
                "rezzer",
                "read",
                "m.eml",
                "--account-address",
                "secret.person@example.org",
            ],
            vec![
                "rezzer",
                "convert",
                "dir",
                "-o",
                "out",
                "--account-address",
                "secret.person@example.org",
            ],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            let shown = format!("{cli:?}");
            assert!(!shown.contains("secret"), "{shown}");
            assert!(shown.contains("account_addresses"), "{shown}");
        }
    }

    #[test]
    fn other_errors_pass_unchanged() {
        let e = Cli::try_parse_from(["rezzer", "rea"]).unwrap_err();
        let text = e.render().to_string();
        assert_eq!(hide_suggestion(e).render().to_string(), text);
        let e = Cli::try_parse_from(["rezzer", "read"]).unwrap_err();
        let text = e.render().to_string();
        assert_eq!(hide_suggestion(e).render().to_string(), text);
    }
}
