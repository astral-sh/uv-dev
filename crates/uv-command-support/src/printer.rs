use std::io::{self, Write};

use anstream::{eprint, print};
use indicatif::ProgressDrawTarget;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrinterMode {
    /// A printer that suppresses all output.
    Silent,
    /// A printer that suppresses most output, but preserves "important" stdout.
    Quiet,
    /// A printer that prints to standard streams (e.g., stdout).
    Default,
    /// A printer that prints all output, including debug messages.
    Verbose,
    /// A printer that prints to standard streams, excluding all progress outputs
    NoProgress,
    /// A printer that streams progress updates to stdout as newline-delimited JSON.
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Printer {
    mode: PrinterMode,
    error_format: uv_errors::ErrorFormat,
}

impl Printer {
    /// Suppress all output, including important stdout.
    pub fn silent() -> Self {
        Self {
            mode: PrinterMode::Silent,
            error_format: uv_errors::ErrorFormat::Text,
        }
    }

    /// Create a printer from the global output settings.
    pub fn new(quiet: u8, verbose: u8, no_progress: bool) -> Self {
        let mode = if quiet == 1 {
            PrinterMode::Quiet
        } else if quiet > 1 {
            PrinterMode::Silent
        } else if verbose > 0 {
            PrinterMode::Verbose
        } else if no_progress {
            PrinterMode::NoProgress
        } else {
            PrinterMode::Default
        };
        Self {
            mode,
            error_format: uv_errors::ErrorFormat::Text,
        }
    }

    #[must_use]
    pub fn with_error_format(mut self, format: uv_errors::ErrorFormat) -> Self {
        self.error_format = format;
        self
    }

    pub fn error_format(self) -> uv_errors::ErrorFormat {
        self.error_format
    }

    /// Report a command failure on the regular stderr stream, respecting output suppression.
    pub fn write_error_message(self, message: impl std::fmt::Display) -> std::fmt::Result {
        use std::fmt::Write as _;

        match self.error_format {
            uv_errors::ErrorFormat::Text => writeln!(self.stderr(), "{message}"),
            uv_errors::ErrorFormat::Json => uv_errors::write_error_chain_with_options(
                anyhow::anyhow!("{message}").as_ref(),
                &uv_errors::Hints::none(),
                uv_errors::ErrorOptions::default()
                    .with_format(self.error_format)
                    .with_stream(self.stderr()),
            ),
        }
    }

    pub fn is_quiet(self) -> bool {
        matches!(self.mode, PrinterMode::Quiet | PrinterMode::Silent)
    }

    /// Enable structured progress unless progress output has been explicitly suppressed.
    #[must_use]
    pub fn with_jsonl_progress(mut self) -> Self {
        if matches!(self.mode, PrinterMode::Default | PrinterMode::Verbose) {
            self.mode = PrinterMode::Jsonl;
        }
        self
    }

    /// Whether progress updates should be streamed as newline-delimited JSON.
    pub fn emits_jsonl_progress(self) -> bool {
        matches!(self.mode, PrinterMode::Jsonl)
    }

    /// Return whether this printer suppresses progress output.
    pub const fn suppresses_progress(self) -> bool {
        match self.mode {
            PrinterMode::Silent => true,
            PrinterMode::Quiet => true,
            PrinterMode::Default => false,
            // Confusingly, hide the progress bar when in verbose mode.
            // Otherwise, it gets interleaved with debug messages.
            PrinterMode::Verbose => true,
            PrinterMode::NoProgress | PrinterMode::Jsonl => true,
        }
    }

    /// Return the [`ProgressDrawTarget`] for this printer.
    pub fn target(self) -> ProgressDrawTarget {
        if self.suppresses_progress() {
            ProgressDrawTarget::hidden()
        } else {
            ProgressDrawTarget::stderr()
        }
    }

    /// Return the [`Stdout`] for this printer.
    pub fn stdout_important(self) -> Stdout {
        match self.mode {
            PrinterMode::Silent => Stdout::Disabled,
            PrinterMode::Quiet => Stdout::Enabled,
            PrinterMode::Default => Stdout::Enabled,
            PrinterMode::Verbose => Stdout::Enabled,
            PrinterMode::NoProgress | PrinterMode::Jsonl => Stdout::Enabled,
        }
    }

    /// Write a serialized report verbatim. Terminal color filters can strip valid JSON data.
    pub fn write_json(self, json: &str) -> io::Result<()> {
        if self.stdout_important() == Stdout::Disabled {
            return Ok(());
        }
        match writeln!(io::stdout().lock(), "{json}") {
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            result => result,
        }
    }

    /// Return the [`Stdout`] for this printer.
    pub fn stdout(self) -> Stdout {
        match self.mode {
            PrinterMode::Silent => Stdout::Disabled,
            PrinterMode::Quiet => Stdout::Disabled,
            PrinterMode::Default => Stdout::Enabled,
            PrinterMode::Verbose => Stdout::Enabled,
            PrinterMode::NoProgress | PrinterMode::Jsonl => Stdout::Enabled,
        }
    }

    /// Return the [`Stderr`] for this printer.
    pub fn stderr_important(self) -> Stderr {
        match self.mode {
            PrinterMode::Silent => Stderr::Disabled,
            PrinterMode::Quiet => Stderr::Enabled,
            PrinterMode::Default => Stderr::Enabled,
            PrinterMode::Verbose => Stderr::Enabled,
            PrinterMode::NoProgress | PrinterMode::Jsonl => Stderr::Enabled,
        }
    }

    /// Return the [`Stderr`] for this printer.
    pub fn stderr(self) -> Stderr {
        match self.mode {
            PrinterMode::Silent => Stderr::Disabled,
            PrinterMode::Quiet => Stderr::Disabled,
            PrinterMode::Default => Stderr::Enabled,
            PrinterMode::Verbose => Stderr::Enabled,
            PrinterMode::NoProgress | PrinterMode::Jsonl => Stderr::Enabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdout {
    Enabled,
    Disabled,
}

impl std::fmt::Write for Stdout {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        match self {
            Self::Enabled => {
                print!("{s}");
            }
            Self::Disabled => {}
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stderr {
    Enabled,
    Disabled,
}

impl std::fmt::Write for Stderr {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        match self {
            Self::Enabled => {
                eprint!("{s}");
            }
            Self::Disabled => {}
        }

        Ok(())
    }
}
