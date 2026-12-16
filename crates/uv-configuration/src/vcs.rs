use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::Deserialize;
use uv_distribution_types::{Requirement, UnresolvedRequirement};
use uv_git::GIT;
use uv_pypi_types::VerbatimParsedUrl;

#[derive(Debug, thiserror::Error)]
pub enum VersionControlError {
    #[error("Attempted to initialize a Git repository, but `git` was not found in PATH")]
    GitNotInstalled,
    #[error("Failed to initialize Git repository at `{0}`\nstdout: {1}\nstderr: {2}")]
    GitInit(PathBuf, String, String),
    #[error("`git` command failed")]
    GitCommand(#[source] std::io::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The version control system to use.
#[derive(Clone, Copy, Debug, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub enum VersionControlSystem {
    /// Use Git for version control.
    #[default]
    Git,
    /// Do not use any version control system.
    None,
}

impl VersionControlSystem {
    /// Initializes the VCS system based on the provided path.
    pub fn init(&self, path: &Path) -> Result<(), VersionControlError> {
        match self {
            Self::Git => {
                let Ok(git) = GIT.as_ref() else {
                    return Err(VersionControlError::GitNotInstalled);
                };

                let output = git
                    .build_command()
                    .arg("init")
                    .current_dir(path)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
                    .map_err(VersionControlError::GitCommand)?;
                if !output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(VersionControlError::GitInit(
                        path.to_path_buf(),
                        stdout.to_string(),
                        stderr.to_string(),
                    ));
                }

                // Create the `.gitignore`, if it doesn't exist.
                match fs_err::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path.join(".gitignore"))
                {
                    Ok(mut file) => file.write_all(GITIGNORE.as_bytes())?,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(err) => return Err(err.into()),
                }

                Ok(())
            }
            Self::None => Ok(()),
        }
    }
}

impl std::fmt::Display for VersionControlSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git => write!(f, "git"),
            Self::None => write!(f, "none"),
        }
    }
}

const GITIGNORE: &str = "# Python-generated files
__pycache__/
*.py[oc]
build/
dist/
wheels/
*.egg-info

# Virtual environments
.venv
";

/// Setting for Git LFS (Large File Storage) support.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GitLfsSetting {
    /// Git LFS is disabled (default).
    #[default]
    Disabled,
    /// Git LFS is enabled. Tracks whether it came from an environment variable.
    Enabled { from_env: bool },
}

impl GitLfsSetting {
    pub fn from_environment(value: Option<bool>) -> Self {
        if value == Some(true) {
            Self::Enabled { from_env: true }
        } else {
            Self::Disabled
        }
    }

    /// An explicit `--lfs` only applies to the requested packages.
    #[must_use]
    pub fn with_cli(&self, lfs: bool) -> Self {
        if lfs {
            Self::Enabled { from_env: false }
        } else {
            self.clone()
        }
    }

    /// Resolve the LFS mode for a Git source with an optional per-source override.
    pub fn resolve(&self, explicit: Option<bool>) -> bool {
        explicit.unwrap_or(matches!(self, Self::Enabled { .. }))
    }

    /// Apply the default only to Git requirements.
    pub fn apply(&self, requirement: &mut Requirement) {
        if let Some(git) = requirement.source.git_mut() {
            git.set_lfs(self.resolve(None).into());
        }
    }

    /// Apply the default before looking up the name of a Git requirement.
    pub fn apply_unresolved(&self, requirement: &mut UnresolvedRequirement) {
        if let Some(git) = requirement.git_mut() {
            git.set_lfs(self.resolve(None).into());
        }
    }

    /// Lower a PEP 508 requirement without consulting `tool.uv.sources`.
    pub fn direct_requirement(
        &self,
        requirement: uv_pep508::Requirement<VerbatimParsedUrl>,
    ) -> Requirement {
        let mut requirement = Requirement::from(requirement);
        self.apply(&mut requirement);
        requirement
    }
}
