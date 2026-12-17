use edera_check::recorders::postinstall::system::SystemRecorder as postrecorder;
use edera_check::report::{create_base_path, create_gzip_from, report_path, write_group_report};

use anyhow::{Result, anyhow};
use console::style;
use edera_check::helpers::{CheckGroup, host_executor::HostNamespaceExecutor};

pub async fn do_collect(report_dir: Option<String>, journal_since: String) -> Result<()> {
    let host_executor = HostNamespaceExecutor::new()?;

    let base_path = report_path(&host_executor, report_dir, "collect").await?;

    let groups: Vec<Box<dyn CheckGroup>> = vec![Box::new(postrecorder::new(
        host_executor.clone(),
        &base_path,
        journal_since,
    ))];

    create_base_path(&base_path).map_err(|e| anyhow!("failed to create bundle base path: {e}"))?;

    for group in groups {
        println!(
            "{} {} [{}] - {}",
            style("Running Group").cyan(),
            style(group.name()).cyan().bold(),
            style(group.category()).white().bold(),
            group.description()
        );
        let result = group.run().await;
        result.log_individual_checks();
        write_group_report(group, &result, &base_path)?;
    }

    create_gzip_from(base_path, host_executor).await
}
