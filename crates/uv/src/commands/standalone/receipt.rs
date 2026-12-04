//! The on-disk standalone receipt shared with released versions of uv.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};

use uv_fs::{LockedFile, LockedFileMode};
use uv_static::EnvVars;

/// The executable names in uv release archives. Receipts use the platform's filename.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum Executable {
    #[cfg_attr(not(windows), serde(rename = "uv"))]
    #[cfg_attr(windows, serde(rename = "uv.exe", alias = "uv"))]
    Uv,
    #[cfg_attr(not(windows), serde(rename = "uvx"))]
    #[cfg_attr(windows, serde(rename = "uvx.exe", alias = "uvx"))]
    Uvx,
    #[cfg(windows)]
    #[serde(rename = "uvw.exe", alias = "uvw")]
    Uvw,
}

impl Executable {
    pub(super) const ALL: &'static [Self] = &[
        Self::Uv,
        Self::Uvx,
        #[cfg(windows)]
        Self::Uvw,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Uv if cfg!(windows) => "uv.exe",
            Self::Uv => "uv",
            Self::Uvx if cfg!(windows) => "uvx.exe",
            Self::Uvx => "uvx",
            #[cfg(windows)]
            Self::Uvw => "uvw.exe",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Receipt {
    install_prefix: PathBuf,
    binaries: Vec<Executable>,
    source: Source,
    version: Version,
    provider: Provider,
    #[serde(default)]
    install_layout: Layout,
    #[serde(default = "modify_path_default")]
    modify_path: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Layout {
    Flat,
    CargoHome,
    Hierarchical,
    #[default]
    Unspecified,
}

/// Receipts created before cargo-dist 0.23 always configured the shell.
fn modify_path_default() -> bool {
    true
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
enum Provider {
    CargoDist { version: Version },
    Uv { version: Version },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "release_type")]
enum Source {
    #[serde(rename = "github")]
    Github {
        owner: String,
        name: String,
        app_name: AppName,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum AppName {
    Uv,
}

impl Source {
    fn compiled() -> Result<Self> {
        let repository = env!("CARGO_PKG_REPOSITORY")
            .strip_prefix("https://github.com/")
            .context("Expected a GitHub release repository")?;
        let (owner, name) = repository
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .split_once('/')
            .context("Expected a GitHub owner and repository")?;
        Ok(Self::Github {
            owner: owner.to_owned(),
            name: name.to_owned(),
            app_name: AppName::Uv,
        })
    }
}

impl Receipt {
    pub(super) fn new(directory: &Path, modify_path: bool) -> Result<Self> {
        let version = Version::parse(env!("CARGO_PKG_VERSION"))?;
        Ok(Self {
            install_prefix: directory.to_owned(),
            install_layout: Layout::Flat,
            binaries: Executable::ALL.to_vec(),
            source: Source::compiled()?,
            provider: Provider::Uv {
                version: version.clone(),
            },
            version,
            modify_path,
        })
    }

    pub(super) fn belongs_to(&self, directory: &Path) -> bool {
        let same = |path: &Path| uv_fs::is_same_file_allow_missing(path, directory) == Some(true);
        match self.install_layout {
            Layout::Flat => same(&self.install_prefix),
            Layout::CargoHome | Layout::Hierarchical => same(&self.install_prefix.join("bin")),
            Layout::Unspecified => {
                // Old receipts may record either the prefix or the bin directory itself.
                same(&self.install_prefix)
                    || (!self.install_prefix.join(Executable::Uv.name()).exists()
                        && same(&self.install_prefix.join("bin")))
            }
        }
    }

    pub(super) fn read(path: &Path) -> Result<Self> {
        serde_json::from_slice(&fs_err::read(path)?)
            .with_context(|| format!("Invalid install receipt at `{}`", path.display()))
    }

    pub(super) fn write(&self, path: &Path) -> Result<()> {
        uv_fs::write_atomic_sync(path, serde_json::to_vec(self)?)?;
        Ok(())
    }
}

/// The shared receipt serializes writers across installation directories.
pub(super) struct SharedReceipt {
    path: PathBuf,
    _lock: LockedFile,
}

impl SharedReceipt {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) async fn for_install() -> Result<Self> {
        let path = shared_paths()?
            .into_iter()
            .next()
            .context("Missing receipt directory")?;
        Self::lock(path).await
    }

    pub(super) async fn lock(path: PathBuf) -> Result<Self> {
        let parent = path.parent().context("Missing receipt directory")?;
        fs_err::create_dir_all(parent)?;
        let lock = LockedFile::acquire(
            parent.join(".uv-receipt.lock"),
            LockedFileMode::Exclusive,
            "uv install receipt",
        )
        .await?;
        Ok(Self { path, _lock: lock })
    }
}

/// The first location is the default for new receipts. A user may set
/// `XDG_CONFIG_HOME` after installing into the platform's default location.
pub(super) fn shared_paths() -> Result<Vec<PathBuf>> {
    const NAME: &str = "uv-receipt.json";
    if std::env::var_os("AXOUPDATER_CONFIG_WORKING_DIR").is_some() {
        return Ok(vec![std::env::current_dir()?.join(NAME)]);
    }
    if let Some(path) = std::env::var_os("AXOUPDATER_CONFIG_PATH") {
        return Ok(vec![PathBuf::from(path).join(NAME)]);
    }
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os(EnvVars::XDG_CONFIG_HOME).filter(|s| !s.is_empty()) {
        paths.push(PathBuf::from(path).join("uv").join(NAME));
    }
    #[cfg(windows)]
    if let Some(path) = std::env::var_os(EnvVars::LOCALAPPDATA) {
        paths.push(PathBuf::from(path).join("uv").join(NAME));
    }
    #[cfg(not(windows))]
    if let Ok(path) = etcetera::home_dir() {
        paths.push(path.join(".config/uv").join(NAME));
    }
    Ok(paths)
}

pub(in crate::commands) fn shared_path() -> Result<PathBuf> {
    let paths = shared_paths()?;
    for path in &paths {
        if path.exists() {
            return Ok(path.clone());
        }
    }
    paths
        .into_iter()
        .next()
        .context("Missing receipt directory")
}
