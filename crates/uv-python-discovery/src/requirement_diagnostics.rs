use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use uv_errors::{Diagnostic, SourceAnnotation, SourceFile, SourceSnippet};
use uv_fs::Simplified;
use uv_normalize::{GroupName, PackageName};
use uv_pep440::{Version, VersionSpecifiers, release_specifiers_to_ranges};
use uv_toml::{
    SourceMap,
    SourcePathSegment::{Index, Key},
};
use uv_workspace::{RequiresPythonDeclaration, RequiresPythonSources, Workspace};

use crate::{PythonRequirementConflicts, PythonSelectionError};

/// Input documents that contributed to the interpreter requirement.
#[derive(Clone, Debug)]
pub struct Manifests(BTreeMap<Option<PackageName>, Document>);

#[derive(Clone)]
struct Document {
    root: PathBuf,
    text: Arc<str>,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Manifests {
    pub(crate) fn new(workspace: &Workspace, sources: &RequiresPythonSources) -> Self {
        let mut documents = BTreeMap::new();
        for key in sources.keys() {
            let (package, root, manifest) = match key {
                RequiresPythonDeclaration::Member(package, _) => {
                    let Some(member) = workspace.packages().get(package) else {
                        continue;
                    };
                    (
                        Some(package.clone()),
                        member.root().as_path(),
                        member.pyproject_toml(),
                    )
                }
                RequiresPythonDeclaration::Workspace(_) => (
                    None,
                    workspace.install_path().as_path(),
                    workspace.pyproject_toml(),
                ),
            };
            documents.entry(package).or_insert_with(|| Document {
                root: root.to_path_buf(),
                text: manifest.diagnostic_source().clone(),
            });
        }
        Self(documents)
    }

    pub(crate) fn conflicts(
        &self,
        sources: &RequiresPythonSources,
        version: &Version,
    ) -> Vec<SourceSnippet<'static>> {
        let mut sites = Vec::new();
        let mut declarations = BTreeMap::new();
        for (key, spec) in sources {
            let (package, group) = match key {
                RequiresPythonDeclaration::Member(name, group) => {
                    (Some(name.clone()), group.as_ref())
                }
                RequiresPythonDeclaration::Workspace(group) => (None, Some(group)),
            };
            let (project, groups) = declarations
                .entry(package)
                .or_insert_with(|| (None, Vec::new()));
            if let Some(group) = group {
                groups.push(group.clone());
            } else {
                *project = Some(spec);
            }
        }
        for (package, (project, mut pending)) in declarations {
            let Some(doc) = self.0.get(&package) else {
                continue;
            };
            let Ok(map) = SourceMap::parse(&doc.text) else {
                continue;
            };
            let source = SourceFile::new(
                doc.root
                    .join("pyproject.toml")
                    .portable_display()
                    .to_string(),
                doc.text.clone(),
            );
            let mut add = |path: &[uv_toml::SourcePathSegment<'_>], label| {
                if let Some(range) = map.span(path) {
                    sites.push(
                        map.declaration_scope(path)
                            .snippet(&source, &range)
                            .with_annotation(SourceAnnotation::primary(range).with_label(label)),
                    );
                }
            };
            if let Some(spec) = project {
                let path = [Key("project"), Key("requires-python")];
                if map
                    .string(&path)
                    .and_then(|value| value.parse::<VersionSpecifiers>().ok())
                    .as_ref()
                    == Some(spec)
                {
                    add(&path, format!("project requires Python `{spec}`"));
                }
            }

            // A selected group inherits bounds from its includes. Point at each
            // incompatible declaration once, even through a diamond of includes.
            let mut seen = BTreeSet::new();
            while let Some(group) = pending.pop() {
                if !seen.insert(group.clone()) {
                    continue;
                }
                let table = [Key("tool"), Key("uv"), Key("dependency-groups")];
                if let Some(key) = map.keys(&table).and_then(|mut keys| {
                    keys.find(|key| key.parse::<GroupName>().ok().as_ref() == Some(&group))
                }) {
                    let path = [
                        Key("tool"),
                        Key("uv"),
                        Key("dependency-groups"),
                        Key(key),
                        Key("requires-python"),
                    ];
                    if let Some(spec) = map
                        .string(&path)
                        .and_then(|s| s.parse::<VersionSpecifiers>().ok())
                        && !release_specifiers_to_ranges(spec.clone()).contains(version)
                    {
                        add(&path, format!("group `{group}` requires Python `{spec}`"));
                    }
                }
                let table = [Key("dependency-groups")];
                let Some(key) = map.keys(&table).and_then(|mut keys| {
                    keys.find(|key| key.parse::<GroupName>().ok().as_ref() == Some(&group))
                }) else {
                    continue;
                };
                for index in 0..map
                    .array_len(&[Key("dependency-groups"), Key(key)])
                    .unwrap_or(0)
                {
                    if let Some(group) = map
                        .string(&[
                            Key("dependency-groups"),
                            Key(key),
                            Index(index),
                            Key("include-group"),
                        ])
                        .and_then(|s| s.parse().ok())
                    {
                        pending.push(group);
                    }
                }
            }
        }
        sites
    }
}

impl PythonSelectionError {
    /// Locate interpreter pins and conflicting manifest declarations.
    pub fn diagnostic(&self) -> Option<Diagnostic<'_>> {
        let (pin, conflicts) = match self {
            Self::RequestedPythonProjectIncompatibility(.., conflicts)
            | Self::RequiresPythonProjectIncompatibility(.., conflicts) => (None, conflicts),
            Self::DotPythonVersionProjectIncompatibility {
                pin,
                requires_python_sources,
                ..
            } => (pin.as_deref(), requires_python_sources),
            _ => return None,
        };
        let mut diagnostic = Diagnostic::default();
        if let Some(pin) = pin {
            diagnostic = diagnostic.with_snippet(pin.clone());
        }
        if let PythonRequirementConflicts::Workspace { locations, .. } = conflicts.as_ref() {
            for site in locations {
                diagnostic = diagnostic.with_snippet(site.clone());
            }
        }
        Some(diagnostic)
    }
}
