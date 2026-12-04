// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine service: install check, load on first use, one job at a time.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

use pagevision::model::{ALL_FILES, ModelFiles};
use rezzer_limits::CancelToken;
use rezzer_vision::{
    FAKE_MODEL, FakeEngine, ProgressFn, VisionClock, VisionConfig, VisionEngine, VisionError,
    VisionService, WAITING, check_memory, write_marker,
};

/// A model folder with four small files and a marker that matches them.
fn installed_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for f in ALL_FILES {
        std::fs::write(dir.path().join(f.local), f.local).unwrap();
    }
    write_marker(dir.path()).unwrap();
    dir
}

fn cfg(dir: &Path) -> VisionConfig {
    VisionConfig {
        model_dir: Some(dir.to_path_buf()),
        ..VisionConfig::default()
    }
}

fn service(loader: rezzer_vision::EngineLoader, dir: &Path) -> VisionService {
    VisionService::new(Some(loader), cfg(dir), VisionClock::manual().0).with_memory_probe(|| None)
}

fn quiet() -> ProgressFn {
    Arc::new(|_| {})
}

fn fake(_: &ModelFiles, _: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    Ok(Box::new(FakeEngine::new(vec![])))
}

static NOT_INSTALLED_LOADS: AtomicUsize = AtomicUsize::new(0);
fn not_installed_loader(
    f: &ModelFiles,
    c: &VisionConfig,
) -> Result<Box<dyn VisionEngine>, VisionError> {
    NOT_INSTALLED_LOADS.fetch_add(1, Ordering::SeqCst);
    fake(f, c)
}

#[test]
fn not_installed_without_a_marker() {
    let dir = tempfile::tempdir().unwrap();
    let s = service(not_installed_loader, dir.path());
    assert!(!s.installed());
    let r = s.run(&CancelToken::default(), &quiet(), |_| ());
    assert_eq!(r, Err(VisionError::NotInstalled));
    assert_eq!(NOT_INSTALLED_LOADS.load(Ordering::SeqCst), 0);
}

#[test]
fn no_loader_is_not_installed() {
    let dir = installed_dir();
    let s = VisionService::new(None, cfg(dir.path()), VisionClock::real());
    assert!(!s.installed());
    let r = s.run(&CancelToken::default(), &quiet(), |_| ());
    assert_eq!(r, Err(VisionError::NoVisionBuild));
}

static ONCE_LOADS: AtomicUsize = AtomicUsize::new(0);
fn once_loader(f: &ModelFiles, c: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    ONCE_LOADS.fetch_add(1, Ordering::SeqCst);
    fake(f, c)
}

#[test]
fn the_engine_loads_once_for_two_jobs() {
    let dir = installed_dir();
    let s = service(once_loader, dir.path());
    assert!(s.installed());
    for _ in 0..2 {
        let id = s
            .run(&CancelToken::default(), &quiet(), |e| {
                e.model_id().to_string()
            })
            .unwrap();
        assert_eq!(id, FAKE_MODEL);
    }
    assert_eq!(ONCE_LOADS.load(Ordering::SeqCst), 1);
}

static FLAKY_LOADS: AtomicUsize = AtomicUsize::new(0);
fn flaky_loader(f: &ModelFiles, c: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    if FLAKY_LOADS.fetch_add(1, Ordering::SeqCst) == 0 {
        return Err(VisionError::Load("first try".to_string()));
    }
    fake(f, c)
}

#[test]
fn a_failed_load_is_tried_again_by_the_next_job() {
    let dir = installed_dir();
    let s = service(flaky_loader, dir.path());
    let first = s.run(&CancelToken::default(), &quiet(), |_| ());
    assert_eq!(first, Err(VisionError::Load("first try".to_string())));
    assert!(s.run(&CancelToken::default(), &quiet(), |_| ()).is_ok());
    assert_eq!(FLAKY_LOADS.load(Ordering::SeqCst), 2);
}

#[test]
fn a_second_job_waits_and_says_so() {
    let dir = installed_dir();
    let s = Arc::new(service(fake, dir.path()));
    let (holding_tx, holding_rx) = mpsc::channel::<()>();
    let (waiting_tx, waiting_rx) = mpsc::channel::<()>();
    let first = {
        let s = s.clone();
        thread::spawn(move || {
            s.run(&CancelToken::default(), &quiet(), |_| {
                holding_tx.send(()).unwrap();
                // Holds the engine until the second job says it waits.
                waiting_rx.recv().unwrap();
                1
            })
        })
    };
    holding_rx.recv().unwrap();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = seen.clone();
    let waiting_tx = Mutex::new(waiting_tx);
    let waiting: ProgressFn = Arc::new(move |p| {
        sink.lock().unwrap().push(p.message);
        let _ = waiting_tx.lock().unwrap().send(());
    });
    let second = s.run(&CancelToken::default(), &waiting, |_| 2);
    assert_eq!(first.join().unwrap(), Ok(1));
    assert_eq!(second, Ok(2));
    assert_eq!(*seen.lock().unwrap(), [WAITING]);
}

#[test]
fn a_job_alone_does_not_wait() {
    let dir = installed_dir();
    let s = service(fake, dir.path());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = seen.clone();
    let waiting: ProgressFn = Arc::new(move |p| sink.lock().unwrap().push(p.message));
    s.run(&CancelToken::default(), &waiting, |_| ()).unwrap();
    assert!(seen.lock().unwrap().is_empty());
}

static CANCEL_LOADS: AtomicUsize = AtomicUsize::new(0);
fn cancel_loader(f: &ModelFiles, c: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    CANCEL_LOADS.fetch_add(1, Ordering::SeqCst);
    fake(f, c)
}

#[test]
fn a_cancelled_job_does_not_load() {
    let dir = installed_dir();
    let s = service(cancel_loader, dir.path());
    let cancel = CancelToken::default();
    cancel.cancel();
    assert_eq!(
        s.run(&cancel, &quiet(), |_| ()),
        Err(VisionError::Cancelled)
    );
    assert_eq!(CANCEL_LOADS.load(Ordering::SeqCst), 0);
}

static MEMORY_LOADS: AtomicUsize = AtomicUsize::new(0);
fn memory_loader(f: &ModelFiles, c: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    MEMORY_LOADS.fetch_add(1, Ordering::SeqCst);
    fake(f, c)
}

#[test]
fn too_little_memory_is_a_clear_error() {
    assert!(matches!(
        check_memory(Some(1 << 30), 4 << 30),
        Err(VisionError::Memory { .. })
    ));
    assert!(check_memory(None, 4 << 30).is_ok());
    let dir = installed_dir();
    let s = service(memory_loader, dir.path()).with_memory_probe(|| Some(1 << 20));
    let r = s.run(&CancelToken::default(), &quiet(), |_| ());
    assert!(
        matches!(r, Err(VisionError::Memory { have, .. }) if have == 1 << 20),
        "{r:?}"
    );
    assert_eq!(MEMORY_LOADS.load(Ordering::SeqCst), 0);
}

static PANIC_LOADS: AtomicUsize = AtomicUsize::new(0);
fn panic_loader(f: &ModelFiles, c: &VisionConfig) -> Result<Box<dyn VisionEngine>, VisionError> {
    PANIC_LOADS.fetch_add(1, Ordering::SeqCst);
    fake(f, c)
}

#[test]
fn a_job_that_panicked_costs_one_reload_not_one_per_job() {
    let dir = installed_dir();
    let s = service(panic_loader, dir.path());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        s.run(&CancelToken::default(), &quiet(), |_| panic!("job failed"))
    }));
    assert!(panicked.is_err());
    for _ in 0..2 {
        s.run(&CancelToken::default(), &quiet(), |_| ()).unwrap();
    }
    // The first load, then one after the panic.
    assert_eq!(PANIC_LOADS.load(Ordering::SeqCst), 2);
}
