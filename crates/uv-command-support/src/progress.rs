mod event;

use event::{AttemptStatus, TransferStatus};
pub use event::{
    JsonlProgressEvent, PackageIdentity, PackageProgress, PackageStatus, PackageSubject,
    ProgressEvent, ResolutionProgress, TransferSubject, emit_jsonl_progress,
};
use std::time::{Duration, Instant};

use std::env;
use std::fmt::{self, Write};
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use owo_colors::OwoColorize;
use rustc_hash::FxHashMap;
use uv_console::human_readable_bytes;
use uv_distribution_types::{BuildableSource, BuiltDist, Name};
use uv_redacted::SafeUrl;
use uv_static::EnvVars;

use crate::Printer;

/// Since downloads, fetches and builds run in parallel, their message output order is
/// non-deterministic, so can't capture them in test output.
static HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS: LazyLock<bool> =
    LazyLock::new(|| env::var(EnvVars::UV_INTERNAL__TEST_NO_CLI_PROGRESS).is_ok());
static NEXT_PROGRESS_ID: AtomicUsize = AtomicUsize::new(1);

#[derive(Debug)]
pub struct ProgressReporter {
    pub printer: Printer,
    pub root: ProgressBar,
    mode: ProgressMode,
}

#[derive(Debug)]
enum ProgressMode {
    /// Reports top-level progress.
    Single,
    /// Reports progress of all concurrent download, build, and checkout processes.
    Multi {
        multi_progress: MultiProgress,
        state: Arc<Mutex<BarState>>,
    },
}

#[derive(Debug)]
enum ProgressBarKind {
    /// A progress bar with an increasing value, such as a download.
    Numeric {
        progress: ProgressBar,
        /// The download size in bytes, if known.
        size: Option<u64>,
        /// The operation represented by this progress bar.
        direction: Direction,
        subject: Option<Arc<TransferSubject>>,
        last_update: Option<Instant>,
    },
    /// A progress spinner for a task, such as a build.
    Spinner { progress: ProgressBar },
}

impl Deref for ProgressBarKind {
    type Target = ProgressBar;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Numeric { progress, .. } => progress,
            Self::Spinner { progress } => progress,
        }
    }
}

#[derive(Debug)]
struct BarState {
    /// The number of bars that precede any download bars (i.e., build/checkout status).
    headers: usize,
    /// A list of download bar sizes, in descending order.
    sizes: Vec<u64>,
    /// A map of progress bars, by ID.
    bars: FxHashMap<usize, ProgressBarKind>,
    /// The maximum length of all bar names encountered.
    max_len: usize,
}

impl Default for BarState {
    fn default() -> Self {
        Self {
            headers: 0,
            sizes: Vec::default(),
            bars: FxHashMap::default(),
            // Avoid resizing the progress bar templates too often by starting with a padding
            // that's wider than most package names.
            max_len: 20,
        }
    }
}

impl BarState {
    /// Returns a process-wide unique ID for a new progress bar.
    fn next_id() -> usize {
        NEXT_PROGRESS_ID.fetch_add(1, Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
    Extract,
    Hash,
}

impl Direction {
    fn as_str(&self) -> &str {
        match self {
            Self::Download => "Downloading",
            Self::Upload => "Uploading",
            Self::Extract => "Extracting",
            Self::Hash => "Hashing",
        }
    }
}

impl ProgressReporter {
    pub fn new(root: ProgressBar, multi_progress: MultiProgress, printer: Printer) -> Self {
        let mode = if env::var(EnvVars::JPY_SESSION_NAME).is_ok() && !printer.emits_jsonl_progress()
        {
            // Disable concurrent progress bars when running inside a Jupyter notebook
            // because the Jupyter terminal does not support clearing previous lines.
            // See: https://github.com/astral-sh/uv/issues/3887.
            ProgressMode::Single
        } else {
            ProgressMode::Multi {
                state: Arc::default(),
                multi_progress,
            }
        };

        Self {
            printer,
            root,
            mode,
        }
    }

    pub fn emit_progress(&self, event: ProgressEvent) {
        emit_jsonl_progress(self.printer, event);
    }

    pub fn on_build_start(&self, source: &BuildableSource) -> usize {
        let ProgressMode::Multi {
            multi_progress,
            state,
        } = &self.mode
        else {
            return 0;
        };

        let mut state = state.lock().unwrap();
        let id = BarState::next_id();

        let progress = multi_progress.insert_before(
            &self.root,
            ProgressBar::with_draw_target(None, self.printer.target()),
        );

        progress.set_style(ProgressStyle::with_template("{wide_msg}").unwrap());
        let message = format!("   {} {}", "Building".bold().cyan(), source.color_display());
        if multi_progress.is_hidden() && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS {
            let _ = writeln!(self.printer.stderr(), "{message}");
        }
        progress.set_message(message);

        state.headers += 1;
        state.bars.insert(id, ProgressBarKind::Spinner { progress });
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::build(AttemptStatus::Started, id, source));
        }
        id
    }

    /// Finish reporting a build using the caller's source display.
    pub fn on_build_complete(&self, source: &BuildableSource, id: usize) {
        let ProgressMode::Multi {
            state,
            multi_progress,
        } = &self.mode
        else {
            return;
        };

        let progress = {
            let mut state = state.lock().unwrap();
            state.headers -= 1;
            state.bars.remove(&id).unwrap()
        };

        let message = format!(
            "      {} {}",
            "Built".bold().green(),
            source.color_display()
        );
        if multi_progress.is_hidden() && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS {
            let _ = writeln!(self.printer.stderr(), "{message}");
        }
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::build(AttemptStatus::Completed, id, source));
        }
        progress.finish_with_message(message);
    }

    /// Close an abandoned build without presenting it as completed.
    pub fn on_build_failed(&self, source: &BuildableSource, id: usize) {
        let ProgressMode::Multi { state, .. } = &self.mode else {
            return;
        };
        let progress = {
            let mut state = state.lock().unwrap();
            let Some(progress) = state.bars.remove(&id) else {
                return;
            };
            state.headers -= 1;
            progress
        };
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::build(AttemptStatus::Failed, id, source));
        }
        progress.finish_and_clear();
    }

    pub fn on_request_start(
        &self,
        direction: Direction,
        name: String,
        size: Option<u64>,
        subject: impl FnOnce() -> TransferSubject,
    ) -> usize {
        let ProgressMode::Multi {
            multi_progress,
            state,
        } = &self.mode
        else {
            return 0;
        };

        let subject = self
            .printer
            .emits_jsonl_progress()
            .then(|| Arc::new(subject()));
        let mut state = state.lock().unwrap();

        // Preserve ascending order.
        let position = size.map_or(0, |size| state.sizes.partition_point(|&len| len < size));
        state.sizes.insert(position, size.unwrap_or(0));
        state.max_len = std::cmp::max(state.max_len, name.len());

        let max_len = state.max_len;
        for progress in state.bars.values_mut() {
            // Ignore spinners, such as for builds.
            if let ProgressBarKind::Numeric { progress, .. } = progress {
                let template = format!(
                    "{{msg:{max_len}.dim}} {{bar:30.green/black.dim}} {{binary_bytes:>7}}/{{binary_total_bytes:7}}"
                );
                progress.set_style(
                    ProgressStyle::with_template(&template)
                        .unwrap()
                        .progress_chars("--"),
                );
                progress.tick();
            }
        }

        let progress = multi_progress.insert(
            // Make sure not to reorder the initial "Preparing..." bar, or any previous bars.
            position + 1 + state.headers,
            ProgressBar::with_draw_target(size, self.printer.target()),
        );

        if let Some(size) = size {
            // We're using binary bytes to match `human_readable_bytes`.
            progress.set_style(
                ProgressStyle::with_template(
                    &format!(
                        "{{msg:{}.dim}} {{bar:30.green/black.dim}} {{binary_bytes:>7}}/{{binary_total_bytes:7}}", state.max_len
                    ),
                )
                    .unwrap()
                    .progress_chars("--"),
            );
            // If the file is larger than 1MB, show a message to indicate that this may take
            // a while keeping the log concise.
            if multi_progress.is_hidden()
                && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS
                && size > 1024 * 1024
            {
                let _ = writeln!(
                    self.printer.stderr(),
                    "{} {} {}",
                    direction.as_str().bold().cyan(),
                    name,
                    format!("({:.1})", human_readable_bytes(size)).dimmed()
                );
            }
            progress.set_message(name);
        } else {
            progress.set_style(ProgressStyle::with_template("{wide_msg:.dim} ....").unwrap());
            if multi_progress.is_hidden() && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS {
                let _ = writeln!(
                    self.printer.stderr(),
                    "{} {}",
                    direction.as_str().bold().cyan(),
                    name
                );
            }
            progress.set_message(name);
            progress.finish();
        }

        let id = BarState::next_id();
        if let Some(subject) = &subject {
            self.emit_progress(ProgressEvent::transfer(
                direction,
                TransferStatus::Started,
                id,
                subject,
                0,
                size,
            ));
        }
        state.bars.insert(
            id,
            ProgressBarKind::Numeric {
                progress,
                size,
                direction,
                subject,
                last_update: None,
            },
        );
        id
    }

    pub fn on_request_progress(&self, id: usize, bytes: u64) {
        let ProgressMode::Multi { state, .. } = &self.mode else {
            return;
        };

        // Avoid panics due to reads on failed requests.
        // https://github.com/astral-sh/uv/issues/17090
        // TODO(konsti): Add a debug assert once https://github.com/seanmonstar/reqwest/issues/2884
        // is fixed
        if let Some(ProgressBarKind::Numeric {
            progress,
            size,
            direction,
            subject,
            last_update,
        }) = state.lock().unwrap().bars.get_mut(&id)
        {
            progress.inc(bytes);

            if let Some(subject) = subject
                && bytes > 0
                && last_update.is_none_or(|last| last.elapsed() >= Duration::from_millis(100))
            {
                // Intermediate records are samples. The final record always has the exact count.
                *last_update = Some(Instant::now());
                self.emit_progress(ProgressEvent::transfer(
                    *direction,
                    TransferStatus::Updated,
                    id,
                    subject,
                    progress.position(),
                    *size,
                ));
            }
        }
    }

    pub fn on_request_complete(&self, id: usize) {
        self.finish_request(id, TransferStatus::Completed);
    }

    pub fn on_request_failed(&self, id: usize) {
        self.finish_request(id, TransferStatus::Failed);
    }

    fn finish_request(&self, id: usize, status: TransferStatus) {
        let ProgressMode::Multi {
            state,
            multi_progress,
        } = &self.mode
        else {
            return;
        };

        let mut state = state.lock().unwrap();
        if let ProgressBarKind::Numeric {
            progress,
            size,
            direction,
            subject,
            ..
        } = state.bars.remove(&id).unwrap()
        {
            if matches!(status, TransferStatus::Completed)
                && multi_progress.is_hidden()
                && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS
                && size.is_none_or(|size| size > 1024 * 1024)
            {
                let _ = writeln!(
                    self.printer.stderr(),
                    " {} {}",
                    match direction {
                        Direction::Download => "Downloaded",
                        Direction::Upload => "Uploaded",
                        Direction::Extract => "Extracted",
                        Direction::Hash => "Hashed",
                    }
                    .bold()
                    .cyan(),
                    progress.message()
                );
            }
            if let Some(subject) = &subject {
                self.emit_progress(ProgressEvent::transfer(
                    direction,
                    status,
                    id,
                    subject,
                    progress.position(),
                    size,
                ));
            }
            progress.finish_and_clear();
        } else {
            debug_assert!(false, "Request progress bars are numeric");
        }
    }

    pub fn on_download_progress(&self, id: usize, bytes: u64) {
        self.on_request_progress(id, bytes);
    }

    pub fn on_download_complete(&self, id: usize) {
        self.on_request_complete(id);
    }

    pub fn on_download_failed(&self, id: usize) {
        self.on_request_failed(id);
    }

    pub fn on_download_start(&self, dist: &BuiltDist, size: Option<u64>) -> usize {
        self.on_request_start(Direction::Download, dist.name().to_string(), size, || {
            TransferSubject::Package(PackageIdentity::distribution(dist, Some(dist.version())))
        })
    }

    pub fn on_upload_progress(&self, id: usize, bytes: u64) {
        self.on_request_progress(id, bytes);
    }

    pub fn on_upload_complete(&self, id: usize) {
        self.on_request_complete(id);
    }

    pub fn on_upload_start(&self, name: impl fmt::Display, size: Option<u64>) -> usize {
        self.on_request_start(Direction::Upload, name.to_string(), size, || {
            TransferSubject::Artifact {
                filename: name.to_string(),
            }
        })
    }

    pub fn on_hash_progress(&self, id: usize, bytes: u64) {
        self.on_request_progress(id, bytes);
    }

    pub fn on_hash_complete(&self, id: usize) {
        self.on_request_complete(id);
    }

    pub fn on_hash_start(&self, name: impl fmt::Display, size: Option<u64>) -> usize {
        self.on_request_start(Direction::Hash, name.to_string(), size, || {
            TransferSubject::Artifact {
                filename: name.to_string(),
            }
        })
    }

    pub fn on_checkout_start(&self, url: &SafeUrl, rev: &str) -> usize {
        let ProgressMode::Multi {
            multi_progress,
            state,
        } = &self.mode
        else {
            return 0;
        };

        let mut state = state.lock().unwrap();
        let id = BarState::next_id();

        let progress = multi_progress.insert_before(
            &self.root,
            ProgressBar::with_draw_target(None, self.printer.target()),
        );

        progress.set_style(ProgressStyle::with_template("{wide_msg}").unwrap());
        let message = format!("   {} {} ({})", "Updating".bold().cyan(), url, rev.dimmed());
        if multi_progress.is_hidden() && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS {
            let _ = writeln!(self.printer.stderr(), "{message}");
        }
        progress.set_message(message);
        progress.finish();

        state.headers += 1;
        state.bars.insert(id, ProgressBarKind::Spinner { progress });
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::checkout(
                AttemptStatus::Started,
                id,
                url,
                rev,
            ));
        }
        id
    }

    pub fn on_checkout_complete(&self, url: &SafeUrl, rev: &str, id: usize) {
        let ProgressMode::Multi {
            state,
            multi_progress,
        } = &self.mode
        else {
            return;
        };

        let progress = {
            let mut state = state.lock().unwrap();
            state.headers -= 1;
            state.bars.remove(&id).unwrap()
        };

        let message = format!(
            "    {} {} ({})",
            "Updated".bold().green(),
            url,
            rev.dimmed()
        );
        if multi_progress.is_hidden() && !*HAS_UV_INTERNAL__TEST_NO_CLI_PROGRESS {
            let _ = writeln!(self.printer.stderr(), "{message}");
        }
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::checkout(
                AttemptStatus::Completed,
                id,
                url,
                rev,
            ));
        }
        progress.finish_with_message(message);
    }

    /// Close a failed or abandoned checkout without reporting a successful update.
    pub fn on_checkout_failed(&self, url: &SafeUrl, rev: &str, id: usize) {
        let ProgressMode::Multi { state, .. } = &self.mode else {
            return;
        };
        let progress = {
            let mut state = state.lock().unwrap();
            let Some(progress) = state.bars.remove(&id) else {
                return;
            };
            state.headers -= 1;
            progress
        };
        if self.printer.emits_jsonl_progress() {
            self.emit_progress(ProgressEvent::checkout(AttemptStatus::Failed, id, url, rev));
        }
        progress.finish_and_clear();
    }
}
