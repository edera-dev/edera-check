use crate::helpers::{
    CheckGroup, CheckGroupCategory, CheckGroupResult,
    CheckResultValue::{Errored, Failed},
    RecordedOutput,
    host_executor::HostNamespaceExecutor,
    report_file_name,
};

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use flate2::{Compression, write::GzEncoder};
use log::debug;
use std::{
    collections::HashSet,
    env, fmt, fs,
    path::{Path, PathBuf},
};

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

/// The check IDs that were asked for but match no group.
#[derive(Debug)]
pub struct UnknownCheckIds(pub Vec<String>);

impl fmt::Display for UnknownCheckIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown check id: {}", self.0.join(", "))
    }
}

impl std::error::Error for UnknownCheckIds {}

/// Returns the groups to run, in category order: only those in `only_checks` when it is not
/// empty, and none in `skip_checks`. Fails if `only_checks` names a group that is not in `groups`.
pub fn select(
    mut groups: Vec<Box<dyn CheckGroup>>,
    only_checks: &[String],
    skip_checks: &[String],
) -> Result<Vec<Box<dyn CheckGroup>>, UnknownCheckIds> {
    if !only_checks.is_empty() {
        let valid_ids: HashSet<_> = groups.iter().map(|g| g.id().to_string()).collect();
        let unknown: Vec<String> = only_checks
            .iter()
            .filter(|id| !valid_ids.contains(*id))
            .cloned()
            .collect();
        if !unknown.is_empty() {
            return Err(UnknownCheckIds(unknown));
        }
        groups.retain(|group| only_checks.contains(&group.id().to_string()));
    }
    groups.retain(|group| !skip_checks.contains(&group.id().to_string()));

    groups.sort_by_key(|g| g.category());
    Ok(groups)
}

/// A group's result from a run.
#[derive(Debug)]
pub struct GroupReport {
    pub id: String,
    pub category: CheckGroupCategory,
    pub result: CheckGroupResult,
}

/// The result of each group in a run, and the report archive the run wrote.
#[derive(Debug)]
pub struct RunReport {
    pub groups: Vec<GroupReport>,
    pub archive: PathBuf,
}

impl RunReport {
    /// Whether no Required group failed or errored.
    pub fn required_passed(&self) -> bool {
        self.groups.iter().all(|g| {
            g.category != CheckGroupCategory::Required
                || !matches!(g.result.result, Failed(_) | Errored(_))
        })
    }
}

/// The progress of a run, for callers that show it as it happens.
pub enum RunEvent<'a> {
    Started(&'a dyn CheckGroup),
    Finished(&'a GroupReport),
}

/// Runs each group, calls `on_event` as each one starts and finishes, writes the results to
/// the report at `base_path`, and archives the report.
pub async fn run_groups(
    groups: Vec<Box<dyn CheckGroup>>,
    base_path: PathBuf,
    host_executor: &HostNamespaceExecutor,
    mut on_event: impl FnMut(RunEvent<'_>) + Send,
) -> Result<RunReport> {
    create_base_path(&base_path).map_err(|e| anyhow!("failed to create bundle base path: {e}"))?;

    let mut reports = Vec::with_capacity(groups.len());
    for group in groups {
        on_event(RunEvent::Started(group.as_ref()));
        let report = GroupReport {
            id: group.id().to_string(),
            category: group.category(),
            result: group.run().await,
        };
        on_event(RunEvent::Finished(&report));
        write_group_report(&report.id, &report.result, &base_path)?;
        reports.push(report);
    }

    let archive = create_gzip_from(base_path, host_executor.clone()).await?;
    Ok(RunReport {
        groups: reports,
        archive,
    })
}

/// Archives the report at `base_path` on the host, removes `base_path`, and returns the
/// archive's path.
pub async fn create_gzip_from(
    base_path: PathBuf,
    host_executor: HostNamespaceExecutor,
) -> Result<PathBuf> {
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

    Ok(archive_path)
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

pub fn write_group_report(id: &str, result: &CheckGroupResult, path: &Path) -> Result<()> {
    let path = path.join(id);
    fs::create_dir_all(&path).with_context(|| format!("could not create {}", path.display()))?;

    for check in result.results.iter() {
        let path = path.join(report_file_name(&check.id.to_string()));
        match check.output_to_record.as_ref() {
            Some(RecordedOutput::Text(text)) => fs::write(&path, text),
            Some(RecordedOutput::Streamed) => Ok(()),
            None => match &check.note {
                Some(note) => fs::write(&path, format!("{}\n{note}", check.result)),
                None => fs::write(&path, format!("{}", check.result)),
            },
        }
        .with_context(|| format!("failed to write to {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}

    #[allow(dead_code)]
    fn run_groups_is_send(host_executor: &HostNamespaceExecutor) {
        assert_send(&run_groups(
            Vec::new(),
            PathBuf::new(),
            host_executor,
            |_| {},
        ));
    }
}
