use anyhow::{Result, bail};
use flate2::read::GzDecoder;
use procfs::Current;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::helpers::{
    CheckId, CheckResult,
    CheckResultValue::{Errored, Passed, Skipped},
    host_executor::HostNamespaceExecutor,
    report_file_name,
};

pub struct CommonSystemRecorder {
    pub(crate) host_executor: HostNamespaceExecutor,
    report_dir: PathBuf,
}

impl CommonSystemRecorder {
    /// `report_dir` is the directory the group's report files are written to.
    pub fn new(host_executor: HostNamespaceExecutor, report_dir: PathBuf) -> Self {
        CommonSystemRecorder {
            host_executor,
            report_dir,
        }
    }

    /// Runs the given command + args in host namespaces and streams its stdout, unmodified,
    /// to the check's report file. `extra_args` are appended but left out of the check name.
    pub async fn run_tool(&self, tool: &str, extra_args: &[&str]) -> CheckResult {
        let id = CheckId::Captured(tool.to_string());
        let mut tool_args: Vec<String> = tool.split(" ").map(|s| s.to_string()).collect();
        let cmd = tool_args.remove(0);
        tool_args.extend(extra_args.iter().map(|s| s.to_string()));

        // Opened here, not in the host namespace closure, so the file lands in the report
        // directory as this process's mount namespace sees it.
        let report_file = self.report_dir.join(report_file_name(&id.to_string()));
        let stdout = match fs::create_dir_all(&self.report_dir)
            .and_then(|_| fs::File::create(&report_file))
        {
            Ok(f) => f,
            Err(e) => {
                return CheckResult::new(
                    id,
                    Errored(format!("failed to create {}: {e}", report_file.display())),
                );
            }
        };

        let output = match self
            .host_executor
            .spawn_in_host_ns(async move {
                // Not `.output()`, which would replace our stdout with a pipe.
                tokio::process::Command::new(cmd)
                    .args(tool_args)
                    .stdout(stdout)
                    .stderr(Stdio::piped())
                    .spawn()?
                    .wait_with_output()
                    .await
            })
            .await
        {
            Ok(output) => output,
            Err(e) => return CheckResult::new(id, Skipped(e.to_string())),
        };

        let output = match output {
            Ok(output) => output,
            Err(e) => return CheckResult::new(id, Skipped(e.to_string())),
        };

        if !output.status.success() {
            let error_message = String::from_utf8_lossy(&output.stderr);
            return CheckResult::new(id, Skipped(error_message.to_string()));
        }

        CheckResult::new_streamed(id, Passed)
    }

    /// Captures the content of a given file on the host.
    pub async fn record_file(&self, file: &Path) -> Option<CheckResult> {
        self.record_file_as(file, CheckId::Captured(file.display().to_string()))
            .await
    }

    /// Captures the content of a given file on the host, under a check name that does not
    /// follow from the path.
    async fn record_file_as(&self, file: &Path, id: CheckId) -> Option<CheckResult> {
        let local_file = file.to_path_buf();

        self.host_executor
            .spawn_in_host_ns(async move {
                if !local_file.exists() {
                    return None;
                }

                let bytes = match tokio::fs::read(&local_file).await {
                    Ok(b) => b,
                    Err(e) => {
                        return Some(CheckResult::new(
                            id,
                            Errored(format!("failed to read {}: {e}", local_file.display())),
                        ));
                    }
                };

                let content = if bytes.starts_with(&[0x1f, 0x8b]) {
                    // Gzip magic bytes detected
                    let mut decoder = GzDecoder::new(&bytes[..]);
                    let mut s = String::new();
                    decoder.read_to_string(&mut s).map(|_| s)
                } else {
                    String::from_utf8(bytes)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                };

                match content {
                    Ok(c) => Some(CheckResult::new_with_output(id, Passed, Some(c))),
                    Err(e) => Some(CheckResult::new(
                        id,
                        Errored(format!("failed to decode {}: {e}", local_file.display())),
                    )),
                }
            })
            .await
            .unwrap_or_else(|_| panic!("could not record {}", file.display()))
    }

    /// Records verbose PCI device listing.
    ///
    /// Manual equivalent:
    /// ```sh
    /// lspci -vvv
    /// ```
    pub async fn record_lspci(&self) -> CheckResult {
        self.run_tool("lspci -vvv", &[]).await
    }

    /// Records DMI/SMBIOS hardware information (BIOS, board, chassis, CPU, memory).
    ///
    /// Manual equivalent:
    /// ```sh
    /// dmidecode
    /// ```
    pub async fn record_dmidecode(&self) -> CheckResult {
        let id = CheckId::Captured("dmidecode".to_string());

        let in_host = id.clone();
        self.host_executor
            .spawn_in_host_ns(async move {
                let id = in_host;
                let ep_bytes = match std::fs::read("/sys/firmware/dmi/tables/smbios_entry_point") {
                    Ok(b) => b,
                    Err(e) => {
                        return CheckResult::new(
                            id,
                            Skipped(format!("could not read smbios_entry_point: {e}")),
                        );
                    }
                };

                let entry_point = match dmidecode::EntryPoint::search(&ep_bytes) {
                    Ok(ep) => ep,
                    Err(e) => {
                        return CheckResult::new(
                            id,
                            Skipped(format!("could not parse DMI entry point: {e:?}")),
                        );
                    }
                };

                let table_bytes = match std::fs::read("/sys/firmware/dmi/tables/DMI") {
                    Ok(b) => b,
                    Err(e) => {
                        return CheckResult::new(
                            id,
                            Skipped(format!("could not read DMI table: {e}")),
                        );
                    }
                };

                let mut output = String::new();
                for structure in entry_point.structures(&table_bytes) {
                    match structure {
                        Ok(s) => output.push_str(&format!("{s:#?}\n")),
                        Err(e) => output.push_str(&format!("Error: {e:?}\n")),
                    }
                }

                CheckResult::new_with_output(id, Passed, Some(output.trim().to_string()))
            })
            .await
            .unwrap_or_else(|e| CheckResult::new(id, Skipped(e.to_string())))
    }

    /// Records CPU hardware details and feature flags.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/cpuinfo
    /// ```
    pub async fn record_cpuinfo(&self) -> CheckResult {
        self.record_file(PathBuf::from("/proc/cpuinfo").as_ref())
            .await
            .expect("/proc/cpuinfo not found")
    }

    /// Records the kernel command line used to boot the running kernel.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/cmdline
    /// ```
    pub async fn record_cmdline(&self) -> CheckResult {
        self.record_file(PathBuf::from("/proc/cmdline").as_ref())
            .await
            .expect("/proc/cmdline not found")
    }

    /// Records the GRUB bootloader configuration. Checks `/boot/grub2/grub.cfg` first,
    /// falling back to `/boot/grub/grub.cfg`.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /boot/grub2/grub.cfg || cat /boot/grub/grub.cfg
    /// ```
    pub async fn record_grub_cfg(&self) -> CheckResult {
        // prefer grub2 path, since if both are present for any reason,
        // that is likely to be the "correct" one.
        let files = ["/boot/grub2/grub.cfg", "/boot/grub/grub.cfg"];

        for file in files {
            if let Some(result) = self.record_file(&PathBuf::from(file)).await {
                return result;
            }
        }
        CheckResult::new(
            CheckId::RecordGrubConfig,
            Skipped(format!("no grub config found in {:?}", files)),
        )
    }

    /// Records the kernel build configuration. Checks `/proc/config.gz` first (decompressing
    /// if needed), falling back to `/boot/config-$(uname -r)`.
    ///
    /// Manual equivalent:
    /// ```sh
    /// zcat /proc/config.gz || cat /boot/config-$(uname -r)
    /// ```
    pub async fn record_kernel_cfg(&self) -> CheckResult {
        let id = CheckId::RecordKernelConfig;
        // Get kernel version
        //
        let Ok(kver) = self.current_kernel_version().await else {
            return CheckResult::new(id, Errored("failed to find kernel version".to_string()));
        };

        let files = ["/proc/config.gz", &format!("boot/config-{kver}")];

        for file in files {
            if let Some(result) = self.record_file(&PathBuf::from(file)).await {
                return result;
            }
        }
        CheckResult::new(
            id,
            Skipped(format!("no kernel config found in {:?}", files)),
        )
    }

    /// Records the list of currently loaded kernel modules.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cut -d' ' -f1 /proc/modules
    /// ```
    pub async fn record_loaded_modules(&self) -> CheckResult {
        let id = CheckId::RecordLoadedModules;
        match self
            .host_executor
            .spawn_in_host_ns(async move { procfs::KernelModules::current() })
            .await
        {
            Ok(Ok(list)) => CheckResult::new_with_output(
                id,
                Passed,
                Some(list.0.into_keys().collect::<Vec<_>>().join("\n")),
            ),
            Ok(Err(e)) => CheckResult::new(id, Errored(e.to_string())),
            Err(e) => CheckResult::new(id, Skipped(e.to_string())),
        }
    }

    /// Records system memory usage statistics.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/meminfo
    /// ```
    pub async fn record_meminfo(&self) -> CheckResult {
        self.record_file(PathBuf::from("/proc/meminfo").as_ref())
            .await
            .expect("/proc/meminfo not found")
    }

    /// Records virtual memory statistics.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/vmstat
    /// ```
    pub async fn record_vmstat(&self) -> CheckResult {
        self.record_file(PathBuf::from("/proc/vmstat").as_ref())
            .await
            .expect("/proc/vmstat not found")
    }

    /// Records kernel slab allocator statistics.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/slabinfo
    /// ```
    pub async fn record_slabinfo(&self) -> CheckResult {
        self.record_file(PathBuf::from("/proc/slabinfo").as_ref())
            .await
            .expect("/proc/slabinfo not found")
    }

    /// Records currently mounted filesystems.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/mounts
    /// ```
    pub async fn record_mounts(&self) -> CheckResult {
        // `/proc/mounts` follows `/proc/self`, which is the thread group leader, and the
        // leader stays in the container's mount namespace.
        self.record_file_as(
            Path::new("/proc/thread-self/mounts"),
            CheckId::Captured("/proc/mounts".to_string()),
        )
        .await
        .expect("/proc/thread-self/mounts not found")
    }

    /// Records detailed mount point information for the current process.
    ///
    /// Manual equivalent:
    /// ```sh
    /// cat /proc/self/mountinfo
    /// ```
    pub async fn record_mountinfo(&self) -> CheckResult {
        self.record_file_as(
            Path::new("/proc/thread-self/mountinfo"),
            CheckId::Captured("/proc/self/mountinfo".to_string()),
        )
        .await
        .expect("/proc/thread-self/mountinfo not found")
    }

    /// Records network link state for all interfaces.
    ///
    /// Manual equivalent:
    /// ```sh
    /// ip -d link show
    /// ```
    pub async fn record_links(&self) -> CheckResult {
        let id = CheckId::Captured("network links".to_string());
        match self
            .host_executor
            .spawn_in_host_ns(async {
                use futures::TryStreamExt as _;
                let (connection, handle, _) =
                    rtnetlink::new_connection().map_err(|e| e.to_string())?;
                tokio::spawn(connection);
                let links: Vec<_> = handle
                    .link()
                    .get()
                    .execute()
                    .try_collect()
                    .await
                    .map_err(|e: rtnetlink::Error| e.to_string())?;
                Ok::<String, String>(
                    links
                        .iter()
                        .map(|l| format!("{l:#?}"))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                )
            })
            .await
        {
            Ok(Ok(text)) => CheckResult::new_with_output(id, Passed, Some(text)),
            Ok(Err(e)) => CheckResult::new(id, Skipped(e)),
            Err(e) => CheckResult::new(id, Skipped(e.to_string())),
        }
    }

    /// Records IPv4 and IPv6 routes from all routing tables.
    ///
    /// Manual equivalent:
    /// ```sh
    /// ip route show && ip -6 route show
    /// ```
    pub async fn record_routes(&self) -> CheckResult {
        let id = CheckId::Captured("network routes".to_string());
        match self
            .host_executor
            .spawn_in_host_ns(async {
                use futures::TryStreamExt as _;
                let (connection, handle, _) =
                    rtnetlink::new_connection().map_err(|e| e.to_string())?;
                tokio::spawn(connection);
                // AF_UNSPEC (the default) returns all routes for all families,
                // including both IPv4 and IPv6.
                let routes: Vec<_> = handle
                    .route()
                    .get(rtnetlink::packet_route::route::RouteMessage::default())
                    .execute()
                    .try_collect()
                    .await
                    .map_err(|e: rtnetlink::Error| e.to_string())?;
                Ok::<String, String>(
                    routes
                        .iter()
                        .map(|r| format!("{r:#?}"))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                )
            })
            .await
        {
            Ok(Ok(text)) => CheckResult::new_with_output(id, Passed, Some(text)),
            Ok(Err(e)) => CheckResult::new(id, Skipped(e)),
            Err(e) => CheckResult::new(id, Skipped(e.to_string())),
        }
    }

    /// Records neighbour (ARP/NDP) table entries for all interfaces.
    ///
    /// Manual equivalent:
    /// ```sh
    /// ip neigh show
    /// ```
    pub async fn record_neighbours(&self) -> CheckResult {
        let id = CheckId::Captured("network neighbours".to_string());
        match self
            .host_executor
            .spawn_in_host_ns(async {
                use futures::TryStreamExt as _;
                let (connection, handle, _) =
                    rtnetlink::new_connection().map_err(|e| e.to_string())?;
                tokio::spawn(connection);
                let neighbours: Vec<_> = handle
                    .neighbours()
                    .get()
                    .execute()
                    .try_collect()
                    .await
                    .map_err(|e: rtnetlink::Error| e.to_string())?;
                Ok::<String, String>(
                    neighbours
                        .iter()
                        .map(|n| format!("{n:#?}"))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                )
            })
            .await
        {
            Ok(Ok(text)) => CheckResult::new_with_output(id, Passed, Some(text)),
            Ok(Err(e)) => CheckResult::new(id, Skipped(e)),
            Err(e) => CheckResult::new(id, Skipped(e.to_string())),
        }
    }

    /// Records the complete nftables ruleset as JSON, covering all address families
    /// (ip, ip6, inet, arp, bridge, netdev).
    ///
    /// Manual equivalent:
    /// ```sh
    /// nft -j list ruleset
    /// ```
    pub async fn record_nftables_ruleset(&self) -> CheckResult {
        let id = CheckId::Captured("nftables ruleset".to_string());

        match self
            .host_executor
            .spawn_in_host_ns(async {
                nftables::helper::get_current_ruleset_raw(None::<&str>, std::iter::empty::<&str>())
            })
            .await
        {
            Ok(Ok(json)) => CheckResult::new_with_output(id, Passed, Some(json)),
            Ok(Err(e)) => CheckResult::new(id, Skipped(e.to_string())),
            Err(e) => CheckResult::new(id, Skipped(e.to_string())),
        }
    }

    async fn current_kernel_version(&self) -> Result<String> {
        self.host_executor
            .spawn_in_host_ns(async {
                let output = Command::new("uname")
                    .arg("-r")
                    .output()
                    .expect("Failed to execute command");

                if !output.status.success() {
                    let error_message = String::from_utf8_lossy(&output.stderr);
                    bail!("{}", error_message);
                }

                Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
            })
            .await?
    }
}
