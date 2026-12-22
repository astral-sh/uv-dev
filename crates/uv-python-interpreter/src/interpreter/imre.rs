//! Imre compiles a subset of Python that excludes the standard interpreter probe.
//! Its build target describes the language version and native extension format.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use uv_cache::Cache;
use uv_pep440::VersionParseError;
use uv_pep508::MarkerEnvironmentBuilder;
use uv_platform::Libc;
use uv_platform_tags::{Arch, BinaryFormat, Os, PlatformTag};
use uv_pypi_types::Scheme;
use uv_python_types::PythonVersion;

use super::{
    CpuProbe, Error, InterpreterInfo, InterpreterInfoError, InterpreterInfoWire,
    InterpreterMetadata, StatusCodeError,
};
use crate::{PointerSize, PyVenvConfiguration};

#[derive(Deserialize)]
struct BuildTarget {
    implementation: String,
    python_version: String,
    platform_tag: String,
    abi_tag: String,
    archive_suffixes: Vec<Box<str>>,
}

pub(super) fn query(
    executable: &Path,
    canonical: &Path,
    cache: &Cache,
) -> Result<Option<InterpreterInfoWire>, Error> {
    // A virtual environment's bin/python can be a symlink to imre.
    if ![executable, canonical].iter().any(|path| {
        path.file_name()
            .is_some_and(|name| name.as_encoded_bytes().starts_with(b"imre"))
    }) {
        return Ok(None);
    }

    let version =
        InterpreterInfo::run_probe(executable, Command::new(executable).arg("--version"))?;
    let Some(version) = std::str::from_utf8(&version.stdout)
        .ok()
        .filter(|_| version.status.success())
        .and_then(|line| line.trim().strip_prefix("imre "))
    else {
        return Ok(None);
    };

    // Another Python would interpret `build-target` as a script path. Never look
    // for it in the user's working directory.
    let directory = tempfile::tempdir_in(cache.root())?;
    let output = InterpreterInfo::run_probe(
        executable,
        Command::new(executable)
            .current_dir(directory.path())
            .arg("build-target"),
    )?;
    if !output.status.success() {
        return Err(Error::StatusCode(StatusCodeError {
            path: executable.to_owned(),
            code: output.status,
            stdout: String::from_utf8_lossy(&output.stdout).trim().to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }));
    }

    let invalid = |reason: String| Error::QueryScript {
        path: executable.to_owned(),
        err: InterpreterInfoError::InvalidImreTarget { reason },
    };
    let target: BuildTarget =
        serde_json::from_slice(&output.stdout).map_err(|err| invalid(err.to_string()))?;
    if target.implementation != "imre" || target.abi_tag != "imre1" {
        return Err(invalid(format!(
            "{} ({})",
            target.implementation, target.abi_tag
        )));
    }
    let python: PythonVersion = target.python_version.parse().map_err(invalid)?;
    let compiler: PythonVersion = version.parse().map_err(invalid)?;
    if python.release().len() != 2 || compiler.release().len() < 2 {
        return Err(invalid(format!("Imre {version} targeting Python {python}")));
    }

    let (os, arch, machine, system, sys_platform) = match target.platform_tag.parse() {
        Ok(PlatformTag::Linux {
            arch: arch @ (Arch::X86_64 | Arch::Aarch64),
        }) => {
            let os = Libc::linux_os().map_err(|err| invalid(err.to_string()))?;
            (os, arch, arch.name(), "Linux", "linux")
        }
        Ok(PlatformTag::Macos {
            major,
            minor,
            binary_format: BinaryFormat::Arm64,
        }) => (
            Os::Macos { major, minor },
            Arch::Aarch64,
            "arm64",
            "Darwin",
            "darwin",
        ),
        _ => return Err(invalid(target.platform_tag)),
    };
    let uname = rustix::system::uname();
    let markers = MarkerEnvironmentBuilder {
        implementation_name: "imre",
        implementation_version: version,
        os_name: "posix",
        platform_machine: machine,
        platform_python_implementation: "Imre",
        platform_release: &uname.release().to_string_lossy(),
        platform_system: system,
        platform_version: &uname.version().to_string_lossy(),
        python_full_version: &format!("{}.0", target.python_version),
        python_version: &target.python_version,
        sys_platform,
    }
    .try_into()
    .map_err(|err: VersionParseError| invalid(err.to_string()))?;

    // Imre resolves launcher links unless pyvenv.cfg identifies a virtual environment.
    // Release archives are flat, while the shell installer installs into a bin directory.
    let base = canonical.parent().expect("absolute path to the compiler");
    let base_prefix = base
        .parent()
        .filter(|_| base.ends_with("bin"))
        .unwrap_or(base);
    let directory = executable.parent().expect("absolute path to the launcher");
    let venv = directory
        .parent()
        .into_iter()
        .chain([directory])
        .find_map(|prefix| {
            PyVenvConfiguration::parse(prefix.join("pyvenv.cfg"))
                .ok()
                .map(|cfg| (prefix, cfg))
        });
    let (prefix, launcher, scripts) = match &venv {
        Some((prefix, _)) => (*prefix, executable, directory),
        None => (base_prefix, canonical, base),
    };
    let library = format!("imre{}.{}", python.major(), python.minor());
    let packages = |root: &Path| root.join("lib").join(&library).join("site-packages");
    let scheme = |root: &Path, scripts: &Path| {
        let packages = packages(root);
        Scheme {
            purelib: packages.clone(),
            platlib: packages,
            scripts: scripts.to_owned(),
            data: root.to_owned(),
            include: root.join("include").join(&library),
        }
    };
    let installation = scheme(prefix, scripts);
    let mut site_packages = vec![installation.purelib.clone()];
    if venv.is_some_and(|(_, cfg)| cfg.include_system_site_packages) {
        site_packages.push(packages(base_prefix));
    }

    Ok(Some(InterpreterInfoWire {
        os,
        arch,
        cpu_info: CpuProbe::Unavailable("Imre does not report CPU features".into()),
        file_inputs: BTreeSet::new(),
        metadata: InterpreterMetadata {
            markers,
            scheme: installation,
            virtualenv: scheme(Path::new(""), Path::new("bin")),
            manylinux_compatible: false,
            sys_prefix: prefix.to_owned(),
            sys_base_prefix: base_prefix.to_owned(),
            sys_base_exec_prefix: base_prefix.to_owned(),
            sys_base_executable: Some(canonical.to_owned()),
            sys_executable: launcher.to_owned(),
            sys_path: site_packages.clone(),
            site_packages,
            stdlib: base_prefix.join("lib").join(library),
            extension_suffixes: target.archive_suffixes,
            standalone: false,
            pointer_size: PointerSize::Bits64,
            gil_disabled: false,
            debug_enabled: false,
        },
    }))
}
