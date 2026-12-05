use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Error, Result};
use futures::{StreamExt, join};
use indexmap::{IndexMap, IndexSet};
use itertools::Itertools;
use owo_colors::{AnsiColors, OwoColorize};
use rustc_hash::{FxHashMap, FxHashSet};
use tokio::sync::mpsc;
use tracing::{debug, trace, warn};

use crate::upgrade_report::{
    ExecutableChange, InstallationAction, InstallationReport, UpgradeEntry, UpgradeError,
    UpgradeInventory, request_label,
};
use uv_cache::Cache;
use uv_client::BaseClientBuilder;
use uv_configuration::ReportOutputFormat;
use uv_configuration::{Concurrency, PythonUpgrade, PythonUpgradeSource};
use uv_errors::{ErrorOptions, Hints, write_error_chain_with_options};
use uv_fs::Simplified;
use uv_platform::{Arch, Libc};
use uv_preview::{Preview, PreviewFeature};
use uv_python_discovery::ConfigDiscovery;
use uv_python_discovery::PythonVersionFile;
use uv_python_discovery::VersionFileDiscoveryOptions;
use uv_python_discovery::VersionFilePreference;
use uv_python_interpreter::Interpreter;
use uv_python_managed::downloads::{
    self, DownloadResult, ManagedPythonDownload, ManagedPythonDownloadList,
};
use uv_python_managed::{
    ManagedPythonInstallation, ManagedPythonInstallations, PythonExecutable,
    PythonMinorVersionLink, compare_build_versions, create_link_to_executable,
    python_executable_dir,
};
use uv_python_types::{
    ArchRequest, ImplementationName, PythonArchitecture, PythonDownloadRequest, PythonDownloads,
    PythonInstallationKey, PythonInstallationMinorVersionKey, PythonRequest, VersionRequest,
};
use uv_settings::PythonInstallMirrors;
use uv_shell::Shell;
use uv_trampoline_builder::{Launcher, LauncherKind};
use uv_warnings::warn_user;

use crate::{ChangeEvent, ChangeEventKind};
use uv_command_support::{ExitStatus, Printer, ReportWriter, UvError, conjunction, elapsed};
use uv_python_discovery::PythonDownloadReporter;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InstallRequest<'a> {
    /// The original request from the user
    request: PythonRequest,
    /// A download request corresponding to the `request` with platform information filled
    download_request: PythonDownloadRequest,
    /// A download that satisfies the request
    download: &'a ManagedPythonDownload,
}

/// A platform-specific selector can identify installed versions before the catalog is loaded.
struct PreparedRequest {
    request: PythonRequest,
    download_request: PythonDownloadRequest,
}

impl PreparedRequest {
    fn new(request: PythonRequest, arch: Option<PythonArchitecture>) -> Result<Self> {
        let download_request = PythonDownloadRequest::from_request(&request)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "`{}` is not a valid Python download request; see `uv help python` for supported formats and `uv python list --only-downloads` for available versions",
                    request_label(&request)
                )
            })?
            .with_default_arch(arch.map(PythonArchitecture::into_inner))
            .fill()?;

        Ok(Self {
            request,
            download_request,
        })
    }

    fn resolve(self, download_list: &ManagedPythonDownloadList) -> Result<InstallRequest<'_>> {
        let download = match download_list.find(&self.download_request) {
            Ok(download) => download,
            Err(downloads::Error::NoDownloadFound(request))
                if request.libc().is_some_and(Libc::is_musl)
                    && request.arch().is_some_and(|arch| {
                        arch.inner() == Arch::from(&uv_platform_tags::Arch::Armv7L)
                    }) =>
            {
                return Err(anyhow::anyhow!(
                    "uv does not yet provide musl Python distributions on armv7."
                ));
            }
            Err(err) => return Err(err.into()),
        };

        Ok(InstallRequest {
            request: self.request,
            download_request: self.download_request,
            download,
        })
    }
}

impl InstallRequest<'_> {
    fn matches_installation(&self, installation: &ManagedPythonInstallation) -> bool {
        self.download_request.satisfied_by_key(installation.key())
    }

    fn python_request(&self) -> &PythonRequest {
        &self.request
    }
}

impl std::fmt::Display for InstallRequest<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let request = self.request.to_canonical_string();
        let download = self.download_request.to_string();
        if request != download {
            write!(f, "{request} ({download})")
        } else {
            write!(f, "{request}")
        }
    }
}

#[derive(Debug, Default)]
struct Changelog {
    existing: FxHashSet<PythonInstallationKey>,
    installed: FxHashSet<PythonInstallationKey>,
    uninstalled: FxHashSet<PythonInstallationKey>,
    installed_executables: FxHashMap<PythonInstallationKey, FxHashSet<PathBuf>>,
    report: Option<UpgradeChanges>,
}

#[derive(Debug, Default)]
struct UpgradeChanges {
    executables: BTreeMap<PathBuf, ExecutableHistory>,
    /// Each selected installation finishes setup when its shared minor version link is handled.
    minor_links: FxHashMap<PythonInstallationMinorVersionKey, Result<(), UpgradeError>>,
}

/// The initial owner and any direct write to a candidate launcher path.
#[derive(Debug, Default)]
struct ExecutableHistory {
    before: Option<ManagedPythonInstallation>,
    written_by: Option<PythonInstallationKey>,
}

impl Changelog {
    fn record_executable_change(&mut self, path: &Path, owner: &ManagedPythonInstallation) {
        if let Some(report) = &mut self.report {
            report
                .executables
                .entry(path.to_path_buf())
                .or_default()
                .written_by = Some(owner.key().clone());
        }
    }

    fn events(&self) -> impl Iterator<Item = ChangeEvent> {
        let reinstalled = self
            .uninstalled
            .intersection(&self.installed)
            .cloned()
            .collect::<FxHashSet<_>>();
        let uninstalled = self.uninstalled.difference(&reinstalled).cloned();
        let installed = self.installed.difference(&reinstalled).cloned();

        uninstalled
            .map(|key| ChangeEvent {
                key: key.clone(),
                kind: ChangeEventKind::Removed,
            })
            .chain(installed.map(|key| ChangeEvent {
                key: key.clone(),
                kind: ChangeEventKind::Added,
            }))
            .chain(reinstalled.iter().map(|key| ChangeEvent {
                key: key.clone(),
                kind: ChangeEventKind::Reinstalled,
            }))
            .sorted_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.kind.cmp(&b.kind)))
    }
}

#[derive(Debug, Clone, Copy)]
enum InstallErrorKind {
    DownloadUnpack,
    Bin,
    #[cfg_attr(not(windows), allow(dead_code))]
    Registry,
}

#[derive(Debug, thiserror::Error)]
#[error("`{command}` only accepts minor versions, got: {request}")]
pub struct InvalidUpgradeRequestError {
    command: PythonUpgradeSource,
    request: String,
    from_version_file: bool,
}

impl uv_errors::Hinted for InvalidUpgradeRequestError {
    fn hints(&self) -> Hints<'_> {
        if self.from_version_file {
            let mut hints = Hints::explanation("The patch version is pinned in `.python-version`");
            hints.push("Update the pin to the desired Python version");
            hints
        } else {
            Hints::none()
        }
    }
}

/// Download and install Python versions.
#[expect(clippy::fn_params_excessive_bools)]
pub async fn install(
    project_dir: &Path,
    install_dir: Option<PathBuf>,
    targets: Vec<String>,
    reinstall: bool,
    upgrade: PythonUpgrade,
    output_format: ReportOutputFormat,
    bin: Option<bool>,
    registry: Option<bool>,
    force: bool,
    install_mirrors: PythonInstallMirrors,
    client_builder: BaseClientBuilder<'_>,
    default: bool,
    python_arch: Option<PythonArchitecture>,
    python_downloads: PythonDownloads,
    config_discovery: ConfigDiscovery,
    compile_bytecode: bool,
    concurrency: &Concurrency,
    cache: &Cache,
    preview: Preview,
    writer: ReportWriter<'_>,
) -> Result<ExitStatus> {
    let printer = writer.printer();
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let structured_output = matches!(
        output_format,
        ReportOutputFormat::Json | ReportOutputFormat::Jsonl
    );
    let mut report = structured_output.then(UpgradeInventory::default);
    let mut compiler_failed_key = None;
    let mut compiled = FxHashSet::default();
    let compiler = async {
        let mut total_files = 0;
        let mut total_elapsed = std::time::Duration::default();
        let mut total_skipped = 0;
        while let Some(installation) = receiver.recv().await {
            let result = compile_stdlib_bytecode(&installation, concurrency, cache)
                .await
                .with_context(|| {
                    format!(
                        "Failed to bytecode-compile Python standard library for: {}",
                        installation.key()
                    )
                });
            let result = match result {
                Ok(result) => result,
                Err(err) => {
                    compiler_failed_key = Some(installation.key().clone());
                    return Err(err);
                }
            };
            if structured_output {
                compiled.insert(installation.key().clone());
            }
            if let Some((files, elapsed)) = result {
                total_files += files;
                total_elapsed += elapsed;
            } else {
                total_skipped += 1;
            }
        }
        Ok::<_, anyhow::Error>((total_files, total_elapsed, total_skipped))
    };

    let installer = perform_install(
        project_dir,
        install_dir,
        targets,
        reinstall,
        upgrade,
        output_format,
        &mut report,
        bin,
        registry,
        force,
        install_mirrors,
        client_builder,
        cache,
        default,
        python_arch,
        python_downloads,
        config_discovery,
        compile_bytecode.then_some(sender),
        concurrency,
        preview,
        printer,
    );

    let (installer_result, compiler_result) = join!(installer, compiler);

    if let Some(mut report) = report {
        if installer_result.is_err() {
            report.errors.push(UpgradeError::Operation);
        }
        if compiler_result.is_err() {
            // The first compiler error stops the worker with installations still in its queue.
            for entry in &mut report.upgrades {
                if let Some(selected) = &mut entry.selected
                    && !compiled.contains(&selected.target.key)
                {
                    selected.completed = None;
                }
            }
            if let Some(key) = compiler_failed_key.as_ref() {
                report.fail_installation(key, UpgradeError::Bytecode);
            }
            report.errors.push(UpgradeError::Bytecode);
        }
        writer.write(&report.into_report())?;
    }

    let (total_files, total_elapsed, total_skipped) = compiler_result?;
    if total_files > 0 {
        let s = if total_files == 1 { "" } else { "s" };
        writeln!(
            printer.stderr(),
            "{}",
            format!(
                "Bytecode compiled {} {}{}",
                format!("{total_files} file{s}").bold(),
                format!("in {}", elapsed(total_elapsed)).dimmed(),
                if total_skipped > 0 {
                    format!(
                        " (skipped {total_skipped} incompatible version{})",
                        if total_skipped == 1 { "" } else { "s" }
                    )
                } else {
                    String::new()
                }
                .dimmed()
            )
            .dimmed()
        )?;
    } else if total_skipped > 0 {
        writeln!(
            printer.stderr(),
            "{}",
            format!("No compatible versions to bytecode compile (skipped {total_skipped})")
                .dimmed()
        )?;
    }

    installer_result
}

async fn perform_install(
    project_dir: &Path,
    install_dir: Option<PathBuf>,
    targets: Vec<String>,
    reinstall: bool,
    upgrade: PythonUpgrade,
    output_format: ReportOutputFormat,
    report: &mut Option<UpgradeInventory>,
    bin: Option<bool>,
    registry: Option<bool>,
    force: bool,
    install_mirrors: PythonInstallMirrors,
    client_builder: BaseClientBuilder<'_>,
    cache: &Cache,
    default: bool,
    python_arch: Option<PythonArchitecture>,
    python_downloads: PythonDownloads,
    config_discovery: ConfigDiscovery,
    bytecode_compilation_sender: Option<mpsc::UnboundedSender<ManagedPythonInstallation>>,
    concurrency: &Concurrency,
    preview: Preview,
    printer: Printer,
) -> Result<ExitStatus> {
    let start = std::time::Instant::now();

    if matches!(output_format, ReportOutputFormat::Json)
        && !preview.is_enabled(PreviewFeature::JsonOutput)
    {
        warn_user!(
            "The `--output-format json` option is experimental and the schema may change without warning. Pass `--preview-features {}` to disable this warning.",
            PreviewFeature::JsonOutput
        );
    }

    // TODO(zanieb): We should consider marking the Python installation as the default when
    // `--default` is used. It's not clear how this overlaps with a global Python pin, but I'd be
    // surprised if `uv python find` returned the "newest" Python version rather than the one I just
    // installed with the `--default` flag.
    if default && !preview.is_enabled(PreviewFeature::PythonInstallDefault) {
        warn_user!(
            "The `--default` option is experimental and may change without warning. Pass `--preview-features {}` to disable this warning",
            PreviewFeature::PythonInstallDefault
        );
    }

    let mut targets = targets
        .iter()
        .map(|target| PythonRequest::parse(target))
        .collect::<Vec<_>>();
    if let Some(report) = report {
        report.start_requests(&targets);
    }

    if default && targets.len() > 1 {
        anyhow::bail!("The `--default` flag cannot be used with multiple targets");
    }

    // Read the existing installations, lock the directory for the duration
    let installations = ManagedPythonInstallations::from_settings(install_dir.clone())?.init()?;
    let installations_dir = installations.root();
    let scratch_dir = installations.scratch();
    let _lock = installations.lock().await?;
    let existing_installations: Vec<_> = installations
        .find_all()?
        .inspect(|installation| trace!("Found existing installation {}", installation.key()))
        .collect();

    let is_unspecified_upgrade = targets.is_empty()
        && matches!(
            upgrade,
            PythonUpgrade::Enabled(PythonUpgradeSource::Upgrade)
        );
    if is_unspecified_upgrade {
        // Derive a minor version request from each installation. Stable and pre-release
        // installations can share a selector while using different download policies.
        let mut minor_version_requests = IndexMap::<PythonDownloadRequest, Vec<_>>::new();
        for installation in &existing_installations {
            let mut request = PythonDownloadRequest::from(installation);
            // We should always have a version in the request from an existing installation
            let version = request.take_version().unwrap();
            // Drop the patch and prerelease parts from the request
            request = request.with_version(version.only_minor());
            let from = minor_version_requests.entry(request).or_default();
            if report.is_some() {
                from.push(installation.into());
            }
        }
        for (request, from) in minor_version_requests {
            let request = PythonRequest::Key(request);
            if let Some(report) = report {
                report.upgrades.push(UpgradeEntry::pending(&request, from));
            }
            targets.push(request);
        }
    }

    let prepare_requests = |targets: Vec<PythonRequest>, report: Option<&mut UpgradeInventory>| {
        // Report selector errors in input order after loading the catalog.
        let requests = targets
            .into_iter()
            .map(|request| PreparedRequest::new(request, python_arch))
            .collect::<Vec<_>>();
        if let Some(report) = report
            && !is_unspecified_upgrade
        {
            for (entry, request) in report.upgrades.iter_mut().zip(&requests) {
                if let Ok(request) = request {
                    entry.from =
                        previous_installations(&request.download_request, &existing_installations);
                }
            }
        }
        requests
    };
    let mut requests = prepare_requests(targets, report.as_mut());

    let retry_policy = client_builder.retry_policy();
    let download_list = ManagedPythonDownloadList::new(
        &client_builder,
        cache,
        install_mirrors.python_downloads_json_url.as_deref(),
    )
    .await?;
    // Python downloads are performing their own retries to catch stream errors, disable the
    // default retries to avoid the middleware from performing uncontrolled retries.
    let client = client_builder.retries(0).build()?;
    let mut is_default_install = false;
    // TODO(zanieb): We use this variable to special-case .python-version files, but it'd be nice to
    // have generalized request source tracking instead
    let mut is_from_python_version_file = false;
    if requests.is_empty() && !is_unspecified_upgrade {
        let targets = PythonVersionFile::discover(
            project_dir,
            &VersionFileDiscoveryOptions::default()
                .with_config_discovery(config_discovery)
                .with_preference(VersionFilePreference::Versions),
        )
        .await?
        .inspect(|file| {
            debug!(
                "Found Python version file at: {}",
                file.path().user_display()
            );
        })
        .map(PythonVersionFile::into_versions)
        .inspect(|_| is_from_python_version_file = true)
        .unwrap_or_else(|| {
            // If no version file is found and no requests were made
            // TODO(zanieb): We should consider differentiating between a global Python version
            // file here, allowing a request from there to enable `is_default_install`.
            is_default_install = true;
            vec![if reinstall {
                // On bare `--reinstall`, reinstall all Python versions
                PythonRequest::Any
            } else {
                PythonRequest::Default
            }]
        });
        if let Some(report) = report {
            report.start_requests(&targets);
        }
        requests = prepare_requests(targets, report.as_mut());
    }

    let requests = requests
        .into_iter()
        .enumerate()
        .map(|(index, request)| {
            request
                .and_then(|request| request.resolve(&download_list))
                .inspect(|request| {
                    if let Some(report) = report
                        && !(reinstall && matches!(request.request, PythonRequest::Any))
                    {
                        report.upgrades[index]
                            .select(request.download.key(), request.download.build());
                    }
                })
                .map_err(|error| {
                    if let Some(report) = report {
                        report.fail_request(index, UpgradeError::Resolve);
                    }
                    UvError::argument(error)
                })
        })
        .collect::<Result<Vec<_>, _>>()?;

    if requests.is_empty() {
        match upgrade {
            PythonUpgrade::Enabled(PythonUpgradeSource::Upgrade) => {
                writeln!(
                    printer.stderr(),
                    "There are no installed versions to upgrade"
                )?;
            }
            PythonUpgrade::Enabled(PythonUpgradeSource::Install) => {
                writeln!(
                    printer.stderr(),
                    "No Python versions specified for upgrade; did you mean `uv python upgrade`?"
                )?;
            }
            PythonUpgrade::Disabled => {}
        }
        return Ok(ExitStatus::Success);
    }

    let requested_minor_versions = requests
        .iter()
        .filter_map(|request| {
            if let PythonRequest::Version(VersionRequest::MajorMinor(major, minor, ..)) =
                request.python_request()
            {
                Some((*major, *minor))
            } else {
                None
            }
        })
        .collect::<IndexSet<_>>();

    if let PythonUpgrade::Enabled(source) = upgrade {
        if let Some((index, request)) = requests.iter().enumerate().find(|(_, request)| {
            request.request.includes_patch() || request.request.includes_prerelease()
        }) {
            if let Some(report) = report {
                report.fail_request(index, UpgradeError::InvalidRequest);
            }
            return Err(UvError::user(InvalidUpgradeRequestError {
                command: source,
                request: request.request.to_canonical_string().into_owned(),
                from_version_file: is_from_python_version_file,
            })
            .into());
        }
    }

    // Find requests that are already satisfied
    let mut changelog = Changelog {
        report: report.as_ref().map(|_| UpgradeChanges::default()),
        ..Changelog::default()
    };
    let mut unresolved_reinstalls = Vec::new();
    let (satisfied, unsatisfied): (Vec<_>, Vec<_>) = if reinstall {
        // In the reinstall case, we want to iterate over all matching installations instead of
        // stopping at the first match.

        // Keep each resolved operation paired with its originating request for reporting.
        let mut unsatisfied: Vec<(usize, Cow<InstallRequest>)> =
            Vec::with_capacity(existing_installations.len() + requests.len());

        for (request_index, request) in requests.iter().enumerate() {
            let mut matching_installations = existing_installations
                .iter()
                .filter(|installation| request.matches_installation(installation))
                .peekable();

            if matching_installations.peek().is_none() {
                debug!("No installation found for request `{}`", request);
                unsatisfied.push((request_index, Cow::Borrowed(request)));
            }

            for installation in matching_installations {
                changelog.existing.insert(installation.key().clone());

                if matches!(upgrade, PythonUpgrade::Enabled(_))
                    && !matches!(&request.request, &PythonRequest::Any)
                {
                    // An upgrade must reinstall the latest patch, not every matching patch.
                    debug!("Will reinstall the latest patch for `{}`", request);
                    unsatisfied.push((request_index, Cow::Borrowed(request)));
                    break;
                }

                // Construct an install request matching the existing installation.
                match PreparedRequest::new(PythonRequest::Key(installation.into()), python_arch)
                    .and_then(|request| request.resolve(&download_list))
                {
                    Ok(request) => {
                        debug!("Will reinstall `{}`", installation.key());
                        unsatisfied.push((request_index, Cow::Owned(request)));
                    }
                    Err(err) => {
                        // The catalog may have dropped an installed key. Include the failed
                        // expansion alongside any other installations selected for this request.
                        if report.is_some() {
                            let mut entry = UpgradeEntry::pending(
                                request.python_request(),
                                vec![installation.into()],
                            );
                            entry.select(installation.key(), None);
                            entry.errors.push(UpgradeError::Resolve);
                            unresolved_reinstalls.push(entry);
                        }
                        warn_user!(
                            "Failed to create reinstall request for existing installation `{}`: {err}",
                            installation.key().green()
                        );
                    }
                }
            }
        }
        (vec![], unsatisfied)
    } else {
        // If we can find one existing installation that matches the request, it is satisfied
        let mut satisfied = Vec::new();
        let mut unsatisfied = Vec::new();

        for (request_index, request) in requests.iter().enumerate() {
            if matches!(upgrade, PythonUpgrade::Enabled(_)) {
                // If this is an upgrade, the requested version is a minor version but the
                // requested download is the highest patch for that minor version. We need to
                // install it unless an exact match is found (including build version).
                if let Some(installation) = existing_installations
                    .iter()
                    .find(|inst| request.download.key() == inst.key())
                {
                    if matches_build(request.download.build(), installation.build()) {
                        debug!("Found `{}` for request `{}`", installation.key(), request);
                        satisfied.push(installation);
                    } else {
                        // Key matches but build version differs - track as existing for reinstall
                        debug!(
                            "Build version mismatch for `{}`, will upgrade",
                            installation.key()
                        );
                        changelog.existing.insert(installation.key().clone());
                        unsatisfied.push((request_index, Cow::Borrowed(request)));
                    }
                } else {
                    debug!("No installation found for request `{}`", request);
                    unsatisfied.push((request_index, Cow::Borrowed(request)));
                }
            } else if let Some(installation) = existing_installations
                .iter()
                .find(|inst| request.matches_installation(inst))
            {
                debug!("Found `{}` for request `{}`", installation.key(), request);
                satisfied.push(installation);
            } else {
                debug!("No installation found for request `{}`", request);
                unsatisfied.push((request_index, Cow::Borrowed(request)));
            }
        }

        (satisfied, unsatisfied)
    };

    if let Some(report) = report {
        if is_unspecified_upgrade {
            // A bare upgrade can select the same download via both stable and pre-release
            // policies. Report one operation with all of its originating installations.
            let mut selected: IndexMap<_, UpgradeEntry> = IndexMap::new();
            for (request, entry) in requests.iter().zip(std::mem::take(&mut report.upgrades)) {
                let key = request.download.key();
                if let Some(first) = selected.get_mut(key) {
                    first.from.extend(entry.from);
                } else {
                    selected.insert(key, entry);
                }
            }
            report.upgrades = selected.into_values().collect();
        } else if reinstall {
            report.upgrades = expand_reinstall_requests(
                &requests,
                std::mem::take(&mut report.upgrades),
                &unsatisfied,
                &existing_installations,
            );
        }
        report.upgrades.extend(unresolved_reinstalls);
        for installation in &satisfied {
            report.record_installation(installation);
        }
    }

    // For all satisfied installs, bytecode compile them now before any future
    // early return.
    if let Some(ref sender) = bytecode_compilation_sender {
        satisfied
            .iter()
            .copied()
            .cloned()
            .try_for_each(|installation| {
                sender
                    .send(installation)
                    .map_err(|err| anyhow::anyhow!(err))
            })?;
    }

    // Check if Python downloads are banned
    if matches!(python_downloads, PythonDownloads::Never) && !unsatisfied.is_empty() {
        let message = "Python downloads are not allowed (`python-downloads = \"never\"`). Change to `python-downloads = \"manual\"` to allow explicit installs.";
        printer.write_error_message(message)?;
        if let Some(report) = report.as_mut() {
            for (_, request) in &unsatisfied {
                report.fail_installation(request.download.key(), UpgradeError::DownloadsDisabled);
            }
        }
        return Ok(ExitStatus::Failure);
    }

    // TODO(zanieb): We want more feedback on the `is_default_install` behavior before stabilizing
    // it. In particular, it may be confusing because it does not apply when versions are loaded
    // from a `.python-version` file.
    let should_create_default_links =
        default || (is_default_install && preview.is_enabled(PreviewFeature::PythonInstallDefault));

    // Capture existing executable targets under the install lock. A download can
    // repair a dangling link or replace its target with a different build.
    // Surface bin directory errors when setting up the executables.
    let bin_dir = (bin != Some(false)).then(python_executable_dir);
    if let (Some(report), Some(changes), Some(Ok(bin))) =
        (report.as_ref(), &mut changelog.report, &bin_dir)
    {
        let owner = executable_owners(existing_installations.iter());
        changes.executables = report
            .upgrades
            .iter()
            .filter_map(UpgradeEntry::selected_key)
            // Finalization also handles minor-version links for other installed versions.
            .chain(
                existing_installations
                    .iter()
                    .map(ManagedPythonInstallation::key),
            )
            // Existing default aliases can follow the shared minor-version link.
            .flat_map(|key| executable_paths(key, bin, true))
            .unique()
            .map(|path| {
                let before = owner(&path).cloned();
                (
                    path,
                    ExecutableHistory {
                        before,
                        written_by: None,
                    },
                )
            })
            .collect();
    }

    // Find downloads for the requests
    let downloads = unsatisfied
        .iter()
        .map(|(_, request)| request)
        .inspect(|request| {
            debug!(
                "Found download `{}` for request `{}`",
                request.download, request,
            );
        })
        .map(|request| request.download)
        // Ensure we only download each version once
        .unique_by(|download| download.key())
        .collect::<Vec<_>>();

    // Download and unpack the Python versions concurrently
    let reporter = PythonDownloadReporter::new(printer, Some(downloads.len() as u64));
    let replacements = changelog.existing.clone();

    let mut tasks = futures::stream::iter(&downloads)
        .map(async |download| {
            (
                *download,
                download
                    .fetch_with_retry(
                        &client,
                        &retry_policy,
                        installations_dir,
                        &scratch_dir,
                        reinstall || replacements.contains(download.key()),
                        install_mirrors.mirrors(),
                        Some(&reporter),
                    )
                    .await,
            )
        })
        .buffer_unordered(concurrency.downloads);

    let mut errors = vec![];
    let mut downloaded = Vec::with_capacity(downloads.len());
    let mut requests_by_new_installation = BTreeMap::new();
    while let Some((download, result)) = tasks.next().await {
        match result {
            Ok(download_result) => {
                let path = match download_result {
                    // We should only encounter already-available during concurrent installs
                    DownloadResult::AlreadyAvailable(path) => path,
                    DownloadResult::Fetched(path) => path,
                };

                let installation =
                    ManagedPythonInstallation::new(path, download).inspect_err(|_| {
                        if let Some(report) = report.as_mut() {
                            report.fail_installation(download.key(), UpgradeError::Finalize);
                        }
                    })?;
                record_downloaded_installation(
                    report,
                    bytecode_compilation_sender.as_ref(),
                    &installation,
                )?;
                changelog.installed.insert(installation.key().clone());
                for request in &requests {
                    // Take note of which installations satisfied which requests
                    if request.matches_installation(&installation) {
                        requests_by_new_installation
                            .entry(installation.key().clone())
                            .or_insert(Vec::new())
                            .push(request);
                    }
                }
                if changelog.existing.contains(installation.key()) {
                    changelog.uninstalled.insert(installation.key().clone());
                }
                downloaded.push(installation.clone());
            }
            Err(err) => {
                if let Some(report) = report.as_mut() {
                    report.fail_installation(download.key(), UpgradeError::Download);
                }
                errors.push((
                    InstallErrorKind::DownloadUnpack,
                    download.key().clone(),
                    anyhow::Error::new(err),
                ));
            }
        }
    }

    let installations: Vec<_> = downloaded.iter().chain(satisfied.iter().copied()).collect();
    let bin_dir = bin_dir.transpose()?;

    // Ensure that the installations are _complete_ for both downloaded installations and existing
    // installations that match the request
    for installation in &installations {
        let finalize = async {
            installation.ensure_externally_managed().await?;
            installation.ensure_sysconfig_patched().await?;
            installation.ensure_canonical_executables().await?;
            installation.ensure_build_file().await?;
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = finalize {
            if let Some(report) = report.as_mut() {
                finish_upgrade_report(
                    report,
                    &existing_installations,
                    &installations,
                    &downloaded,
                    &changelog,
                    &errors,
                );
                report.fail_installation(installation.key(), UpgradeError::Finalize);
            }
            return Err(error);
        }
        if let Err(e) = installation.ensure_dylib_patched() {
            e.warn_user(installation);
        }

        let upgradeable = (default || is_default_install)
            || requested_minor_versions
                .contains(&(installation.key().major(), installation.key().minor()));

        if let Some(bin_dir) = bin_dir.as_ref() {
            create_bin_links(
                installation,
                bin_dir,
                reinstall,
                force,
                default,
                upgradeable,
                matches!(
                    upgrade,
                    PythonUpgrade::Enabled(PythonUpgradeSource::Upgrade)
                ),
                should_create_default_links,
                &existing_installations,
                &installations,
                &mut changelog,
                &mut errors,
            );
        }

        if !matches!(registry, Some(false)) {
            #[cfg(windows)]
            {
                match uv_python_managed::windows_registry::create_registry_entry(installation) {
                    Ok(()) => {}
                    Err(err) => {
                        errors.push((
                            InstallErrorKind::Registry,
                            installation.key().clone(),
                            err.into(),
                        ));
                    }
                }
            }
        }
    }

    let minor_versions = ManagedPythonInstallation::highest_by_minor_version_key(
        installations
            .iter()
            .copied()
            .chain(existing_installations.iter()),
    );

    let mut link_error = None;
    for (minor_key, installation) in minor_versions {
        let result = installation.ensure_minor_version_link().await;
        if let Some(changes) = &mut changelog.report {
            changes.minor_links.insert(
                minor_key,
                result
                    .as_ref()
                    .copied()
                    .map_err(|_| UpgradeError::MinorVersionLink),
            );
        }
        if let Err(error) = result {
            link_error = Some(error);
            break;
        }
    }
    if let Some(report) = report.as_mut() {
        finish_upgrade_report(
            report,
            &existing_installations,
            &installations,
            &downloaded,
            &changelog,
            &errors,
        );
    }

    if let Some(error) = link_error {
        return Err(error.into());
    }

    if changelog.installed.is_empty() && errors.is_empty() {
        if is_default_install {
            if matches!(
                upgrade,
                PythonUpgrade::Enabled(PythonUpgradeSource::Install)
            ) {
                writeln!(
                    printer.stderr(),
                    "The default Python installation is already on the latest supported patch release. Use `uv python install <request>` to install another version.",
                )?;
            } else {
                writeln!(
                    printer.stderr(),
                    "Python is already installed. Use `uv python install <request>` to install another version.",
                )?;
            }
        } else if matches!(
            upgrade,
            PythonUpgrade::Enabled(PythonUpgradeSource::Upgrade)
        ) && requests.is_empty()
        {
            writeln!(
                printer.stderr(),
                "There are no installed versions to upgrade"
            )?;
        } else if let [request] = requests.as_slice() {
            // Convert to the inner request
            let request = &request.request;
            if is_unspecified_upgrade {
                writeln!(
                    printer.stderr(),
                    "All versions already on latest supported patch release"
                )?;
            } else if matches!(upgrade, PythonUpgrade::Enabled(_)) {
                writeln!(
                    printer.stderr(),
                    "{request} is already on the latest supported patch release"
                )?;
            } else {
                writeln!(printer.stderr(), "{request} is already installed")?;
            }
        } else {
            if matches!(upgrade, PythonUpgrade::Enabled(_)) {
                if is_unspecified_upgrade {
                    writeln!(
                        printer.stderr(),
                        "All versions already on latest supported patch release"
                    )?;
                } else {
                    writeln!(
                        printer.stderr(),
                        "All requested versions already on latest supported patch release"
                    )?;
                }
            } else {
                writeln!(printer.stderr(), "All requested versions already installed")?;
            }
        }
        return Ok(ExitStatus::Success);
    }

    if !changelog.installed.is_empty() {
        for install_key in &changelog.installed {
            // Make a note if the selected python is non-native for the architecture, if none of the
            // matching user requests were explicit.
            //
            // Emscripten is exempted as it is always "emulated".
            let native_arch = Arch::from_env();
            if install_key.arch().family() != native_arch.family()
                && !install_key.os().is_emscripten()
            {
                let not_explicit =
                    requests_by_new_installation
                        .get(install_key)
                        .and_then(|requests| {
                            let all_non_explicit = requests.iter().all(|request| {
                                if let PythonRequest::Key(key) = &request.request {
                                    !matches!(key.arch(), Some(ArchRequest::Explicit(_)))
                                } else {
                                    true
                                }
                            });
                            if all_non_explicit {
                                requests.iter().next()
                            } else {
                                None
                            }
                        });
                if let Some(not_explicit) = not_explicit {
                    let native_request =
                        not_explicit.download_request.clone().with_arch(native_arch);
                    writeln!(
                        printer.stderr(),
                        "{} uv selected a Python distribution with an emulated architecture ({}) for your platform ({}); to require the native architecture, use: {}",
                        "note:".bold(),
                        install_key.arch(),
                        native_arch,
                        native_request
                    )?;
                }
            }
        }
        if changelog.installed.len() == 1 {
            let installed = changelog.installed.iter().next().unwrap();
            // Ex) "Installed Python 3.9.7 in 1.68s"
            writeln!(
                printer.stderr(),
                "{}",
                format!(
                    "Installed {} {}",
                    format!("Python {}", installed.version()).bold(),
                    format!("in {}", elapsed(start.elapsed())).dimmed()
                )
                .dimmed()
            )?;
        } else {
            // Ex) "Installed 2 versions in 1.68s"
            writeln!(
                printer.stderr(),
                "{}",
                format!(
                    "Installed {} {}",
                    format!("{} versions", changelog.installed.len()).bold(),
                    format!("in {}", elapsed(start.elapsed())).dimmed()
                )
                .dimmed()
            )?;
        }

        for event in changelog.events() {
            let executables = format_executables(&event, &changelog.installed_executables);
            match event.kind {
                ChangeEventKind::Added => {
                    writeln!(
                        printer.stderr(),
                        " {} {}{executables}",
                        "+".green(),
                        event.key.bold()
                    )?;
                }
                ChangeEventKind::Removed => {
                    writeln!(
                        printer.stderr(),
                        " {} {}{executables}",
                        "-".red(),
                        event.key.bold()
                    )?;
                }
                ChangeEventKind::Reinstalled => {
                    writeln!(
                        printer.stderr(),
                        " {} {}{executables}",
                        "~".yellow(),
                        event.key.bold(),
                    )?;
                }
            }
        }

        if let Some(bin_dir) = bin_dir.as_ref() {
            warn_if_not_on_path(bin_dir);
        }
    }

    if !errors.is_empty() {
        // If there are only side-effect install errors and the user didn't opt-in, we're only going
        // to warn
        let fatal = !errors.iter().all(|(kind, _, _)| match kind {
            InstallErrorKind::Bin => bin.is_none(),
            InstallErrorKind::Registry => registry.is_none(),
            InstallErrorKind::DownloadUnpack => false,
        });

        for (kind, key, err) in errors
            .into_iter()
            .sorted_unstable_by(|(_, key_a, _), (_, key_b, _)| key_a.cmp(key_b))
        {
            match kind {
                InstallErrorKind::DownloadUnpack => {
                    write_error_chain_with_options(
                        err.context(format!("Failed to install {key}")).as_ref(),
                        &Hints::none(),
                        ErrorOptions::default()
                            .with_format(printer.error_format())
                            .with_stream(printer.stderr()),
                    )?;
                }
                InstallErrorKind::Bin => {
                    let (level, color) = match bin {
                        None => ("warning", AnsiColors::Yellow),
                        Some(false) => continue,
                        Some(true) => ("error", AnsiColors::Red),
                    };

                    write_error_chain_with_options(
                        err.context(format!("Failed to install executable for {key}"))
                            .as_ref(),
                        &Hints::none(),
                        ErrorOptions::default()
                            .with_format(printer.error_format())
                            .with_level(level)
                            .with_color(color)
                            .with_stream(printer.stderr()),
                    )?;
                }
                InstallErrorKind::Registry => {
                    let (level, color) = match registry {
                        None => ("warning", AnsiColors::Yellow),
                        Some(false) => continue,
                        Some(true) => ("error", AnsiColors::Red),
                    };

                    trace!("Error trace: {err:?}");
                    write_error_chain_with_options(
                        err.context(format!("Failed to create registry entry for {key}"))
                            .as_ref(),
                        &Hints::none(),
                        ErrorOptions::default()
                            .with_format(printer.error_format())
                            .with_level(level)
                            .with_color(color)
                            .with_stream(printer.stderr()),
                    )?;
                }
            }
        }

        if fatal {
            return Ok(ExitStatus::Failure);
        }
    }

    Ok(ExitStatus::Success)
}

fn record_downloaded_installation(
    report: &mut Option<UpgradeInventory>,
    bytecode_sender: Option<&mpsc::UnboundedSender<ManagedPythonInstallation>>,
    installation: &ManagedPythonInstallation,
) -> Result<()> {
    if let Some(report) = report.as_mut() {
        report.record_installation(installation);
    }
    if let Some(sender) = bytecode_sender {
        sender
            .send(installation.clone())
            .map_err(|err| anyhow::anyhow!(err))?;
    }
    Ok(())
}

fn previous_installations(
    request: &PythonDownloadRequest,
    before: &[ManagedPythonInstallation],
) -> Vec<InstallationReport> {
    // A minor version request can reinstall a pre-release or upgrade it to a stable release.
    let previous = request.clone().with_prereleases(true);
    before
        .iter()
        .filter(|installation| previous.satisfied_by_key(installation.key()))
        .map(InstallationReport::from)
        .collect()
}

/// Expand `--reinstall any` into the exact-key operations selected by the installer.
fn expand_reinstall_requests(
    requests: &[InstallRequest<'_>],
    pending: Vec<UpgradeEntry>,
    unsatisfied: &[(usize, Cow<'_, InstallRequest<'_>>)],
    before: &[ManagedPythonInstallation],
) -> Vec<UpgradeEntry> {
    let mut entries = Vec::new();
    for (index, (request, entry)) in requests.iter().zip(pending).enumerate() {
        if !matches!(request.request, PythonRequest::Any) {
            entries.push(entry);
            continue;
        }
        for resolved in unsatisfied
            .iter()
            .filter(|(origin, _)| *origin == index)
            .map(|(_, resolved)| resolved)
            .unique_by(|resolved| resolved.download.key())
        {
            let mut entry = UpgradeEntry::pending(
                &request.request,
                previous_installations(&resolved.download_request, before),
            );
            entry.select(resolved.download.key(), resolved.download.build());
            entries.push(entry);
        }
    }
    entries
}

/// Capture finalized installations and executable changes while holding the install lock.
fn finish_upgrade_report(
    report: &mut UpgradeInventory,
    before: &[ManagedPythonInstallation],
    available: &[&ManagedPythonInstallation],
    downloaded: &[ManagedPythonInstallation],
    changelog: &Changelog,
    errors: &[(InstallErrorKind, PythonInstallationKey, Error)],
) {
    let selected = report
        .upgrades
        .iter()
        .filter_map(UpgradeEntry::selected_key)
        .collect::<FxHashSet<_>>();

    // Finalization points each minor-version link at the highest installed patch, which can be
    // newer than every selected patch (e.g., an installed prerelease after a stable request).
    // Attribute an indirect repair in that family to its highest selected patch.
    let selected_for_minor = |installation: &ManagedPythonInstallation| {
        selected
            .iter()
            .copied()
            .filter(|key| {
                PythonInstallationMinorVersionKey::ref_cast(key) == installation.minor_version_key()
            })
            .max()
    };
    let mut executable_changes = FxHashMap::default();
    if let Some(changes) = &changelog.report {
        let owner = executable_owners(before.iter().chain(available.iter().copied()));
        for (path, history) in &changes.executables {
            let target = owner(path);
            let previous_key = history.before.as_ref().map(ManagedPythonInstallation::key);
            let target_key = target.map(ManagedPythonInstallation::key);
            if history.written_by.is_none() && previous_key == target_key {
                continue;
            }
            let request = target_key
                .filter(|key| selected.contains(key))
                .or_else(|| {
                    history
                        .written_by
                        .as_ref()
                        .filter(|key| selected.contains(key))
                })
                .or_else(|| target.and_then(selected_for_minor))
                .or_else(|| history.before.as_ref().and_then(selected_for_minor));
            let change = ExecutableChange {
                path: path.as_path().into(),
                from: history.before.as_ref().map(InstallationReport::from),
                to: target.map(InstallationReport::from),
            };
            if let Some(key) = request {
                executable_changes
                    .entry(key.clone())
                    .or_insert_with(Vec::new)
                    .push(change);
            } else {
                report.additional_executables.push(change);
            }
        }
    }
    for (kind, key, _) in errors {
        match kind {
            InstallErrorKind::DownloadUnpack => {} // Recorded as each download returned.
            InstallErrorKind::Bin => report.fail_installation(key, UpgradeError::Executable),
            InstallErrorKind::Registry => report.fail_installation(key, UpgradeError::Registry),
        }
    }
    for entry in &mut report.upgrades {
        let Some(selected) = &mut entry.selected else {
            continue;
        };
        let key = &selected.target.key;
        entry.executables = executable_changes.get(key).cloned().unwrap_or_default();
        let Some(installation) = available
            .iter()
            .find(|installation| installation.key() == key)
        else {
            continue;
        };
        let link = changelog
            .report
            .as_ref()
            .and_then(|changes| changes.minor_links.get(installation.minor_version_key()));
        match link {
            Some(Ok(())) => {
                selected.completed = Some(
                    if downloaded
                        .iter()
                        .any(|installation| installation.key() == key)
                    {
                        InstallationAction::Downloaded
                    } else {
                        InstallationAction::Reused
                    },
                );
            }
            Some(Err(error)) => entry.errors.push(*error),
            None => {}
        }
    }
}

fn executable_paths(
    key: &PythonInstallationKey,
    bin: &Path,
    include_default_aliases: bool,
) -> impl Iterator<Item = PathBuf> {
    std::iter::once(bin.join(key.executable_name_minor()))
        .chain(include_default_aliases.then(|| bin.join(key.executable_name_major())))
        .chain(include_default_aliases.then(|| bin.join(key.executable_name())))
}

/// Link the binaries of a managed Python installation to the bin directory.
///
/// This function is fallible, but errors are pushed to `errors` instead of being thrown.
#[expect(clippy::fn_params_excessive_bools)]
fn create_bin_links(
    installation: &ManagedPythonInstallation,
    bin: &Path,
    reinstall: bool,
    force: bool,
    default: bool,
    upgradeable: bool,
    upgrade: bool,
    should_create_default_links: bool,
    existing_installations: &[ManagedPythonInstallation],
    installations: &[&ManagedPythonInstallation],
    changelog: &mut Changelog,
    errors: &mut Vec<(InstallErrorKind, PythonInstallationKey, Error)>,
) {
    let mut existing_unmanaged = Vec::new();

    for target in executable_paths(installation.key(), bin, should_create_default_links) {
        if upgrade && !target.try_exists().unwrap_or_default() {
            continue;
        }
        let executable = if upgradeable {
            if let Some(minor_version_link) =
                PythonMinorVersionLink::from_installation(installation)
            {
                minor_version_link.symlink_executable.clone()
            } else {
                installation.executable(false)
            }
        } else {
            installation.executable(false)
        };

        match create_link_to_executable(&target, PythonExecutable::console(&executable)) {
            Ok(()) => {
                changelog.record_executable_change(&target, installation);

                debug!(
                    "Installed executable at `{}` for {}",
                    target.simplified_display(),
                    installation.key(),
                );
                changelog.installed.insert(installation.key().clone());
                changelog
                    .installed_executables
                    .entry(installation.key().clone())
                    .or_default()
                    .insert(target.clone());
            }
            Err(uv_python_managed::Error::LinkExecutable(err))
                if err.kind() == ErrorKind::AlreadyExists =>
            {
                debug!(
                    "Inspecting existing executable at `{}`",
                    target.simplified_display()
                );

                //  Figure out what installation it references, if any
                let existing = find_matching_bin_link(
                    installations
                        .iter()
                        .copied()
                        .chain(existing_installations.iter()),
                    &target,
                );

                match existing {
                    None => {
                        // Determine if the link is valid, i.e., if it points to an existing
                        // Python we don't manage. On Windows, we just assume it is valid because
                        // symlinks are not common for Python interpreters.
                        let valid_link = cfg!(windows)
                            || target
                                .read_link()
                                // Resolve relative targets from the executable's directory.
                                .and_then(|_| target.try_exists())
                                .inspect_err(|err| {
                                    debug!("Failed to inspect executable with error: {err}");
                                })
                                // If we can't verify the link, assume it is valid.
                                .unwrap_or(true);

                        // There's an existing executable we don't manage, require `--force`
                        if valid_link {
                            if !force {
                                if upgrade {
                                    warn_user!(
                                        "Executable already exists at `{}` but is not managed by uv; use `uv python install {}.{}{} --force` to replace it",
                                        target.simplified_display(),
                                        installation.key().major(),
                                        installation.key().minor(),
                                        installation.key().variant().display_suffix()
                                    );
                                } else {
                                    // Defer reporting to allow grouping.
                                    existing_unmanaged.push(target.clone());
                                }
                                continue;
                            }
                            debug!(
                                "Replacing existing executable at `{}` due to `--force`",
                                target.simplified_display()
                            );
                        } else {
                            debug!(
                                "Replacing broken symlink at `{}`",
                                target.simplified_display()
                            );
                        }
                    }
                    Some(existing) if existing == installation => {
                        // The existing link points to the same installation, so we're done unless
                        // they requested we reinstall
                        if !(reinstall || force) {
                            debug!(
                                "Executable at `{}` is already for `{}`",
                                target.simplified_display(),
                                installation.key(),
                            );
                            continue;
                        }
                        debug!(
                            "Replacing existing executable for `{}` at `{}`",
                            installation.key(),
                            target.simplified_display(),
                        );
                    }
                    Some(existing) => {
                        // The existing link points to a different installation, check if it
                        // is reasonable to replace
                        if force {
                            debug!(
                                "Replacing existing executable for `{}` at `{}` with executable for `{}` due to `--force` flag",
                                existing.key(),
                                target.simplified_display(),
                                installation.key(),
                            );
                        } else {
                            if installation.is_upgrade_of(existing) {
                                debug!(
                                    "Replacing existing executable for `{}` at `{}` with executable for `{}` since it is an upgrade",
                                    existing.key(),
                                    target.simplified_display(),
                                    installation.key(),
                                );
                            } else if default {
                                debug!(
                                    "Replacing existing executable for `{}` at `{}` with executable for `{}` since `--default` was requested`",
                                    existing.key(),
                                    target.simplified_display(),
                                    installation.key(),
                                );
                            } else {
                                debug!(
                                    "Executable already exists for `{}` at `{}`. Use `--force` to replace it",
                                    existing.key(),
                                    target.simplified_display()
                                );
                                continue;
                            }
                        }
                    }
                }

                // Replace the existing link
                if let Err(err) = fs_err::remove_file(&target) {
                    errors.push((
                        InstallErrorKind::Bin,
                        installation.key().clone(),
                        anyhow::anyhow!(
                            "Executable already exists at `{}` but could not be removed: {err}",
                            target.simplified_display()
                        ),
                    ));
                    continue;
                }

                // The removal is a completed change even if creating the new link fails.
                changelog.record_executable_change(&target, installation);

                if let Some(existing) = existing {
                    // Ensure we do not report installation of this executable for an existing
                    // key if we undo it
                    changelog
                        .installed_executables
                        .entry(existing.key().clone())
                        .or_default()
                        .remove(&target);
                }

                if let Err(err) =
                    create_link_to_executable(&target, PythonExecutable::console(&executable))
                {
                    errors.push((
                        InstallErrorKind::Bin,
                        installation.key().clone(),
                        Error::new(err).context(format!(
                            "Failed to create link at `{}`",
                            target.simplified_display()
                        )),
                    ));
                    continue;
                }

                debug!(
                    "Updated executable at `{}` to {}",
                    target.simplified_display(),
                    installation.key(),
                );
                changelog.installed.insert(installation.key().clone());
                changelog
                    .installed_executables
                    .entry(installation.key().clone())
                    .or_default()
                    .insert(target.clone());
            }
            Err(err) => {
                errors.push((
                    InstallErrorKind::Bin,
                    installation.key().clone(),
                    Error::new(err),
                ));
            }
        }
    }

    match existing_unmanaged.as_slice() {
        [] => {}
        [executable] => errors.push((
            InstallErrorKind::Bin,
            installation.key().clone(),
            anyhow::anyhow!(
                "Executable already exists at `{}` but is not managed by uv; use `--force` to replace it",
                executable.simplified_display()
            ),
        )),
        executables => errors.push((
            InstallErrorKind::Bin,
            installation.key().clone(),
            anyhow::anyhow!(
                "Executables {} already exist in `{}` but are not managed by uv; use `--force` to replace them",
                conjunction(
                    executables
                        .iter()
                        .filter_map(|path| path.file_name())
                        .map(|name| format!("`{}`", name.to_string_lossy()))
                        .collect(),
                ),
                bin.simplified_display()
            ),
        )),
    }
}

/// Attempt to compile the bytecode for a [`ManagedPythonInstallation`]'s stdlib
async fn compile_stdlib_bytecode(
    installation: &ManagedPythonInstallation,
    concurrency: &Concurrency,
    cache: &Cache,
) -> Result<Option<(usize, std::time::Duration)>> {
    let start = std::time::Instant::now();

    // Explicit matching so this heuristic is updated for future additions
    match installation.implementation() {
        ImplementationName::Pyodide => return Ok(None),
        ImplementationName::GraalPy | ImplementationName::PyPy | ImplementationName::CPython => (),
    }

    let interpreter = Interpreter::query(installation.executable(false), cache)
        .context("Couldn't locate the interpreter")?;

    // Ensure the bytecode compilation occurs in the correct place, in case the installed
    // interpreter reports a weird stdlib path.
    let interpreter_path = installation.path().canonicalize()?;
    let stdlib_path = match interpreter.stdlib().canonicalize() {
        Ok(path) if path.starts_with(&interpreter_path) => path,
        _ => {
            warn!(
                "The stdlib path for {} ({}) is not a subdirectory of its installation path ({}).",
                installation.key(),
                interpreter.stdlib().display(),
                interpreter_path.display()
            );
            return Ok(None);
        }
    };

    let files = uv_installer::compile_tree(
        &stdlib_path,
        &installation.executable(false),
        concurrency,
        cache.root(),
    )
    .await
    .with_context(|| format!("Error compiling bytecode in: {}", stdlib_path.display()))?;
    if files == 0 {
        return Ok(None);
    }
    Ok(Some((files, start.elapsed())))
}

pub(crate) fn format_executables(
    event: &ChangeEvent,
    executables: &FxHashMap<PythonInstallationKey, FxHashSet<PathBuf>>,
) -> String {
    let Some(installed) = executables.get(&event.key) else {
        return String::new();
    };

    if installed.is_empty() {
        return String::new();
    }

    let names = installed
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy())
        // Do not include the `.exe` during comparisons, it can change the ordering
        .sorted_unstable_by(|a, b| a.trim_end_matches(".exe").cmp(b.trim_end_matches(".exe")))
        .join(", ");

    format!(" ({names})")
}

fn warn_if_not_on_path(bin: &Path) {
    if !Shell::contains_path(bin) {
        if let Some(shell) = Shell::from_env() {
            if let Some(command) = shell.prepend_path(bin) {
                if shell.supports_update() {
                    warn_user!(
                        "`{}` is not on your PATH. To use installed Python executables, run `{}` or `{}`.",
                        bin.simplified_display().cyan(),
                        command.green(),
                        "uv python update-shell".green()
                    );
                } else {
                    warn_user!(
                        "`{}` is not on your PATH. To use installed Python executables, run `{}`.",
                        bin.simplified_display().cyan(),
                        command.green()
                    );
                }
            } else {
                warn_user!(
                    "`{}` is not on your PATH. To use installed Python executables, add the directory to your PATH.",
                    bin.simplified_display().cyan(),
                );
            }
        } else {
            warn_user!(
                "`{}` is not on your PATH. To use installed Python executables, add the directory to your PATH.",
                bin.simplified_display().cyan(),
            );
        }
    }
}

/// Index the resolved interpreters at one point in the upgrade. The installation directory
/// itself can be a symlink or junction. Later entries take precedence after a reinstall.
fn executable_owners<'a>(
    installations: impl Iterator<Item = &'a ManagedPythonInstallation>,
) -> impl Fn(&Path) -> Option<&'a ManagedPythonInstallation> {
    let owners: FxHashMap<_, _> = installations
        .filter_map(|installation| {
            let path = dunce::canonicalize(installation.executable(false)).ok()?;
            Some((path, installation))
        })
        .collect();
    move |path| owners.get(&bin_link_target(path)?).copied()
}

/// Find the [`ManagedPythonInstallation`] corresponding to an executable link installed at the
/// given path, if any.
///
/// Will resolve symlinks on Unix. On Windows, will resolve the target link for a trampoline.
fn find_matching_bin_link<'a>(
    mut installations: impl Iterator<Item = &'a ManagedPythonInstallation>,
    path: &Path,
) -> Option<&'a ManagedPythonInstallation> {
    let target = bin_link_target(path)?;
    installations.find(|installation| installation.executable(false) == target)
}

fn bin_link_target(path: &Path) -> Option<PathBuf> {
    if cfg!(unix) {
        if !path.is_symlink() {
            return None;
        }
        fs_err::canonicalize(path).ok()
    } else if cfg!(windows) {
        let launcher = Launcher::try_from_path(path).ok()??;
        if !matches!(launcher.kind, LauncherKind::Python) {
            return None;
        }
        dunce::canonicalize(launcher.python_path).ok()
    } else {
        unreachable!("Only Unix and Windows are supported")
    }
}

/// Check if a download's build version matches an installation's build version.
///
/// Returns `true` if the build versions match (no upgrade needed), `false` if an upgrade is needed.
fn matches_build(download_build: Option<&str>, installation_build: Option<&str>) -> bool {
    match (download_build, installation_build) {
        // Both have build, check if they match
        (Some(d), Some(i)) => compare_build_versions(d, i) == std::cmp::Ordering::Equal,
        // Legacy installation without BUILD file needs upgrade
        (Some(_), None) => false,
        // Download doesn't have build info, assume matches
        (None, _) => true,
    }
}
