pub use diagnostics::diagnostic_for_error;
pub use marker_replacement::{MarkerLabel, MarkerReplacement};
pub use workspace::{
    DefaultGroupsError, DiscoveryOptions, Editability, MemberDiscovery,
    ProjectEnvironmentSelection, ProjectWorkspace, ReferencedMember, RequiresPythonDeclaration,
    RequiresPythonSources, VirtualProject, Workspace, WorkspaceCache, WorkspaceError,
    WorkspaceErrorKind, WorkspaceMember, read_manifest,
};

pub mod dependency_groups;
mod diagnostics;
mod marker_replacement;
pub mod pyproject;
mod workspace;
