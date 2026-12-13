//! CLI integration for F15 Resource Conflict Detector (`americasm-cli conflicts <path>`).

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

pub use americasm_resources::{
    CONFLICT_REPORT_SCHEMA_VERSION, ConflictDetectorConfig, ConflictDiagnostic, ConflictExitCode,
    ConflictKind, ConflictOwner, ConflictReport, ConflictSeverity, ConflictSide,
    SharedEventSummary, detect_conflicts_in_dirs, detect_conflicts_in_path,
};

/// Options controlling `americasm-cli conflicts` execution and CI policy.
#[derive(Clone, Debug, Default)]
pub struct ConflictsCliOptions {
    pub resources_dir: Option<PathBuf>,
    pub json: bool,
    pub strict_unknown: bool,
    pub fail_on_warnings: bool,
    pub include_shared_events: bool,
}

/// Runs the F15 resource conflict detector on a single resource directory or resources collection.
pub fn run_conflicts_check(
    target: &Path,
    extra_resources_dir: Option<&Path>,
) -> Result<ConflictReport, String> {
    detect_conflicts_in_path(target, extra_resources_dir)
}

/// Computes the deterministic CI exit code for a [`ConflictReport`] under the given options.
pub fn evaluate_conflicts_exit_code(
    report: &ConflictReport,
    options: &ConflictsCliOptions,
) -> ConflictExitCode {
    report.exit_code(options.strict_unknown, options.fail_on_warnings)
}
