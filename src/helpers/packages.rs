use crate::helpers::{
    CheckId, CheckResult,
    CheckResultValue::{Failed, Passed},
    host_executor::HostNamespaceExecutor,
    kernel::normalize_module_name,
};

use anyhow::{Result, anyhow, bail};
use log::debug;
use std::{
    fs,
    process::{Command, Output, Stdio},
};

/// The package managers of the distributions that Edera Protect can install on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageManager {
    Dnf,
    Yum,
    Tdnf,
    Zypper,
    Apt,
    Apk,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PackageState {
    Installed,
    /// The package metadata has the package. Apt refreshes its package lists first; the other
    /// managers read only their local metadata cache, and give `Unavailable` without one.
    Installable,
    Unavailable,
}

impl PackageManager {
    pub fn program(self) -> &'static str {
        match self {
            PackageManager::Dnf => "dnf",
            PackageManager::Yum => "yum",
            PackageManager::Tdnf => "tdnf",
            PackageManager::Zypper => "zypper",
            PackageManager::Apt => "apt-get",
            PackageManager::Apk => "apk",
        }
    }

    /// The package managers that the distribution an os-release file describes can have, in
    /// the order to prefer them, from its `ID`, or else from its `ID_LIKE`.
    pub fn for_os_release(os_release: &str) -> &'static [PackageManager] {
        let id = os_release_value(os_release, "ID");
        let like = os_release_value(os_release, "ID_LIKE").unwrap_or_default();
        id.into_iter()
            .chain(like.split_whitespace())
            .map(|id| match id {
                "debian" | "ubuntu" => &[PackageManager::Apt][..],
                "rhel" | "fedora" | "centos" | "amzn" => {
                    &[PackageManager::Dnf, PackageManager::Yum]
                }
                "azurelinux" | "mariner" => &[PackageManager::Tdnf],
                "suse" | "opensuse" | "sles" => &[PackageManager::Zypper],
                "alpine" => &[PackageManager::Apk],
                _ => &[],
            })
            .find(|managers| !managers.is_empty())
            .unwrap_or_default()
    }

    /// The package manager of the host's distribution, as `/etc/os-release` names it. Run it in
    /// the host namespace.
    pub fn for_host() -> Result<PackageManager> {
        let os_release = fs::read_to_string("/etc/os-release")
            .map_err(|e| anyhow!("reading /etc/os-release: {e}"))?;
        let managers = PackageManager::for_os_release(&os_release);
        if managers.is_empty() {
            bail!(
                "unsupported distribution {}",
                os_release_value(&os_release, "ID").unwrap_or("with no ID in /etc/os-release")
            );
        }
        managers
            .iter()
            .copied()
            .find(|manager| {
                Command::new(manager.program())
                    .arg("--version")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .ok_or_else(|| {
                let programs: Vec<_> = managers.iter().map(|m| m.program()).collect();
                anyhow!("{} not found in PATH", programs.join(" or "))
            })
    }

    /// Reads the state of `package` from the package database and the package metadata. It
    /// installs nothing, but refreshes apt's package lists. Run it in the host namespace.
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
            PackageManager::Apt => {
                let update = Command::new("apt-get")
                    .args(["update", "-qq"])
                    .env("LC_ALL", "C")
                    .stdin(Stdio::null())
                    .output()?;
                if !update.status.success() {
                    bail!(
                        "apt-get update failed: {}",
                        String::from_utf8_lossy(&update.stderr).trim()
                    );
                }
                apt_candidate(&String::from_utf8_lossy(
                    &run("apt-cache", &["policy"])?.stdout,
                ))
                .is_some()
            }
            PackageManager::Dnf | PackageManager::Yum => {
                let output = run(self.program(), &["-C", "-q", "repoquery", "--available"])?;
                output.status.success() && !output.stdout.trim_ascii().is_empty()
            }
            PackageManager::Tdnf => run("tdnf", &["-C", "-q", "list", "available"])?
                .status
                .success(),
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

/// The required modules that Ubuntu ships in `linux-modules-extra` instead of `linux-modules`.
/// Its cloud kernels, such as `-aws`, have no `linux-modules-extra` and ship them all in
/// `linux-modules`.
const UBUNTU_EXTRA_MODULES: &[&str] = &["xen_blkback"];

/// The package that provides every module in `missing` for `kernel_release`, on the
/// distribution with `os_id` (the `ID` of os-release), if a single package does.
pub fn kernel_modules_package(
    os_id: &str,
    kernel_release: &str,
    missing: &[String],
) -> Option<String> {
    let in_extra =
        |module: &String| UBUNTU_EXTRA_MODULES.contains(&normalize_module_name(module).as_str());
    match os_id {
        "ubuntu" if !missing.is_empty() && missing.iter().all(in_extra) => {
            Some(format!("linux-modules-extra-{kernel_release}"))
        }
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
    let Some(name) = package else {
        return CheckResult::new(id, Failed(missing));
    };
    let state = host_executor
        .spawn_in_host_ns({
            let name = name.clone();
            async move { PackageManager::for_host()?.state(&name) }
        })
        .await;
    match state {
        Ok(Ok(PackageState::Installable)) => CheckResult::new(id, Passed).with_note(format!(
            "{missing}, which {name} provides: install it before Edera Protect"
        )),
        state => {
            debug!("state of {name}: {state:?}");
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

/// The value of `key` in an os-release file, without its quotes.
pub fn os_release_value<'a>(os_release: &'a str, key: &str) -> Option<&'a str> {
    os_release.lines().find_map(|line| {
        line.strip_prefix(key)?
            .strip_prefix('=')
            .map(|value| value.trim().trim_matches(['"', '\'']))
    })
}

#[cfg(test)]
mod tests {
    use super::{PackageManager, apt_candidate, kernel_modules_package, os_release_value};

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
    fn kernel_modules_package_only_when_it_ships_every_missing_module() {
        let missing = |modules: &[&str]| modules.iter().map(|m| m.to_string()).collect::<Vec<_>>();
        assert_eq!(
            kernel_modules_package("ubuntu", "6.8.0-1-generic", &missing(&["xen-blkback"])),
            Some("linux-modules-extra-6.8.0-1-generic".into())
        );
        assert_eq!(
            kernel_modules_package("ubuntu", "6.8.0-1-generic", &missing(&["nf_tables"])),
            None
        );
        assert_eq!(
            kernel_modules_package(
                "ubuntu",
                "6.8.0-1-generic",
                &missing(&["xen-blkback", "nf_tables"])
            ),
            None
        );
        assert_eq!(
            kernel_modules_package("ubuntu", "6.8.0-1-generic", &[]),
            None
        );
        assert_eq!(
            kernel_modules_package("debian", "6.1.0-1-amd64", &missing(&["xen-blkback"])),
            None
        );
    }

    #[test]
    fn package_manager_comes_from_the_distribution() {
        use PackageManager::*;
        let cases: &[(&str, &[PackageManager])] = &[
            ("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n", &[Apt]),
            ("ID=debian\n", &[Apt]),
            ("ID=\"amzn\"\nID_LIKE=\"fedora\"\n", &[Dnf, Yum]),
            (
                "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n",
                &[Dnf, Yum],
            ),
            ("ID=azurelinux\n", &[Tdnf]),
            ("ID=mariner\n", &[Tdnf]),
            ("ID=\"sles\"\nID_LIKE=\"suse\"\n", &[Zypper]),
            (
                "ID=\"opensuse-leap\"\nID_LIKE=\"suse opensuse\"\n",
                &[Zypper],
            ),
            ("ID=alpine\n", &[Apk]),
            ("ID=nixos\n", &[]),
            ("", &[]),
        ];
        for (os_release, managers) in cases {
            assert_eq!(
                PackageManager::for_os_release(os_release),
                *managers,
                "{os_release:?}"
            );
        }
    }

    #[test]
    fn os_release_value_strips_quotes_and_matches_the_whole_key() {
        let os_release = "NAME=\"Ubuntu\"\nID_LIKE=debian\nID=ubuntu\nVERSION_ID='24.04'\n";
        assert_eq!(os_release_value(os_release, "ID"), Some("ubuntu"));
        assert_eq!(os_release_value(os_release, "ID_LIKE"), Some("debian"));
        assert_eq!(os_release_value(os_release, "VERSION_ID"), Some("24.04"));
        assert_eq!(os_release_value(os_release, "VERSION"), None);
    }
}
