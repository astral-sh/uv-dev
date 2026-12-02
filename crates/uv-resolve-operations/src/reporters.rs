use std::sync::Mutex;
use std::time::Duration;
use uv_command_support::progress::emit_jsonl_progress;

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use uv_command_support::{
    Printer,
    progress::{
        JsonlProgressEvent, ProgressPhase, ProgressReporter, ProgressStatus, ProgressSubject,
    },
};
use uv_distribution_types::VersionOrUrlRef;
use uv_distribution_types::{BuildableSource, BuiltDist};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_redacted::SafeUrl;

#[derive(Debug)]
pub struct ResolverReporter {
    reporter: ProgressReporter,
    state: Mutex<ResolverProgressState>,
}

#[derive(Debug, Default)]
enum ResolverProgressState {
    #[default]
    Pending,
    Started,
    Finished,
}

impl ResolverReporter {
    fn start(&self, state: &mut ResolverProgressState) -> bool {
        match state {
            ResolverProgressState::Finished => false,
            ResolverProgressState::Started => true,
            ResolverProgressState::Pending => {
                self.reporter.emit_progress(&JsonlProgressEvent::new(
                    ProgressPhase::Resolve,
                    ProgressStatus::Started,
                ));
                *state = ResolverProgressState::Started;
                true
            }
        }
    }

    #[must_use]
    pub(super) fn with_length(self, length: u64) -> Self {
        {
            let mut state = self.state.lock().unwrap();
            if self.start(&mut state) {
                self.reporter.root.set_length(length);
                let event =
                    JsonlProgressEvent::new(ProgressPhase::Resolve, ProgressStatus::Updated)
                        .with_requirements(length);
                self.reporter.emit_progress(&event);
            }
        }
        self
    }
}

impl From<Printer> for ResolverReporter {
    fn from(printer: Printer) -> Self {
        let multi_progress = MultiProgress::with_draw_target(printer.target());
        let root = multi_progress.add(ProgressBar::with_draw_target(None, printer.target()));
        root.enable_steady_tick(Duration::from_millis(200));
        root.set_style(
            ProgressStyle::with_template("{spinner:.white} {wide_msg:.dim}")
                .unwrap()
                .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]),
        );
        root.set_message("Resolving dependencies...");

        Self {
            reporter: ProgressReporter::new(root, multi_progress, printer),
            state: Mutex::default(),
        }
    }
}

impl uv_resolver::ResolverReporter for ResolverReporter {
    fn on_progress(&self, name: &PackageName, version_or_url: &VersionOrUrlRef) {
        let mut state = self.state.lock().unwrap();
        if !self.start(&mut state) {
            return;
        }
        match version_or_url {
            VersionOrUrlRef::Version(version) => {
                self.reporter.root.set_message(format!("{name}=={version}"));
            }
            VersionOrUrlRef::Url(url) => {
                self.reporter.root.set_message(format!("{name} @ {url}"));
            }
        }
        if self.reporter.printer.emits_jsonl_progress() {
            let event = JsonlProgressEvent::new(ProgressPhase::Resolve, ProgressStatus::Updated)
                .with_subject(ProgressSubject::candidate(name, version_or_url));
            self.reporter.emit_progress(&event);
        }
    }

    fn on_complete(&self, success: bool) {
        let mut state = self.state.lock().unwrap();
        if !self.start(&mut state) {
            return;
        }
        *state = ResolverProgressState::Finished;
        self.reporter.root.set_message("");
        self.reporter.emit_progress(&JsonlProgressEvent::new(
            ProgressPhase::Resolve,
            if success {
                ProgressStatus::Completed
            } else {
                ProgressStatus::Failed
            },
        ));
        self.reporter.root.finish_and_clear();
    }

    fn on_build_start(&self, source: &BuildableSource) -> usize {
        self.reporter.on_build_start(source)
    }

    fn on_build_complete(&self, source: &BuildableSource, id: usize) {
        self.reporter.on_build_complete(source, id);
    }

    fn on_build_failed(&self, source: &BuildableSource, id: usize) {
        self.reporter.on_build_failed(source, id);
    }

    fn on_checkout_start(&self, url: &SafeUrl, rev: &str) -> usize {
        self.reporter.on_checkout_start(url, rev)
    }

    fn on_checkout_complete(&self, url: &SafeUrl, rev: &str, id: usize) {
        self.reporter.on_checkout_complete(url, rev, id);
    }

    fn on_checkout_failed(&self, url: &SafeUrl, rev: &str, id: usize) {
        self.reporter.on_checkout_failed(url, rev, id);
    }

    fn on_download_start(&self, dist: &BuiltDist, size: Option<u64>) -> usize {
        self.reporter.on_download_start(dist, size)
    }

    fn on_download_progress(&self, id: usize, bytes: u64) {
        self.reporter.on_download_progress(id, bytes);
    }

    fn on_download_complete(&self, _name: &PackageName, id: usize) {
        self.reporter.on_download_complete(id);
    }

    fn on_download_failed(&self, _name: &PackageName, id: usize) {
        self.reporter.on_download_failed(id);
    }
}

impl uv_distribution::Reporter for ResolverReporter {
    fn on_build_start(&self, source: &BuildableSource) -> usize {
        self.reporter.on_build_start(source)
    }

    fn on_build_complete(&self, source: &BuildableSource, id: usize) {
        self.reporter.on_build_complete(source, id);
    }

    fn on_build_failed(&self, source: &BuildableSource, id: usize) {
        self.reporter.on_build_failed(source, id);
    }

    fn on_download_start(&self, dist: &BuiltDist, size: Option<u64>) -> usize {
        self.reporter.on_download_start(dist, size)
    }

    fn on_download_progress(&self, id: usize, bytes: u64) {
        self.reporter.on_download_progress(id, bytes);
    }

    fn on_download_complete(&self, _name: &PackageName, id: usize) {
        self.reporter.on_download_complete(id);
    }

    fn on_download_failed(&self, _name: &PackageName, id: usize) {
        self.reporter.on_download_failed(id);
    }

    fn on_checkout_start(&self, url: &SafeUrl, rev: &str) -> usize {
        self.reporter.on_checkout_start(url, rev)
    }

    fn on_checkout_complete(&self, url: &SafeUrl, rev: &str, id: usize) {
        self.reporter.on_checkout_complete(url, rev, id);
    }

    fn on_checkout_failed(&self, url: &SafeUrl, rev: &str, id: usize) {
        self.reporter.on_checkout_failed(url, rev, id);
    }
}

#[derive(Debug)]
pub struct LatestVersionReporter {
    printer: Printer,
    progress: ProgressBar,
    completed: bool,
}

impl From<Printer> for LatestVersionReporter {
    fn from(printer: Printer) -> Self {
        let progress = ProgressBar::with_draw_target(None, printer.target());
        progress.set_style(
            ProgressStyle::with_template("{bar:20} [{pos}/{len}] {wide_msg:.dim}").unwrap(),
        );
        progress.set_message("Fetching latest versions...");
        Self {
            printer,
            progress,
            completed: false,
        }
    }
}

impl LatestVersionReporter {
    #[must_use]
    pub fn with_length(self, length: u64) -> Self {
        self.progress.set_length(length);
        let event = JsonlProgressEvent::new(ProgressPhase::LatestVersion, ProgressStatus::Started)
            .with_packages(0, Some(length));
        emit_jsonl_progress(self.printer, &event);
        self
    }

    pub fn on_fetch_progress(&self, name: &PackageName, version: Option<&Version>) {
        if let Some(version) = version {
            self.progress.set_message(format!("{name} v{version}"));
        }
        self.progress.inc(1);
        if self.printer.emits_jsonl_progress() {
            let event =
                JsonlProgressEvent::new(ProgressPhase::LatestVersion, ProgressStatus::Updated)
                    .with_subject(ProgressSubject::package(name, version))
                    .with_packages(self.progress.position(), self.progress.length());
            emit_jsonl_progress(self.printer, &event);
        }
    }

    pub fn on_fetch_complete(mut self) {
        self.finish(ProgressStatus::Completed);
        self.completed = true;
    }

    fn finish(&self, status: ProgressStatus) {
        self.progress.set_message("");
        let event = JsonlProgressEvent::new(ProgressPhase::LatestVersion, status)
            .with_packages(self.progress.position(), self.progress.length());
        emit_jsonl_progress(self.printer, &event);
        self.progress.finish_and_clear();
    }
}

impl Drop for LatestVersionReporter {
    fn drop(&mut self) {
        if !self.completed && self.progress.length().is_some() {
            self.finish(ProgressStatus::Failed);
        }
    }
}
