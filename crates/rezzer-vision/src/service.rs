// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine service: loads the model on first use and runs one job at a time.

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use pagevision::model::ModelFiles;
use rezzer_limits::CancelToken;

use crate::{
    EngineLoader, InstallState, ProgressFn, StepOptions, VisionClock, VisionConfig, VisionEngine,
    VisionError, VisionProgress, check_memory, install_state, model_need, models_dir,
};

/// What a job that waits for another one reports, once.
pub const WAITING: &str = "waiting for another vision job";

/// Measures the memory a load may use; [`crate::available_memory`] by default.
pub type MemoryProbe = fn() -> Option<u64>;

type Slot = Option<Box<dyn VisionEngine>>;

/// The engine of one process: loaded by the first job that needs it, then kept. Jobs take
/// turns; a job that has to wait says so once.
pub struct VisionService {
    loader: Option<EngineLoader>,
    cfg: VisionConfig,
    clock: VisionClock,
    memory: MemoryProbe,
    engine: Mutex<Slot>,
}

impl VisionService {
    /// A service that loads with `loader`; `None` is a build without vision.
    pub fn new(loader: Option<EngineLoader>, cfg: VisionConfig, clock: VisionClock) -> Self {
        VisionService {
            loader,
            cfg,
            clock,
            memory: crate::available_memory,
            engine: Mutex::new(None),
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
    /// model (`NotInstalled`), when the job is cancelled before it gets the engine, and when
    /// the first load finds too little memory or fails. A failed load is tried again by the
    /// next job.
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
        let mut slot = self.take_turn(waiting);
        if cancel.is_cancelled() {
            return Err(VisionError::Cancelled);
        }
        let engine = match &mut *slot {
            Some(engine) => engine,
            empty => {
                check_memory((self.memory)(), model_need())?;
                empty.insert(loader(&ModelFiles::in_dir(&dir), &self.cfg)?)
            }
        };
        Ok(job(engine.as_mut()))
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

    /// The engine slot, after any job that holds it. A job that panicked leaves an engine in
    /// an unknown state: it is dropped, the lock is made usable again and the next job loads
    /// the engine once more.
    fn take_turn(&self, waiting: &ProgressFn) -> MutexGuard<'_, Slot> {
        let held = match self.engine.try_lock() {
            Ok(slot) => return slot,
            Err(TryLockError::Poisoned(p)) => Err(p),
            Err(TryLockError::WouldBlock) => {
                waiting(VisionProgress {
                    progress: 0.0,
                    total: 0,
                    message: WAITING.to_string(),
                });
                self.engine.lock()
            }
        };
        held.unwrap_or_else(|p| {
            let mut slot = p.into_inner();
            *slot = None;
            self.engine.clear_poison();
            slot
        })
    }
}
