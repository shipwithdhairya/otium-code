//! The PC going to sleep and waking up: how long it slept, whether it is back online, and keeping it awake during work.
//! Windows has one clock that counts sleep and one that doesn't; the difference is the time asleep.
use crate::{bus, planner};
use once_cell::sync::Lazy;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// A run cut off by sleep usually ends within this time after waking.
const AFTER_WAKE: Duration = Duration::from_secs(15 * 60);
/// Differences smaller than this are the clocks' own steps, not sleep (ms).
const STEP: i64 = 2000;

/// Tests can't put the PC to sleep: they add time asleep here (ms).
#[cfg(test)]
pub static PRETEND: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
#[cfg(test)]
fn pretend() -> i64 { PRETEND.load(Ordering::SeqCst) }
#[cfg(not(test))]
fn pretend() -> i64 { 0 }

/// (time since the PC started, the part of it that it was awake), in ms.
#[cfg(windows)]
fn clocks() -> (i64, i64) {
    let mut t = 0u64;
    unsafe {
        windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t);
        (windows_sys::Win32::System::SystemInformation::GetTickCount64() as i64, (t / 10_000) as i64)
    }
}
#[cfg(not(windows))]
fn clocks() -> (i64, i64) {
    static T0: Lazy<std::time::Instant> = Lazy::new(std::time::Instant::now);
    let t = T0.elapsed().as_millis() as i64;
    (t, t)
}

/// A clock that stands still while the PC sleeps.
pub fn clock() -> Duration { Duration::from_millis(clocks().1.max(0) as u64) }
/// Time asleep since the PC started (ms). Keep it from the start of some work, for `slept` and `cut_short`.
pub fn asleep() -> i64 { let _ = &*SEEN; raw() }
fn raw() -> i64 { let (all, awake) = clocks(); all - awake + pretend() }

/// (time asleep as last seen, when the PC last woke, whether it was found online since).
struct Seen { asleep: i64, woke: Option<Duration>, online: bool }
static SEEN: Lazy<Mutex<Seen>> = Lazy::new(|| Mutex::new(Seen { asleep: raw(), woke: None, online: false }));
/// Notes a wake-up. Returns how long the PC slept if this is the first look since.
fn look() -> Option<i64> {
    let mut x = SEEN.lock().unwrap();
    let a = raw();
    let slept = a - x.asleep;
    if slept <= STEP { return None; }
    *x = Seen { asleep: a, woke: Some(clock()), online: false };
    Some(slept)
}

pub fn slept(before: i64) -> bool { asleep() - before > STEP }
/// The PC slept since `before`, and woke recently enough for that to be why something failed now.
pub fn cut_short(before: i64) -> bool {
    look();
    slept(before) && SEEN.lock().unwrap().woke.is_some_and(|w| clock().saturating_sub(w) < AFTER_WAKE)
}

/// Waits `d` of time awake.
pub async fn pause(d: Duration) {
    let end = clock() + d;
    while clock() < end { tokio::time::sleep((end - clock()).min(Duration::from_secs(5))).await; }
}

/// Waits until the internet answers, `most` has passed, or `stop` says so.
pub async fn online(most: Duration, stop: impl Fn() -> bool) {
    // Behind a proxy a direct connection says nothing.
    if ["HTTPS_PROXY", "https_proxy", "ALL_PROXY"].iter().any(|k| std::env::var_os(k).is_some()) { return; }
    let end = clock() + most;
    while clock() < end && !stop() {
        for host in ["api.anthropic.com:443", "chatgpt.com:443"] {
            if matches!(tokio::time::timeout(Duration::from_secs(4), tokio::net::TcpStream::connect(host)).await, Ok(Ok(_))) {
                SEEN.lock().unwrap().online = true;
                return;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
/// Shortly after waking, holds new work back until the internet is there. Otherwise returns at once.
pub async fn settled() {
    look();
    let fresh = { let x = SEEN.lock().unwrap(); !x.online && x.woke.is_some_and(|w| clock().saturating_sub(w) < Duration::from_secs(120)) };
    if fresh { online(Duration::from_secs(120), || false).await; }
}

/// Held while something runs that sleep would cut off.
pub struct Busy(());
static BUSY: AtomicUsize = AtomicUsize::new(0);
impl Busy { pub fn new() -> Self { BUSY.fetch_add(1, Ordering::SeqCst); Busy(()) } }
impl Drop for Busy { fn drop(&mut self) { BUSY.fetch_sub(1, Ordering::SeqCst); } }

/// Asks Windows not to go to sleep by itself (the screen may still turn off). It holds for the calling thread, until that
/// thread takes it back or ends.
#[cfg(windows)]
fn keep_awake(on: bool) -> bool {
    use windows_sys::Win32::System::Power::*;
    unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) != 0 }
}
#[cfg(not(windows))]
fn keep_awake(_: bool) -> bool { true }

/// A thread of its own, since staying awake is asked for per thread.
pub fn watch() {
    look();
    std::thread::spawn(|| {
        let mut held = false;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            if let Some(ms) = look() {
                bus::log("info", format!("The PC woke up after {} min asleep", (ms / 60_000).max(1)));
                planner::kick();
            }
            let busy = BUSY.load(Ordering::SeqCst) > 0;
            if busy != held && keep_awake(busy) { held = busy; }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_clocks_agree_while_awake() {
        let (a, c) = (raw(), clock());
        std::thread::sleep(Duration::from_millis(300));
        assert!((raw() - a).abs() < 100, "time awake counted as asleep");
        assert!(clock() - c >= Duration::from_millis(250));
    }
    #[cfg(windows)]
    #[test]
    fn staying_awake_is_asked_for_and_taken_back() {
        use windows_sys::Win32::System::Power::*;
        assert!(keep_awake(true));
        // Each call returns what was set before it.
        assert_eq!(unsafe { SetThreadExecutionState(ES_CONTINUOUS) } & ES_SYSTEM_REQUIRED, ES_SYSTEM_REQUIRED);
        assert!(keep_awake(false));
        assert_eq!(unsafe { SetThreadExecutionState(ES_CONTINUOUS) } & ES_SYSTEM_REQUIRED, 0);
    }
}
