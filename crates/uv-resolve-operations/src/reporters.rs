use std::sync::Mutex;
use std::time::Duration;
use uv_command_support::progress::emit_jsonl_progress;

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use uv_command_support::{
    Printer,
    progress::{
        PackageIdentity, PackageProgress, PackageStatus, PackageSubject, ProgressEvent,
        ProgressReporter, ResolutionProgress,
    },
};
use uv_distribution_types::{BuildableSource, BuiltDist};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::VerbatimUrl;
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
    #[must_use]
    pub(super) fn with_length(self, length: u64) -> Self {
        self.reporter.root.set_length(length);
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
    fn on_start(&self) {
        let mut state = self.state.lock().unwrap();
        if !matches!(*state, ResolverProgressState::Pending) {
            return;
        }
        *state = ResolverProgressState::Started;
        self.reporter
            .emit_progress(ProgressEvent::Resolve(ResolutionProgress::Started {
                input_requirements: self.reporter.root.length(),
            }));
    }

    fn on_progress(&self, name: &PackageName, version: &Version, url: Option<&VerbatimUrl>) {
        let state = self.state.lock().unwrap();
        if !matches!(*state, ResolverProgressState::Started) {
            return;
        }
        self.reporter.root.set_message(format!("{name}=={version}"));
        if self.reporter.printer.emits_jsonl_progress() {
            let event = ProgressEvent::Resolve(ResolutionProgress::Updated {
                subject: PackageSubject::Package(PackageIdentity::new(
                    name,
                    Some(version),
                    url.map(VerbatimUrl::to_report_url),
                )),
            });
            self.reporter.emit_progress(event);
        }
    }

    fn on_complete(&self, success: bool) {
        let mut state = self.state.lock().unwrap();
        if !matches!(*state, ResolverProgressState::Started) {
            return;
        }
        *state = ResolverProgressState::Finished;
        self.reporter.root.set_message("");
        self.reporter
            .emit_progress(ProgressEvent::Resolve(if success {
                ResolutionProgress::Completed
            } else {
                ResolutionProgress::Failed
            }));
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

impl LatestVersionReporter {
    pub fn new(printer: Printer, length: u64) -> Self {
        let progress = ProgressBar::with_draw_target(Some(length), printer.target());
        progress.set_style(
            ProgressStyle::with_template("{bar:20} [{pos}/{len}] {wide_msg:.dim}").unwrap(),
        );
        progress.set_message("Fetching latest versions...");
        let event =
            ProgressEvent::LatestVersion(PackageProgress::new(PackageStatus::Started, &progress));
        emit_jsonl_progress(printer, event);
        Self {
            printer,
            progress,
            completed: false,
        }
    }

    pub fn on_fetch_progress(&self, name: &PackageName, version: Option<&Version>) {
        if let Some(version) = version {
            self.progress.set_message(format!("{name} v{version}"));
        }
        self.progress.inc(1);
        if self.printer.emits_jsonl_progress() {
            let event = ProgressEvent::LatestVersion(PackageProgress::new(
                PackageStatus::updated(PackageIdentity::new(name, version, None)),
                &self.progress,
            ));
            emit_jsonl_progress(self.printer, event);
        }
    }

    pub fn on_fetch_complete(mut self) {
        self.finish(PackageStatus::Completed);
        self.completed = true;
    }

    fn finish(&self, status: PackageStatus) {
        self.progress.set_message("");
        let event = ProgressEvent::LatestVersion(PackageProgress::new(status, &self.progress));
        emit_jsonl_progress(self.printer, event);
        self.progress.finish_and_clear();
    }
}

impl Drop for LatestVersionReporter {
    fn drop(&mut self) {
        if !self.completed {
            self.finish(PackageStatus::Failed);
        }
    }
}
