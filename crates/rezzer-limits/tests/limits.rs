// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::time::Duration;

use rezzer_limits::{Budget, CancelToken, Clock, Limits, contain};

const GIB: u64 = 1024 * 1024 * 1024;

#[test]
fn defaults_match_spec() {
    let l = Limits::default();
    assert_eq!(l.max_file_bytes, 2 * GIB);
    assert_eq!(l.max_unpacked_bytes, 4 * GIB);
    assert_eq!(l.max_ratio, 100);
    assert_eq!(l.max_depth, 256);
    assert_eq!(l.max_time, Duration::from_secs(120));
    assert_eq!(l.max_memory_bytes, 2 * GIB);
    assert_eq!(l.page_tokens, 20_000);
    assert_eq!(l.max_elements, 2_000_000);
    assert_eq!(l.max_text_bytes, 256 * 1024 * 1024);
}

#[test]
fn max_markup_bytes_default_and_config() {
    assert_eq!(Limits::default().max_markup_bytes, 134_217_728);
    assert_eq!(Limits::default().max_markup_bytes, 128 * 1024 * 1024);
    let l: Limits = serde_json::from_str(r#"{"max_markup_bytes": 10}"#).unwrap();
    assert_eq!(l.max_markup_bytes, 10);
    assert_eq!(l.max_text_bytes, Limits::default().max_text_bytes);
    // The neighbours stay refused when misspelled.
    assert!(serde_json::from_str::<Limits>(r#"{"max_markup_byte": 10}"#).is_err());
}

#[test]
fn depth_limit_hits_at_max() {
    let b = Budget::new(Limits {
        max_depth: 3,
        ..Limits::default()
    });
    let _a = b.enter().unwrap();
    let _b = b.enter().unwrap();
    let _c = b.enter().unwrap();
    let err = b.enter().unwrap_err();
    assert_eq!(err.limit, "depth");
    assert_eq!(err.to_string(), "depth limit reached (4 levels > 3 levels)");
}

#[test]
fn depth_guard_decrements_on_drop() {
    let b = Budget::new(Limits {
        max_depth: 1,
        ..Limits::default()
    });
    drop(b.enter().unwrap());
    assert!(b.enter().is_ok());
    let _g = b.enter();
    assert!(b.enter().is_err());
    assert!(b.enter().is_err());
}

#[test]
fn a_step_clock_moves_by_its_step() {
    let clock = Clock::steps(Duration::from_millis(10));
    let b = Budget::with_clock(
        Limits {
            max_time: Duration::from_millis(25),
            ..Limits::default()
        },
        CancelToken::default(),
        clock.clone(),
    );
    assert!(b.check_time().is_ok());
    assert!(b.check_time().is_ok());
    let err = b.check_time().unwrap_err();
    assert_eq!(err.limit, "time");
    assert_eq!((err.value, err.max), (30, 25));
    assert!(b.time_stopped());
    assert_eq!(clock.reads(), 3);
    // `elapsed` is a reading too.
    assert_eq!(b.elapsed(), Duration::from_millis(40));
    assert_eq!(clock.reads(), 4);
}

#[test]
fn the_real_clock_is_the_default() {
    assert!(matches!(Clock::default(), Clock::Real));
    let clock = Clock::default();
    let b = Budget::with_clock(Limits::default(), CancelToken::default(), clock.clone());
    assert!(b.check_time().is_ok());
    assert!(b.elapsed() < Duration::from_secs(60));
    assert_eq!(clock.reads(), 0);
}

#[test]
fn time_limit_hits() {
    let b = Budget::new(Limits {
        max_time: Duration::from_millis(0),
        ..Limits::default()
    });
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(b.check_time().unwrap_err().limit, "time");
}

#[test]
fn unpacked_limit_hits() {
    let b = Budget::new(Limits {
        max_unpacked_bytes: 10,
        ..Limits::default()
    });
    assert!(b.add_unpacked(6).is_ok());
    let err = b.add_unpacked(6).unwrap_err();
    assert_eq!(err.limit, "unpacked");
    assert_eq!((err.value, err.max), (12, 10));
    assert_eq!(
        err.to_string(),
        "unpacked limit reached (12 bytes > 10 bytes)"
    );
}

#[test]
fn unpacked_counter_saturates() {
    let b = Budget::new(Limits::default());
    assert!(b.add_unpacked(u64::MAX).is_err());
    let err = b.add_unpacked(u64::MAX).unwrap_err();
    assert_eq!((err.value, err.max), (u64::MAX, 4 * GIB));
    assert!(b.add_unpacked(1).is_err());
}

#[test]
fn time_hit_names_milliseconds() {
    let b = Budget::new(Limits {
        max_time: Duration::from_millis(0),
        ..Limits::default()
    });
    std::thread::sleep(Duration::from_millis(2));
    let err = b.check_time().unwrap_err();
    assert_eq!(err.unit, "ms");
    assert!(err.to_string().starts_with("time limit reached ("));
    assert!(err.to_string().ends_with(" ms > 0 ms)"));
}

#[test]
fn unknown_config_key_is_rejected() {
    assert!(serde_json::from_str::<Limits>(r#"{"max_dept": 5}"#).is_err());
}

#[test]
fn cancel_makes_check_time_fail() {
    let b = Budget::new(Limits::default());
    assert!(!b.is_cancelled());
    b.cancel();
    assert!(b.is_cancelled());
    assert_eq!(b.check_time().unwrap_err().limit, "cancelled");
}

#[test]
fn contain_catches_panic() {
    let r: Result<(), String> = contain(|| panic!("boom"));
    assert!(r.unwrap_err().contains("boom"));
    assert_eq!(contain(|| 7), Ok(7));
}

#[test]
fn contain_catches_formatted_panic() {
    let n = 5;
    let r = contain(|| panic!("bad {n}"));
    assert_eq!(r.unwrap_err(), "bad 5");
}

#[test]
fn budget_is_send_sync() {
    fn assert_ss<T: Send + Sync>() {}
    assert_ss::<Budget>();
}

#[test]
fn limits_serde_roundtrip_with_seconds() {
    let json = serde_json::to_value(Limits::default()).unwrap();
    assert_eq!(json["max_time"], 120);
    let back: Limits = serde_json::from_value(json).unwrap();
    assert_eq!(back, Limits::default());
    let partial: Limits = serde_json::from_str(r#"{"max_depth": 5}"#).unwrap();
    assert_eq!(partial.max_depth, 5);
    assert_eq!(partial.max_ratio, 100);
}

#[test]
fn a_shared_cancel_token_stops_the_budget() {
    let token = CancelToken::default();
    let b = Budget::with_cancel(Limits::default(), token.clone());
    assert!(b.check_time().is_ok());
    assert!(!token.is_cancelled());
    token.cancel();
    assert!(b.is_cancelled());
    assert_eq!(b.check_time().unwrap_err().limit, "cancelled");
    // Cancelling through the budget is seen by every holder of the token.
    let other = CancelToken::default();
    Budget::with_cancel(Limits::default(), other.clone()).cancel();
    assert!(other.is_cancelled());
}

#[test]
fn element_budget_hits_after_max() {
    let b = Budget::new(Limits {
        max_elements: 10,
        ..Limits::default()
    });
    assert!(b.add_elements(4).is_ok());
    assert!(b.add_elements(6).is_ok());
    let hit = b.add_elements(1).unwrap_err();
    assert_eq!(hit.limit, "elements");
    assert_eq!(hit.value, 11);
    assert_eq!(hit.max, 10);
    assert_eq!(hit.unit, "count");
    // Stays over the limit.
    assert!(b.add_elements(0).is_err());
    assert_eq!(b.elements(), 11);
}

#[test]
fn element_budget_saturates() {
    let b = Budget::new(Limits::default());
    assert!(b.add_elements(u64::MAX).is_err());
    assert!(b.add_elements(u64::MAX).is_err());
    assert_eq!(b.elements(), u64::MAX);
}

#[test]
fn max_elements_reads_from_config() {
    let l: Limits = serde_json::from_str(r#"{"max_elements": 7}"#).unwrap();
    assert_eq!(l.max_elements, 7);
}

#[test]
fn text_runs_are_checked_one_by_one() {
    let b = Budget::new(Limits {
        max_text_bytes: 10,
        ..Limits::default()
    });
    assert!(b.charge_text(10).is_ok());
    assert!(b.charge_text(10).is_ok());
    let hit = b.charge_text(11).unwrap_err();
    assert_eq!(
        (hit.limit, hit.value, hit.max, hit.unit),
        ("text", 11, 10, "bytes")
    );
}

#[test]
fn max_text_bytes_reads_from_config() {
    let l: Limits = serde_json::from_str(r#"{"max_text_bytes": 7}"#).unwrap();
    assert_eq!(l.max_text_bytes, 7);
}

#[test]
fn a_time_stop_stays_noted() {
    let b = Budget::new(Limits::default());
    assert!(b.check_time().is_ok());
    assert!(!b.time_stopped());
    b.note_time_stop();
    assert!(b.time_stopped());
    assert!(b.check_time().is_ok());
    assert!(b.time_stopped());
}

#[test]
fn a_failed_time_check_is_a_time_stop() {
    let over = Budget::new(Limits {
        max_time: Duration::ZERO,
        ..Limits::default()
    });
    std::thread::sleep(Duration::from_millis(2));
    assert!(!over.time_stopped());
    assert_eq!(over.check_time().unwrap_err().limit, "time");
    assert!(over.time_stopped());
    let cancelled = Budget::new(Limits::default());
    cancelled.cancel();
    assert!(!cancelled.time_stopped());
    assert!(cancelled.check_time().is_err());
    assert!(cancelled.time_stopped());
}

#[test]
fn elements_given_back_count_again_until_the_limit_was_hit() {
    let b = Budget::new(Limits {
        max_elements: 3,
        ..Limits::default()
    });
    assert!(b.add_elements(3).is_ok());
    b.release_elements(1);
    assert_eq!(b.elements(), 2);
    assert!(b.add_elements(1).is_ok());
    // Once over the limit, giving elements back does not open it again.
    assert!(b.add_elements(1).is_err());
    b.release_elements(1);
    assert_eq!(b.elements(), 4);
    assert!(b.add_elements(1).is_err());
    // Never below zero.
    let c = Budget::new(Limits::default());
    c.release_elements(5);
    assert_eq!(c.elements(), 0);
}

#[test]
fn time_kept_back_ends_a_step_early_and_leaves_the_limit_as_it_is() {
    // A clock of 10 ms a reading under a limit of 100 ms, with 40 ms kept back: a step that
    // looks ahead ends after 60 ms, the limit itself after 100 ms. Without time kept back
    // the two checks agree.
    let limits = Limits {
        max_time: Duration::from_millis(100),
        ..Limits::default()
    };
    let budget = Budget::with_clock(
        limits,
        CancelToken::default(),
        Clock::steps(Duration::from_millis(10)),
    );
    budget.keep_time(Duration::from_millis(40));
    assert_eq!(budget.kept_time(), Duration::from_millis(40));
    for _ in 0..6 {
        assert!(budget.check_time_ahead().is_ok());
    }
    let hit = budget.check_time_ahead().expect_err("70 ms of 60");
    assert_eq!((hit.limit, hit.value, hit.max), ("time", 70, 60));
    assert!(budget.time_stopped());
    assert!(budget.check_time().is_ok(), "80 ms of 100");
    // Less kept back: the same step goes on.
    budget.keep_time(Duration::from_millis(10));
    assert!(budget.check_time_ahead().is_ok(), "90 ms of 90");
    assert!(budget.check_time_ahead().is_err(), "100 ms of 90");
}

#[test]
fn the_container_and_walk_limits_have_their_defaults() {
    let l = Limits::default();
    assert_eq!(l.max_container_bytes, 1024 * GIB);
    assert_eq!(l.max_container_entries, 1_000_000);
    assert_eq!(l.max_walk_depth, 64);
    assert_eq!(l.max_container_depth, 3);
    assert_eq!(l.max_nested_container_bytes, 512 * 1024 * 1024);
}

#[test]
fn the_container_and_walk_limits_read_from_config() {
    let l: Limits = serde_json::from_str(
        r#"{"max_container_bytes": 1, "max_container_entries": 2, "max_walk_depth": 3,
            "max_container_depth": 4, "max_nested_container_bytes": 5}"#,
    )
    .unwrap();
    assert_eq!(l.max_container_bytes, 1);
    assert_eq!(l.max_container_entries, 2);
    assert_eq!(l.max_walk_depth, 3);
    assert_eq!(l.max_container_depth, 4);
    assert_eq!(l.max_nested_container_bytes, 5);
    let bad: Result<Limits, _> = serde_json::from_str(r#"{"max_walk_dept": 3}"#);
    assert!(bad.is_err(), "an unknown field is still refused");
}

#[test]
fn the_container_and_walk_limits_read_from_a_toml_config() {
    let l: Limits = toml::from_str(
        "max_container_bytes = 1\nmax_container_entries = 2\nmax_walk_depth = 3\n\
         max_container_depth = 4\nmax_nested_container_bytes = 5\n",
    )
    .unwrap();
    assert_eq!(
        (
            l.max_container_bytes,
            l.max_container_entries,
            l.max_walk_depth,
            l.max_container_depth,
            l.max_nested_container_bytes
        ),
        (1, 2, 3, 4, 5)
    );
    assert!(toml::from_str::<Limits>("max_walk_dept = 3").is_err());
}

#[test]
fn the_container_and_walk_limits_serialize_and_round_trip() {
    let l = Limits {
        max_container_bytes: 10,
        max_container_entries: 11,
        max_walk_depth: 12,
        max_container_depth: 13,
        max_nested_container_bytes: 14,
        ..Limits::default()
    };
    let back: Limits = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
    assert_eq!(back, l);
}

#[test]
fn the_declared_mime_cap_is_pinned() {
    // RFC 6838: 127 characters for the type, 127 for the subtype, the rest for parameters.
    assert_eq!(rezzer_limits::MAX_MIME_BYTES, 256);
}

/// A token made with `after(n)` answers n questions with "not cancelled", then cancels
/// itself and stays cancelled; clones share it.
#[test]
fn a_token_cancels_itself_after_its_questions() {
    let t = rezzer_limits::CancelToken::after(2);
    let c = t.clone();
    assert!(!t.is_cancelled());
    assert!(!c.is_cancelled());
    assert!(t.is_cancelled());
    assert!(c.is_cancelled());
    assert!(t.is_cancelled());
    let now = rezzer_limits::CancelToken::after(0);
    assert!(now.is_cancelled());
}

#[test]
fn a_cancel_runs_the_registered_wakers_until_they_are_dropped() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let token = CancelToken::default();
    let woken = Arc::new(AtomicUsize::new(0));
    let count = woken.clone();
    let waker = token.clone().on_cancel(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    token.cancel();
    assert!(token.is_cancelled());
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    drop(waker);
    token.cancel();
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "a dropped waker does not run"
    );
}
