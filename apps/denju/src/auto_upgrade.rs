//! Optional daily upgrades, run by the background service.
//!
//! The service starts a separate `denju upgrade --unattended` process, which installs and checks
//! the new version but leaves the service alone. The service then replaces itself with it.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use denju_local::{LocalPaths, ServiceManager};
use denju_wire::CliErrorCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    build_version,
    commands::AutoUpgradeArg,
    context::{local_error, now_unix_ms},
    setup::RuntimeError,
    upgrade::installation_source,
};

const SETTINGS_VERSION: u32 = 1;
/// The service inherits almost no environment, so `--auto on` records what an upgrade needs: how
/// the npm launcher started Denju, and a PATH on which npm and Node can be found.
const RECORDED_ENVIRONMENT: [&str; 6] = [
    "PATH",
    "DENJU_INSTALL_SOURCE",
    "DENJU_INSTALL_PACKAGE",
    "DENJU_INSTALL_TARGET",
    "DENJU_INSTALL_MANAGER",
    "DENJU_INSTALL_COMMAND",
];

#[derive(Debug, Serialize, Deserialize)]
struct Settings {
    version: u32,
    environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LastCheck {
    pub checked_at_unix_ms: i64,
    pub state: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AutoUpgradeOutcome {
    pub enabled: bool,
    pub service_running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check: Option<LastCheck>,
}

pub(crate) fn configure(argument: AutoUpgradeArg) -> Result<AutoUpgradeOutcome, RuntimeError> {
    let paths = LocalPaths::discover().map_err(local_error)?;
    let settings = settings_path(&paths);
    match argument {
        AutoUpgradeArg::On => {
            if cfg!(windows) {
                return Err(RuntimeError::new(
                    CliErrorCode::InvalidArguments,
                    "automatic upgrades are not available on Windows yet",
                )
                .recovery("denju upgrade"));
            }
            installation_source(&paths)?;
            let environment = RECORDED_ENVIRONMENT
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?)))
                .collect();
            fs::create_dir_all(&paths.root).map_err(local_error)?;
            write_json(
                &settings,
                &Settings {
                    version: SETTINGS_VERSION,
                    environment,
                },
            )?;
        }
        AutoUpgradeArg::Off => match fs::remove_file(&settings) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(local_error(error));
            }
            _ => {}
        },
        AutoUpgradeArg::Status => {}
    }
    Ok(AutoUpgradeOutcome {
        enabled: settings.is_file(),
        service_running: ServiceManager::status(&paths).is_ok_and(|status| status.running),
        last_check: read_json(&last_check_path(&paths)),
    })
}

pub(crate) fn configure_text(outcome: &AutoUpgradeOutcome) -> String {
    if !outcome.enabled {
        return "Automatic upgrades are off.".to_owned();
    }
    let mut lines = vec!["Automatic upgrades are on. Denju checks once a day.".to_owned()];
    if !outcome.service_running {
        lines.push(
            "The background service is not running, so nothing is checked until it is.".into(),
        );
    }
    if let Some(last) = &outcome.last_check {
        lines.push(match (&last.error, last.state.as_str()) {
            (Some(error), _) => format!("The last check failed: {error}"),
            (None, "upgraded") => format!("The last check upgraded Denju to {}.", last.version),
            _ => format!("The last check found nothing newer than {}.", last.version),
        });
    }
    lines.join("\n")
}

/// Returns once a newer version is installed, with the executable the service should become.
pub(crate) async fn run(paths: &LocalPaths, second: Duration) -> Result<PathBuf, RuntimeError> {
    // Once the file is replaced, Linux reports this path as deleted.
    let executable = std::env::current_exe().map_err(local_error)?;
    let mut wait = Duration::ZERO;
    loop {
        // Look at the setting often, so turning it on or off needs no restart.
        let tick = second * 300;
        tokio::time::sleep(tick).await;
        wait = wait.saturating_sub(tick);
        let Some(settings) = read_json::<Settings>(&settings_path(paths))
            .filter(|settings| settings.version == SETTINGS_VERSION)
        else {
            // Turning it off and on again asks for a check now.
            wait = Duration::ZERO;
            continue;
        };
        if !wait.is_zero() {
            continue;
        }
        let result = upgrade(&executable, &settings).await;
        // This also picks up a version that somebody installed without restarting the service.
        let upgraded = matches!(&result, Ok(check) if check.version != build_version());
        wait = second * if result.is_ok() { 86_400 } else { 21_600 };
        let last = result.unwrap_or_else(|error| LastCheck {
            checked_at_unix_ms: 0,
            state: "failed".to_owned(),
            version: build_version().to_owned(),
            error: Some(error.message),
        });
        // Losing this record must not stop the service.
        let _ = write_json(
            &last_check_path(paths),
            &LastCheck {
                checked_at_unix_ms: now_unix_ms(),
                ..last
            },
        );
        if upgraded {
            return Ok(executable);
        }
    }
}

async fn upgrade(executable: &Path, settings: &Settings) -> Result<LastCheck, RuntimeError> {
    #[derive(Deserialize)]
    struct Envelope {
        result: Option<Upgraded>,
        error: Option<Failed>,
    }
    #[derive(Deserialize)]
    struct Upgraded {
        state: String,
        version: String,
    }
    #[derive(Deserialize)]
    struct Failed {
        message: String,
    }

    if let Some(target) = settings.environment.get("DENJU_INSTALL_TARGET")
        && Path::new(target).canonicalize().ok() != executable.canonicalize().ok()
    {
        return Err(local_error(
            "Denju was installed another way since; run denju upgrade --auto on again",
        ));
    }
    let output = tokio::process::Command::new(executable)
        .args(["--json", "upgrade", "--unattended"])
        .envs(&settings.environment)
        .env_remove("DENJU_INSTALL_VERSION")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(local_error)?;
    let envelope: Envelope = serde_json::from_slice(&output.stdout).map_err(local_error)?;
    match (envelope.result, envelope.error) {
        (Some(result), _) => Ok(LastCheck {
            checked_at_unix_ms: 0,
            state: result.state,
            version: result.version,
            error: None,
        }),
        (None, Some(error)) => Err(local_error(error.message)),
        (None, None) => Err(local_error("the upgrade gave no result")),
    }
}

/// Continues the service as the upgraded executable. Keeping the process means that systemd,
/// launchd, and a plain session all go on supervising it.
#[cfg(unix)]
pub(crate) fn become_upgraded(executable: &Path) -> RuntimeError {
    use std::os::unix::process::CommandExt;

    let arguments = std::env::args_os().skip(1);
    local_error(
        std::process::Command::new(executable)
            .args(arguments)
            .exec(),
    )
}

#[cfg(not(unix))]
pub(crate) fn become_upgraded(_: &Path) -> RuntimeError {
    local_error("automatic upgrades are not available on this platform")
}

/// Whether `candidate` is a later plain `major.minor.patch` version than `current`.
pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(version: &str) -> Option<[u64; 3]> {
        let numbers: Vec<u64> = version
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        numbers.try_into().ok()
    }
    matches!((parts(candidate), parts(current)), (Some(a), Some(b)) if a > b)
}

fn settings_path(paths: &LocalPaths) -> PathBuf {
    paths.root.join("auto-upgrade.json")
}

fn last_check_path(paths: &LocalPaths) -> PathBuf {
    paths.run.join("auto-upgrade.last.json")
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), RuntimeError> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(value).map_err(local_error)?).map_err(local_error)?;
    fs::rename(temporary, path).map_err(local_error)
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn only_a_later_plain_version_counts_as_newer() {
        assert!(is_newer("0.4.10", "0.4.9"));
        assert!(is_newer("1.0.0", "0.9.9"));
        for (candidate, current) in [
            ("0.4.2", "0.4.2"),
            ("0.4.1", "0.4.2"),
            ("0.5.0-rc.1", "0.4.2"),
            ("0.5.0", "0.4.2-dry-run"),
            ("0.5", "0.4.2"),
        ] {
            assert!(!is_newer(candidate, current), "{candidate} vs {current}");
        }
    }
}
