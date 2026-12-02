use std::time::Duration;

use indicatif::{ProgressBar, ProgressStyle};
use uv_command_support::Printer;
use uv_command_support::progress::{
    JsonlProgressEvent, ProgressPhase, ProgressStatus, ProgressSubject, emit_jsonl_progress,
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
        reporter.emit(ProgressStatus::Started, None);
        reporter
    }

    pub(crate) fn update(&self, dependency: &uv_audit::Dependency) {
        self.progress.inc(1);
        self.emit(ProgressStatus::Updated, Some(dependency));
    }

    fn emit(&self, status: ProgressStatus, dependency: Option<&uv_audit::Dependency>) {
        if self.printer.emits_jsonl_progress() {
            let mut event = JsonlProgressEvent::new(ProgressPhase::Audit, status)
                .with_packages(self.progress.position(), self.progress.length());
            if let Some(dependency) = dependency {
                event = event.with_subject(ProgressSubject::package(
                    dependency.name(),
                    Some(dependency.version()),
                ));
            }
            emit_jsonl_progress(self.printer, &event);
        }
    }

    pub(crate) fn on_audit_complete(mut self) {
        self.finish(ProgressStatus::Completed);
        self.completed = true;
    }

    fn finish(&self, status: ProgressStatus) {
        self.progress.set_message("");
        self.emit(status, None);
        self.progress.finish_and_clear();
    }
}

impl Drop for AuditReporter {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(ProgressStatus::Failed);
        }
    }
}
