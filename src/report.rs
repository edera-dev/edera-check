use crate::helpers::{
    CheckGroup, CheckGroupCategory, CheckGroupResult,
    CheckResultValue::{Errored, Failed, Passed},
    RecordedOutput,
    host_executor::HostNamespaceExecutor,
    report_file_name,
};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use console::{Emoji, style};
use flate2::{Compression, write::GzEncoder};
use log::debug;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

static SPARKLE: Emoji = Emoji("✨", "[*]");

/// Returns the directory that a `stage` run collects its report in, under `report_dir` or the
/// temporary directory, named for the host.
pub async fn report_path(
    host_executor: &HostNamespaceExecutor,
    report_dir: Option<String>,
    stage: &str,
) -> Result<PathBuf> {
    let hostname = host_executor
        .spawn_in_host_ns(async { std::fs::read_to_string("/proc/sys/kernel/hostname") })
        .await?
        .context("failed to read the host name")?;

    let base_dir = if let Some(dir) = report_dir {
        PathBuf::from(dir)
    } else {
        env::temp_dir()
    };

    Ok(report_base_path(base_dir, hostname.trim(), stage))
}

/// Runs each group, writes its results to the report at `base_path`, and fails if a
/// Required group did not pass.
pub async fn run_groups(
    groups: Vec<Box<dyn CheckGroup>>,
    base_path: PathBuf,
    host_executor: &HostNamespaceExecutor,
    stage: &str,
) -> Result<()> {
    let mut required_groups_result = Passed;
    let mut all_groups_result = Passed;

    create_base_path(&base_path).map_err(|e| anyhow!("failed to create bundle base path: {e}"))?;
    // Run each check group
    for group in groups {
        println!(
            "{} {} [{}] - {}",
            style("Running Group").cyan(),
            style(group.name()).cyan().bold(),
            style(group.category()).white().bold(),
            group.description()
        );

        let check_group_result = group.run().await;

        check_group_result.log_individual_checks();

        check_group_result.log_group(group.category());

        // Set final result to Failed if we failed and aren't already in an Errored state
        // However, do not allow Optional groups to count towards Errored or Failed state.
        if matches!(check_group_result.result, Failed(_)) {
            if matches!(group.category(), CheckGroupCategory::Required)
                && !matches!(required_groups_result, Errored(_))
            {
                required_groups_result = Failed(String::from("group failed"));
            } else if !matches!(all_groups_result, Errored(_)) {
                all_groups_result = Failed(String::from("group failed"));
            }
        }

        if matches!(check_group_result.result, Errored(_)) {
            if matches!(group.category(), CheckGroupCategory::Required) {
                required_groups_result = Errored(String::from("group errored"));
            } else {
                all_groups_result = Errored(String::from("group errored"));
            }
        }

        write_group_report(group, &check_group_result, &base_path)?;
    }

    create_gzip_from(base_path, host_executor.clone()).await?;

    match required_groups_result {
        Errored(_) | Failed(_) => bail!("Required {stage} checks did not pass"),
        _ => Ok(()),
    }
}

pub async fn create_gzip_from(
    base_path: PathBuf,
    host_executor: HostNamespaceExecutor,
) -> Result<()> {
    let mut archive_path = base_path.clone();
    archive_path.as_mut_os_string().push(".tar.gz");

    let collected = base_path.clone();
    let targz_content = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        {
            let enc = GzEncoder::new(&mut buf, Compression::default());
            let mut tar = tar::Builder::new(enc);
            tar.append_dir_all(".", &base_path)
                .context("failed to append to tar")?;
            tar.into_inner()
                .context("failed to finish tar")?
                .finish()
                .context("failed to finish gzip encoder")?;
        }
        Ok(buf)
    })
    .await??;

    debug!("Read {} bytes of tar", targz_content.len());

    let host_archive = archive_path.clone();
    host_executor
        .spawn_in_host_ns(async move {
            // The report directory was created in this process's mount namespace, which in
            // a container is not the host's.
            if let Some(parent) = host_archive.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .with_context(|| format!("could not create {} on host", parent.display()))?;
            }
            tokio::fs::write(&host_archive, targz_content)
                .await
                .with_context(|| format!("could not write {} to host", host_archive.display()))
        })
        .await??;

    fs::remove_dir_all(&collected)
        .with_context(|| format!("failed to remove results directory {}", collected.display()))?;

    println!(
        "{} {} Report saved: {}",
        SPARKLE,
        style("All Done!").green(),
        style(archive_path.display()).cyan()
    );
    Ok(())
}

fn report_base_path(base_dir: PathBuf, hostname: &str, stage: &str) -> PathBuf {
    let now = Utc::now();

    base_dir.join(format!(
        "edera-{}-report-{}-{}",
        stage,
        hostname,
        now.format("%Y%m%d-%H%M%S")
    ))
}

pub fn create_base_path(base_path: &Path) -> Result<()> {
    fs::create_dir_all(base_path)
        .with_context(|| format!("could not create {}", base_path.display()))?;
    debug!("Writing all files to {}", base_path.to_string_lossy());
    Ok(())
}

pub fn write_group_report(
    group: Box<dyn CheckGroup>,
    result: &CheckGroupResult,
    path: &Path,
) -> Result<()> {
    let path = path.join(group.id());
    fs::create_dir_all(&path).with_context(|| format!("could not create {}", path.display()))?;

    for check in result.results.iter() {
        let path = path.join(report_file_name(&check.name));
        match check.output_to_record.as_ref() {
            Some(RecordedOutput::Text(text)) => fs::write(&path, text),
            Some(RecordedOutput::Streamed) => Ok(()),
            None => fs::write(&path, format!("{}", check.result)),
        }
        .with_context(|| format!("failed to write to {}", path.display()))?;
    }
    Ok(())
}
