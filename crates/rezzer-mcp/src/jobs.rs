// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Conversion jobs of the MCP server: a folder or a ZIP archive converted into a collection
//! on a thread of its own, while the tools answer. `rez` starts a job, `job` reports, waits on
//! and cancels it. A job starts at once, so there is no queued state. The jobs live as long as
//! the server process; their ids are `job-1`, `job-2` and so on.

use std::collections::HashMap;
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

/// The running and finished jobs of one server process.
#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    jobs: Mutex<HashMap<String, Arc<Job>>>,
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
    progress: Arc<ProgressCell>,
    cancel: CancelToken,
    run: Mutex<Run>,
}

/// The run thread of a job, and once it is joined what it gave.
enum Run {
    Working(JoinHandle<Result<RunReport, ConvertError>>),
    Over(Result<RunReport, String>),
}

impl Jobs {
    pub fn new() -> Jobs {
        Jobs::default()
    }

    /// Plans the run (so a refused source or output fails here, and the address is known at
    /// once) and starts it on a thread of its own. The run stops when `opts.request.cancel` is
    /// set, by [`Jobs::cancel`] or [`Jobs::cancel_all`].
    pub fn start(
        &self,
        pipeline: Arc<Pipeline>,
        opts: ConvertOptions,
    ) -> Result<JobStarted, ConvertError> {
        let address = plan_run(&opts.source, &opts.output)?;
        let id = format!("job-{}", self.next.fetch_add(1, Ordering::SeqCst) + 1);
        let progress = Arc::clone(&opts.progress);
        let cancel = opts.request.cancel.clone();
        let output_dir = opts.output.to_string_lossy().into_owned();
        let handle = std::thread::Builder::new()
            .name(format!("rezzer-{id}"))
            .spawn(move || convert(&pipeline, &opts))
            .map_err(|e| ConvertError::Source(format!("cannot start the run: {e}")))?;
        let job = Job {
            output_dir,
            address: address.clone(),
            progress,
            cancel,
            run: Mutex::new(Run::Working(handle)),
        };
        self.lock().insert(id.clone(), Arc::new(job));
        Ok(JobStarted { id, address })
    }

    /// How the job `id` stands, or `None` for an id this server never gave.
    pub fn status(&self, id: &str) -> Option<JobStatus> {
        let job = self.lock().get(id).cloned()?;
        Some(job.status(id))
    }

    /// Asks the job `id` to stop: the run finishes or cuts the units in work and stores its
    /// state as stopped, so a later run on the same output resumes it. False for an unknown
    /// id. A job that is over stays as it is.
    pub fn cancel(&self, id: &str) -> bool {
        let Some(job) = self.lock().get(id).cloned() else {
            return false;
        };
        job.cancel.cancel();
        true
    }

    /// Asks every job to stop: called when the connection is over.
    pub fn cancel_all(&self) {
        for job in self.lock().values() {
            job.cancel.cancel();
        }
    }

    /// Waits until no job's run thread is working any more, at most `within`. True when all
    /// have ended. Called after [`Jobs::cancel_all`] when the connection is over, so the runs
    /// store their state as stopped before the process ends.
    pub fn wait_all(&self, within: Duration) -> bool {
        let jobs: Vec<Arc<Job>> = self.lock().values().cloned().collect();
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

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Job>>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Job {
    /// True while the run thread has not ended.
    fn is_working(&self) -> bool {
        let run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(&*run, Run::Working(handle) if !handle.is_finished())
    }

    fn status(&self, id: &str) -> JobStatus {
        let mut run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        if let Run::Working(handle) = &*run
            && handle.is_finished()
        {
            let Run::Working(handle) = std::mem::replace(&mut *run, Run::Over(Err(String::new())))
            else {
                unreachable!("checked above")
            };
            let outcome = match handle.join() {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err(INTERNAL_ERROR.to_string()),
            };
            *run = Run::Over(outcome);
        }
        // Taken after the join, so a finished run's snapshot holds its final counts.
        let progress = self.progress.snapshot();
        let (state, summary, message, address) = match &*run {
            Run::Working(_) => ("running", None, None, self.address.clone()),
            Run::Over(Ok(report)) => {
                let state = match report.status {
                    RunStatus::Done => "done",
                    RunStatus::Stopped if self.cancel.is_cancelled() => "cancelled",
                    // Running is never the end of a run that returned; read as failed.
                    RunStatus::Stopped | RunStatus::Failed | RunStatus::Running => "failed",
                };
                (
                    state,
                    Some(report.summary),
                    report.message.clone(),
                    report.address.clone(),
                )
            }
            Run::Over(Err(message)) => {
                ("failed", None, Some(message.clone()), self.address.clone())
            }
        };
        JobStatus {
            id: id.to_string(),
            state,
            output_dir: self.output_dir.clone(),
            address,
            progress,
            summary,
            message,
        }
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
