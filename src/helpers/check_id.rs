use std::fmt;

/// The identity of an individual check. Its `Display` form is the name that the output and the
/// report file show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CheckId {
    ByoKernelVersion,
    ByoKernelModules,
    KernelModules,
    IommuSupport,
    DevKvm,
    KvmModules,
    EnoughMemory,
    NumaNodeCount,
    PvhSupport,
    SupportedDockerRuntime,
    NftBinary,
    LinuxUtilityBinaries,
    GrubMkconfigBinary,
    ServiceManagerBinary,
    PackageManagerBinary,
    EnoughDiskSpace {
        mount: String,
    },
    PostinstallKernelVersion,
    PostinstallKernelModules,
    GuestTypeSupport,
    ProtectDaemonStatus,
    ProtectStorageStatus,
    ProtectNetworkStatus,
    ProtectCriStatus,
    KubeletStatus,
    RecordGrubConfig,
    RecordKernelConfig,
    RecordLoadedModules,
    /// A recorder's capture of a tool's output, a file or a directory, named by what it captured.
    Captured(String),
}

impl fmt::Display for CheckId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CheckId::ByoKernelVersion | CheckId::PostinstallKernelVersion => {
                f.write_str("Host Kernel Version Is Good")
            }
            CheckId::ByoKernelModules
            | CheckId::KernelModules
            | CheckId::PostinstallKernelModules => f.write_str("Host Has Necessary Modules"),
            CheckId::IommuSupport => f.write_str("IOMMU Support"),
            CheckId::DevKvm => f.write_str("/dev/kvm check"),
            CheckId::KvmModules => f.write_str("Host has necessary kernel modules"),
            CheckId::EnoughMemory => f.write_str("Enough Memory"),
            CheckId::NumaNodeCount => f.write_str("NUMA Node Count"),
            CheckId::PvhSupport => f.write_str("PVH Support"),
            CheckId::SupportedDockerRuntime => f.write_str("Supported Docker Runtime"),
            CheckId::NftBinary => f.write_str("'nft' Binary Present"),
            CheckId::LinuxUtilityBinaries => f.write_str("Basic Linux Utility Binaries Present"),
            CheckId::GrubMkconfigBinary => f.write_str("'grub-mkconfig' Binary Present"),
            CheckId::ServiceManagerBinary => f.write_str("Service Manager Binary Present"),
            CheckId::PackageManagerBinary => f.write_str("Package Manager Binary Present"),
            CheckId::EnoughDiskSpace { mount } => write!(f, "Enough Disk Space for {mount}"),
            CheckId::GuestTypeSupport => f.write_str("Guest Type Support"),
            CheckId::ProtectDaemonStatus => f.write_str("Protect daemon status"),
            CheckId::ProtectStorageStatus => f.write_str("Protect storage daemon status"),
            CheckId::ProtectNetworkStatus => f.write_str("Protect network daemon status"),
            CheckId::ProtectCriStatus => f.write_str("Protect CRI daemon status"),
            CheckId::KubeletStatus => f.write_str("kubelet status"),
            CheckId::RecordGrubConfig => f.write_str("Record grub config"),
            CheckId::RecordKernelConfig => f.write_str("Record kernel config"),
            CheckId::RecordLoadedModules => {
                f.write_str("Record current host kernel loaded modules")
            }
            CheckId::Captured(what) => write!(f, "Captured {what}"),
        }
    }
}
