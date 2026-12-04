use std::time::Duration;

use indicatif::{ProgressBar, ProgressStyle};
use uv_command_support::Printer;
use uv_command_support::progress::{
    PackageIdentity, PackageProgress, PackageStatus, ProgressEvent, emit_jsonl_progress,
};

#[derive(Debug)]
pub(crate) struct AuditReporter {
    printer: Printer,
    progress: ProgressBar,
    completed: bool,
}

impl AuditReporter {
    pub(crate) fn new(printer: Printer, total: u64) -> Self {
        let progress = ProgressBar::with_draw_target(Some(total), printer.target());
        progress.enable_steady_tick(Duration::from_millis(200));
        progress.set_style(
            ProgressStyle::with_template("{spinner:.white} {wide_msg:.dim}")
                .unwrap()
                .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
        progress.set_message("Auditing dependencies...");
        let reporter = Self {
            printer,
            progress,
            completed: false,
        };
        reporter.emit(PackageStatus::Started);
        reporter
    }

    pub(crate) fn update(&self, dependency: &uv_audit::Dependency) {
        self.progress.inc(1);
        if self.printer.emits_jsonl_progress() {
            self.emit(PackageStatus::updated(PackageIdentity::new(
                dependency.name(),
                Some(dependency.version()),
                None,
            )));
        }
    }

    fn emit(&self, status: PackageStatus) {
        emit_jsonl_progress(
            self.printer,
            ProgressEvent::Audit(PackageProgress::new(status, &self.progress)),
        );
    }

    pub(crate) fn on_audit_complete(mut self) {
        self.finish(PackageStatus::Completed);
        self.completed = true;
    }

    fn finish(&self, status: PackageStatus) {
        self.progress.set_message("");
        self.emit(status);
        self.progress.finish_and_clear();
    }
}

impl Drop for AuditReporter {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(PackageStatus::Failed);
        }
    }
}
