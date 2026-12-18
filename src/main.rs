mod collect_cmd;
mod postinstall_cmd;
mod preinstall_cmd;

use clap::{ArgAction, Args, Parser, Subcommand};
use console::{Emoji, style};
use edera_check::helpers::{BaseHypervisor, CheckGroup, host_executor::HostNamespaceExecutor};
use edera_check::report::{self, RunEvent, RunReport};

use anyhow::{Context, Result, bail};
use nix::unistd::Uid;
use std::{
    fs,
    path::{Path, PathBuf},
    process,
};

static SPARKLE: Emoji = Emoji("✨", "[*]");

#[derive(Parser)]
#[command(name = "edera-check")]
#[command(about = "CLI to run checks before installing or using Edera", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum PreinstallAction {
    /// List available check groups and their IDs.
    ListChecks,
}

#[derive(Subcommand)]
enum PostinstallAction {
    /// List available check groups and their IDs.
    ListChecks,
}

#[derive(Args)]
struct PreinstallArgs {
    #[command(subcommand)]
    action: Option<PreinstallAction>,

    /// Require the running kernel to support bring-your-own kernel use. Set to false, those
    /// checks do not run, and the GRUB and /boot checks run (default false for xen, true for kvm)
    #[arg(short, long, action = ArgAction::Set, num_args = 0..=1,
          require_equals = true, default_missing_value = "true")]
    byo_kernel: Option<bool>,

    /// Collect information and configuration snapshot of current system (default true)
    #[arg(short, long, default_value_t = true, action = ArgAction::Set, num_args = 0..=1,
          require_equals = true, default_missing_value = "true")]
    record_hostinfo: bool,

    /// Which hypervisor to run checks against
    #[arg(long, default_value = "xen")]
    hypervisor: BaseHypervisor,

    /// Run only selected checks, instead of default behavior of running all.
    /// Will override all other check enablement flags.
    #[arg(short, long, value_delimiter = ',')]
    only_checks: Vec<String>,

    /// Do not run the selected checks.
    #[arg(long, value_delimiter = ',')]
    skip_checks: Vec<String>,

    /// Directory path to write report to. Will be created if it doesn't exist. Defaults to `/tmp`
    #[arg(short = 'd', long)]
    report_dir: Option<String>,
}

#[derive(Args)]
struct PostinstallArgs {
    #[command(subcommand)]
    action: Option<PostinstallAction>,

    /// Collect information and configuration snapshot of current system (default true)
    #[arg(short, long, default_value_t = true, action = ArgAction::Set, num_args = 0..=1,
          require_equals = true, default_missing_value = "true")]
    record_hostinfo: bool,

    /// Run only selected checks, instead of default behavior of running all.
    /// Will override all other check enablement flags.
    #[arg(short, long, value_delimiter = ',')]
    only_checks: Vec<String>,

    /// Directory path to write report to. Will be created if it doesn't exist. Defaults to `/tmp`
    #[arg(short = 'd', long)]
    report_dir: Option<String>,

    #[command(flatten)]
    journal: JournalArgs,
}

#[derive(Args)]
struct CollectArgs {
    /// Directory path to write report to. Will be created if it doesn't exist. Defaults to `/tmp`
    #[arg(short = 'd', long)]
    report_dir: Option<String>,

    #[command(flatten)]
    journal: JournalArgs,
}

#[derive(Args)]
struct JournalArgs {
    /// Only record journal entries since this time, in any `journalctl --since` format
    #[arg(long, default_value = "-24h", allow_hyphen_values = true)]
    journal_since: String,
}

#[derive(Subcommand)]
enum Commands {
    #[command(
        about = "Run before installing Edera to validate hardware/host installation readiness.\nAlso collects a system information snapshot."
    )]
    Preinstall(PreinstallArgs),
    #[command(
        about = "Run after installing Edera to validate workload readiness.\nAlso collects a system information snapshot."
    )]
    Postinstall(PostinstallArgs),
    #[command(about = "Run after installing Edera to collect a system information snapshot.")]
    Collect(CollectArgs),
}

#[tokio::main(flavor = "multi_thread", worker_threads = 10)]
async fn main() -> Result<()> {
    env_logger::init();

    if !Uid::effective().is_root() {
        println!("{}", style("This tool must be run as root").red().bold());
        process::exit(1);
    }

    let cli = Cli::parse();
    match cli.command {
        Commands::Preinstall(args) => preinstall_cmd::do_preinstall(args).await,
        Commands::Postinstall(args) => {
            postinstall_cmd::do_postinstall(
                matches!(args.action, Some(PostinstallAction::ListChecks)),
                args.record_hostinfo,
                args.only_checks,
                args.report_dir,
                args.journal.journal_since,
            )
            .await
        }
        Commands::Collect(args) => {
            collect_cmd::do_collect(args.report_dir, args.journal.journal_since).await
        }
    }
}

/// Returns the hypervisor Edera runs on, picked the way protect-daemon picks its runtime: Xen
/// when booted under Xen, otherwise KVM only if the KVM runtime was installed.
async fn booted_under_edera(
    host_executor: &HostNamespaceExecutor,
) -> Result<Option<BaseHypervisor>> {
    host_executor
        .spawn_in_host_ns(async {
            if !Path::new("/var/lib/edera/protect/.install-completed").exists() {
                return None;
            }
            let xen = Path::new("/sys/hypervisor/type");
            if xen.exists() && fs::read_to_string(xen).unwrap_or_default().trim() == "xen" {
                return Some(BaseHypervisor::Xen);
            }
            [
                "/usr/libexec/edera-protect/cloud-hypervisor",
                "/usr/libexec/edera-protect/virtiofsd",
            ]
            .iter()
            .all(|p| Path::new(p).exists())
            .then_some(BaseHypervisor::Kvm)
        })
        .await
        .context("failed to check Edera boot status")
}

fn print_group_start(group: &dyn CheckGroup) {
    println!(
        "{} {} [{}] - {}",
        style("Running Group").cyan(),
        style(group.name()).cyan().bold(),
        style(group.category()).white().bold(),
        group.description()
    );
}

fn print_report_saved(archive: &Path) {
    println!(
        "{} {} Report saved: {}",
        SPARKLE,
        style("All Done!").green(),
        style(archive.display()).cyan()
    );
}

fn print_event(event: RunEvent<'_>) {
    match event {
        RunEvent::Started(group) => print_group_start(group),
        RunEvent::Finished(group) => {
            group.result.log_individual_checks();
            group.result.log_group(&group.category);
        }
    }
}

/// Prints where the report of a `stage` run is, and fails if a Required group did not pass.
fn finish_run(run: &RunReport, stage: &str) -> Result<()> {
    print_report_saved(&run.archive);

    if !run.required_passed() {
        bail!("Required {stage} checks did not pass");
    }
    Ok(())
}

/// Runs the groups of a `stage` run, prints their results, and fails if a Required group did
/// not pass.
async fn run_and_print(
    groups: Vec<Box<dyn CheckGroup>>,
    base_path: PathBuf,
    host_executor: &HostNamespaceExecutor,
    stage: &str,
) -> Result<()> {
    let run = report::run_groups(groups, base_path, host_executor, print_event).await?;
    finish_run(&run, stage)
}
