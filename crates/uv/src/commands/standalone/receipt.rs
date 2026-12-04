//! Ownership records for standalone installations and migration from shared receipts.

use std::collections::BTreeMap;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{Installation, Running};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use uv_pypi_types::Digest;

use uv_fs::{LockedFile, LockedFileMode, Simplified};
use uv_static::EnvVars;

/// The executable names in uv release archives. Receipts use the platform's filename.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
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
    /// Content digests distinguish managed executables from files replaced in-place.
    checksums: Option<BTreeMap<Executable, Digest<32>>>,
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
    pub(super) fn new(
        directory: &Path,
        staged: &Path,
        binaries: &[Executable],
        modify_path: bool,
    ) -> Result<Self> {
        Self::with_source(
            directory,
            staged,
            binaries,
            modify_path,
            Source::compiled()?,
        )
    }

    fn with_source(
        directory: &Path,
        staged: &Path,
        binaries: &[Executable],
        modify_path: bool,
        source: Source,
    ) -> Result<Self> {
        let version = Version::parse(env!("CARGO_PKG_VERSION"))?;
        Ok(Self {
            install_prefix: directory.to_owned(),
            install_layout: Layout::Flat,
            binaries: binaries.to_vec(),
            checksums: Some(
                binaries
                    .iter()
                    .map(|&name| fingerprint(&staged.join(name.name())).map(|hash| (name, hash)))
                    .collect::<io::Result<_>>()?,
            ),
            source,
            provider: Provider::Uv {
                version: version.clone(),
            },
            version,
            modify_path,
        })
    }

    fn belongs_to(&self, directory: &Path) -> bool {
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

    fn read(path: &Path) -> Result<Self> {
        ensure!(
            fs_err::symlink_metadata(path)?.is_file(),
            "Expected a regular receipt at `{}`",
            path.display()
        );
        serde_json::from_slice(&fs_err::read(path)?)
            .with_context(|| format!("Invalid install receipt at `{}`", path.display()))
    }
}

pub(super) const RECEIPT_NAME: &str = ".uv-receipt.json";

/// Ask the verified distribution which receipt it consumes. A custom release or
/// a downgrade can use the shared path regardless of the current uv version.
async fn uses_shared_receipt(staged: &Path) -> Result<bool> {
    let output = tokio::process::Command::from(super::files::installer_command(staged))
        .arg("--print-receipt-name")
        .output()
        .await
        .context("Failed to run the downloaded uv")?;
    if output.status.code() == Some(2) {
        // Earlier versions reject the command or the option during argument parsing.
        return Ok(true);
    }
    ensure!(
        output.status.success() && output.stdout.trim_ascii_end() == RECEIPT_NAME.as_bytes(),
        "Could not determine the downloaded uv's receipt location"
    );
    Ok(false)
}

/// The first location is the default for legacy receipts. A user may set
/// `XDG_CONFIG_HOME` after installing into the platform's default location.
fn shared_paths() -> Result<Vec<PathBuf>> {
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

/// Receipt files for a locked installation, including any shared receipts it owns.
pub(super) struct Receipts {
    installation: Installation,
    destination: PathBuf,
    owned: Vec<PathBuf>,
    _locks: Vec<LockedFile>,
}

impl Receipts {
    pub(super) fn installation(&self) -> &Installation {
        &self.installation
    }

    pub(super) async fn lock(directory: &Path, shared: bool) -> Result<Self> {
        let installation = Installation::lock(directory).await?;
        let dir = installation.directory();
        let local = dir.join(RECEIPT_NAME);
        let mut owned = Vec::new();
        if fs_err::symlink_metadata(&local).is_ok() {
            ensure!(
                Receipt::read(&local)?.belongs_to(dir),
                "Receipt at `{}` belongs to another installation",
                local.display()
            );
            owned.push(local.clone());
        }
        let paths = shared_paths()?;
        let shared_destination = if shared {
            let path = paths.first().context("Missing shared receipt directory")?;
            let parent = path.parent().context("Missing shared receipt directory")?;
            fs_err::create_dir_all(parent)?;
            Some(fs_err::canonicalize(parent)?.join("uv-receipt.json"))
        } else {
            None
        };
        let destination = shared_destination.unwrap_or(local);
        let identifies_install = |path: &Path| Receipt::read(path).is_ok_and(|r| r.belongs_to(dir));
        let mut shared_paths = std::collections::BTreeSet::new();
        for path in paths {
            if identifies_install(&path) {
                shared_paths.insert(fs_err::canonicalize(&path)?);
            }
        }
        if shared {
            shared_paths.insert(destination.clone());
        }
        let mut locks = Vec::new();
        for path in shared_paths {
            locks.push(
                LockedFile::acquire(
                    path.with_file_name(".uv-receipt.lock"),
                    LockedFileMode::Exclusive,
                    "uv install receipt",
                )
                .await?,
            );
            // Another installation may have acquired the shared slot in the meantime.
            if identifies_install(&path) {
                owned.push(path);
            } else if path == destination && fs_err::symlink_metadata(&path).is_ok() {
                anyhow::bail!(
                    "The requested version needs the shared receipt at `{}`, which belongs to another installation",
                    path.display()
                );
            }
        }
        Ok(Self {
            installation,
            destination,
            owned,
            _locks: locks,
        })
    }

    /// Retire obsolete records, then atomically write the destination receipt.
    /// On error, restore the original bytes including fields from older schemas.
    pub(super) fn commit(&self, receipt: Option<&Receipt>) -> Result<()> {
        let mut removed = Vec::new();
        let result: Result<()> = (|| {
            for path in &self.owned {
                if receipt.is_some() && path == &self.destination {
                    continue;
                }
                let bytes = fs_err::read(path)?;
                fs_err::remove_file(path)?;
                removed.push((path, bytes));
            }
            if let Some(receipt) = receipt {
                uv_fs::write_atomic_sync(&self.destination, serde_json::to_vec(receipt)?)?;
            }
            Ok(())
        })();
        if let Err(mut error) = result {
            for (path, bytes) in removed {
                if let Err(err) = uv_fs::write_atomic_sync(path, bytes) {
                    error = error.context(format!(
                        "Failed to restore receipt `{}`: {err}",
                        path.display()
                    ));
                }
            }
            return Err(error);
        }
        Ok(())
    }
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
        let local = directory.join(RECEIPT_NAME);
        for path in std::iter::once(local.clone()).chain(shared_paths()?) {
            if !path.exists() {
                continue;
            }
            let receipt = Receipt::read(&path)?;
            if receipt.belongs_to(directory) {
                ensure!(
                    receipt.binaries.contains(&Executable::Uv),
                    "Install receipt does not own uv"
                );
                let path = fs_err::canonicalize(path)?;
                return Ok(Self {
                    running,
                    path,
                    receipt,
                });
            }
            other = Some(receipt.install_prefix);
            if path == local {
                break;
            }
        }
        if let Some(other) = other {
            anyhow::bail!(
                "The standalone installer recorded an installation at `{}`, but the running uv is in `{}`",
                other.display(),
                directory.display()
            );
        }
        anyhow::bail!(
            "No standalone installation receipt for `{}`. If uv was installed by a package manager, use it to manage uv.",
            directory.simplified_display()
        )
    }

    pub(super) fn repository(&self) -> (&str, &str) {
        let Source::Github { owner, name, .. } = &self.receipt.source;
        (owner, name)
    }

    pub(super) fn directory(&self) -> &Path {
        &self.running.directory
    }

    async fn lock(&self, shared: bool) -> Result<Receipts> {
        let receipts = Receipts::lock(self.directory(), shared).await?;
        ensure!(
            receipts.owned.contains(&self.path) && Receipt::read(&self.path)? == self.receipt,
            "The installation changed while waiting for the lock"
        );
        Ok(receipts)
    }

    fn verify_for_removal(&self) -> Result<()> {
        self.running.verify()?;
        ensure!(
            self.receipt.version == Version::parse(env!("CARGO_PKG_VERSION"))?,
            "The install receipt identifies uv {}, but the running uv is {}",
            self.receipt.version,
            env!("CARGO_PKG_VERSION")
        );
        for &name in &self.receipt.binaries {
            let path = self.directory().join(name.name());
            let metadata = match fs_err::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(err) if name != Executable::Uv && err.kind() == io::ErrorKind::NotFound => {
                    continue;
                }
                Err(err) => return Err(err.into()),
            };
            ensure!(
                metadata.is_file(),
                "Expected a regular file at `{}`",
                path.simplified_display()
            );
            if let Some(hashes) = &self.receipt.checksums {
                ensure!(
                    hashes.get(&name) == Some(&fingerprint(&path)?),
                    "Refusing to remove `{}`: the file has changed since installation",
                    path.simplified_display()
                );
            }
        }
        Ok(())
    }

    pub(super) async fn uninstall(&self, dry_run: bool) -> Result<()> {
        if dry_run {
            return self.verify_for_removal();
        }
        let receipts = self.lock(false).await?;
        self.verify_for_removal()?;
        receipts
            .installation
            .commit(&self.running, None, &self.receipt.binaries, || {
                receipts.commit(None)
            })
    }

    pub(super) async fn replace(&self, staged: &Path, version: Version) -> Result<()> {
        let binaries = archive_binaries(staged)?;
        let shared = uses_shared_receipt(staged).await?;
        let receipts = self.lock(shared).await?;
        let receipt = Receipt {
            version,
            ..Receipt::with_source(
                self.directory().simplified(),
                staged,
                &binaries,
                self.receipt.modify_path,
                self.receipt.source.clone(),
            )?
        };
        receipts.installation.commit(
            &self.running,
            Some((staged, &receipt.binaries)),
            &self.receipt.binaries,
            || receipts.commit(Some(&receipt)),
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

fn fingerprint(path: &Path) -> io::Result<Digest<32>> {
    let mut reader = io::BufReader::new(fs_err::File::open(path)?);
    let mut hash = Sha256::new();
    loop {
        let bytes = reader.fill_buf()?;
        let len = bytes.len();
        if len == 0 {
            break;
        }
        hash.update(bytes);
        reader.consume(len);
    }
    Ok(Digest::from_bytes(hash.finalize().into()))
}
