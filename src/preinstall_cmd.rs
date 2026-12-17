use crate::{PreinstallAction, PreinstallArgs, booted_under_edera};
use anyhow::Result;
use console::style;

use edera_check::helpers::host_executor::HostNamespaceExecutor;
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

    let base_path = report::report_path(&host_executor, report_dir, "preinstall").await?;

    let groups = preinstall::check_groups(
        &host_executor,
        run_checks_for,
        byo_kernel,
        record_hostinfo,
        &base_path,
        &skip_checks,
    )?;

    if list_only {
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

    let groups = preinstall::select(groups, &only_checks, &skip_checks)?;

    report::run_groups(groups, base_path, &host_executor, "preinstall").await
}
