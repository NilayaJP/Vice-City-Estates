//! The frame probe: a read-only measurement of the game's per-frame update.
//!
//! It finds the update function by pattern, swaps it for a stub that counts the call (thread id,
//! time since the last call) and then calls the original function with the same arguments. The
//! logger thread reports the numbers every few seconds and notes F9 to F12 as marks, so a test
//! run can say "now in a vehicle", "now in a cutscene" and the log shows whether the update kept
//! running.

use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

pub const MAX_THREADS: usize = 4;

static TICKS: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicI64 = AtomicI64::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static GAP_COUNT: AtomicU32 = AtomicU32::new(0);
static DT_SUM: AtomicI64 = AtomicI64::new(0);
static DT_COUNT: AtomicU64 = AtomicU64::new(0);
static DT_MIN: AtomicI64 = AtomicI64::new(i64::MAX);
static DT_MAX: AtomicI64 = AtomicI64::new(0);
static THREADS: [AtomicU32; MAX_THREADS] = [const { AtomicU32::new(0) }; MAX_THREADS];
static OTHER_THREADS: AtomicU32 = AtomicU32::new(0);
/// The QPC time of the last call from the thread in the same slot of `THREADS`.
static SEEN_AT: [AtomicI64; MAX_THREADS] = [const { AtomicI64::new(0) }; MAX_THREADS];
/// A call further apart than this many QPC counts is a gap (set at start: 250 ms).
static GAP_LIMIT: AtomicI64 = AtomicI64::new(i64::MAX);

/// Prepares the counters; `frequency` is the QPC frequency.
pub fn init(frequency: i64, original: usize) {
    GAP_LIMIT.store(frequency / 4, Relaxed);
    ORIGINAL.store(original, Relaxed);
}

/// What the probe saw since the last `take`.
#[derive(Debug, Default, PartialEq)]
pub struct Interval {
    pub calls: u64,
    pub total_calls: u64,
    pub dt_min: i64,
    pub dt_avg: i64,
    pub dt_max: i64,
    pub gaps: u32,
    pub threads: Vec<u32>,
    pub other_threads: u32,
}

/// Reads and resets the interval counters.
pub fn take() -> Interval {
    let calls = DT_COUNT.swap(0, Relaxed);
    let sum = DT_SUM.swap(0, Relaxed);
    let min = DT_MIN.swap(i64::MAX, Relaxed);
    Interval {
        calls,
        total_calls: TICKS.load(Relaxed),
        dt_min: if calls == 0 { 0 } else { min },
        dt_avg: if calls == 0 { 0 } else { sum / calls as i64 },
        dt_max: DT_MAX.swap(0, Relaxed),
        gaps: GAP_COUNT.swap(0, Relaxed),
        threads: THREADS
            .iter()
            .map(|t| t.load(Relaxed))
            .filter(|t| *t != 0)
            .collect(),
        other_threads: OTHER_THREADS.load(Relaxed),
    }
}

pub fn total_calls() -> u64 {
    TICKS.load(Relaxed)
}

/// One call of the update.
pub fn on_tick(now: i64, thread: u32) {
    TICKS.fetch_add(1, Relaxed);
    let last = LAST.swap(now, Relaxed);
    if last != 0 {
        let dt = now - last;
        DT_COUNT.fetch_add(1, Relaxed);
        DT_SUM.fetch_add(dt, Relaxed);
        DT_MIN.fetch_min(dt, Relaxed);
        DT_MAX.fetch_max(dt, Relaxed);
        if dt > GAP_LIMIT.load(Relaxed) {
            GAP_COUNT.fetch_add(1, Relaxed);
        }
    }
    for (slot, seen) in THREADS.iter().zip(&SEEN_AT) {
        match slot.compare_exchange(0, thread, Relaxed, Relaxed) {
            Ok(_) => return seen.store(now, Relaxed),
            Err(current) if current == thread => return seen.store(now, Relaxed),
            Err(_) => {}
        }
    }
    OTHER_THREADS.fetch_add(1, Relaxed);
}

/// The threads that called the update, with the QPC time of each one's last call.
pub fn threads_seen() -> Vec<(u32, i64)> {
    THREADS
        .iter()
        .zip(&SEEN_AT)
        .map(|(t, s)| (t.load(Relaxed), s.load(Relaxed)))
        .filter(|(t, _)| *t != 0)
        .collect()
}

/// Calls from threads that did not fit into the table.
pub fn other_threads() -> u32 {
    OTHER_THREADS.load(Relaxed)
}

/// The function that replaces the game's update stub. The stub passes its arguments on to the
/// real handler, so this does too (the four integer registers) and returns 1 like the stub.
///
/// # Safety
/// Only called by the game, through the patched stub, after `init` stored the original.
pub unsafe extern "system" fn frame_hook(a: usize, b: usize, c: usize, d: usize) -> u8 {
    on_tick(crate::win::qpc(), crate::win::thread_id());
    // A panic must not unwind into the game.
    let _ = std::panic::catch_unwind(crate::native_game::on_frame);
    let _ = std::panic::catch_unwind(crate::estates::on_frame);
    let original = ORIGINAL.load(Relaxed);
    if original != 0 {
        let f: unsafe extern "system" fn(usize, usize, usize, usize) =
            std::mem::transmute(original);
        f(a, b, c, d);
    }
    1
}

/// The log line for an interval, in milliseconds.
pub fn describe(i: &Interval, seconds: f64, frequency: i64) -> String {
    let ms = |v: i64| v as f64 * 1000.0 / frequency as f64;
    if i.calls == 0 && i.total_calls == 0 {
        return format!("TICK {seconds:.1}s: no call of the update yet");
    }
    if i.calls == 0 {
        return format!(
            "TICK {seconds:.1}s: NO CALLS in the interval (total {})",
            i.total_calls
        );
    }
    format!(
        "TICK {seconds:.1}s: calls={} dt_ms min={:.2} avg={:.2} max={:.2} gaps={} threads={:?} other_threads={} total={}",
        i.calls,
        ms(i.dt_min),
        ms(i.dt_avg),
        ms(i.dt_max),
        i.gaps,
        i.threads,
        i.other_threads,
        i.total_calls
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The counters are process-wide, so everything runs in one test.
    #[test]
    fn counts_calls_gaps_and_threads() {
        init(1000, 0); // 1 count = 1 ms, gap limit 250
        let _ = take();
        on_tick(1000, 7);
        on_tick(1016, 7);
        on_tick(1033, 7);
        on_tick(1500, 9); // a gap of 467
        let i = take();
        assert_eq!(i.calls, 3);
        assert_eq!((i.dt_min, i.dt_max), (16, 467));
        assert_eq!(i.gaps, 1);
        assert_eq!(i.threads, vec![7, 9]);
        assert_eq!(take().calls, 0);
        let line = describe(&i, 5.0, 1000);
        assert!(
            line.contains("calls=3") && line.contains("gaps=1"),
            "{line}"
        );
        assert!(describe(&take(), 5.0, 1000).contains("NO CALLS"));
    }
}
