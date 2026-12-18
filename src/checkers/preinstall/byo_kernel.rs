use crate::helpers::{
    BaseHypervisor, CheckGroup, CheckGroupCategory, CheckGroupResult, CheckId, CheckResult,
    CheckResultValue::{Errored, Failed, Passed},
    host_executor::HostNamespaceExecutor,
    kernel as khelper, packages,
};

use async_trait::async_trait;
use futures::{FutureExt, future::join_all};
use procfs::sys::kernel;
use std::fs;

const GROUP_IDENTIFIER: &str = "byokernel";
const NAME: &str = "Bring-Your-Own Kernel Checks";
// Modules that the currently running kernel must have as loaded/builtin/loadable
// in order for it to be usable as a BYO kernel
const REQUIRED_MODULES_XEN: &[&str] = &[
    "nf_tables",
    "xen_evtchn",
    "xen-privcmd",
    "xen-netback",
    "xen-pciback",
    "xen-blkback",
    "xen-gntdev",
    "xen-gntalloc",
];
// The `kvm` group checks the virtualization modules.
const REQUIRED_MODULES_KVM: &[&str] = &["nf_tables"];

const KVER_FLOOR_PATCH: u16 = 0;
const KVER_FLOOR_MINOR: u8 = 15;
const KVER_FLOOR_MAJOR: u8 = 5;

pub struct BYOKernelChecks {
    host_executor: HostNamespaceExecutor,
    hypervisor: BaseHypervisor,
}

impl BYOKernelChecks {
    pub fn new(host_executor: HostNamespaceExecutor, hypervisor: BaseHypervisor) -> Self {
        BYOKernelChecks {
            host_executor,
            hypervisor,
        }
    }

    /// Run all the checkers asynchronously, then
    /// join and collect the results.
    pub async fn run_all(&self) -> CheckGroupResult {
        let results = join_all([self.has_modules().boxed(), self.version_is_good().boxed()]).await;

        let mut group_result = Passed;
        for res in results.iter() {
            // Set group result to Failed if we failed and aren't already in an Errored state
            if !matches!(group_result, Errored(_)) && matches!(res.result, Failed(_)) {
                group_result = Failed("".into());
            }

            if matches!(res.result, Errored(_)) {
                group_result = Errored("".into());
            }
        }

        CheckGroupResult {
            name: NAME.to_string(),
            result: group_result,
            results,
        }
    }

    /// Checks that the running kernel is at least version 5.15.0.
    ///
    /// Manual equivalent:
    /// ```sh
    /// uname -r  # must be >= 5.15.0
    /// ```
    async fn version_is_good(&self) -> CheckResult {
        let id = CheckId::ByoKernelVersion;
        let floor = kernel::Version::new(KVER_FLOOR_MAJOR, KVER_FLOOR_MINOR, KVER_FLOOR_PATCH);

        let passed = khelper::host_kver_above_floor(&self.host_executor, floor).await;

        match passed {
            Err(e) => CheckResult::new(id, Errored(e.to_string())),
            Ok(true) => CheckResult::new(id, Passed),
            Ok(false) => CheckResult::new(
                id,
                Failed(String::from("current kernel version is unsupported")),
            ),
        }
    }

    /// Checks that all required networking modules, and on Xen the Xen modules, are available as built-in,
    /// currently loaded, or loadable (present in `modules.dep`) for the running kernel.
    ///
    /// Manual equivalent:
    /// ```sh
    /// KV=$(uname -r)
    /// for mod in nf_tables xen_evtchn xen-privcmd xen-netback xen-pciback xen-blkback xen-gntdev xen-gntalloc; do
    ///   grep -q "$mod" /lib/modules/$KV/modules.builtin \
    ///     || grep -q "^${mod} " /proc/modules \
    ///     || grep -q "$mod" /lib/modules/$KV/modules.dep \
    ///     && echo "$mod: OK" || echo "$mod: MISSING"
    /// done
    /// ```
    async fn has_modules(&self) -> CheckResult {
        let id = CheckId::ByoKernelModules;

        let required_modules: Vec<String> = match self.hypervisor {
            BaseHypervisor::Xen => REQUIRED_MODULES_XEN,
            BaseHypervisor::Kvm => REQUIRED_MODULES_KVM,
        }
        .iter()
        .map(|s| s.to_string())
        .collect();

        // Search builtin modules
        let remaining = match khelper::find_builtins(&self.host_executor, &required_modules).await {
            Ok(r) => r,
            Err(e) => {
                return CheckResult::new(id, Errored(format!("getting kernel builtins {e}")));
            }
        };

        // Search loaded modules
        let remaining = match khelper::find_loaded(&self.host_executor, &remaining).await {
            Ok(r) => r,
            Err(e) => {
                return CheckResult::new(id, Errored(format!("getting kernel modules {e}")));
            }
        };

        // Search loadable modules
        let remaining = match khelper::find_loadable(&self.host_executor, &remaining).await {
            Ok(r) => r,
            Err(e) => {
                return CheckResult::new(id, Errored(format!("getting kernel modules {e}")));
            }
        };
        if remaining.is_empty() {
            return CheckResult::new(id, Passed);
        }

        let package = self
            .host_executor
            .spawn_in_host_ns({
                let remaining = remaining.clone();
                async move {
                    let os_release = fs::read_to_string("/etc/os-release").ok()?;
                    packages::kernel_modules_package(
                        packages::os_release_value(&os_release, "ID")?,
                        &khelper::kernel_release().ok()?,
                        &remaining,
                    )
                }
            })
            .await
            .ok()
            .flatten();
        packages::missing_unless_installable(
            &self.host_executor,
            id,
            format!("missing {:?}", remaining),
            package,
        )
        .await
    }
}

#[async_trait]
impl CheckGroup for BYOKernelChecks {
    fn id(&self) -> &str {
        GROUP_IDENTIFIER
    }

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Bring Your Own Kernel requirement checks"
    }

    async fn run(&self) -> CheckGroupResult {
        self.run_all().await
    }

    fn category(&self) -> CheckGroupCategory {
        CheckGroupCategory::Required
    }
}
