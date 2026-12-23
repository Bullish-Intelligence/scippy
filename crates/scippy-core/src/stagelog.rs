//! Timers for the stages of a run: the pack-wide stages, the native pack, the snapshot, the
//! publish, and the SCIP write.
//!
//! The log is off unless `SCIPPY_SHARD_LOG` is set. When it is off, each call costs one branch.
//! The log adds the time of each named stage across calls, and prints one line for each stage.
//! The time is the CPU time of the calling thread, read from `/proc`. When `/proc` has no
//! figure, the time is wall time.

use std::time::Instant;

/// A start mark. It is `None` when the log is off.
#[doc(hidden)]
pub struct Mark(Option<(Instant, u64)>);

/// The accumulated time of the named stages.
#[doc(hidden)]
pub struct StageLog {
    on: bool,
    rows: Vec<(&'static str, u64, u64, u64)>,
}

/// CPU nanoseconds that the calling thread has run, or 0 when `/proc` has no figure.
fn thread_cpu_ns() -> u64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

impl StageLog {
    pub fn new() -> Self {
        Self {
            on: std::env::var_os("SCIPPY_SHARD_LOG").is_some(),
            rows: Vec::new(),
        }
    }

    pub fn start(&self) -> Mark {
        Mark(self.on.then(|| (Instant::now(), thread_cpu_ns())))
    }

    /// Add the time since `mark` to the stage `name`.
    pub fn add(&mut self, name: &'static str, mark: Mark) {
        let Some((wall, cpu)) = mark.0 else {
            return;
        };
        let wall = wall.elapsed().as_nanos() as u64;
        let cpu = thread_cpu_ns().saturating_sub(cpu);
        match self.rows.iter_mut().find(|r| r.0 == name) {
            Some(row) => {
                row.1 += wall;
                row.2 += cpu;
                row.3 += 1;
            }
            None => self.rows.push((name, wall, cpu, 1)),
        }
    }

    /// Add the rows of another log. A stage that both logs have adds up.
    pub fn merge(&mut self, other: StageLog) {
        for (name, wall, cpu, calls) in other.rows {
            match self.rows.iter_mut().find(|r| r.0 == name) {
                Some(row) => {
                    row.1 += wall;
                    row.2 += cpu;
                    row.3 += calls;
                }
                None => self.rows.push((name, wall, cpu, calls)),
            }
        }
    }

    /// Print one line for each stage, in the order of the first call.
    pub fn print(&self, label: &str) {
        for (name, wall, cpu, calls) in &self.rows {
            eprintln!(
                "stage {label} {name} wall_ms {:.1} cpu_ms {:.1} calls {calls}",
                *wall as f64 / 1e6,
                *cpu as f64 / 1e6
            );
        }
    }
}

impl Default for StageLog {
    fn default() -> Self {
        Self::new()
    }
}
