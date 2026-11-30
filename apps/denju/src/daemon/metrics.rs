use std::{fs, time::Duration};

use denju_local::LocalPaths;
use denju_wire::CliErrorCode;
use serde::Serialize;
use tokio::sync::watch;

use crate::{
    context::{local_error, now_unix_ms},
    setup::RuntimeError,
};

#[derive(Clone, Default, Serialize)]
pub(super) struct RemoteStats {
    pub remote_attempts_total: u64,
    pub remote_sync_errors_total: u64,
    pub consecutive_remote_failures: u64,
    pub last_remote_error_category: Option<CliErrorCode>,
    pub last_remote_error_unix_ms: Option<i64>,
    pub remote_in_flight: bool,
    pub last_remote_sync_duration_ms: u64,
    pub retry_delay_ms: u64,
    pub next_remote_attempt_unix_ms: Option<i64>,
    pub last_remote_success_unix_ms: Option<i64>,
}

#[derive(Default, Serialize)]
pub(super) struct Health {
    pub updated_at_unix_ms: i64,
    pub iterations: u64,
    pub watcher_mode: &'static str,
    pub last_scan_full_hash: bool,
    pub full_hash_scans_total: u64,
    pub periodic_full_hash_scans_total: u64,
    pub last_full_hash_at_unix_ms: Option<i64>,
    pub capture_errors_total: u64,
    pub last_capture_duration_ms: u64,
}

impl Health {
    pub(super) fn write(
        &self,
        paths: &LocalPaths,
        remote: &RemoteStats,
        process: &ProcessStats,
    ) -> Result<(), RuntimeError> {
        #[derive(Serialize)]
        struct Snapshot<'a> {
            version: u32,
            #[serde(flatten)]
            local: &'a Health,
            #[serde(flatten)]
            remote: &'a RemoteStats,
            process: &'a ProcessStats,
        }
        let snapshot = Snapshot {
            version: 2,
            local: self,
            remote,
            process,
        };
        let bytes = serde_json::to_vec(&snapshot).map_err(local_error)?;
        let temporary = paths.run.join("daemon.metrics.json.tmp");
        fs::write(&temporary, bytes).map_err(local_error)?;
        fs::rename(temporary, paths.run.join("daemon.metrics.json")).map_err(local_error)?;
        fs::write(
            paths.run.join("daemon.health"),
            self.updated_at_unix_ms.to_string(),
        )
        .map_err(local_error)
    }
}

#[derive(Clone, Default, Serialize)]
pub(super) struct ProcessStats {
    sampled_at_unix_ms: i64,
    resident_bytes: Option<u64>,
    virtual_bytes: Option<u64>,
    threads: Option<u64>,
    open_descriptors_or_handles: Option<u64>,
}

pub(super) async fn sample_process(output: watch::Sender<ProcessStats>) {
    loop {
        let mut stats = process_stats().await;
        stats.sampled_at_unix_ms = now_unix_ms();
        output.send_replace(stats);
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

#[cfg(target_os = "linux")]
async fn process_stats() -> ProcessStats {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| -> Option<u64> {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    ProcessStats {
        resident_bytes: field("VmRSS:").and_then(|n| n.checked_mul(1024)),
        virtual_bytes: field("VmSize:").and_then(|n| n.checked_mul(1024)),
        threads: field("Threads:"),
        open_descriptors_or_handles: fs::read_dir("/proc/self/fd")
            .ok()
            .map(|fds| fds.count().saturating_sub(1) as u64),
        ..Default::default()
    }
}

#[cfg(any(target_os = "macos", windows))]
async fn sample_command(program: &str, args: &[&str]) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    command.args(args).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW for the background service.
    let result = tokio::time::timeout(Duration::from_secs(3), command.output())
        .await
        .ok()?
        .ok()?;
    if !result.status.success() {
        return None;
    }
    String::from_utf8(result.stdout).ok()
}

#[cfg(target_os = "macos")]
async fn process_stats() -> ProcessStats {
    let pid = std::process::id().to_string();
    let sizes = sample_command("/bin/ps", &["-p", &pid, "-o", "rss=,vsz="])
        .await
        .unwrap_or_default();
    let mut fields = sizes
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok());
    ProcessStats {
        resident_bytes: fields.next().and_then(|n| n.checked_mul(1024)),
        virtual_bytes: fields.next().and_then(|n| n.checked_mul(1024)),
        threads: sample_command("/bin/ps", &["-M", "-p", &pid, "-o", "state="])
            .await
            .map(|s| s.lines().filter(|line| !line.trim().is_empty()).count() as u64),
        ..Default::default()
    }
}

#[cfg(windows)]
async fn process_stats() -> ProcessStats {
    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return ProcessStats::default();
    };
    let shell = std::path::PathBuf::from(system_root)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!(
        "$p=Get-Process -Id {}; $p.WorkingSet64; $p.VirtualMemorySize64; $p.Threads.Count; $p.HandleCount",
        std::process::id()
    );
    let values = sample_command(
        &shell.to_string_lossy(),
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
    .await
    .unwrap_or_default();
    let mut fields = values.split_whitespace().filter_map(|v| v.parse().ok());
    ProcessStats {
        resident_bytes: fields.next(),
        virtual_bytes: fields.next(),
        threads: fields.next(),
        open_descriptors_or_handles: fields.next(),
        ..Default::default()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn process_stats() -> ProcessStats {
    ProcessStats::default()
}
