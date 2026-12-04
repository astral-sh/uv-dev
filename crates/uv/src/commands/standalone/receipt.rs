//! The on-disk standalone receipt shared with released versions of uv.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{Installation, Running};
use semver::Version;
use serde::{Deserialize, Serialize};

use uv_fs::{LockedFile, LockedFileMode, Simplified};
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

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Receipt {
    install_prefix: PathBuf,
    #[serde(deserialize_with = "read_inventory")]
    binaries: Vec<Executable>,
    source: Source,
    version: Version,
    provider: Provider,
    #[serde(default)]
    install_layout: Layout,
    #[serde(default = "modify_path_default")]
    modify_path: bool,
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Layout {
    Flat,
    CargoHome,
    Hierarchical,
    #[default]
    Unspecified,
}

/// Forks may list additional executables in cargo-dist receipts.
/// Only uv's own binaries can be replaced or removed.
fn read_inventory<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Executable>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Uv(Executable),
        Other(String),
    }
    let mut inventory = Vec::new();
    for entry in Vec::<Entry>::deserialize(de)? {
        match entry {
            Entry::Uv(name) => inventory.push(name),
            Entry::Other(name) => {
                if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\', ':', '\0'])
                {
                    return Err(serde::de::Error::custom(
                        "Expected a filename in the executable inventory",
                    ));
                }
            }
        }
    }
    Ok(inventory)
}

/// Receipts created before cargo-dist 0.23 always configured the shell.
fn modify_path_default() -> bool {
    true
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
enum Provider {
    CargoDist { version: Version },
    Uv { version: Version },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "release_type")]
enum Source {
    #[serde(rename = "github")]
    Github {
        owner: String,
        name: String,
        app_name: AppName,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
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
        Self::with_source(directory, modify_path, Source::compiled()?)
    }

    fn with_source(directory: &Path, modify_path: bool, source: Source) -> Result<Self> {
        let version = Version::parse(env!("CARGO_PKG_VERSION"))?;
        Ok(Self {
            install_prefix: directory.to_owned(),
            install_layout: Layout::Flat,
            binaries: Executable::ALL.to_vec(),
            source,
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

/// The receipt and executable identity observed before resolving an update.
pub(super) struct Managed {
    running: Running,
    path: PathBuf,
    receipt: Receipt,
}

impl Managed {
    pub(super) fn current() -> Result<Self> {
        let running = Running::current()?;
        running.verify()?;
        let directory = &running.directory;
        let mut other = None;
        for path in shared_paths()? {
            if !path.exists() {
                continue;
            }
            let receipt = Receipt::read(&path)?;
            if receipt.belongs_to(directory) {
                ensure!(
                    receipt.binaries.contains(&Executable::Uv),
                    "Install receipt does not own uv"
                );
                return Ok(Self {
                    running,
                    path,
                    receipt,
                });
            }
            other = Some(receipt.install_prefix);
        }
        if let Some(other) = other {
            anyhow::bail!(
                "The standalone installer recorded an installation at `{}`, but the running uv is in `{}`",
                other.display(),
                directory.display()
            );
        }
        anyhow::bail!(
            "Self-update is only available for uv binaries installed via the standalone installation scripts.\n\n\
             If you installed uv with pip, brew, or another package manager, update uv with `pip install --upgrade`, `brew upgrade`, or similar."
        )
    }

    pub(super) fn repository(&self) -> (&str, &str) {
        let Source::Github { owner, name, .. } = &self.receipt.source;
        (owner, name)
    }

    pub(super) fn directory(&self) -> &Path {
        &self.running.directory
    }

    pub(super) async fn replace(&self, staged: &Path, version: Version) -> Result<()> {
        let binaries = archive_binaries(staged)?;
        let installation = Installation::lock(self.directory()).await?;
        let shared = SharedReceipt::lock(self.path.clone()).await?;
        ensure!(
            Receipt::read(&shared.path)? == self.receipt,
            "Installation changed during update"
        );
        let receipt = Receipt {
            binaries,
            version,
            ..Receipt::with_source(
                self.directory().simplified(),
                self.receipt.modify_path,
                self.receipt.source.clone(),
            )?
        };
        installation.commit(
            &self.running,
            staged,
            &receipt.binaries,
            &self.receipt.binaries,
            || receipt.write(&shared.path),
        )
    }
}

/// Early releases only shipped uv. Install the companions present in the target distribution.
fn archive_binaries(directory: &Path) -> Result<Vec<Executable>> {
    ensure!(
        fs_err::symlink_metadata(directory)?.is_dir(),
        "Expected a directory at `{}`",
        directory.display()
    );
    let mut binaries = Vec::new();
    for &binary in Executable::ALL {
        let path = directory.join(binary.name());
        let meta = match fs_err::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && binary != Executable::Uv => {
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        ensure!(
            meta.is_file() && meta.len() > 0,
            "Invalid executable in archive: {}",
            binary.name()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                meta.permissions().mode() & 0o100 != 0,
                "Missing executable permission on {}",
                binary.name()
            );
        }
        binaries.push(binary);
    }
    Ok(binaries)
}
