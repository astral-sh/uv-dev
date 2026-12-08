use indicatif::{MultiProgress, ProgressBar};

use uv_command_support::{
    Printer,
    progress::{Direction, ProgressReporter, TransferSubject},
};
use uv_pep440::Version;

pub(crate) struct BinaryDownloadReporter {
    reporter: ProgressReporter,
}

impl BinaryDownloadReporter {
    /// Initialize a [`BinaryDownloadReporter`] for a single binary download.
    pub(crate) fn single(printer: Printer) -> Self {
        let multi_progress = MultiProgress::with_draw_target(printer.target());
        let root = multi_progress.add(ProgressBar::with_draw_target(None, printer.target()));
        let reporter = ProgressReporter::new(root, multi_progress, printer);
        Self { reporter }
    }
}

impl uv_bin_install::Reporter for BinaryDownloadReporter {
    fn on_download_start(&self, name: &str, version: &Version, size: Option<u64>) -> usize {
        self.reporter.on_request_start(
            Direction::Download,
            format!("{name} v{version}"),
            size,
            || TransferSubject::Binary {
                name: name.to_owned(),
                version: version.to_string(),
            },
        )
    }

    fn on_download_progress(&self, id: usize, inc: u64) {
        self.reporter.on_request_progress(id, inc);
    }

    fn on_download_complete(&self, id: usize) {
        self.reporter.on_request_complete(id);
    }

    fn on_download_failed(&self, id: usize) {
        self.reporter.on_request_failed(id);
    }
}
