//! Discovers importable modules provided by an installed wheel.
//!
//! Installed wheels record installed paths in `<name>-<version>.dist-info/RECORD`. Python source
//! files, legacy sourceless bytecode, and recognized native extension modules located under the
//! import root contribute a [`ModuleName`] and its parent package prefixes.
//!
//! This is intentionally file-based: it does not infer modules exposed through `.pth` files,
//! legacy namespace declarations in `__init__.py`, or `.pyi`-only stub distributions.

use std::collections::BTreeSet;
use std::path::{Component, Path};

use fs_err::File;
use tracing::debug;
use uv_fs::{Simplified, normalize_path};
use uv_install_wheel::recover_record_entries;
use uv_pypi_types::ModuleName;

use crate::installed::InstalledDist;

/// Coverage of the installed distribution's statically discoverable modules.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
pub enum ModuleDiscovery {
    /// The importable file paths in the installation record were inspected.
    Record,
    /// The installation record gives a partial view of the distribution's modules.
    Partial {
        #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
        limitations: BTreeSet<ModuleDiscoveryLimitation>,
    },
    /// There is no usable installation record.
    Unavailable { reason: ModuleDiscoveryFailure },
}

/// A limitation of statically inspecting an installed distribution.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleDiscoveryLimitation {
    /// An editable installation can expose modules from the source tree.
    Editable,
    /// A path configuration file can add import paths or install import hooks.
    PathFile,
    /// At least one row of the installation record could not be read.
    InvalidRecord,
}

/// Why the distribution's recorded file paths could not be inspected.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleDiscoveryFailure {
    /// The installation uses a metadata format other than `.dist-info`.
    UnsupportedLayout,
    MissingRecord,
    UnreadableRecord,
}

/// Statically discovered module names and the coverage of their file inventory.
pub struct DiscoveredModules {
    pub names: BTreeSet<ModuleName>,
    pub discovery: ModuleDiscovery,
}

impl DiscoveredModules {
    fn unavailable(reason: ModuleDiscoveryFailure) -> Self {
        Self {
            names: BTreeSet::new(),
            discovery: ModuleDiscovery::Unavailable { reason },
        }
    }
}

impl InstalledDist {
    /// Collect modules from readable entries in the distribution's installation record.
    pub fn discover_modules(&self, extension_suffixes: &[Box<str>]) -> DiscoveredModules {
        let dist_info = self.install_path();
        let Some(root) = dist_info
            .parent()
            .filter(|_| has_extension(dist_info, "dist-info"))
        else {
            return DiscoveredModules::unavailable(ModuleDiscoveryFailure::UnsupportedLayout);
        };

        let record_path = dist_info.join("RECORD");
        let record = match File::open(&record_path).inspect_err(|err| {
            debug!(
                "Failed to open `{}`: {err}",
                record_path.simplified_display()
            );
        }) {
            Ok(record) => record,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return DiscoveredModules::unavailable(ModuleDiscoveryFailure::MissingRecord);
            }
            Err(_) => {
                return DiscoveredModules::unavailable(ModuleDiscoveryFailure::UnreadableRecord);
            }
        };

        let mut names = BTreeSet::new();
        let mut limitations = BTreeSet::new();
        if self.is_editable() {
            limitations.insert(ModuleDiscoveryLimitation::Editable);
        }
        for entry in recover_record_entries(record) {
            let entry = match entry.inspect_err(|err| {
                debug!(
                    "Failed to read entry in `{}`: {err}",
                    record_path.simplified_display()
                );
            }) {
                Ok(entry) => entry,
                Err(err) if err.is_io_error() => {
                    return DiscoveredModules::unavailable(
                        ModuleDiscoveryFailure::UnreadableRecord,
                    );
                }
                Err(_) => {
                    limitations.insert(ModuleDiscoveryLimitation::InvalidRecord);
                    continue;
                }
            };
            let Some(components) = record_path_components(&entry.path, root) else {
                continue;
            };
            if matches!(&components[..], [file] if file.ends_with(".pth")) {
                limitations.insert(ModuleDiscoveryLimitation::PathFile);
            }
            add_record_components(&components, extension_suffixes, &mut names);
        }

        let discovery = if limitations.is_empty() {
            ModuleDiscovery::Record
        } else {
            ModuleDiscovery::Partial { limitations }
        };
        DiscoveredModules { names, discovery }
    }
}

fn add_record_components(
    components: &[Box<str>],
    extension_suffixes: &[Box<str>],
    modules: &mut BTreeSet<ModuleName>,
) {
    let Some((file_name, parents)) = components.split_last() else {
        return;
    };
    let file_name = file_name.as_ref();

    // Metadata and other entries under `.dist-info` directories are not modules.
    if components
        .iter()
        .any(|component| has_extension(component.as_ref(), "dist-info"))
    {
        return;
    }
    // Files in a `.data` directory that were not relocated into the import root are not modules.
    // Relocated files are recorded at their installed paths instead.
    if components
        .first()
        .is_some_and(|component| has_extension(component.as_ref(), "data"))
    {
        return;
    }

    let mut module_components = parents
        .iter()
        .map(std::convert::AsRef::as_ref)
        .collect::<Vec<_>>();
    // We intentionally skip `.pyi` files here because we're looking for runtime module ownership.
    // Type stubs will require separate ownership modeling.
    if file_name == "__init__.py" {
        // The parent path is the package.
    } else if let Some(stem) = file_name.strip_suffix(".py") {
        module_components.push(stem);
    } else if let Some(stem) = bytecode_module_stem(file_name, parents) {
        if stem != "__init__" {
            module_components.push(stem);
        }
    } else if let Some(stem) = {
        // Python reports the recognized suffixes in import lookup order through
        // `importlib.machinery.EXTENSION_SUFFIXES`; preserve that order so a generic suffix such
        // as `.so` does not consume a more-specific suffix such as `.abi3.so`.
        extension_suffixes.iter().find_map(|suffix| {
            let stem = file_name.strip_suffix(suffix.as_ref())?;
            (!stem.is_empty()).then_some(stem)
        })
    } {
        if stem != "__init__" {
            module_components.push(stem);
        }
    } else {
        return;
    }

    add_module_components(&module_components, modules);
}

fn record_path_components(path: &str, root: &Path) -> Option<Vec<Box<str>>> {
    let normalized = normalize_path(Path::new(path));
    let path = normalized.as_ref();
    let path = if path.is_absolute() {
        path.strip_prefix(root)
            .or_else(|_| path.simplified().strip_prefix(root.simplified()))
            .ok()?
    } else {
        path
    };

    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(component) => {
                components.push(Box::from(component.to_str()?));
            }
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) | Component::RootDir => return None,
        }
    }

    Some(components)
}

/// Return the module stem for importable sourceless bytecode in a `RECORD` path.
///
/// CPython can import `package/module.pyc` directly when only bytecode is installed. In
/// contrast, `package/__pycache__/module.cpython-312.pyc` is not an import source without
/// `package/module.py`.
fn bytecode_module_stem<'a>(file_name: &'a str, parents: &[Box<str>]) -> Option<&'a str> {
    let stem = file_name.strip_suffix(".pyc")?;
    if parents
        .last()
        .is_some_and(|parent| parent.as_ref() == "__pycache__")
    {
        // A `.pyc` file in `__pycache__` does not make the module importable
        // without the corresponding source file. Sourceless imports use the
        // legacy `module.pyc` location instead.
        return None;
    }

    Some(stem)
}

fn has_extension(path: impl AsRef<Path>, extension: &str) -> bool {
    path.as_ref()
        .extension()
        .is_some_and(|candidate| candidate == extension)
}

fn add_module_components(components: &[&str], modules: &mut BTreeSet<ModuleName>) {
    let Ok(module) = ModuleName::from_components(components.iter().copied()) else {
        return;
    };

    modules.extend(module.prefixes());
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use indoc::indoc;
    use uv_pypi_types::ModuleName;

    fn extension_suffixes() -> Vec<Box<str>> {
        [
            ".cpython-312-darwin.so",
            ".cpython-314td-darwin.so",
            ".abi3.so",
            ".cp312-win_amd64.pyd",
            ".so",
        ]
        .into_iter()
        .map(Box::from)
        .collect()
    }

    fn add_record_module(
        path: &str,
        extension_suffixes: &[Box<str>],
        modules: &mut BTreeSet<ModuleName>,
    ) {
        if let Some(components) = super::record_path_components(path, std::path::Path::new("")) {
            super::add_record_components(&components, extension_suffixes, modules);
        }
    }

    fn module_names(modules: BTreeSet<ModuleName>) -> String {
        modules
            .into_iter()
            .map(|module| module.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn record_module_normalizes_record_paths() {
        let mut modules = BTreeSet::new();
        add_record_module("./package/../café.py", &[], &mut modules);

        assert_eq!(module_names(modules), "café");
    }

    #[test]
    fn record_module_from_legacy_bytecode() {
        let mut modules = BTreeSet::new();
        add_record_module("package/module.pyc", &[], &mut modules);
        add_record_module("legacy.pyc", &[], &mut modules);

        assert_eq!(
            module_names(modules),
            indoc! {"
                legacy
                package
                package.module"
            }
        );
    }

    #[test]
    fn record_module_ignores_pycache_bytecode() {
        let mut modules = BTreeSet::new();
        add_record_module(
            "package/__pycache__/module.cpython-312.opt-1.pyc",
            &[],
            &mut modules,
        );
        add_record_module(
            "package/__pycache__/__init__.cpython-312.pyc",
            &[],
            &mut modules,
        );

        assert_eq!(module_names(modules), "");
    }

    #[test]
    fn record_module_from_extension_module() {
        let extension_suffixes = extension_suffixes();
        let mut modules = BTreeSet::new();
        add_record_module(
            "package/extension.cpython-312-darwin.so",
            &extension_suffixes,
            &mut modules,
        );
        add_record_module(
            "package/free_threaded.cpython-314td-darwin.so",
            &extension_suffixes,
            &mut modules,
        );
        add_record_module("package/limited.abi3.so", &extension_suffixes, &mut modules);
        add_record_module(
            "package/windows.cp312-win_amd64.pyd",
            &extension_suffixes,
            &mut modules,
        );
        add_record_module(
            "package/__init__.cpython-312-darwin.so",
            &extension_suffixes,
            &mut modules,
        );
        add_record_module("plain.so", &extension_suffixes, &mut modules);

        assert_eq!(
            module_names(modules),
            indoc! {"
                package
                package.extension
                package.free_threaded
                package.limited
                package.windows
                plain"
            }
        );
    }

    #[test]
    fn record_module_ignores_unrecognized_extension_suffixes() {
        let extension_suffixes = extension_suffixes();
        let mut modules = BTreeSet::new();
        add_record_module(
            "package/extension.not-an-extension-tag.so",
            &extension_suffixes,
            &mut modules,
        );
        add_record_module(
            "package/bogus.pypynonsense.so",
            &extension_suffixes,
            &mut modules,
        );

        assert_eq!(module_names(modules), "");
    }
}
