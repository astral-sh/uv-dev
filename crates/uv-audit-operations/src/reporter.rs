use std::time::Duration;

use indicatif::{ProgressBar, ProgressStyle};
use uv_command_support::Printer;
use uv_command_support::progress::{AttemptStatus, ProgressEvent, emit_jsonl_progress};

#[derive(Debug)]
pub(crate) struct AuditReporter {
    printer: Printer,
    progress: ProgressBar,
    completed: bool,
}

impl From<Printer> for AuditReporter {
    fn from(printer: Printer) -> Self {
        let progress = ProgressBar::with_draw_target(None, printer.target());
        progress.enable_steady_tick(Duration::from_millis(200));
        progress.set_style(
            ProgressStyle::with_template("{spinner:.white} {wide_msg:.dim}")
                .unwrap()
                .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
        progress.set_message("Auditing dependencies...");
        emit_jsonl_progress(
            printer,
            ProgressEvent::Audit {
                status: AttemptStatus::Started,
            },
        );
        Self {
            printer,
            progress,
            completed: false,
        }
    }
}

impl AuditReporter {
    pub(crate) fn on_audit_complete(mut self) {
        self.finish(AttemptStatus::Completed);
        self.completed = true;
    }

    fn finish(&self, status: AttemptStatus) {
        self.progress.set_message("");
        emit_jsonl_progress(self.printer, ProgressEvent::Audit { status });
        self.progress.finish_and_clear();
    }
}

impl Drop for AuditReporter {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(AttemptStatus::Failed);
        }
    }
}
