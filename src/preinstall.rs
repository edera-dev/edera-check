use crate::checkers::preinstall::{
    byo_kernel::BYOKernelChecks, iommu::IOMMUChecks, kernel::KernelChecks, kvm::KvmChecks,
    memory::MemoryChecks, numa::NUMAChecks, pvh::PVHChecks, system::SystemChecks,
};
use crate::helpers::{BaseHypervisor, CheckGroup, host_executor::HostNamespaceExecutor};
use crate::recorders::preinstall::system::SystemRecorder as prerecorder;

use anyhow::{Result, bail};
use std::{collections::HashSet, path::Path};

/// Returns the groups that a preinstall run for `hypervisor` includes, with the host recorder
/// when `record_hostinfo` is set. Fails if `skip_checks` names a group that no run has.
pub fn check_groups(
    host_executor: &HostNamespaceExecutor,
    hypervisor: BaseHypervisor,
    byo_kernel: Option<bool>,
    record_hostinfo: bool,
    base_path: &Path,
    skip_checks: &[String],
) -> Result<Vec<Box<dyn CheckGroup>>> {
    // The installer keeps the running kernel by default on KVM, and installs the Edera kernel
    // by default on Xen.
    let byo_kernel = byo_kernel.unwrap_or(hypervisor == BaseHypervisor::Kvm);
    // Only an install of the Edera kernel changes what the host boots.
    let changes_boot = !byo_kernel;

    // a vector of boxed implementors of CheckGroup. a trait that represents a group of checks
    // for a particular category of attributes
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
    let unknown: Vec<&str> = skip_checks
        .iter()
        .filter(|id| !candidates.iter().any(|(_, group)| group.id() == *id))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        bail!(
            "unknown check id: {}. Run `edera-check preinstall list-checks` for the valid checks",
            unknown.join(", ")
        );
    }

    Ok(candidates
        .into_iter()
        .filter_map(|(included, group)| included.then_some(group))
        .collect())
}

/// Returns the groups to run, in category order: only those in `only_checks` when it is not
/// empty, and none in `skip_checks`. Fails if `only_checks` names a group that is not in `groups`.
pub fn select(
    mut groups: Vec<Box<dyn CheckGroup>>,
    only_checks: &[String],
    skip_checks: &[String],
) -> Result<Vec<Box<dyn CheckGroup>>> {
    // If only-checks is specified, only include checks that match the provided ID.
    if !only_checks.is_empty() {
        let valid_ids: HashSet<_> = groups.iter().map(|g| g.id().to_string()).collect();
        let unknown: Vec<&str> = only_checks
            .iter()
            .filter(|id| !valid_ids.contains(*id))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            bail!(
                "unknown check id: {}. Run `edera-check preinstall list-checks` for the valid checks",
                unknown.join(", ")
            );
        }
        groups.retain(|group| only_checks.contains(&group.id().to_string()));
    }
    groups.retain(|group| !skip_checks.contains(&group.id().to_string()));

    groups.sort_by_key(|g| g.category());
    Ok(groups)
}
