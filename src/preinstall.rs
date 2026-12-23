use crate::checkers::preinstall::{
    byo_kernel::BYOKernelChecks, iommu::IOMMUChecks, kernel::KernelChecks, kvm::KvmChecks,
    memory::MemoryChecks, numa::NUMAChecks, pvh::PVHChecks, system::SystemChecks,
};
use crate::helpers::{BaseHypervisor, CheckGroup, host_executor::HostNamespaceExecutor};
use crate::recorders::preinstall::system::SystemRecorder as prerecorder;

use crate::report::{self, RunEvent, RunReport, UnknownCheckIds};

use anyhow::Result;
use std::path::Path;

/// What a preinstall run checks and where it writes its report.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub hypervisor: BaseHypervisor,
    /// Whether the host keeps its running kernel. `None` takes the installer's default for
    /// the hypervisor.
    pub byo_kernel: Option<bool>,
    /// Whether the run records information about the host in the report.
    pub record_hostinfo: bool,
    /// The IDs of the only groups to run. Empty runs every group.
    pub only_checks: Vec<String>,
    /// The IDs of the groups not to run.
    pub skip_checks: Vec<String>,
    /// The directory that holds the report archive. `None` is the temporary directory.
    pub report_dir: Option<String>,
}

/// Runs the preinstall groups that `options` selects, calls `on_event` as each one starts and
/// finishes, and writes the report archive. Fails with `UnknownCheckIds` if `options` names a
/// group that does not exist.
pub async fn run(
    host_executor: &HostNamespaceExecutor,
    options: &Options,
    on_event: impl FnMut(RunEvent<'_>) + Send,
) -> Result<RunReport> {
    let base_path =
        report::report_path(host_executor, options.report_dir.clone(), "preinstall").await?;
    let groups = check_groups(host_executor, options, &base_path)?;
    let groups = report::select(groups, &options.only_checks, &options.skip_checks)?;
    report::run_groups(groups, base_path, host_executor, on_event).await
}

/// Returns the groups that a preinstall run for `options.hypervisor` includes, with the host
/// recorder when `options.record_hostinfo` is set, before `only_checks` and `skip_checks` apply.
/// The recorder writes under `base_path`. Fails if `options.skip_checks` names a group that no
/// run has.
pub fn check_groups(
    host_executor: &HostNamespaceExecutor,
    options: &Options,
    base_path: &Path,
) -> Result<Vec<Box<dyn CheckGroup>>, UnknownCheckIds> {
    let Options {
        hypervisor,
        byo_kernel,
        record_hostinfo,
        skip_checks,
        ..
    } = options.clone();
    // The installer keeps the running kernel by default on KVM, and installs the Edera kernel
    // by default on Xen.
    let byo_kernel = byo_kernel.unwrap_or(hypervisor == BaseHypervisor::Kvm);
    // Only an install of the Edera kernel changes what the host boots.
    let changes_boot = !byo_kernel;

    // Every preinstall group, with whether this run includes it.
    let xen = hypervisor == BaseHypervisor::Xen;
    let candidates: Vec<(bool, Box<dyn CheckGroup>)> = vec![
        (
            true,
            Box::new(SystemChecks::new(host_executor.clone(), changes_boot)),
        ),
        (true, Box::new(MemoryChecks::new(host_executor.clone()))),
        (
            true,
            Box::new(PVHChecks::new(host_executor.clone(), hypervisor.clone())),
        ),
        (!xen, Box::new(KvmChecks::new(host_executor.clone()))),
        (xen, Box::new(KernelChecks::new(host_executor.clone()))),
        (true, Box::new(IOMMUChecks::new(host_executor.clone()))),
        (xen, Box::new(NUMAChecks::new(host_executor.clone()))),
        (
            byo_kernel,
            Box::new(BYOKernelChecks::new(host_executor.clone(), hypervisor)),
        ),
        (
            record_hostinfo,
            Box::new(prerecorder::new(host_executor.clone(), base_path)),
        ),
    ];

    // A skip list can name a group that only another hypervisor or flag runs.
    let unknown: Vec<String> = skip_checks
        .iter()
        .filter(|id| !candidates.iter().any(|(_, group)| group.id() == *id))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(UnknownCheckIds(unknown));
    }

    Ok(candidates
        .into_iter()
        .filter_map(|(included, group)| included.then_some(group))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}

    #[allow(dead_code)]
    fn run_is_send(host_executor: &HostNamespaceExecutor, options: &Options) {
        assert_send(&run(host_executor, options, |_| {}));
    }
}
