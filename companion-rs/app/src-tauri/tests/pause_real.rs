//! Pause on the real companion (the Runtime, `bureau_runtime::start`): its threads are gone after the
//! pause and come back on resume, and the lock is released in between. The unit tests in
//! lifecycle.rs show the same with a stand-in loop; this one proves the real feeds' threads
//! (the stats pollers) end with the runtime too.
//!
//! No board is needed: with no pairing the loop opens its stats sources, finds nothing to sign
//! in with, and waits. The token comes from the environment so the real keychain is never read.
#![cfg(windows)]

use std::time::{Duration, Instant};

use bureau_app::lifecycle::{Companion, real_runner};
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::status::RunState;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

fn thread_count() -> usize {
    let pid = unsafe { GetCurrentProcessId() };
    let mut count = 0;
    // SAFETY: a snapshot of this machine's threads, walked with the documented calls and closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).expect("thread snapshot");
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        if Thread32First(snap, &mut entry).is_ok() {
            loop {
                if entry.th32OwnerProcessID == pid {
                    count += 1;
                }
                if Thread32Next(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    count
}

fn wait_until(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + within;
    while !ok() {
        assert!(
            Instant::now() < end,
            "timed out: {what} (threads: {})",
            thread_count()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn pause_ends_the_real_companions_threads_and_resume_brings_them_back() {
    // SAFETY: the only test in this binary; nothing else reads or writes the environment now.
    unsafe { std::env::set_var("BUREAU_TOKEN", "test-token") };
    let dir = tempfile::tempdir().unwrap();
    let companion = Companion::new(dir.path(), real_runner(), |_, _| {});
    let lock_free = || {
        InstanceLock::acquire(&dir.path().join(LOCK_NAME))
            .unwrap()
            .is_some()
    };
    let before = thread_count();

    companion.start();
    assert_eq!(companion.live().state, RunState::Running);
    wait_until(
        "the companion's threads start",
        Duration::from_secs(15),
        || thread_count() >= before + 3,
    );
    let running = thread_count();
    assert!(!lock_free(), "the running companion holds companion.lock");

    companion.pause();
    assert_eq!(companion.live().state, RunState::Paused);
    wait_until("the threads end", Duration::from_secs(15), || {
        thread_count() <= before + 1
    });
    assert!(lock_free(), "paused: the lock is released");

    companion.start();
    wait_until("it runs again", Duration::from_secs(15), || {
        thread_count() >= before + 3
    });
    companion.shutdown();
    wait_until("the threads end again", Duration::from_secs(15), || {
        thread_count() <= before + 1
    });
    eprintln!("threads: {before} idle, {running} running");
}
