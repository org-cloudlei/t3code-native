//! `T3_DEBUG_STATS=1` prints event, render and paint counts every 5s to find idle work.

use std::sync::atomic::{AtomicU64, Ordering};

pub static EVENTS: AtomicU64 = AtomicU64::new(0);
pub static RENDERS: AtomicU64 = AtomicU64::new(0);
pub static SIDEBAR_RENDERS: AtomicU64 = AtomicU64::new(0);

pub fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

pub fn start() {
    if std::env::var_os("T3_DEBUG_STATS").is_none() {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        eprintln!(
            "stats: events={} workspace_renders={} sidebar_renders={}",
            EVENTS.swap(0, Ordering::Relaxed),
            RENDERS.swap(0, Ordering::Relaxed),
            SIDEBAR_RENDERS.swap(0, Ordering::Relaxed),
        );
    });
}
