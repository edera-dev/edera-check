use async_trait::async_trait;
use bytesize::ByteSize;
use futures::{FutureExt, future::join_all};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use walkdir::{WalkDir, os::unix::MetadataExt};

use crate::helpers::{
    CheckGroup, CheckGroupCategory, CheckGroupResult, CheckId, CheckResult,
    CheckResultValue::{Errored, Failed, Passed, Skipped},
    host_executor::HostNamespaceExecutor,
};
use crate::recorders::common::CommonSystemRecorder;

const GROUP_IDENTIFIER: &str = "sysinfo";
const NAME: &str = "Postinstall System Info Recorder";

pub struct SystemRecorder {
    common: CommonSystemRecorder,
    journal_since: String,
}

impl SystemRecorder {
    /// `report_path` is the bundle directory that holds every group's report directory.
    /// `journal_since` bounds every journal export, as a `journalctl --since` value.
    pub fn new(
        host_executor: HostNamespaceExecutor,
        report_path: &Path,
        journal_since: String,
    ) -> Self {
        SystemRecorder {
            common: CommonSystemRecorder::new(host_executor, report_path.join(GROUP_IDENTIFIER)),
            journal_since,
        }
    }

    async fn run_journal_export(&self, tool: &str) -> CheckResult {
        self.common
            .run_tool(tool, &["--since", &self.journal_since])
            .await
    }

    /// Run all the recorders asynchronously, then
    /// join and collect the results.
    pub async fn run_all(&self) -> CheckGroupResult {
        let results = join_all([
            self.common.record_lspci().boxed(),
            self.common.record_dmidecode().boxed(),
            self.common.record_cpuinfo().boxed(),
            self.common.record_cmdline().boxed(),
            self.common.record_grub_cfg().boxed(),
            self.common.record_kernel_cfg().boxed(),
            self.common.record_loaded_modules().boxed(),
            self.common.record_meminfo().boxed(),
            self.common.record_vmstat().boxed(),
            self.common.record_slabinfo().boxed(),
            self.common.record_mounts().boxed(),
            self.common.record_mountinfo().boxed(),
            self.common.record_nftables_ruleset().boxed(),
            self.common.record_links().boxed(),
            self.common.record_routes().boxed(),
            self.common.record_neighbours().boxed(),
            self.record_hv_console().boxed(),
            self.record_hv_debug_info().boxed(),
            self.record_daemon_logs().boxed(),
            self.record_cri_logs().boxed(),
            self.record_storage_logs().boxed(),
            self.record_kubelet_logs().boxed(),
            self.record_network_logs().boxed(),
            self.record_containerd_logs().boxed(),
            self.record_crio_logs().boxed(),
            self.record_shim_events_logs().boxed(),
            self.record_shim_daemon_log().boxed(),
            self.record_shim_processes().boxed(),
            self.record_shim_scratch_usage().boxed(),
            self.record_protect_state_usage().boxed(),
            self.record_containerd_config().boxed(),
            self.record_containerd_config_dump().boxed(),
            self.record_crio_config().boxed(),
            self.record_crictl_pods().boxed(),
            self.record_crictl_containers().boxed(),
            self.record_ctr_tasks().boxed(),
            self.record_oxenstored_logs().boxed(),
            self.record_xen_capabilities().boxed(),
            self.record_boot_log().boxed(),
            self.record_orchestrator_logs().boxed(),
            self.record_preinit_logs().boxed(),
            self.record_daemon_toml().boxed(),
        ])
        .await;

        let mut group_result = Passed;
        for res in results.iter() {
            if !matches!(group_result, Errored(_)) && matches!(res.result, Failed(_)) {
                group_result = Failed(String::from("group failed"));
            }

            if matches!(res.result, Errored(_)) {
                group_result = Errored(String::from("group errored"));
            }
        }

        CheckGroupResult {
            name: NAME.to_string(),
            result: group_result,
            results,
        }
    }

    /// Records the Xen hypervisor console log via the protect-ctl tool.
    ///
    /// Manual equivalent:
    /// ```sh
    /// protect-ctl host hv-console
    /// ```
    pub async fn record_hv_console(&self) -> CheckResult {
        self.common
            .run_tool("protect-ctl host hv-console", &[])
            .await
    }

    /// Records the Xen hypervisor debug state via the protect-ctl tool.
    ///
    /// Manual equivalent:
    /// ```sh
    /// protect-ctl host hv-debug-info
    /// ```
    pub async fn record_hv_debug_info(&self) -> CheckResult {
        self.common
            .run_tool("protect-ctl host hv-debug-info", &[])
            .await
    }

    /// Records the `protect-daemon` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-daemon -o export --since <journal-since>
    /// ```
    pub async fn record_daemon_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-daemon -o export")
            .await
    }

    /// Records the `protect-cri` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-cri -o export --since <journal-since>
    /// ```
    pub async fn record_cri_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-cri -o export")
            .await
    }

    /// Records the `protect-storage` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-storage -o export --since <journal-since>
    /// ```
    pub async fn record_storage_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-storage -o export")
            .await
    }

    /// Records the `protect-network` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-network -o export --since <journal-since>
    /// ```
    pub async fn record_network_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-network -o export")
            .await
    }

    /// Records the `containerd` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u containerd -o export --since <journal-since>
    /// ```
    pub async fn record_containerd_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u containerd -o export")
            .await
    }

    /// Records the `crio` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u crio -o export --since <journal-since>
    /// ```
    pub async fn record_crio_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u crio -o export")
            .await
    }

    /// Records the journalctl log of the ttrpc events sink the shim needs under CRI-O.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u edera-shim-events -o export --since <journal-since>
    /// ```
    pub async fn record_shim_events_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u edera-shim-events -o export")
            .await
    }

    /// Records the shim daemon's stderr, which holds panics and errors from before the shim
    /// connects its log to the container runtime.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /tmp/edera-shim-daemon.log
    /// ```
    pub async fn record_shim_daemon_log(&self) -> CheckResult {
        let file = "/tmp/edera-shim-daemon.log";
        match self.common.record_file(&PathBuf::from(file)).await {
            Some(result) => result,
            None => CheckResult::new(
                CheckId::Captured(file.to_string()),
                Skipped("file not found".to_string()),
            ),
        }
    }

    /// Records age, CPU time and memory of each running shim process.
    ///
    /// Manual equivalent:
    /// ```sh
    /// ps -o pid,ppid,etime,time,pcpu,rss,args -p "$(pgrep -d, -f containerd-shim-edera)"
    /// ```
    pub async fn record_shim_processes(&self) -> CheckResult {
        let tool = "ps -o pid,ppid,etime,time,pcpu,rss,args -p";
        // Matched by exe rather than comm, since comm truncates to "containerd-shim" and
        // would also match runc shims. Selecting PIDs keeps other command lines out of the report.
        let pids =
            self.common
                .host_executor
                .spawn_in_host_ns(async {
                    let mut pids = Vec::new();
                    for entry in std::fs::read_dir("/proc")?.flatten() {
                        let pid = entry.file_name().to_string_lossy().into_owned();
                        if !pid.bytes().all(|b| b.is_ascii_digit()) {
                            continue;
                        }
                        let Ok(exe) = std::fs::read_link(entry.path().join("exe")) else {
                            continue;
                        };
                        if exe.file_name().is_some_and(|n| {
                            n.to_string_lossy().starts_with("containerd-shim-edera")
                        }) {
                            pids.push(pid);
                        }
                    }
                    std::io::Result::Ok(pids)
                })
                .await;
        match pids {
            Ok(Ok(pids)) if !pids.is_empty() => {
                self.common.run_tool(tool, &[&pids.join(",")]).await
            }
            Ok(Ok(_)) => CheckResult::new(
                CheckId::Captured(tool.to_string()),
                Skipped("no containerd-shim-edera processes running".to_string()),
            ),
            Ok(Err(e)) => {
                CheckResult::new(CheckId::Captured(tool.to_string()), Errored(e.to_string()))
            }
            Err(e) => CheckResult::new(CheckId::Captured(tool.to_string()), Errored(e.to_string())),
        }
    }

    /// Records disk use of the shim's image unpack scratch directories.
    ///
    /// Manual equivalent:
    /// ```sh
    /// du -h -d 1 /var/lib/edera/protect/tmp
    /// ```
    pub async fn record_shim_scratch_usage(&self) -> CheckResult {
        self.record_dir_usage("/var/lib/edera/protect/tmp").await
    }

    /// Records disk use of each entry in the Edera Protect state directory, which shows the shim
    /// image cache size.
    ///
    /// Manual equivalent:
    /// ```sh
    /// du -h -d 1 /var/lib/edera/protect
    /// ```
    pub async fn record_protect_state_usage(&self) -> CheckResult {
        self.record_dir_usage("/var/lib/edera/protect").await
    }

    /// Records the allocated size of each direct child of `dir`, then of `dir`, counted in blocks
    /// like `du` and without crossing into other filesystems.
    async fn record_dir_usage(&self, dir: &'static str) -> CheckResult {
        let id = CheckId::Captured(format!("disk usage of {dir}"));
        let usage = self
            .common
            .host_executor
            .spawn_in_host_ns(async move {
                let root = Path::new(dir);
                let mut children: BTreeMap<PathBuf, u64> = BTreeMap::new();
                let mut total = 0u64;
                let mut unreadable = 0usize;
                for entry in WalkDir::new(root).same_file_system(true) {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(e) if e.depth() == 0 => return Err(std::io::Error::from(e)),
                        Err(_) => {
                            unreadable += 1;
                            continue;
                        }
                    };
                    let Ok(metadata) = entry.metadata() else {
                        unreadable += 1;
                        continue;
                    };
                    let bytes = metadata.blocks() * 512;
                    total += bytes;
                    if let Some(child) = entry
                        .path()
                        .strip_prefix(root)
                        .ok()
                        .and_then(|rel| rel.components().next())
                    {
                        *children.entry(root.join(child)).or_default() += bytes;
                    }
                }
                let mut out = String::new();
                for (path, bytes) in &children {
                    out.push_str(&format!("{}\t{}\n", ByteSize(*bytes), path.display()));
                }
                out.push_str(&format!("{}\t{}\n", ByteSize(total), root.display()));
                if unreadable > 0 {
                    out.push_str(&format!("{unreadable} entries could not be read\n"));
                }
                Ok(out)
            })
            .await;
        match usage {
            Ok(Ok(out)) => CheckResult::new_with_output(id, Passed, Some(out)),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                CheckResult::new(id, Skipped("directory not found".to_string()))
            }
            Ok(Err(e)) => CheckResult::new(id, Errored(e.to_string())),
            Err(e) => CheckResult::new(id, Errored(e.to_string())),
        }
    }

    /// Records the containerd configuration file.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /etc/containerd/config.toml
    /// ```
    pub async fn record_containerd_config(&self) -> CheckResult {
        let file = "/etc/containerd/config.toml";
        match self.common.record_file(&PathBuf::from(file)).await {
            Some(result) => result,
            // Absent on CRI-O hosts.
            None => CheckResult::new(
                CheckId::Captured(file.to_string()),
                Skipped("file not found".to_string()),
            ),
        }
    }

    /// Records the effective containerd configuration, with defaults and drop-ins merged.
    ///
    /// Manual equivalent:
    /// ```sh
    /// containerd config dump
    /// ```
    pub async fn record_containerd_config_dump(&self) -> CheckResult {
        self.common.run_tool("containerd config dump", &[]).await
    }

    /// Records every CRI-O drop-in configuration file, where the `edera` runtime handler is set.
    ///
    /// Manual equivalent:
    /// ```sh
    /// tail -n +1 /etc/crio/crio.conf.d/*
    /// ```
    pub async fn record_crio_config(&self) -> CheckResult {
        let dir = "/etc/crio/crio.conf.d";
        let id = CheckId::Captured(dir.to_string());
        let content = self
            .common
            .host_executor
            .spawn_in_host_ns(async move {
                let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                paths.sort();
                let mut out = String::new();
                for path in paths {
                    out.push_str(&format!("==> {} <==\n", path.display()));
                    out.push_str(&std::fs::read_to_string(&path)?);
                    out.push('\n');
                }
                std::io::Result::Ok(out)
            })
            .await;
        match content {
            Ok(Ok(out)) => CheckResult::new_with_output(id, Passed, Some(out)),
            // Absent on containerd hosts.
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                CheckResult::new(id, Skipped("directory not found".to_string()))
            }
            Ok(Err(e)) => CheckResult::new(id, Errored(e.to_string())),
            Err(e) => CheckResult::new(id, Errored(e.to_string())),
        }
    }

    /// Records the CRI pod sandboxes, from containerd or CRI-O.
    ///
    /// Manual equivalent:
    /// ```sh
    /// crictl pods
    /// ```
    pub async fn record_crictl_pods(&self) -> CheckResult {
        self.common.run_tool("crictl pods", &[]).await
    }

    /// Records every CRI container, exited ones too, from containerd or CRI-O.
    ///
    /// Manual equivalent:
    /// ```sh
    /// crictl ps -a
    /// ```
    pub async fn record_crictl_containers(&self) -> CheckResult {
        self.common.run_tool("crictl ps -a", &[]).await
    }

    /// Records the containerd tasks in the Kubernetes namespace, which shows tasks whose shim
    /// is still running.
    ///
    /// Manual equivalent:
    /// ```sh
    /// ctr --timeout 15s -n k8s.io tasks list
    /// ```
    pub async fn record_ctr_tasks(&self) -> CheckResult {
        // ctr waits forever by default if containerd accepts the connection but never answers.
        self.common
            .run_tool("ctr --timeout 15s -n k8s.io tasks list", &[])
            .await
    }

    /// Records the `oxenstored` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u oxenstored -o export --since <journal-since>
    /// ```
    pub async fn record_oxenstored_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u oxenstored -o export")
            .await
    }

    /// Records the `kubelet` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u kubelet -o export --since <journal-since>
    /// ```
    pub async fn record_kubelet_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u kubelet -o export")
            .await
    }

    /// Records the current boot kernel journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -b -o export --since <journal-since>
    /// ```
    pub async fn record_boot_log(&self) -> CheckResult {
        self.run_journal_export("journalctl -b -o export").await
    }

    /// Records the Xen hypervisor capability string.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /sys/hypervisor/properties/capabilities
    /// ```
    pub async fn record_xen_capabilities(&self) -> CheckResult {
        let file = "/sys/hypervisor/properties/capabilities";
        match self.common.record_file(&PathBuf::from(file)).await {
            Some(result) => result,
            // Absent on KVM hosts.
            None => CheckResult::new(
                CheckId::Captured(file.to_string()),
                Skipped("file not found".to_string()),
            ),
        }
    }

    /// Records the `protect-orchestrator` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-orchestrator -o export --since <journal-since>
    /// ```
    pub async fn record_orchestrator_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-orchestrator -o export")
            .await
    }

    /// Records the `protect-preinit` journalctl log.
    ///
    /// Manual equivalent:
    /// ```sh
    /// journalctl -u protect-preinit -o export --since <journal-since>
    /// ```
    pub async fn record_preinit_logs(&self) -> CheckResult {
        self.run_journal_export("journalctl -u protect-preinit -o export")
            .await
    }

    /// Records the Edera Protect daemon configuration.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /var/lib/edera/protect/daemon.toml
    /// ```
    pub async fn record_daemon_toml(&self) -> CheckResult {
        let file = "/var/lib/edera/protect/daemon.toml";
        match self.common.record_file(&PathBuf::from(file)).await {
            Some(result) => result,
            None => CheckResult::new(
                CheckId::Captured(file.to_string()),
                Skipped("file not found".to_string()),
            ),
        }
    }
}

#[async_trait]
impl CheckGroup for SystemRecorder {
    fn id(&self) -> &str {
        GROUP_IDENTIFIER
    }

    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        "Record postinstall system information"
    }

    async fn run(&self) -> CheckGroupResult {
        self.run_all().await
    }

    fn category(&self) -> CheckGroupCategory {
        CheckGroupCategory::Advisory
    }
}
