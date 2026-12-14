//! Low-volume JNI health summaries; never log each query or change search behavior.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(300);
const SLOW: Duration = Duration::from_secs(10);

pub(super) struct Diagnostics {
    handle: i64,
    opened: Instant,
    started: AtomicU64,
    completed: AtomicU64,
    failed: AtomicU64,
    no_path: AtomicU64,
    slow: AtomicU64,
    max_ms: AtomicU64,
    workspace_bytes: AtomicU64,
    last_warning: AtomicU64,
}
impl Diagnostics {
    pub(super) fn start(handle: i64) -> Arc<Self> {
        let value = Arc::new(Self {
            handle,
            opened: Instant::now(),
            started: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            no_path: AtomicU64::new(0),
            slow: AtomicU64::new(0),
            max_ms: AtomicU64::new(0),
            workspace_bytes: AtomicU64::new(0),
            last_warning: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&value);
        // No router/workspace is retained by this monitor between summaries.
        if let Err(error) = std::thread::Builder::new()
            .name("rust-pt-health".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(INTERVAL);
                    let Some(value) = weak.upgrade() else { break };
                    if value.started.load(Relaxed) > value.completed.load(Relaxed) {
                        value.summary("progress");
                    }
                }
            })
        {
            eprintln!("[RustPT] health monitor unavailable: {error}");
        }
        value
    }
    pub(super) fn query(&self) -> QueryLog<'_> {
        let number = self.started.fetch_add(1, Relaxed) + 1;
        QueryLog {
            diagnostics: self,
            start: Instant::now(),
            number,
            failed: true,
        }
    }
    pub(super) fn summary(&self, phase: &str) {
        // Load completed first: concurrent starts must not cause subtraction underflow.
        let completed = self.completed.load(Relaxed);
        let started = self.started.load(Relaxed);
        eprintln!(
            "[RustPT] {phase} handle={} elapsed_s={} started={} completed={} active={} failed={} no_path={} slow_10s={} max_query_ms={} sampled_retained_workspace_peak_bytes={} {}",
            self.handle,
            self.opened.elapsed().as_secs(),
            started,
            completed,
            started.saturating_sub(completed),
            self.failed.load(Relaxed),
            self.no_path.load(Relaxed),
            self.slow.load(Relaxed),
            self.max_ms.load(Relaxed),
            self.workspace_bytes.load(Relaxed),
            process_memory()
        );
    }
}

pub(super) struct QueryLog<'a> {
    diagnostics: &'a Diagnostics,
    start: Instant,
    number: u64,
    failed: bool,
}
impl QueryLog<'_> {
    pub(super) fn sample_workspace(&self) -> bool {
        self.number.is_multiple_of(4096) || self.start.elapsed() >= SLOW
    }
    pub(super) fn workspace(&self, bytes: usize) {
        self.diagnostics
            .workspace_bytes
            .fetch_max(bytes as u64, Relaxed);
    }
    pub(super) fn success(&mut self, has_path: bool) {
        self.failed = false;
        if !has_path {
            self.diagnostics.no_path.fetch_add(1, Relaxed);
        }
    }
}
impl Drop for QueryLog<'_> {
    fn drop(&mut self) {
        let diagnostics = self.diagnostics;
        let elapsed = self.start.elapsed();
        diagnostics
            .max_ms
            .fetch_max(elapsed.as_millis() as u64, Relaxed);
        if self.failed {
            diagnostics.failed.fetch_add(1, Relaxed);
        }
        if elapsed >= SLOW {
            diagnostics.slow.fetch_add(1, Relaxed);
        }
        diagnostics.completed.fetch_add(1, Relaxed);
        // At most one slow/failure warning per router per five minutes.
        if elapsed >= SLOW || self.failed {
            let now = diagnostics.opened.elapsed().as_secs() + 1;
            let previous = diagnostics.last_warning.load(Relaxed);
            if (previous == 0 || now.saturating_sub(previous) >= INTERVAL.as_secs())
                && diagnostics
                    .last_warning
                    .compare_exchange(previous, now, Relaxed, Relaxed)
                    .is_ok()
            {
                eprintln!(
                    "[RustPT] query warning handle={} query={} elapsed_ms={} failed={}",
                    diagnostics.handle,
                    self.number,
                    elapsed.as_millis(),
                    self.failed
                );
                diagnostics.summary("query-warning");
            }
        }
    }
}

fn process_memory() -> String {
    // Linux reports whole-process RSS/high-water RSS, including Java and native code.
    // Other hosts simply omit these counters; they are not native-only measurements.
    std::fs::read_to_string("/proc/self/status")
        .map(|status| {
            status
                .lines()
                .filter(|line| {
                    line.starts_with("VmRSS:")
                        || line.starts_with("VmHWM:")
                        || line.starts_with("Threads:")
                })
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_else(|_| "process_memory=unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_success_failure_and_sampled_workspace() {
        let diagnostics = Diagnostics::start(1);
        {
            let mut query = diagnostics.query();
            query.workspace(123);
            query.success(false);
        }
        {
            let _query = diagnostics.query();
        }
        assert_eq!(diagnostics.started.load(Relaxed), 2);
        assert_eq!(diagnostics.completed.load(Relaxed), 2);
        assert_eq!(diagnostics.failed.load(Relaxed), 1);
        assert_eq!(diagnostics.no_path.load(Relaxed), 1);
        assert_eq!(diagnostics.workspace_bytes.load(Relaxed), 123);
    }
}
