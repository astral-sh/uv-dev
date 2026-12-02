use std::ops::Range;
use std::str::FromStr;

use uv_errors::{Diagnostic, SourceFile};
use uv_fs::Simplified;
use uv_pep508::MarkerTree;
use uv_pypi_types::SupportedEnvironments;
use uv_toml::SourceMap;
use uv_toml::SourcePathSegment::{Index, Key};
use uv_workspace::MarkerReplacement;
use uv_workspace::Workspace;

/// The workspace-owned environment list that was validated.
#[derive(Debug, Clone, Copy)]
pub enum EnvironmentMarkersKind {
    Supported,
    Required,
}

impl std::fmt::Display for EnvironmentMarkersKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Supported => f.write_str("Supported"),
            Self::Required => f.write_str("Required"),
        }
    }
}

impl EnvironmentMarkersKind {
    fn key(self) -> &'static str {
        match self {
            Self::Supported => "environments",
            Self::Required => "required-environments",
        }
    }

    fn declarations(self, workspace: &Workspace) -> Option<&SupportedEnvironments> {
        match self {
            Self::Supported => workspace.environments(),
            Self::Required => workspace.required_environments(),
        }
    }
}

/// Source locations and an optional exact edit for overlapping environment declarations.
#[derive(Debug)]
pub struct EnvironmentMarkersDiagnostic {
    source: SourceFile,
    scope: uv_toml::DeclarationScope,
    primary: Range<usize>,
    related: Range<usize>,
}

impl EnvironmentMarkersDiagnostic {
    pub(crate) fn new(
        workspace: &Workspace,
        kind: EnvironmentMarkersKind,
        environments: &SupportedEnvironments,
        related_index: usize,
        primary_index: usize,
    ) -> Option<Self> {
        // Equal marker values do not establish that command-line or merged configuration came
        // from this document. Only locate the actual retained workspace-owned list.
        if !std::ptr::eq(kind.declarations(workspace)?, environments) {
            return None;
        }
        let source = SourceFile::new(
            workspace
                .install_path()
                .join("pyproject.toml")
                .portable_display()
                .to_string(),
            workspace.pyproject_toml().diagnostic_source().clone(),
        );
        Self::from_source(
            source,
            kind,
            environments.as_markers(),
            related_index,
            primary_index,
        )
    }

    fn from_source(
        source: SourceFile,
        kind: EnvironmentMarkersKind,
        markers: &[MarkerTree],
        related_index: usize,
        primary_index: usize,
    ) -> Option<Self> {
        if related_index == primary_index {
            return None;
        }
        let left = *markers.get(related_index)?;
        let right = *markers.get(primary_index)?;
        if left.is_disjoint(right) {
            return None;
        }

        let map = SourceMap::parse(source.text()).ok()?;
        let parent = [Key("tool"), Key("uv"), Key(kind.key())];
        if map.array_len(&parent)? != markers.len() {
            return None;
        }
        for (index, expected) in markers.iter().enumerate() {
            let path = [Key("tool"), Key("uv"), Key(kind.key()), Index(index)];
            if MarkerTree::from_str(map.string(&path)?).ok()? != *expected {
                return None;
            }
        }

        let primary = map.span(&[
            Key("tool"),
            Key("uv"),
            Key(kind.key()),
            Index(primary_index),
        ])?;
        let related = map.span(&[
            Key("tool"),
            Key("uv"),
            Key(kind.key()),
            Index(related_index),
        ])?;
        Some(Self {
            scope: map.declaration_scope(&parent),
            source,
            primary,
            related,
        })
    }

    pub(crate) fn locate(&self, replacement: &mut MarkerReplacement) {
        replacement.locate(&self.source, self.primary.clone());
    }

    fn diagnostic(&self, kind: EnvironmentMarkersKind) -> Diagnostic<'_> {
        self.scope.conflict(
            &self.source,
            (&self.primary, "overlapping marker"),
            (&self.related, "conflicts with this marker"),
            format!("{kind} environment markers overlap"),
        )
    }
}

/// Return the declaration locations associated with a lock operation error.
pub fn diagnostic_for_error(error: &crate::LockError) -> Option<Diagnostic<'_>> {
    if let crate::LockError::OverlappingMarkers {
        kind, diagnostic, ..
    } = error
    {
        return diagnostic.as_ref().map(|d| d.diagnostic(*kind));
    }
    None
}
