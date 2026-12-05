// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine service: loads the model on first use, runs one job at a time and drops the
//! engine after a long idle time.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pagevision::model::ModelFiles;
use rezzer_limits::CancelToken;

use crate::{
    EngineLoader, InstallState, ProgressFn, StepOptions, VisionClock, VisionConfig, VisionEngine,
    VisionError, VisionProgress, check_memory, install_state, model_need, models_dir,
};

/// What a job that waits for another one reports, once.
pub const WAITING: &str = "waiting for another vision job";

/// How long a loaded engine may sit unused before [`VisionService::unload_if_idle`] drops it.
/// The model takes about 3.4 GB; a vision run is usually followed by more within minutes (the
/// agent reads a page, then asks for the next), and a load costs a few seconds, so ten minutes
/// keeps the engine for a working session and gives the memory back after it.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(600);

/// Measures the memory a load may use; [`crate::available_memory`] by default.
pub type MemoryProbe = fn() -> Option<u64>;

type Slot = Option<Box<dyn VisionEngine>>;

/// The engine and whether a job holds it.
#[derive(Default)]
struct State {
    /// The loaded engine, when no job holds it.
    engine: Slot,
    /// A job holds the engine (or loads it).
    busy: bool,
    /// When the last job ended, on the service's clock.
    last_used: Duration,
}

/// The state and the signal that it changed: a job gave the engine back, or a waiting job was
/// cancelled.
#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is valid after any panic: the turn guard sets it before it unwinds.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The engine of one process: loaded by the first job that needs it, then kept until it was
/// idle for [`IDLE_UNLOAD`]. Jobs take turns; a job that has to wait says so once, and a cancel
/// takes it out of the wait at once.
pub struct VisionService {
    loader: Option<EngineLoader>,
    cfg: VisionConfig,
    clock: VisionClock,
    memory: MemoryProbe,
    queue: Arc<Queue>,
}

/// One job's turn with the engine. Dropping it gives the engine back and wakes the waiting
/// jobs; after a panic in the job the engine is in an unknown state and is dropped, so the
/// next job loads it again.
struct Turn<'a> {
    service: &'a VisionService,
    engine: Slot,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let engine = self.engine.take();
        let kept = if std::thread::panicking() {
            None
        } else {
            engine
        };
        let dropped = {
            let mut state = self.service.queue.lock();
            state.busy = false;
            state.last_used = self.service.clock.now();
            std::mem::replace(&mut state.engine, kept)
        };
        self.service.queue.changed.notify_all();
        // Only one engine exists, and it was out: nothing was in the slot.
        drop(dropped);
    }
}

impl VisionService {
    /// A service that loads with `loader`; `None` is a build without vision.
    pub fn new(loader: Option<EngineLoader>, cfg: VisionConfig, clock: VisionClock) -> Self {
        VisionService {
            loader,
            cfg,
            clock,
            memory: crate::available_memory,
            queue: Arc::default(),
        }
    }

    /// The same service with another memory probe, for tests that must not depend on the
    /// machine.
    pub fn with_memory_probe(mut self, memory: MemoryProbe) -> Self {
        self.memory = memory;
        self
    }

    /// The `[vision]` settings.
    pub fn config(&self) -> &VisionConfig {
        &self.cfg
    }

    /// The clock of the service.
    pub fn clock(&self) -> &VisionClock {
        &self.clock
    }

    /// The step options of a job: the call timeout of the settings, this clock and `cancel`.
    pub fn step_options(&self, cancel: CancelToken) -> StepOptions {
        StepOptions {
            call_timeout: Duration::from_secs(self.cfg.call_timeout_secs),
            clock: self.clock.clone(),
            cancel,
        }
    }

    /// Whether a model is installed: the cheap marker check, `false` without a loader.
    pub fn installed(&self) -> bool {
        self.loader.is_some() && self.verified()
    }

    fn verified(&self) -> bool {
        models_dir(&self.cfg).is_some_and(|dir| install_state(&dir) == InstallState::Verified)
    }

    /// Runs `job` with the engine. Fails without a loader (`NoVisionBuild`), without a verified
    /// model (`NotInstalled`), when the job is cancelled before it gets the engine (also while
    /// it waits for another job), and when the first load finds too little memory or fails. A
    /// failed load is tried again by the next job.
    pub fn run<R>(
        &self,
        cancel: &CancelToken,
        waiting: &ProgressFn,
        job: impl FnOnce(&mut dyn VisionEngine) -> R,
    ) -> Result<R, VisionError> {
        let (loader, dir) = self.ready()?;
        if cancel.is_cancelled() {
            return Err(VisionError::Cancelled);
        }
        let mut turn = self.take_turn(cancel, waiting)?;
        if cancel.is_cancelled() {
            return Err(VisionError::Cancelled);
        }
        let engine = match &mut turn.engine {
            Some(engine) => engine,
            empty => {
                check_memory((self.memory)(), model_need())?;
                empty.insert(loader(&ModelFiles::in_dir(&dir), &self.cfg)?)
            }
        };
        Ok(job(engine.as_mut()))
    }

    /// Drops the engine when no job holds it and none has used it for [`IDLE_UNLOAD`] on the
    /// service's clock. True when it dropped one; the next job loads again.
    pub fn unload_if_idle(&self) -> bool {
        let engine = {
            let mut state = self.queue.lock();
            let idle = self.clock.now().saturating_sub(state.last_used);
            if state.busy || idle < IDLE_UNLOAD {
                return false;
            }
            state.engine.take()
        };
        // The engine is dropped outside the lock: freeing a model's memory takes a moment.
        engine.is_some()
    }

    /// The checks [`VisionService::run`] makes before it loads anything: a build with vision
    /// (`NoVisionBuild`) and a verified model (`NotInstalled`). A run that has nothing to read
    /// makes only these, so it fails as a run with targets would, but loads no model.
    pub fn check(&self) -> Result<(), VisionError> {
        self.ready().map(drop)
    }

    fn ready(&self) -> Result<(EngineLoader, std::path::PathBuf), VisionError> {
        let Some(loader) = self.loader else {
            return Err(VisionError::NoVisionBuild);
        };
        let dir = models_dir(&self.cfg).ok_or(VisionError::NotInstalled)?;
        if install_state(&dir) != InstallState::Verified {
            return Err(VisionError::NotInstalled);
        }
        Ok((loader, dir))
    }

    /// The engine, after any job that holds it. A job that has to wait says so once through
    /// `waiting`; a cancel wakes it, and it leaves the wait with `Cancelled`.
    fn take_turn(
        &self,
        cancel: &CancelToken,
        waiting: &ProgressFn,
    ) -> Result<Turn<'_>, VisionError> {
        let mut state = self.queue.lock();
        if state.busy {
            drop(state);
            waiting(VisionProgress {
                progress: 0.0,
                total: 0,
                message: WAITING.to_string(),
            });
            let queue = Arc::clone(&self.queue);
            // The lock is taken before the wake, so a cancel between the check below and the
            // wait cannot be missed.
            let _waker = cancel.on_cancel(move || {
                drop(queue.lock());
                queue.changed.notify_all();
            });
            state = self.queue.lock();
            while state.busy && !cancel.is_cancelled() {
                state = self
                    .queue
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if state.busy {
                return Err(VisionError::Cancelled);
            }
        }
        state.busy = true;
        let engine = state.engine.take();
        Ok(Turn {
            service: self,
            engine,
        })
    }
}
