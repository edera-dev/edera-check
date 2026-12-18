use crate::{PreinstallAction, PreinstallArgs, booted_under_edera, finish_run, print_event};
use anyhow::{Result, anyhow};
use console::style;

use edera_check::helpers::host_executor::HostNamespaceExecutor;
use edera_check::report::UnknownCheckIds;
use edera_check::{preinstall, report};

use anyhow::bail;
use std::process;

pub async fn do_preinstall(args: PreinstallArgs) -> Result<()> {
    let PreinstallArgs {
        action,
        byo_kernel,
        record_hostinfo,
        hypervisor: run_checks_for,
        only_checks,
        skip_checks,
        report_dir,
    } = args;
    let list_only = matches!(action, Some(PreinstallAction::ListChecks));

    // If we are in a privileged container running in the host pid namespace,
    // this creates a tokio thread pool that runs stuff outside of the container context,
    // directly on the host.
    // If we are in a regular old `sudo`'d binary running naked on the host,
    // this is effectively a silent no-op.
    let host_executor = HostNamespaceExecutor::new()?;

    let options = preinstall::Options {
        hypervisor: run_checks_for,
        byo_kernel,
        record_hostinfo,
        only_checks,
        skip_checks,
        report_dir,
    };

    if list_only {
        let base_path =
            report::report_path(&host_executor, options.report_dir.clone(), "preinstall").await?;
        let groups = preinstall::check_groups(&host_executor, &options, &base_path)
            .map_err(list_checks_hint)?;
        let id_w = groups
            .iter()
            .map(|g| g.id().len())
            .max()
            .unwrap_or(0)
            .max("ID".len());
        let cat_w = groups
            .iter()
            .map(|g| g.category().to_string().len())
            .max()
            .unwrap_or(0)
            .max("Category".len());
        println!(
            "Available preinstall check groups (selectively run checks with '--only-checks <ID>'):\n"
        );
        println!("  {:<id_w$}  {:<cat_w$}  Description", "ID", "Category");
        println!(
            "  {}",
            "-".repeat(id_w + 2 + cat_w + 2 + "Description".len())
        );
        for group in &groups {
            let cat = group.category().to_string();
            println!(
                "  {}{}  {}{}  {}",
                style(group.id()).cyan().bold(),
                " ".repeat(id_w - group.id().len()),
                style(&cat).white().bold(),
                " ".repeat(cat_w - cat.len()),
                group.description()
            );
        }
        return Ok(());
    }

    // See if we are already booted under Edera. If so, error out and suggest `postinstall`
    // as the command to run.
    match booted_under_edera(&host_executor).await {
        Ok(Some(_)) => {
            println!(
                "{}",
                style("Edera is already installed. Run `edera-check postinstall` instead.")
                    .red()
                    .bold()
            );
            process::exit(1);
        }
        Ok(None) => (),
        Err(e) => {
            bail!("Error: {}", e);
        }
    };

    if record_hostinfo {
        println!(
            "Collecting information about the current host as part of locally-generated preinstall report."
        );
        println!("The information collected will remain on this host.");
    }

    let run = preinstall::run(&host_executor, &options, print_event)
        .await
        .map_err(|e| match e.downcast::<UnknownCheckIds>() {
            Ok(unknown) => list_checks_hint(unknown),
            Err(e) => e,
        })?;

    finish_run(&run, "preinstall")
}

fn list_checks_hint(e: UnknownCheckIds) -> anyhow::Error {
    anyhow!("{e}. Run `edera-check preinstall list-checks` for the valid checks")
}
