// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Conversion jobs of the MCP server: a folder or a ZIP archive converted into a collection
//! on a thread of its own, while the tools answer. `rez` starts a job, `job` reports, waits on
//! and cancels it. A job starts at once, so there is no queued state. The jobs live as long as
//! the server process; their ids are `job-1`, `job-2` and so on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rezzer_collection::{
    ConvertError, ConvertOptions, Progress, ProgressCell, ProgressLine, RunReport, RunStatus,
    Summary, convert, plan_run,
};
use rezzer_pipeline::{CancelToken, Pipeline};
use serde::Serialize;

/// How often [`Jobs::wait_all`] looks whether the run threads have ended. Only bounds how
/// late the end of the server sees them.
const WAIT_ALL_STEP: Duration = Duration::from_millis(10);

/// The message of a job whose run thread ended with a panic.
const INTERNAL_ERROR: &str = "the run stopped with an internal error";

/// The most jobs this server runs at once. Each job reads with `default_workers()` threads (one
/// per core) and holds up to `2 * workers + 1` archive members of up to 64 MiB in memory: two
/// jobs keep every core busy twice over already, so a third would only share the same cores
/// and add its memory. Two and not one, so an agent can look at a small folder while a large
/// one converts. A start past it is refused with a message; a job that ended frees its place.
pub const MAX_RUNNING_JOBS: usize = 2;

/// The message of a start refused because the connection is over.
const STOPPING: &str = "the server is stopping: no new job is started";

/// The running and finished jobs of one server process.
#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    state: Mutex<State>,
}

/// The jobs, and whether [`Jobs::cancel_all`] closed the set: one lock for both, so a start
/// either comes before the close (and is cancelled with the rest) or is refused.
#[derive(Default)]
struct State {
    closed: bool,
    jobs: HashMap<String, Arc<Job>>,
}

/// A job that was started: its id and the run's address (the run folder's name in the
/// output folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStarted {
    pub id: String,
    pub address: String,
}

/// How a job stands, as the `job` tool returns it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobStatus {
    /// The job id, for example `job-1`.
    pub id: String,
    /// `running`, `done`, `failed` or `cancelled`.
    pub state: &'static str,
    /// The output folder the run folder is in, as the call gave it.
    pub output_dir: String,
    /// The run's address: the run folder's name in `output_dir`.
    pub address: String,
    /// How far the run is.
    pub progress: Progress,
    /// The counts of the run, once it is over and got as far as its walk.
    pub summary: Option<Summary>,
    /// Why the run failed or stopped, or what it has to say about its end.
    pub message: Option<String>,
}

impl JobStatus {
    /// True once the job will not change any more.
    pub fn is_over(&self) -> bool {
        self.state != "running"
    }
}

struct Job {
    output_dir: String,
    address: String,
    /// The run folder, its output folder resolved, so two names of one folder are one.
    run_dir: PathBuf,
    progress: Arc<ProgressCell>,
    cancel: CancelToken,
    run: Mutex<Run>,
}

/// The run thread of a job, and once it is joined how the job ended. The end is decided once,
/// at the join: a cancel that comes later changes nothing.
enum Run {
    Working(JoinHandle<Result<RunReport, ConvertError>>),
    Over(End),
}

/// How a job ended.
struct End {
    state: &'static str,
    summary: Option<Summary>,
    message: Option<String>,
    address: Option<String>,
}

impl Jobs {
    pub fn new() -> Jobs {
        Jobs::default()
    }

    /// Plans the run (so a refused source or output fails here, and the address is known at
    /// once) and starts it on a thread of its own. The run stops when `opts.request.cancel` is
    /// set, by [`Jobs::cancel`] or [`Jobs::cancel_all`]. After [`Jobs::cancel_all`] every start
    /// is refused.
    pub fn start(
        &self,
        pipeline: Arc<Pipeline>,
        opts: ConvertOptions,
    ) -> Result<JobStarted, ConvertError> {
        let address = plan_run(&opts.source, &opts.output)?;
        let progress = Arc::clone(&opts.progress);
        let cancel = opts.request.cancel.clone();
        let output_dir = opts.output.to_string_lossy().into_owned();
        let run_dir = resolved(&opts.output).join(&address);
        // Held until the job is in the set, so `cancel_all` sees it or this start sees the
        // close, and two starts never pass the checks below together.
        let mut state = self.lock();
        if state.closed {
            return Err(ConvertError::Source(STOPPING.to_string()));
        }
        let working: Vec<&Arc<Job>> = state.jobs.values().filter(|j| j.is_working()).collect();
        // Refused here, with the words the CLI uses for a held output, instead of a job that
        // starts and fails on the lock of its run folder.
        if working.iter().any(|job| job.run_dir == run_dir) {
            return Err(ConvertError::Locked { run: run_dir });
        }
        if working.len() >= MAX_RUNNING_JOBS {
            return Err(ConvertError::Source(format!(
                "this server already runs {MAX_RUNNING_JOBS} jobs, the most it runs at once; \
                 wait for one to end (call job with wait_seconds) or cancel one, then call rez \
                 again"
            )));
        }
        let id = format!("job-{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        let handle = std::thread::Builder::new()
            .name(format!("rezzer-{id}"))
            .spawn(move || convert(&pipeline, &opts))
            .map_err(|e| ConvertError::Source(format!("cannot start the run: {e}")))?;
        let job = Job {
            output_dir,
            address: address.clone(),
            run_dir,
            progress,
            cancel,
            run: Mutex::new(Run::Working(handle)),
        };
        state.jobs.insert(id.clone(), Arc::new(job));
        Ok(JobStarted { id, address })
    }

    /// How the job `id` stands, or `None` for an id this server never gave.
    pub fn status(&self, id: &str) -> Option<JobStatus> {
        let job = self.lock().jobs.get(id).cloned()?;
        Some(job.status(id))
    }

    /// Asks the job `id` to stop: the run finishes or cuts the units in work and stores its
    /// state as stopped, so a later run on the same output resumes it. False for an unknown
    /// id. A job that is over stays as it is.
    pub fn cancel(&self, id: &str) -> bool {
        let Some(job) = self.lock().jobs.get(id).cloned() else {
            return false;
        };
        job.cancel();
        true
    }

    /// Asks every job to stop and refuses new ones: called when the connection is over.
    pub fn cancel_all(&self) {
        let mut state = self.lock();
        state.closed = true;
        for job in state.jobs.values() {
            job.cancel();
        }
    }

    /// Waits until no job's run thread is working any more, at most `within`. True when all
    /// have ended. Called after [`Jobs::cancel_all`] when the connection is over, so the runs
    /// store their state as stopped before the process ends.
    pub fn wait_all(&self, within: Duration) -> bool {
        let jobs: Vec<Arc<Job>> = self.lock().jobs.values().cloned().collect();
        let end = Instant::now() + within;
        loop {
            if !jobs.iter().any(|job| job.is_working()) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(WAIT_ALL_STEP);
        }
    }

    /// The run folders of the jobs whose run thread still works, sorted.
    pub fn still_working(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = self
            .lock()
            .jobs
            .values()
            .filter(|job| job.is_working())
            .map(|job| job.run_dir.clone())
            .collect();
        folders.sort();
        folders
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Job {
    /// True while the run thread has not ended.
    fn is_working(&self) -> bool {
        let run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(&*run, Run::Working(handle) if !handle.is_finished())
    }

    /// Asks the run to stop while its thread works. A run that has ended is not touched, so a
    /// run that stopped on its own is never read as cancelled.
    fn cancel(&self) {
        let run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(&*run, Run::Working(handle) if !handle.is_finished()) {
            self.cancel.cancel();
        }
    }

    fn status(&self, id: &str) -> JobStatus {
        let mut run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        if let Run::Working(handle) = &*run
            && handle.is_finished()
        {
            let Run::Working(handle) = std::mem::replace(
                &mut *run,
                Run::Over(End {
                    state: "failed",
                    summary: None,
                    message: None,
                    address: None,
                }),
            ) else {
                unreachable!("checked above")
            };
            *run = Run::Over(self.end(handle.join()));
        }
        // Taken after the join, so a finished run's snapshot holds its final counts.
        let progress = self.progress.snapshot();
        let (state, summary, message, address) = match &*run {
            Run::Working(_) => ("running", None, None, None),
            Run::Over(end) => (
                end.state,
                end.summary,
                end.message.clone(),
                end.address.clone(),
            ),
        };
        JobStatus {
            id: id.to_string(),
            state,
            output_dir: self.output_dir.clone(),
            address: address.unwrap_or_else(|| self.address.clone()),
            progress,
            summary,
            message,
        }
    }

    /// How the job ended, from what its run thread gave. Decided once, right after the join:
    /// the run stopped by a cancel only if the cancel was asked while it worked (see
    /// [`Job::cancel`]).
    fn end(&self, joined: std::thread::Result<Result<RunReport, ConvertError>>) -> End {
        match joined {
            Ok(Ok(report)) => End {
                state: match report.status {
                    RunStatus::Done => "done",
                    RunStatus::Stopped if self.cancel.is_cancelled() => "cancelled",
                    // Running is never the end of a run that returned; read as failed.
                    RunStatus::Stopped | RunStatus::Failed | RunStatus::Running => "failed",
                },
                summary: Some(report.summary),
                message: report.message,
                address: Some(report.address),
            },
            Ok(Err(e)) => End {
                state: "failed",
                summary: None,
                message: Some(e.to_string()),
                address: None,
            },
            Err(_) => End {
                state: "failed",
                summary: None,
                message: Some(INTERNAL_ERROR.to_string()),
                address: None,
            },
        }
    }
}

/// The one stderr line the server writes when jobs did not stop within `within` at the end of
/// the connection: the run folders still working, which may stay marked as running. `None`
/// when all stopped.
pub fn stop_wait_line(folders: &[PathBuf], within: Duration) -> Option<String> {
    if folders.is_empty() {
        return None;
    }
    let list: Vec<String> = folders
        .iter()
        .map(|f| f.display().to_string().replace(['\n', '\r'], " "))
        .collect();
    Some(format!(
        "rezzer: these runs were still working {} seconds after they were told to stop, and may \
         stay marked as running: {}; a later run on the same source and output resumes them",
        within.as_secs(),
        list.join(", ")
    ))
}

/// `path` with its nearest existing folder resolved (links, `..`, letter case as the file
/// system has it) and the rest joined as given: an output folder that a job makes later still
/// gets the name it will have.
fn resolved(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return rezzer_pipeline::strip_verbatim(real);
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => resolved(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// One line on how far a run is, for a progress notification and the `job` text:
/// `reading: 3 of 5 items, 2 unchanged, 0 not read`.
pub fn progress_line(p: &Progress) -> String {
    // A new line keeper always gives a line on its first offer.
    ProgressLine::new(true)
        .offer(Duration::ZERO, p)
        .unwrap_or_default()
}

/// The text of a `job` answer.
pub fn status_text(s: &JobStatus) -> String {
    let how = match &s.summary {
        Some(summary) => rezzer_collection::summary_line(&s.address, summary),
        None => progress_line(&s.progress),
    };
    let mut text = format!("{} {}: {how}", s.id, s.state);
    if let Some(message) = &s.message {
        text.push_str(&format!("\n{message}"));
    }
    text.push_str(&format!("\nThe run is {} in {}.", s.address, s.output_dir));
    match s.state {
        "done" => text.push_str(" Use overview, list and read to look at it."),
        "cancelled" | "failed" => {
            text.push_str(" Call rez again with the same path and output_dir to resume it.")
        }
        _ => {}
    }
    text.push('\n');
    text
}
