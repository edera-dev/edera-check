use crate::helpers::{
    CheckId, CheckResult,
    CheckResultValue::{Failed, Passed},
    host_executor::HostNamespaceExecutor,
};

use anyhow::Result;
use log::{debug, warn};
use std::process::{Command, Output, Stdio};

/// The package managers that an installer can use, in the order that it tries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageManager {
    Dnf,
    Yum,
    Zypper,
    Apt,
    Apk,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PackageState {
    Installed,
    /// The local package metadata has the package. A manager with no metadata cache gives
    /// `Unavailable`, because the check does not download metadata.
    Installable,
    Unavailable,
}

impl PackageManager {
    pub const ALL: [PackageManager; 5] = [
        PackageManager::Dnf,
        PackageManager::Yum,
        PackageManager::Zypper,
        PackageManager::Apt,
        PackageManager::Apk,
    ];

    pub fn program(self) -> &'static str {
        match self {
            PackageManager::Dnf => "dnf",
            PackageManager::Yum => "yum",
            PackageManager::Zypper => "zypper",
            PackageManager::Apt => "apt-get",
            PackageManager::Apk => "apk",
        }
    }

    /// The first package manager in PATH. Run it in the host namespace.
    pub fn find() -> Option<PackageManager> {
        PackageManager::ALL.into_iter().find(|manager| {
            Command::new(manager.program())
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    }

    /// Reads the state of `package` from the package database and the local metadata, with no
    /// change to the host. Run it in the host namespace.
    pub fn state(self, package: &str) -> Result<PackageState> {
        let run = |program: &str, args: &[&str]| -> Result<Output> {
            Ok(Command::new(program)
                .args(args)
                .arg(package)
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .output()?)
        };
        let installed = match self {
            PackageManager::Apt => {
                run("dpkg-query", &["-W", "-f=${db:Status-Status}"])?.stdout == b"installed"
            }
            PackageManager::Apk => run("apk", &["info", "-e"])?.status.success(),
            _ => run("rpm", &["-q"])?.status.success(),
        };
        if installed {
            return Ok(PackageState::Installed);
        }
        let installable = match self {
            PackageManager::Apt => apt_candidate(&String::from_utf8_lossy(
                &run("apt-cache", &["policy"])?.stdout,
            ))
            .is_some(),
            PackageManager::Dnf | PackageManager::Yum => {
                let output = run(self.program(), &["-C", "-q", "repoquery", "--available"])?;
                output.status.success() && !output.stdout.trim_ascii().is_empty()
            }
            PackageManager::Zypper => run(
                "zypper",
                &[
                    "--no-refresh",
                    "-n",
                    "-q",
                    "search",
                    "-x",
                    "-t",
                    "package",
                    "--uninstalled-only",
                ],
            )?
            .status
            .success(),
            PackageManager::Apk => !run("apk", &["search", "-x", "-q"])?
                .stdout
                .trim_ascii()
                .is_empty(),
        };
        Ok(if installable {
            PackageState::Installable
        } else {
            PackageState::Unavailable
        })
    }
}

/// The package that provides the kernel modules of `kernel_release` that its base package lacks,
/// on the distribution with `os_id` (the `ID` of os-release).
pub fn kernel_modules_package(os_id: &str, kernel_release: &str) -> Option<String> {
    match os_id {
        "ubuntu" => Some(format!("linux-modules-extra-{kernel_release}")),
        _ => None,
    }
}

/// Gives the result of a check that found something `missing` that `package` provides: the check passes
/// when the host can install the package, because an installer installs it before Edera
/// Protect needs it, and fails when the package is already installed or cannot be installed.
pub async fn missing_unless_installable(
    host_executor: &HostNamespaceExecutor,
    id: CheckId,
    missing: String,
    package: Option<String>,
) -> CheckResult {
    let Some(package) = package else {
        return CheckResult::new(id, Failed(missing));
    };
    let state = host_executor
        .spawn_in_host_ns({
            let package = package.clone();
            async move {
                let manager = PackageManager::find()
                    .ok_or_else(|| anyhow::anyhow!("no supported package manager in PATH"))?;
                manager.state(&package)
            }
        })
        .await;
    match state {
        Ok(Ok(PackageState::Installable)) => {
            let note =
                format!("{missing}, which {package} provides: install it before Edera Protect");
            warn!("{note}");
            CheckResult::new_with_output(id, Passed, Some(note))
        }
        state => {
            debug!("state of {package}: {state:?}");
            CheckResult::new(id, Failed(missing))
        }
    }
}

/// The version that `apt-cache policy` would install, if any.
fn apt_candidate(policy: &str) -> Option<&str> {
    policy
        .lines()
        .find_map(|line| line.trim().strip_prefix("Candidate:"))
        .map(str::trim)
        .filter(|candidate| *candidate != "(none)")
}

/// The `ID` of an os-release file.
pub fn os_release_id(os_release: &str) -> Option<&str> {
    os_release
        .lines()
        .find_map(|line| line.strip_prefix("ID="))
        .map(|id| id.trim_matches('"'))
}

#[cfg(test)]
mod tests {
    use super::{apt_candidate, os_release_id};

    #[test]
    fn apt_candidate_is_none_for_an_unknown_or_uninstallable_package() {
        let installable = "linux-modules-extra-6.8.0-147-generic:\n  Installed: (none)\n  Candidate: 6.8.0-147.147\n  Version table:\n";
        assert_eq!(apt_candidate(installable), Some("6.8.0-147.147"));
        assert_eq!(
            apt_candidate(
                "linux-modules-extra-6.8.0-1-custom:\n  Installed: (none)\n  Candidate: (none)\n"
            ),
            None
        );
        assert_eq!(apt_candidate(""), None);
    }

    #[test]
    fn os_release_id_ignores_id_like_and_quotes() {
        assert_eq!(
            os_release_id("NAME=\"Ubuntu\"\nID_LIKE=debian\nID=ubuntu\n"),
            Some("ubuntu")
        );
        assert_eq!(os_release_id("ID=\"amzn\"\n"), Some("amzn"));
    }
}
