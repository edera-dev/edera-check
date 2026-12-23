pub mod check_id;
pub mod cpu;
pub mod disk;
pub mod host_executor;
pub mod iommu;
pub mod kernel;
pub mod packages;
pub mod services;

pub use check_id::CheckId;

use async_trait::async_trait;
use console::{Emoji, style};
use std::fmt;

static CHECK: Emoji = Emoji("✅", "[+]");
static WARN: Emoji = Emoji("⚠", "[!]");
static ERROR: Emoji = Emoji("❌", "[X]");

/// CheckResultValue is the final value for the result of an individual check.
///
/// Failed means a check ran successfully but did not pass. Errored means a check hit an
/// error while executing.
///
/// Failed and Errored should contain a descriptive string explaining the result.
#[derive(Debug)]
pub enum CheckResultValue {
    Passed,
    Failed(String),
    Errored(String),
    Skipped(String),
}

impl fmt::Display for CheckResultValue {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CheckResultValue::Passed => write!(f, "Passed"),
            CheckResultValue::Failed(msg) if msg.is_empty() => write!(f, "Failed"),
            CheckResultValue::Failed(msg) => write!(f, "Failed: {msg}"),
            CheckResultValue::Errored(msg) if msg.is_empty() => write!(f, "Errored"),
            CheckResultValue::Errored(msg) => write!(f, "Errored: {msg}"),
            CheckResultValue::Skipped(msg) if msg.is_empty() => write!(f, "Skipped"),
            CheckResultValue::Skipped(msg) => write!(f, "Skipped: {msg}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CheckGroupCategory {
    Required,
    Optional(String),
    Advisory,
}

impl fmt::Display for CheckGroupCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckGroupCategory::Required => write!(f, "Required"),
            CheckGroupCategory::Advisory => write!(f, "Advisory"),
            CheckGroupCategory::Optional(_) => write!(f, "Optional"),
        }
    }
}

/// CheckResult is the end result of an individual check. It carries the identity of the
/// individual check as well as the end result.
#[derive(Debug)]
pub struct CheckResult {
    pub id: CheckId,

    /// result is the final result of an individual check
    pub result: CheckResultValue,

    /// output_to_record is an optional field used to return output that should be recorded into an
    /// information bundle
    pub output_to_record: Option<RecordedOutput>,

    /// note is something the user must act on even though the check passed, such as a package
    /// to install before Edera Protect.
    pub note: Option<String>,
}

#[derive(Default, Clone, Debug, PartialEq, clap::ValueEnum)]
pub enum BaseHypervisor {
    #[default]
    Xen,
    Kvm,
}

#[derive(Debug)]
pub enum RecordedOutput {
    Text(String),
    /// The check already wrote its output to its report file, at `report_file_name(name)`.
    Streamed,
}

/// Flattens a check name into the file name its output is recorded under. Script Checks
/// default to the path of the script as the name so we need to sanitize.
pub fn report_file_name(check_name: &str) -> String {
    check_name
        .replace(" ", "_")
        .replace("/", "_")
        .replace(".", "")
}

impl CheckResult {
    pub fn new(id: CheckId, result: CheckResultValue) -> Self {
        Self::new_with_output(id, result, None)
    }

    pub fn new_with_output(
        id: CheckId,
        result: CheckResultValue,
        output_to_record: Option<String>,
    ) -> Self {
        Self {
            id,
            result,
            output_to_record: output_to_record.map(RecordedOutput::Text),
            note: None,
        }
    }

    pub fn new_streamed(id: CheckId, result: CheckResultValue) -> Self {
        Self {
            id,
            result,
            output_to_record: Some(RecordedOutput::Streamed),
            note: None,
        }
    }

    pub fn with_note(mut self, note: String) -> Self {
        self.note = Some(note);
        self
    }
}

/// CheckGroupResult is the result for a top-level group of checks. The result field is calculated
/// from the set of individual checks within that group.
#[derive(Debug)]
pub struct CheckGroupResult {
    /// name is the name of the group of checks
    pub name: String,

    /// result is the top-level result of the group of checks. It is calculated from the results of
    /// each individual check.
    pub result: CheckResultValue,

    /// results is the list of results from each individual check within this group.
    pub results: Vec<CheckResult>,
}

impl CheckGroupResult {
    /// log_group is a pretty-print helper to log the result of the group based on what the result
    /// value is.
    pub fn log_group(&self, category: &CheckGroupCategory) {
        let name = &self.name;
        let result = &self.result;
        let s = format!("{}: {}", name, result);
        match result {
            CheckResultValue::Passed => println!("{} {}", CHECK, style(s).green().bold()),
            CheckResultValue::Failed(_) | CheckResultValue::Errored(_) => match category {
                CheckGroupCategory::Optional(opt) => println!(
                    "{} {}\n{} {} [Optional]",
                    WARN,
                    style(opt).yellow().dim(),
                    WARN,
                    style(s).yellow().dim()
                ),
                // Advisory groups never fail the run, so they must not look like they did.
                CheckGroupCategory::Advisory => {
                    println!("{} {} [Advisory]", WARN, style(s).yellow().dim())
                }
                CheckGroupCategory::Required => {
                    println!("{} {}", ERROR, style(s).bright().red().bold())
                }
            },
            CheckResultValue::Skipped(reason) => println!(
                "{} {} - {}",
                WARN,
                style(s).yellow().dim(),
                style(reason).yellow().dim()
            ),
        }
    }

    /// log_individual_checks is a pretty-print helper to log the results of each individual check
    /// within a group.
    pub fn log_individual_checks(&self) {
        for check_result in self.results.iter() {
            let name = &check_result.id;
            let result = &check_result.result;
            let s = format!("    • {}: {}", name, result);
            match result {
                CheckResultValue::Passed => println!("{}", style(s).magenta().dim()),
                CheckResultValue::Failed(_) => println!("{}", style(s).red().dim()),
                CheckResultValue::Errored(_) => println!("{}", style(s).red().dim()),
                CheckResultValue::Skipped(_) => println!("{}", style(s).yellow().dim()),
            }
            if let Some(note) = &check_result.note {
                println!("      {} {}", WARN, style(note).yellow());
            }
        }
    }
}

/// CheckGroup is a trait representing a group of checks.
#[async_trait]
pub trait CheckGroup: Send + Sync {
    /// name is the name of the check group
    fn name(&self) -> &str;

    /// id is the identifier for the check group. This field is used when skipping or selecting
    /// certain check groups to run so it should be env/cli friendly.
    fn id(&self) -> &str;

    /// description is a longer form text field explaining what this check group is intended for.
    fn description(&self) -> &str;

    /// run is the main entry point that runs the checks within the check group.
    async fn run(&self) -> CheckGroupResult;

    /// category indicates whether this check group's pass/fail state
    /// is a blocker, simply means some optional feature is unavailable, or otherwise.
    fn category(&self) -> CheckGroupCategory;
}
