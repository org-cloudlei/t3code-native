//! `T3_DEBUG_RENDERS=1` prints how often each view rendered, to catch idle repaints.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;

static COUNTS: OnceLock<Mutex<(Instant, HashMap<&'static str, u64>)>> = OnceLock::new();

pub fn render(view: &'static str) {
    if std::env::var_os("T3_DEBUG_RENDERS").is_none() {
        return;
    }
    let counts = COUNTS.get_or_init(|| Mutex::new((Instant::now(), HashMap::new())));
    let mut guard = counts.lock().unwrap();
    *guard.1.entry(view).or_default() += 1;
    if guard.0.elapsed().as_secs() >= 5 {
        eprintln!("renders/5s: {:?}", guard.1);
        guard.1.clear();
        guard.0 = Instant::now();
    }
}
