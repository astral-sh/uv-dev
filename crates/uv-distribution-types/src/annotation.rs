use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use uv_fs::Simplified;
use uv_normalize::PackageName;
use uv_pep508::RequirementOrigin;
use uv_redacted::escape_control_characters;

/// Source of a dependency, e.g., a `-r requirements.txt` file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceAnnotation {
    /// A `-c constraints.txt` file.
    Constraint(RequirementOrigin),
    /// An `--override overrides.txt` file.
    Override(RequirementOrigin),
    /// A `-r requirements.txt` file.
    Requirement(RequirementOrigin),
}

impl std::fmt::Display for SourceAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Requirement(origin) | Self::Constraint(origin) | Self::Override(origin)) = self;
        let path = origin.path().portable_display().to_string();
        // Pip joins a requirement ending in a backslash to the next line, even when
        // the backslash is part of an inline comment.
        let path = if path.trim_end().ends_with('\\') {
            Cow::Owned(format!("{path:?}"))
        } else {
            escape_control_characters(&path)
        };
        match self {
            Self::Constraint(_) => return write!(f, "-c {path}"),
            Self::Override(_) => f.write_str("--override ")?,
            Self::Requirement(RequirementOrigin::File(_)) => f.write_str("-r ")?,
            Self::Requirement(_) => {}
        }
        match origin {
            RequirementOrigin::File(_) => f.write_str(&path),
            RequirementOrigin::Project(_, project_name) => write!(f, "{project_name} ({path})"),
            RequirementOrigin::Group(_, project_name, group) => {
                if let Some(project_name) = project_name {
                    write!(f, "{project_name} ")?;
                }
                write!(f, "({path}:{group})")
            }
            RequirementOrigin::Workspace => f.write_str("(workspace)"),
        }
    }
}

/// A collection of source annotations.
#[derive(Default, Debug, Clone)]
pub struct SourceAnnotations(BTreeMap<PackageName, BTreeSet<SourceAnnotation>>);

impl SourceAnnotations {
    /// Add a source annotation to the collection for the given package.
    pub fn add(&mut self, package: &PackageName, annotation: SourceAnnotation) {
        self.0
            .entry(package.clone())
            .or_default()
            .insert(annotation);
    }

    /// Return the source annotations for a given package.
    pub fn get(&self, package: &PackageName) -> Option<&BTreeSet<SourceAnnotation>> {
        self.0.get(package)
    }
}
