/// The output format for listing Python installations.
#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum PythonListFormat {
    /// Plain text (for humans).
    #[default]
    Text,
    /// JSON (for computers).
    Json,
    /// Newline-delimited JSON, including progress updates.
    Jsonl,
}

/// The output format for audit findings.
#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum AuditOutputFormat {
    /// Display the result in a human-readable format.
    #[default]
    Text,
    /// Display the result in JSON format.
    Json,
    /// Stream progress updates and the result as newline-delimited JSON.
    Jsonl,
    /// Display the result in SARIF format.
    Sarif,
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum VersionFormat {
    /// Display the version as plain text.
    Text,
    /// Display the version as JSON.
    Json,
    /// Stream progress updates and the version as newline-delimited JSON.
    Jsonl,
}

#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum SyncFormat {
    /// Display the result in a human-readable format.
    #[default]
    Text,
    /// Display the result in JSON format.
    Json,
    /// Stream progress updates and the result as newline-delimited JSON.
    Jsonl,
}

#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum MetadataOutputFormat {
    /// Display workspace metadata as JSON.
    #[default]
    Json,
    /// Stream progress updates and workspace metadata as newline-delimited JSON.
    Jsonl,
}

#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum PipInstallFormat {
    /// Display the result in a human-readable format.
    #[default]
    Text,
    /// Display the result in JSON format.
    Json,
}

/// The output format for command reports such as `uv lock` and `uv pip check`.
#[derive(Debug, Default, Clone, Copy)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum ReportOutputFormat {
    /// Display the result in a human-readable format.
    #[default]
    Text,
    /// Display the result as JSON.
    Json,
    /// Stream newline-delimited JSON.
    Jsonl,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum TreeFormat {
    /// Display the dependency graph as a human-readable tree.
    #[default]
    Text,
    /// Display the dependency graph as JSON.
    Json,
}

/// The output version for workspace metadata. The default is the latest supported version.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataOutputVersion {
    /// An unstable, experimental schema.
    #[default]
    Preview,
}

impl From<&str> for MetadataOutputVersion {
    fn from(version: &str) -> Self {
        match version {
            "preview" => Self::Preview,
            _ => Self::default(),
        }
    }
}

#[derive(Debug, Default, Clone)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum ListFormat {
    /// Display the list of packages in a human-readable table.
    #[default]
    Columns,
    /// Display the list of packages in a `pip freeze`-like format, with one package per line
    /// alongside its version.
    Freeze,
    /// Display the list of packages in a machine-readable JSON format.
    Json,
}

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    /// Display options for a human-readable tool list.
    pub struct ToolListOutput: u8 {
        const PATHS = 1 << 0;
        const VERSION_SPECIFIERS = 1 << 1;
        const WITH = 1 << 2;
        const EXTRAS = 1 << 3;
        const PYTHON = 1 << 4;
    }
}
