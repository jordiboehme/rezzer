// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `rezzer convert <SOURCE> -o <DIR>`: a folder, a ZIP archive or an mbox file into a
//! collection. The summary line names the mails, attachments and copies when there is mail.
//!
//! The run works on its own thread. This thread shows the progress on stderr until the run
//! is finished, then prints the summary on stdout. A thread of its own waits for Ctrl-C: the
//! first one asks the run to stop after the files in work, a second one ends the process at
//! once. Both are safe, since a unit is placed by a rename only once it is whole and the
//! journal names only placed units.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rezzer_collection::{
    ConvertError, ConvertOptions, ConvertSource, ProgressCell, ProgressLine, RunReport, RunStatus,
    TestHooks, convert, default_workers, summary_line,
};
use rezzer_model::Registry;
use rezzer_pipeline::{CancelToken, Config, Pipeline, Request};

use crate::{ConvertArgs, print};

/// What a stopped run says on stderr.
const STOPPED: &str = "stopped; run the same command again to resume";

/// The progress phase of a run that has not begun its walk yet.
const PLANNING: &str = "planning";

/// How often the progress is looked at. The line itself is shown at most four times a second
/// on a terminal and every ten seconds otherwise ([`ProgressLine`]); this only bounds how late
/// a due line and the end of the run are seen.
const POLL_EVERY: Duration = Duration::from_millis(100);

/// The phase the last progress line of a run that did not end as done shows.
const STOPPED_PHASE: &str = "stopped";

/// The test gate: `<n>:<folder>` parks the read of the nth unit until `<folder>/go` exists or
/// the run is stopped, and says so with `<folder>/parked`; `end:<folder>` parks the CLI the
/// same way once the run is over and the CLI has claimed its ending. The tests of a killed and a stopped
/// run use it, so they stop the run at a known unit and never race with it. Only a debug
/// build (the one `cargo test` builds) looks at it; a release build never parks a read,
/// whatever the environment says.
const PAUSE_VAR: &str = "REZZER_TEST_PAUSE_AT";

/// How often a read parked at the test gate looks for its way out. Only tests wait there.
const GATE_POLL: Duration = Duration::from_millis(1);

/// What the Ctrl-C handler does: asks the run to stop. The workers finish or cut the units in
/// work, the run stores its state as stopped and ends.
pub(crate) fn on_stop(cancel: &CancelToken) {
    cancel.cancel();
}

pub(crate) fn run(
    config: Config,
    registry: Registry,
    args: &ConvertArgs,
) -> Result<ExitCode, String> {
    let pipeline = Pipeline::new(config, registry);
    let request = Request {
        part_size: args.part_size,
        table_style: args.table_style,
        notes: args.notes,
        account_addresses: crate::account_addresses(&args.account_addresses),
        ..Request::default()
    };
    let cancel = request.cancel.clone();
    let pause = if cfg!(debug_assertions) {
        std::env::var(PAUSE_VAR).ok()
    } else {
        None
    };
    let hooks = test_hooks(pause.as_deref(), &cancel)?;
    let opts = ConvertOptions {
        source: ConvertSource::Path(args.source.clone()),
        output: args.output_dir.clone(),
        request,
        workers: args.jobs.unwrap_or_else(default_workers),
        include_hidden: args.include_hidden,
        progress: Arc::new(ProgressCell::new()),
        hooks,
    };
    let ending = Arc::new(Ending::default());
    listen_for_stop(cancel, ending.clone())?;
    let stderr = std::io::stderr();
    let show = (!args.quiet).then(|| stderr.is_terminal());
    let result = watch(&pipeline, &opts, show, &ending, &mut stderr.lock());
    if !ending.claim() {
        // A second Ctrl-C came first: its handler prints the stopped line and ends the
        // process, so nothing more is said here.
        loop {
            std::thread::park();
        }
    }
    if let Some(folder) = end_gate(pause.as_deref()) {
        park_at(&folder, &CancelToken::default());
    }
    finish(&result.map_err(|e| e.to_string())?)
}

/// The hooks of a run: the test gate ([`PAUSE_VAR`]) when `pause` is given in a debug build,
/// else none.
fn test_hooks(pause: Option<&str>, cancel: &CancelToken) -> Result<TestHooks, String> {
    let Some(value) = pause.filter(|_| cfg!(debug_assertions)) else {
        return Ok(TestHooks::default());
    };
    if end_gate(pause).is_some() {
        return Ok(TestHooks::default());
    }
    let bad = || {
        format!("{PAUSE_VAR} must be <n>:<folder> with n from 1 on or end:<folder>, not {value:?}")
    };
    let (n, folder) = value.split_once(':').ok_or_else(bad)?;
    let n: u64 = n.parse().ok().filter(|n| *n > 0).ok_or_else(bad)?;
    let folder = PathBuf::from(folder);
    let cancel = cancel.clone();
    let seen = AtomicU64::new(0);
    Ok(TestHooks {
        before_read: Some(Arc::new(move |_: &str| {
            if seen.fetch_add(1, Ordering::SeqCst) + 1 != n {
                return;
            }
            park_at(&folder, &cancel);
        })),
        ..TestHooks::default()
    })
}

/// The folder of the test gate `end:<folder>` in a debug build: the CLI parks there once the
/// run is over and it has claimed the ending, before the summary.
fn end_gate(pause: Option<&str>) -> Option<PathBuf> {
    let folder = pause
        .filter(|_| cfg!(debug_assertions))?
        .strip_prefix("end:")?;
    Some(PathBuf::from(folder))
}

/// Parks at the test gate in `folder`: says so with `folder/parked`, then waits until
/// `folder/go` exists or `cancel` is cancelled.
fn park_at(folder: &std::path::Path, cancel: &CancelToken) {
    let _ = std::fs::write(folder.join("parked"), b"");
    while !folder.join("go").exists() && !cancel.is_cancelled() {
        std::thread::sleep(GATE_POLL);
    }
}

/// Who ends the process: the main thread when the run is over, or the second Ctrl-C. Only one
/// of them prints the stopped line.
#[derive(Debug, Default)]
struct Ending {
    claimed: AtomicBool,
    /// A progress line on a terminal has no newline yet.
    line_open: AtomicBool,
}

impl Ending {
    /// True for the first caller only.
    fn claim(&self) -> bool {
        !self.claimed.swap(true, Ordering::SeqCst)
    }
}

/// What a second Ctrl-C prints before it ends the process: the stopped line, after a newline
/// when a progress line is open on the terminal. `None` when the main thread is ending the
/// run already and prints the stopped line itself.
fn second_stop(ending: &Ending) -> Option<String> {
    if !ending.claim() {
        return None;
    }
    let newline = if ending.line_open.load(Ordering::SeqCst) {
        "\n"
    } else {
        ""
    };
    Some(format!("{newline}rezzer: {STOPPED}\n"))
}

/// What a Ctrl-C does.
#[derive(Debug, PartialEq, Eq)]
enum Signaled {
    /// Ask the run to stop.
    Stop,
    /// End the process with 1 at once, after printing the line, if any.
    Exit(Option<String>),
}

/// What a Ctrl-C does: the first one asks the run to stop, a second one ends the process with
/// the stopped line ([`second_stop`]). Once the main thread has claimed the ending, any Ctrl-C
/// ends the process with 1 and prints nothing more, so a summary stuck on a full stdout pipe
/// cannot keep the process alive. The handler claims the ending only to exit, so a claim it
/// sees is the main thread's.
fn on_signal(ending: &Ending, first: bool) -> Signaled {
    if ending.claimed.load(Ordering::SeqCst) {
        return Signaled::Exit(None);
    }
    if first {
        return Signaled::Stop;
    }
    Signaled::Exit(second_stop(ending))
}

/// Starts the thread that waits for Ctrl-C. The handler is in place when this returns, so a
/// Ctrl-C from then on stops the run the safe way. The thread is never joined: it ends with
/// the process.
fn listen_for_stop(cancel: CancelToken, ending: Arc<Ending>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot wait for Ctrl-C: {e}"))?;
    let mut signal = {
        let _in = runtime.enter();
        Interrupts::new().map_err(|e| format!("cannot wait for Ctrl-C: {e}"))?
    };
    std::thread::Builder::new()
        .name("rezzer-ctrl-c".to_string())
        .spawn(move || {
            runtime.block_on(async move {
                let mut first = true;
                while signal.recv().await.is_some() {
                    match on_signal(&ending, first) {
                        Signaled::Stop => on_stop(&cancel),
                        // Once a handler is in place the system's own Ctrl-C (end the
                        // process) is gone, so it is ended here.
                        Signaled::Exit(line) => {
                            if let Some(line) = line {
                                let _ = std::io::stderr().write_all(line.as_bytes());
                            }
                            std::process::exit(1);
                        }
                    }
                    first = false;
                }
            });
        })
        .map_err(|e| format!("cannot wait for Ctrl-C: {e}"))?;
    Ok(())
}

/// Ctrl-C as a stream. Unlike `tokio::signal::ctrl_c()`, which sets its handler only when it
/// is first polled, these set it when they are made, and they keep it between two signals.
#[cfg(unix)]
struct Interrupts(tokio::signal::unix::Signal);

#[cfg(unix)]
impl Interrupts {
    fn new() -> std::io::Result<Interrupts> {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map(Interrupts)
    }

    async fn recv(&mut self) -> Option<()> {
        self.0.recv().await
    }
}

#[cfg(windows)]
struct Interrupts(tokio::signal::windows::CtrlC);

#[cfg(windows)]
impl Interrupts {
    fn new() -> std::io::Result<Interrupts> {
        tokio::signal::windows::ctrl_c().map(Interrupts)
    }

    async fn recv(&mut self) -> Option<()> {
        self.0.recv().await
    }
}

/// Runs `opts` on a thread of its own and shows its progress on `err` while it works: as one
/// line rewritten in place when `show` is `Some(true)` (a terminal), as plain lines when it is
/// `Some(false)`, not at all when it is `None`. Once the run has a report, the last line shown
/// holds its final counts.
fn watch(
    pipeline: &Pipeline,
    opts: &ConvertOptions,
    show: Option<bool>,
    ending: &Arc<Ending>,
    err: &mut impl Write,
) -> Result<RunReport, ConvertError> {
    let mut shown = Shown::new(show, ending.clone());
    let started = Instant::now();
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("rezzer-convert".to_string())
            .spawn_scoped(scope, || convert(pipeline, opts))
            .map_err(|e| ConvertError::Source(format!("cannot start the run: {e}")))?;
        while !(opts.progress.finished() || worker.is_finished()) {
            let p = opts.progress.snapshot();
            // The plan checks the source, the output and the lock and may refuse the run: no
            // line before the walk, so a refused run says only why.
            if !matches!(p.phase.as_str(), "" | PLANNING) {
                shown.offer(started.elapsed(), &p, false, err);
            }
            std::thread::sleep(POLL_EVERY);
        }
        let result = match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        // The run is over, so this snapshot holds the final counts. A run that gave an error
        // shows none: the error says it all. A run that did not end as done says so.
        if let Ok(report) = &result {
            let mut p = opts.progress.snapshot();
            if report.status != RunStatus::Done {
                p.phase = STOPPED_PHASE.to_string();
            }
            shown.offer(started.elapsed(), &p, true, err);
        }
        shown.end(err);
        result
    })
}

/// The progress lines shown so far.
struct Shown {
    show: Option<bool>,
    line: Option<ProgressLine>,
    /// The last line shown, so the final one is not shown twice.
    last: Option<String>,
    /// Told whether a line is open on the terminal.
    ending: Arc<Ending>,
}

impl Shown {
    fn new(show: Option<bool>, ending: Arc<Ending>) -> Shown {
        Shown {
            show,
            line: show.map(ProgressLine::new),
            last: None,
            ending,
        }
    }

    /// Shows the line for `p` when one is due, and always when `last` is set (then without
    /// an ETA).
    fn offer(
        &mut self,
        now: Duration,
        p: &rezzer_collection::Progress,
        last: bool,
        err: &mut impl Write,
    ) {
        let (Some(terminal), Some(line)) = (self.show, self.line.as_mut()) else {
            return;
        };
        // A finished or stopped run has nothing left: its last count's ETA would say
        // "about 0 s left".
        let ended;
        let p = if last {
            ended = rezzer_collection::Progress {
                eta_seconds: None,
                ..p.clone()
            };
            &ended
        } else {
            p
        };
        let mut text = line.offer(now, p);
        if text.is_none() && last {
            // The throttle holds the line back; a new line's first offer always gives one.
            text = ProgressLine::new(terminal).offer(now, p);
        }
        let Some(text) = text else {
            return;
        };
        if self.last.as_deref() == Some(text.as_str()) {
            return;
        }
        // A failed write to stderr is not worth stopping the run for.
        let _ = if terminal {
            // Spaces clear what is left of a longer line before.
            let width = self.last.as_ref().map_or(0, |l| l.chars().count());
            let pad = width.saturating_sub(text.chars().count());
            self.ending.line_open.store(true, Ordering::SeqCst);
            write!(err, "\r{text}{}", " ".repeat(pad))
        } else {
            writeln!(err, "{text}")
        };
        let _ = err.flush();
        self.last = Some(text);
    }

    /// Ends the line on a terminal, so what follows starts on a line of its own.
    fn end(&mut self, err: &mut impl Write) {
        if self.show == Some(true) && self.last.is_some() {
            let _ = writeln!(err);
            let _ = err.flush();
            self.ending.line_open.store(false, Ordering::SeqCst);
        }
    }
}

/// The exit code of a run: 0 when every unit is complete and nothing is not read, 2 when a
/// unit is partial or failed or something is not read, 1 when the run did not end as done.
fn exit_code(report: &RunReport) -> u8 {
    let s = &report.summary;
    match report.status {
        RunStatus::Done if s.partial == 0 && s.failed == 0 && s.not_read == 0 => 0,
        RunStatus::Done => 2,
        RunStatus::Running | RunStatus::Stopped | RunStatus::Failed => 1,
    }
}

/// Says how the run ended: its message on stderr, the summary on stdout, and the stopped
/// line on stderr when it did not end as done.
fn finish(report: &RunReport) -> Result<ExitCode, String> {
    if let Some(message) = &report.message {
        let line = message.split_whitespace().collect::<Vec<_>>().join(" ");
        let _ = writeln!(std::io::stderr(), "rezzer: {line}");
    }
    print(&format!(
        "{}\n",
        summary_line(&report.address, &report.summary)
    ))?;
    if report.status != RunStatus::Done {
        return Err(STOPPED.to_string());
    }
    Ok(ExitCode::from(exit_code(report)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn pipeline() -> Pipeline {
        let mut registry = Registry::new();
        registry.register(Box::new(rezzer_read_text::TextReader));
        let config = Config {
            cache: false,
            ..Config::default()
        };
        Pipeline::new(config, registry)
    }

    fn options(src: &std::path::Path, out: &std::path::Path, request: Request) -> ConvertOptions {
        ConvertOptions {
            source: ConvertSource::Path(src.to_path_buf()),
            output: out.to_path_buf(),
            request,
            workers: 1,
            include_hidden: false,
            progress: Arc::new(ProgressCell::new()),
            hooks: TestHooks::default(),
        }
    }

    /// The longest time the read hook waits for the stop. It only ends a test that would
    /// hang; the hook leaves as soon as the stop is there.
    const WAIT_AT_MOST: Duration = Duration::from_secs(300);

    #[test]
    fn the_stop_handler_cancels_and_the_run_ends_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(src.join(name), "Some text.\n").unwrap();
        }
        let out = dir.path().join("out");
        let request = Request::default();
        let token = request.cancel.clone();
        let (reached, wait) = mpsc::channel::<()>();
        let stop = token.clone();
        let mut opts = options(&src, &out, request);
        opts.hooks.before_read = Some(Arc::new(move |_: &str| {
            let _ = reached.send(());
            let start = Instant::now();
            while !stop.is_cancelled() {
                assert!(start.elapsed() < WAIT_AT_MOST, "no stop came");
                std::thread::yield_now();
            }
        }));
        let p = pipeline();
        let mut shown = Vec::new();
        let ending = Arc::new(Ending::default());
        let report = std::thread::scope(|scope| {
            let run = scope.spawn(|| watch(&p, &opts, Some(false), &ending, &mut shown));
            // A run that ends before its first read (an error) would leave this wait without
            // end: the hook that sends lives on in `opts`.
            loop {
                match wait.recv_timeout(Duration::from_millis(20)) {
                    Ok(()) => break,
                    Err(_) if run.is_finished() => {
                        panic!(
                            "the run ended before a read: {:?}",
                            run.join().unwrap().err()
                        )
                    }
                    Err(_) => {}
                }
            }
            on_stop(&token);
            run.join().unwrap()
        })
        .unwrap();
        assert_eq!(report.status, RunStatus::Stopped);
        assert_eq!(exit_code(&report), 1);
        let tmp = std::fs::read_dir(report.run_dir.join(".rezzer/tmp")).unwrap();
        assert_eq!(tmp.count(), 0);
        // The last line shown holds the final counts, and says the run stopped.
        let shown = String::from_utf8(shown).unwrap();
        let last = shown.lines().last().unwrap();
        assert!(last.starts_with("stopped: "), "{shown}");
        let p = opts.progress.snapshot();
        assert!(
            last.ends_with(&format!(
                "{} unchanged, {} not read",
                p.unchanged, p.not_read
            )),
            "{shown}"
        );
    }

    #[test]
    fn exit_codes_follow_the_counts_and_the_status() {
        let report = |status, f: fn(&mut rezzer_collection::Summary)| {
            let mut summary = rezzer_collection::Summary::default();
            f(&mut summary);
            RunReport {
                run_dir: std::path::PathBuf::new(),
                address: "src".to_string(),
                summary,
                status,
                message: None,
                spills: 0,
            }
        };
        assert_eq!(exit_code(&report(RunStatus::Done, |s| s.read = 3)), 0);
        assert_eq!(exit_code(&report(RunStatus::Done, |s| s.partial = 1)), 2);
        assert_eq!(exit_code(&report(RunStatus::Done, |s| s.failed = 1)), 2);
        assert_eq!(exit_code(&report(RunStatus::Done, |s| s.not_read = 1)), 2);
        for status in [RunStatus::Stopped, RunStatus::Failed, RunStatus::Running] {
            assert_eq!(exit_code(&report(status, |s| s.read = 3)), 1);
        }
    }

    #[test]
    fn a_terminal_line_is_rewritten_in_place_and_ends_with_a_new_line() {
        let mut out = Vec::new();
        let mut shown = Shown::new(Some(true), Arc::default());
        let mut p = rezzer_collection::Progress {
            phase: "reading".to_string(),
            total: Some(100),
            done: 10,
            ..Default::default()
        };
        shown.offer(Duration::ZERO, &p, false, &mut out);
        // Within the throttle: nothing.
        p.done = 11;
        shown.offer(Duration::from_millis(100), &p, false, &mut out);
        // The end is always shown, here shorter than the line before.
        p.phase = "done".to_string();
        p.done = 100;
        p.eta_seconds = Some(0);
        shown.offer(Duration::from_millis(150), &p, true, &mut out);
        shown.end(&mut out);
        let a = "reading: 10 of 100 items, 0 unchanged, 0 not read";
        let b = "done: 100 of 100 items, 0 unchanged, 0 not read";
        let pad = " ".repeat(a.len() - b.len());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("\r{a}\r{b}{pad}\n")
        );
    }

    #[test]
    fn quiet_shows_nothing() {
        let mut out = Vec::new();
        let mut shown = Shown::new(None, Arc::default());
        shown.offer(Duration::ZERO, &Default::default(), true, &mut out);
        shown.end(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_stopped_line_comes_once() {
        // A second Ctrl-C before the run is over: the handler prints it, the main thread
        // then says nothing.
        let ending = Ending::default();
        assert_eq!(
            second_stop(&ending).as_deref(),
            Some("rezzer: stopped; run the same command again to resume\n")
        );
        assert!(!ending.claim());
        // A second Ctrl-C after the main thread began to end the run: nothing from it.
        let ending = Ending::default();
        assert!(ending.claim());
        assert_eq!(second_stop(&ending), None);
        // An open line on a terminal is ended first.
        let ending = Ending::default();
        ending.line_open.store(true, Ordering::SeqCst);
        assert!(
            second_stop(&ending)
                .unwrap()
                .starts_with("\nrezzer: stopped")
        );
    }

    #[test]
    fn a_terminal_line_is_open_until_it_ends() {
        let ending = Arc::new(Ending::default());
        let mut shown = Shown::new(Some(true), ending.clone());
        let mut out = Vec::new();
        shown.offer(Duration::ZERO, &Default::default(), false, &mut out);
        assert!(ending.line_open.load(Ordering::SeqCst));
        shown.end(&mut out);
        assert!(!ending.line_open.load(Ordering::SeqCst));
        // Plain lines are never open.
        let ending = Arc::new(Ending::default());
        let mut shown = Shown::new(Some(false), ending.clone());
        shown.offer(Duration::ZERO, &Default::default(), false, &mut out);
        assert!(!ending.line_open.load(Ordering::SeqCst));
    }

    /// The test gate is honoured only by a debug build. Run with `--release`, this checks that
    /// a release build ignores it.
    #[test]
    fn only_a_debug_build_has_the_test_gate() {
        let hooks = test_hooks(Some("1:/nowhere"), &CancelToken::default()).unwrap();
        assert_eq!(hooks.before_read.is_some(), cfg!(debug_assertions));
        assert!(
            test_hooks(None, &CancelToken::default())
                .unwrap()
                .before_read
                .is_none()
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_gate_parks_the_nth_read_until_go_or_a_stop() {
        fn wait_for(path: &std::path::Path) {
            let start = Instant::now();
            while !path.exists() {
                assert!(start.elapsed() < WAIT_AT_MOST, "never parked");
                std::thread::yield_now();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let value = format!("2:{}", dir.path().display());
        let cancel = CancelToken::default();
        let hooks = test_hooks(Some(&value), &cancel).unwrap();
        let hook = hooks.before_read.unwrap();
        hook("a");
        assert!(!dir.path().join("parked").exists());
        std::thread::scope(|scope| {
            let second = scope.spawn(|| hook("b"));
            wait_for(&dir.path().join("parked"));
            assert!(!second.is_finished());
            std::fs::write(dir.path().join("go"), b"").unwrap();
            second.join().unwrap();
        });
        hook("c");

        let dir = tempfile::tempdir().unwrap();
        let value = format!("1:{}", dir.path().display());
        let hooks = test_hooks(Some(&value), &cancel).unwrap();
        let hook = hooks.before_read.unwrap();
        std::thread::scope(|scope| {
            let first = scope.spawn(|| hook("a"));
            wait_for(&dir.path().join("parked"));
            on_stop(&cancel);
            first.join().unwrap();
        });

        for bad in ["", "0:/x", "x:/x", "3"] {
            let Err(err) = test_hooks(Some(bad), &CancelToken::default()) else {
                panic!("{bad:?} was taken");
            };
            assert!(err.starts_with(PAUSE_VAR), "{err}");
        }
    }

    #[test]
    fn a_ctrl_c_after_the_main_thread_claimed_the_ending_exits_silently() {
        let stopped = "rezzer: stopped; run the same command again to resume\n";
        // While the run works: stop first, then end with the stopped line.
        let ending = Ending::default();
        assert_eq!(on_signal(&ending, true), Signaled::Stop);
        assert_eq!(
            on_signal(&ending, false),
            Signaled::Exit(Some(stopped.to_string()))
        );
        // Once the main thread ends the run: any Ctrl-C ends the process, saying nothing.
        for first in [true, false] {
            let ending = Ending::default();
            assert!(ending.claim());
            assert_eq!(on_signal(&ending, first), Signaled::Exit(None));
        }
    }
}
