use std::collections::{BTreeMap, VecDeque};
use std::fmt::Display;
use std::path::Path;

use uv_configuration::MetadataOutputVersion;
use uv_distribution_filename::WheelFilename;
use uv_distribution_types::{
    InspectedDist, InstalledDist, InstalledDistKind, InstalledMatch, ModuleDiscovery, Name,
    Requirement, RequiresPython, ResolvedDist, UrlString,
};
use uv_fs::{PortablePath, PortablePathBuf};
use uv_normalize::{ExtraName, GroupName, PackageName};
use uv_pep440::Version;
use uv_pep508::{MarkerTree, StringVersion};
use uv_pypi_types::{ConflictItem, ConflictKind, ConflictSet, Conflicts, HashDigest, ModuleName};
use uv_python_interpreter::{Interpreter, PythonEnvironment};
use uv_python_types::LenientImplementationName;

use crate::lock::{
    Dependency, DirectSource, Package, PackageId, RegistrySource, Source, SourceDist,
    SourceDistMetadata, Wheel, WheelWireSource,
};
use crate::{Lock, LockedResolution};

#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct MetadataError(#[from] serde_json::Error);

/// The full `uv workspace metadata` JSON object
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false)))]
#[derive(Debug, serde::Serialize)]
pub struct Metadata {
    /// Format information
    schema: SchemaReport,
    /// Absolute path to the workspace root
    ///
    /// Ideally absolute paths to things that are found in subdirs of this should have exactly
    /// this as a prefix so it can be stripped to get relative paths if one wants.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    workspace_root: PortablePathBuf,
    /// Information about the existing or synchronized environment, when available.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    environment: Option<MetadataEnvironment>,
    /// The entry point into the dependency graph.
    #[serde(flatten)]
    root: MetadataRoot,
    /// The version of python required by the workspace
    ///
    /// Every `marker` we emit implicitly assumes this constraint to keep things clean
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    requires_python: RequiresPython,
    /// Info about conflicting packages
    conflicts: MetadataConflicts,
    /// Information about importable modules, keyed by module name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minProperties" = 1)))]
    #[cfg_attr(
        feature = "schemars",
        schemars(with = "BTreeMap<String, MetadataModule>")
    )]
    modules: BTreeMap<ModuleName, MetadataModule>,
    /// An index of which nodes are workspace members
    ///
    /// These entries are often what you should use as the entry-points into the `resolve` graph.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    members: Vec<MetadataWorkspaceMember>,
    /// The dependency graph.
    #[cfg_attr(feature = "schemars", schemars(extend("minProperties" = 1)))]
    resolution: BTreeMap<MetadataNodeIdFlat, MetadataNode>,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum MetadataRoot {
    #[cfg_attr(feature = "schemars", schemars(transform = omit_root("workspace")))]
    Script(MetadataScript),
    #[cfg_attr(feature = "schemars", schemars(transform = omit_root("script")))]
    Workspace(MetadataWorkspace),
}

/// State the excluded field explicitly so generated clients can narrow the flattened
/// root by checking for `metadata.workspace` or `metadata.script`.
#[cfg(feature = "schemars")]
fn omit_root(name: &'static str) -> impl Fn(&mut schemars::Schema) {
    move |schema| {
        schema
            .get_mut("properties")
            .expect("an externally tagged variant has properties")[name] = false.into();
    }
}

/// The schema metadata for the metadata report.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(serde::Serialize, Debug, Default)]
struct SchemaReport {
    /// The version of the schema.
    version: MetadataOutputVersion,
}

/// Information about the existing or synchronized environment for the workspace.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
struct MetadataEnvironment {
    /// Absolute path to the environment root.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    root: PortablePathBuf,
    /// Information about the Python interpreter in the environment.
    python: PythonReport,
    /// Locked packages selected for the inspected interpreter, by normalized name.
    #[cfg_attr(
        feature = "schemars",
        schemars(schema_with = "selected_packages_schema")
    )]
    selected_packages: BTreeMap<PackageName, String>,
    /// Installed distributions, keyed by selected resolution IDs or generated IDs for unmanaged
    /// distributions.
    packages: BTreeMap<MetadataNodeIdFlat, MetadataInstalledPackage>,
}

#[cfg(feature = "schemars")]
fn selected_packages_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "propertyNames": generator.subschema_for::<PackageName>(),
        "additionalProperties": {"type": "string"}
    })
}

/// A distribution installed in a Python environment.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
struct MetadataInstalledPackage {
    /// The normalized name of the distribution.
    name: PackageName,
    /// The installed version of the distribution.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    version: Version,
    /// The absolute path to the distribution's installed metadata.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Whether the distribution was installed as editable.
    editable: bool,
    /// Relationship to the selected package with the same name, when one exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<MetadataInstalledSelection>,
    /// Coverage of static module discovery for this distribution.
    module_discovery: ModuleDiscovery,
    /// The installation's recorded origin, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_url: Option<uv_pypi_types::DirectUrl>,
    #[serde(flatten)]
    #[cfg_attr(feature = "schemars", schemars(schema_with = "optional_declarations"))]
    declarations: Option<InstalledDeclarations>,
}

/// All declarations come from reading one installed metadata record.
#[cfg(feature = "schemars")]
fn optional_declarations(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "oneOf": [
            generator.subschema_for::<InstalledDeclarations>(),
            {"type": "object", "properties": {"requires_dist": false, "requires_python": false, "provides_extra": false}}
        ]
    })
}

/// Comparison with the resolution node selected for this interpreter.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(extend("unevaluatedProperties" = false)))]
#[derive(Debug, serde::Serialize)]
struct MetadataInstalledSelection {
    /// The selected node's key in the resolution graph.
    resolution_id: String,
    #[serde(flatten)]
    relation: InstalledMatch,
}

/// Dependency declarations read from a distribution's installed metadata.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
struct InstalledDeclarations {
    /// Dependencies with their unevaluated markers.
    requires_dist: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requires_python: Option<String>,
    provides_extra: Vec<ExtraName>,
}

impl MetadataInstalledPackage {
    fn from_dist(
        dist: &InstalledDist,
        selection: Option<MetadataInstalledSelection>,
        module_discovery: ModuleDiscovery,
    ) -> Self {
        Self {
            selection,
            name: dist.name().clone(),
            version: dist.version().clone(),
            path: PortablePathBuf::from(dist.install_path()),
            editable: dist.is_editable(),
            module_discovery,
            direct_url: match &dist.kind {
                InstalledDistKind::Url(dist) => dist.origin.metadata.for_report(),
                _ => None,
            },
            // An unmanaged distribution with incomplete core metadata can still own modules.
            declarations: dist
                .read_metadata()
                .ok()
                .map(|metadata| InstalledDeclarations {
                    requires_dist: metadata
                        .requires_dist
                        .iter()
                        .map(|requirement| {
                            requirement
                                .display_with_url(|url| url.parsed_url.to_report_url())
                                .to_string()
                        })
                        .collect(),
                    requires_python: metadata.requires_python.as_ref().map(ToString::to_string),
                    provides_extra: metadata.provides_extra.to_vec(),
                }),
        }
    }
}

/// Information about the Python interpreter in an existing environment.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
pub struct PythonReport {
    /// Interpreter installation key, as shown by `uv python list`.
    key: String,
    /// Absolute path to the Python executable.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Full Python version.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    version: StringVersion,
    /// Python implementation name.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    implementation: LenientImplementationName,
}

impl From<&Interpreter> for PythonReport {
    fn from(interpreter: &Interpreter) -> Self {
        Self {
            key: interpreter.key().to_string(),
            path: PortablePathBuf::from(interpreter.sys_executable()),
            version: interpreter.python_full_version().clone(),
            implementation: LenientImplementationName::from(interpreter.implementation_name()),
        }
    }
}

impl PythonReport {
    /// The version reported by the interpreter.
    pub fn version(&self) -> &StringVersion {
        &self.version
    }
    /// The implementation reported by the interpreter.
    pub fn implementation(&self) -> &LenientImplementationName {
        &self.implementation
    }

    /// Return the path to the Python executable.
    fn path(&self) -> &Path {
        self.path.as_ref()
    }

    /// Set the path to the Python executable.
    #[must_use]
    fn with_path(mut self, path: PortablePathBuf) -> Self {
        self.path = path;
        self
    }
}

/// The script entry-point.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
pub(crate) struct MetadataScript {
    /// Absolute path to the script.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Key for the script's node in the `resolution` graph.
    id: MetadataNodeIdFlat,
}

impl MetadataScript {
    pub(crate) fn new(path: PortablePathBuf, id: MetadataNodeIdFlat) -> Self {
        Self { path, id }
    }
}

/// The workspace entry-point.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
pub(crate) struct MetadataWorkspace {
    /// Absolute path to the workspace root.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Key for the workspace's node in the `resolution` graph.
    id: MetadataNodeIdFlat,
}

impl MetadataWorkspace {
    pub(crate) fn new(path: PortablePathBuf, id: MetadataNodeIdFlat) -> Self {
        Self { path, id }
    }
}

/// Info for looking up workspace members, most information is stored in the node behind `id`
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
pub(crate) struct MetadataWorkspaceMember {
    /// Package name
    name: PackageName,
    /// Absolute path to the member
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// Key for the package's node in the `resolve` graph
    id: MetadataNodeIdFlat,
}

impl MetadataWorkspaceMember {
    /// Construct a workspace member from the local source recorded in the lockfile.
    pub(crate) fn from_locked_package(
        workspace_root: &PortablePathBuf,
        package_id: &PackageId,
    ) -> Option<Self> {
        let path = match &package_id.source {
            Source::Directory(path) | Source::Editable(path) | Source::Virtual(path) => path,
            Source::Registry(_) | Source::Git(..) | Source::Direct(..) | Source::Path(_) => {
                return None;
            }
        };
        Some(Self {
            name: package_id.name.clone(),
            path: normalize_workspace_relative_path(workspace_root, path),
            id: MetadataNodeId::from_package_id(
                workspace_root,
                package_id,
                MetadataNodeKind::Package,
            )
            .to_flat(),
        })
    }
}

/// Information about an importable module.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
struct MetadataModule {
    /// Installed distributions that provide this module.
    owners: Vec<MetadataModuleOwner>,
}

/// An installed distribution that provides an importable module.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, serde::Serialize)]
struct MetadataModuleOwner {
    /// Key in `environment.packages` and, for a matched distribution, `resolution`.
    package_id: MetadataNodeIdFlat,
}

/// A node in the metadata report.
///
/// There are 6 kinds of nodes:
///
/// * workspaces: `workspace+/workspace`
/// * scripts:    `script+/workspace/script.py`
/// * packages:   `mypackage==1.0.0@registry+https://pypi.org/simple`
/// * extras:     `mypackage[myextra]==1.0.0@registry+https://pypi.org/simple`
/// * groups:     `mypackage:mygroup==1.0.0@registry+https://pypi.org/simple`
/// * build:      `mypackage(build)==1.0.0@registry+https://pypi.org/simple`
///
/// Workspace and script nodes are special cases that only ever exist in the root of the graph.
///
/// A workspace node is only ever used to hang `dependency-groups` off of, to represent the fact
/// that workspaces can define groups that aren't otherwise associated with any package
/// (in this way there's technically two kinds of group nodes, since this changes their id format).
///
/// A script node is basically just a package, but, it's a script so it's identified by path
/// instead of name/version.
///
/// Build nodes are stubbed out, but never actually used yet, so they're under-defined.
///
///
/// # What's an Edge?
///
/// Strictly speaking the only edges of the graph are the `dependencies` field of each node.
/// These are the things that must be installed for the node's requirements to be satisfied
/// (possibly qualified by a marker).
///
/// `optional-dependencies`, `dependency-groups` and `build-system` define things that *look*
/// like edges but aren't really -- there is no dependency from `mypackage` to
/// `mypackage[extra]` or `mypackage:group`. There *is* a dependency from `mypackage[extra]`
/// to `mypackage`, and that is expressed by including `mypackage` in the `dependencies` of
/// `mypackage[extra]`.
///
/// The `optional_dependencies` entry on a `mypackage` node is essentially just a listing
/// that the `mypackage[extra]` node *exists*. In this way if `mypackage` is a workspace
/// member then `mypackage`, `mypackage[extra]`, and `mypackage:group` are all equally "roots"
/// of the dependency graph (and arguably `workspace` isn't a root at all even though
/// `workspace:group` is).
///
///
/// # Simple Example
///
/// A package like this:
///
/// ```toml
/// [project]
/// name = "mypackage"
/// version = 1.0.0
///
/// dependencies = ["httpx"]
///
/// [project.optional-dependencies]
/// cli = ["rich"]
///
/// [dependency-groups]
/// dev = ["typing-extensions"]
///
/// [build-system]
/// requires = ["hatchling"]
/// ```
///
/// will get 4 nodes with the following edges (Version and Source omitted here for brevity):
///
/// * `mypackage`
///   * `httpx`
/// * `mypackage(build)`
///   * `hatchling`
/// * `mypackage[cli]`
///   * `mypackage`
///   * `rich`
/// * `mypackage:dev`
///   * `typing-extensions`
///
/// Note that `mypackage[cli]` has a dependency edge on `mypackage` while `mypackage:dev` does not.
/// This is because `mypackage[cli]` is fundamentally an augmentation of `mypackage` while `mypackage:dev`
/// is just a list of packages that happens to be defined by `mypackage`'s pyproject.toml.
///
/// ---------
///
/// Workspace nodes and script nodes
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MetadataNode {
    /// A unique id for this node that will be used to refer to it
    #[serde(flatten)]
    id: MetadataNodeId,
    /// Dependencies of this node (the edges of The Graph)
    dependencies: Vec<MetadataDependency>,
    /// Extras
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    optional_dependencies: Vec<MetadataExtra>,
    /// Groups
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    dependency_groups: Vec<MetadataGroup>,
    /// The latest known version of this package, when requested by the caller.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    latest_version: Option<Version>,
    /// Info about building the package
    #[serde(skip_serializing_if = "Option::is_none", default)]
    build_system: Option<MetadataBuildSystem>,
    /// The source distribution found
    #[serde(skip_serializing_if = "Option::is_none", default)]
    sdist: Option<MetadataSourceDist>,
    /// Wheels we found
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minItems" = 1)))]
    wheels: Vec<MetadataWheel>,
}

impl MetadataNode {
    pub(crate) fn new(id: MetadataNodeId) -> Self {
        Self {
            id,
            dependencies: Vec::new(),
            dependency_groups: Vec::new(),
            optional_dependencies: Vec::new(),
            latest_version: None,
            wheels: Vec::new(),
            build_system: None,
            sdist: None,
        }
    }

    pub(crate) fn from_package_id(
        workspace_root: &PortablePathBuf,
        id: &PackageId,
        kind: MetadataNodeKind,
    ) -> Self {
        Self::new(MetadataNodeId::from_package_id(workspace_root, id, kind))
    }

    fn from_script(path: PortablePathBuf, dependencies: Vec<MetadataDependency>) -> Self {
        let mut node = Self::new(MetadataNodeId::from_script(path));
        node.dependencies = dependencies;
        node
    }

    fn from_workspace(path: PortablePathBuf, dependency_groups: Vec<MetadataGroup>) -> Self {
        let mut node = Self::new(MetadataNodeId::from_workspace(path));
        node.dependency_groups = dependency_groups;
        node
    }

    fn from_workspace_group(
        path: PortablePathBuf,
        group: GroupName,
        dependencies: Vec<MetadataDependency>,
    ) -> Self {
        let mut node = Self::new(MetadataNodeId::from_workspace_group(path, group));
        node.dependencies = dependencies;
        node
    }

    fn add_dependency(
        &mut self,
        workspace_root: &PortablePathBuf,
        dependency: &Dependency,
        parent_reachability: MarkerTree,
    ) {
        let mut marker = dependency.simplified_marker.as_simplified_marker_tree();
        marker = marker.and(parent_reachability);
        let marker = marker.try_to_string();
        let extras = dependency.extra();
        if extras.is_empty() {
            let id = MetadataNodeId::from_package_id(
                workspace_root,
                &dependency.package_id,
                MetadataNodeKind::Package,
            );
            self.dependencies.push(MetadataDependency {
                id: id.to_flat(),
                marker,
            });
            return;
        }
        for extra in extras {
            let id = MetadataNodeId::from_package_id(
                workspace_root,
                &dependency.package_id,
                MetadataNodeKind::Extra(extra.clone()),
            );
            self.dependencies.push(MetadataDependency {
                id: id.to_flat(),
                marker: marker.clone(),
            });
        }
    }

    pub(crate) fn add_resolution_dependency(
        &mut self,
        id: MetadataNodeIdFlat,
        marker: Option<MetadataMarker>,
    ) {
        self.dependencies.push(MetadataDependency { id, marker });
    }

    pub(crate) fn add_optional_dependency(&mut self, name: ExtraName, id: MetadataNodeIdFlat) {
        self.optional_dependencies.push(MetadataExtra { name, id });
    }

    pub(crate) fn add_dependency_group(&mut self, name: GroupName, id: MetadataNodeIdFlat) {
        self.dependency_groups.push(MetadataGroup { name, id });
    }

    pub(crate) fn set_latest_version(&mut self, version: Option<Version>) {
        self.latest_version = version;
    }

    pub(crate) fn set_wheels_from_package(
        &mut self,
        workspace_root: &PortablePathBuf,
        package: &Package,
    ) {
        self.wheels = package
            .wheels
            .iter()
            .map(|wheel| MetadataWheel::from_wheel(workspace_root, wheel))
            .collect();
    }

    pub(crate) fn normalize_resolution(&mut self) {
        self.dependencies.sort();
        self.dependencies.dedup();
        self.optional_dependencies.sort();
        self.optional_dependencies.dedup();
        self.dependency_groups.sort();
        self.dependency_groups.dedup();
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum MetadataWorkspaceNodeKind {
    Workspace,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum MetadataWorkspaceGroupNodeKind {
    Group(GroupName),
}
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum MetadataScriptNodeKind {
    Script,
}

fn root_dependencies<'lock>(
    workspace_root: &PortablePathBuf,
    lock: &'lock Lock,
    requirements: impl IntoIterator<Item = &'lock Requirement>,
) -> Vec<MetadataDependency> {
    let mut dependencies = Vec::new();

    // Root requirements retain names, extras, and markers rather than resolved package IDs. Match
    // them to the locked packages using the same name and fork-marker logic as lock export.
    for requirement in requirements {
        for package in lock
            .packages()
            .iter()
            .filter(|package| package.name() == &requirement.name)
        {
            let Some(marker) = lock.root_requirement_marker(requirement, package) else {
                continue;
            };

            let marker = marker.try_to_string();
            let mut has_extra_node = false;
            for extra in requirement
                .extras
                .iter()
                .filter(|extra| package.optional_dependencies.contains_key(*extra))
            {
                let id = MetadataNodeId::from_package_id(
                    workspace_root,
                    &package.id,
                    MetadataNodeKind::Extra(extra.clone()),
                );
                dependencies.push(MetadataDependency {
                    id: id.to_flat(),
                    marker: marker.clone(),
                });
                has_extra_node = true;
            }

            if !has_extra_node {
                let id = MetadataNodeId::from_package_id(
                    workspace_root,
                    &package.id,
                    MetadataNodeKind::Package,
                );
                dependencies.push(MetadataDependency {
                    id: id.to_flat(),
                    marker,
                });
            }
        }
    }

    dependencies
}

/// Determine the standalone reachability marker for every package-derived metadata node.
///
/// Dependency markers in the lock are simplified under the conditions required to reach their
/// parent. Metadata consumers evaluate each edge marker independently, so restore those conditions
/// by propagating markers from the metadata graph's entry points.
fn metadata_reachability<'lock>(
    workspace_root: &PortablePathBuf,
    members: impl Iterator<Item = &'lock Package>,
    lock: &'lock Lock,
) -> BTreeMap<MetadataNodeIdFlat, MarkerTree> {
    let mut reachability = BTreeMap::new();
    let mut queue = VecDeque::new();
    let always = MarkerTree::TRUE;

    for package in members {
        add_metadata_reachability(
            workspace_root,
            &mut reachability,
            &mut queue,
            package,
            MetadataNodeKind::Package,
            always,
        );
        for extra in package.optional_dependencies.keys() {
            add_metadata_reachability(
                workspace_root,
                &mut reachability,
                &mut queue,
                package,
                MetadataNodeKind::Extra(extra.clone()),
                always,
            );
        }
        for group in package.dependency_groups.keys() {
            add_metadata_reachability(
                workspace_root,
                &mut reachability,
                &mut queue,
                package,
                MetadataNodeKind::Group(group.clone()),
                always,
            );
        }
    }

    for requirement in lock
        .requirements()
        .iter()
        .chain(lock.dependency_groups().values().flatten())
    {
        for package in lock
            .packages()
            .iter()
            .filter(|package| package.name() == &requirement.name)
        {
            let Some(marker) = lock.root_requirement_marker(requirement, package) else {
                continue;
            };
            let mut has_extra_node = false;
            for extra in requirement
                .extras
                .iter()
                .filter(|extra| package.optional_dependencies.contains_key(*extra))
            {
                add_metadata_reachability(
                    workspace_root,
                    &mut reachability,
                    &mut queue,
                    package,
                    MetadataNodeKind::Extra(extra.clone()),
                    marker,
                );
                has_extra_node = true;
            }
            if !has_extra_node {
                add_metadata_reachability(
                    workspace_root,
                    &mut reachability,
                    &mut queue,
                    package,
                    MetadataNodeKind::Package,
                    marker,
                );
            }
        }
    }

    while let Some((package, kind)) = queue.pop_front() {
        let id =
            MetadataNodeId::from_package_id(workspace_root, &package.id, kind.clone()).to_flat();
        let Some(parent_reachability) = reachability.get(&id).copied() else {
            continue;
        };

        if matches!(kind, MetadataNodeKind::Extra(_)) {
            add_metadata_reachability(
                workspace_root,
                &mut reachability,
                &mut queue,
                package,
                MetadataNodeKind::Package,
                parent_reachability,
            );
        }

        let dependencies: &[Dependency] = match &kind {
            MetadataNodeKind::Package => package.dependencies.as_slice(),
            MetadataNodeKind::Extra(extra) => package
                .optional_dependencies
                .get(extra)
                .map_or(&[], Vec::as_slice),
            MetadataNodeKind::Group(group) => package
                .dependency_groups
                .get(group)
                .map_or(&[], Vec::as_slice),
            MetadataNodeKind::Build => &[],
        };
        for dependency in dependencies {
            let mut dependency_reachability =
                dependency.simplified_marker.as_simplified_marker_tree();
            dependency_reachability = dependency_reachability.and(parent_reachability);
            let dependency_package = lock.package(dependency.index);
            if dependency.extra.is_empty() {
                add_metadata_reachability(
                    workspace_root,
                    &mut reachability,
                    &mut queue,
                    dependency_package,
                    MetadataNodeKind::Package,
                    dependency_reachability,
                );
            } else {
                for extra in &dependency.extra {
                    add_metadata_reachability(
                        workspace_root,
                        &mut reachability,
                        &mut queue,
                        dependency_package,
                        MetadataNodeKind::Extra(extra.clone()),
                        dependency_reachability,
                    );
                }
            }
        }
    }

    reachability
}

fn add_metadata_reachability<'lock>(
    workspace_root: &PortablePathBuf,
    reachability: &mut BTreeMap<MetadataNodeIdFlat, MarkerTree>,
    queue: &mut VecDeque<(&'lock Package, MetadataNodeKind)>,
    package: &'lock Package,
    kind: MetadataNodeKind,
    marker: MarkerTree,
) {
    let id = MetadataNodeId::from_package_id(workspace_root, &package.id, kind.clone()).to_flat();
    let changed = if let Some(existing) = reachability.get_mut(&id) {
        let previous = *existing;
        *existing = existing.or(marker);
        *existing != previous
    } else {
        reachability.insert(id, marker);
        true
    };
    if changed {
        queue.push_back((package, kind));
    }
}

/// The unique key for every node in the graph.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum MetadataNodeId {
    Package(MetadataPackageNodeId),
    Script(MetadataScriptNodeId),
    Workspace(MetadataWorkspaceNodeId),
    WorkspaceGroup(MetadataWorkspaceGroupNodeId),
}

/// The unique key for a package-derived node.
///
/// (It's not entirely clear to me that two nodes can differ only by `source` but it doesn't hurt.)
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MetadataPackageNodeId {
    /// The name of the package
    name: PackageName,
    /// The version of the package, if any could be found (source trees may have no version)
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    version: Option<Version>,
    /// The source of the package (directory, registry, URL...)
    source: MetadataSource,
    /// What kind of node is this?
    kind: MetadataNodeKind,
}

/// The unique key for a script node.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MetadataScriptNodeId {
    kind: MetadataScriptNodeKind,
    /// Absolute path to the script.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
}

/// The unique key for a workspace node.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MetadataWorkspaceNodeId {
    kind: MetadataWorkspaceNodeKind,
    /// Absolute path to the workspace root.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
}

/// The unique key for a dependency group defined on the workspace root.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MetadataWorkspaceGroupNodeId {
    kind: MetadataWorkspaceGroupNodeKind,
    /// Absolute path to the workspace root.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
}

/// This is intended to be an opaque unique id for referring to a node
///
/// It's human readable for convenience but parsing it or relying on it is inadvisable.
type MetadataNodeIdFlat = String;

impl MetadataNodeId {
    fn from_unmanaged_distribution(dist: &InstalledDist) -> Self {
        Self::Package(MetadataPackageNodeId {
            name: dist.name().clone(),
            version: Some(dist.version().clone()),
            source: MetadataSource::Unmanaged {
                unmanaged: PortablePathBuf::from(dist.install_path()),
            },
            kind: MetadataNodeKind::Package,
        })
    }

    pub(crate) fn from_script(path: PortablePathBuf) -> Self {
        Self::Script(MetadataScriptNodeId {
            kind: MetadataScriptNodeKind::Script,
            path,
        })
    }

    pub(crate) fn from_workspace(path: PortablePathBuf) -> Self {
        Self::Workspace(MetadataWorkspaceNodeId {
            kind: MetadataWorkspaceNodeKind::Workspace,
            path,
        })
    }

    pub(crate) fn from_workspace_group(path: PortablePathBuf, group: GroupName) -> Self {
        Self::WorkspaceGroup(MetadataWorkspaceGroupNodeId {
            kind: MetadataWorkspaceGroupNodeKind::Group(group),
            path,
        })
    }

    pub(crate) fn from_package_id(
        workspace_root: &PortablePathBuf,
        id: &PackageId,
        kind: MetadataNodeKind,
    ) -> Self {
        let name = id.name.clone();
        let version = id.version.clone();
        let source = MetadataSource::from_source(workspace_root, id.source.clone());

        Self::Package(MetadataPackageNodeId {
            name,
            version,
            source,
            kind,
        })
    }

    fn as_package(&self) -> Option<&MetadataPackageNodeId> {
        match self {
            Self::Package(package) => Some(package),
            Self::Script(_) | Self::Workspace(_) | Self::WorkspaceGroup(_) => None,
        }
    }

    pub(crate) fn to_flat(&self) -> MetadataNodeIdFlat {
        self.to_string()
    }
}

impl Display for MetadataNodeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Package(package) => match &package.version {
                Some(version) => write!(
                    f,
                    "{}{}=={version}@{}",
                    package.name, package.kind, package.source
                ),
                None => write!(f, "{}{}@{}", package.name, package.kind, package.source),
            },
            Self::Script(script) => write!(f, "script+{}", script.path),
            Self::Workspace(workspace) => write!(f, "workspace+{}", workspace.path),
            Self::WorkspaceGroup(group) => {
                let MetadataWorkspaceGroupNodeKind::Group(name) = &group.kind;
                write!(f, "workspace+{}:{name}", group.path)
            }
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct MetadataDependency {
    id: MetadataNodeIdFlat,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    marker: Option<MetadataMarker>,
}

type MetadataMarker = String;

/// The kind a node can have in the dependency graph
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MetadataNodeKind {
    /// The node is the package itself
    /// its edges are `project.dependencies`
    Package,
    /// The node is for building the package's sdist into a wheel
    /// its edges are `build-system.requires`
    #[expect(dead_code)]
    Build,
    /// The node is for an extra defined on the package
    /// its edges are `project.optional-dependencies.myextra`
    Extra(ExtraName),
    /// The node is for a dependency-group defined on the package
    /// its edges are `dependency-groups.mygroup`
    Group(GroupName),
}

impl Display for MetadataNodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Don't apply any special decoration, this is the default
            Self::Package => Ok(()),
            Self::Build => f.write_str("(build)"),
            Self::Extra(extra_name) => write!(f, "[{extra_name}]"),
            Self::Group(group_name) => write!(f, ":{group_name}"),
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged, rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
enum MetadataSource {
    Registry {
        registry: MetadataRegistrySource,
    },
    Git {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        git: MetadataSourceUrl,
    },
    Direct {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: MetadataSourceUrl,
        #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
        subdirectory: Option<PortablePathBuf>,
    },
    Path {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        path: PortablePathBuf,
    },
    Directory {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        directory: PortablePathBuf,
    },
    Editable {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        editable: PortablePathBuf,
    },
    Virtual {
        r#virtual: PortablePathBuf,
    },
    /// An unmanaged distribution found installed in the environment, identified by its metadata path.
    Unmanaged {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        unmanaged: PortablePathBuf,
    },
}

impl Display for MetadataSource {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Registry {
                registry: MetadataRegistrySource::Url(url),
            }
            | Self::Git { git: url }
            | Self::Direct { url, .. } => {
                if let Some(digest) = &url.digest {
                    write!(f, "{}-hash+{digest}", self.name())
                } else {
                    write!(f, "{}+{}", self.name(), url.url)
                }
            }
            Self::Registry {
                registry: MetadataRegistrySource::Path(path),
            }
            | Self::Path { path }
            | Self::Directory { directory: path }
            | Self::Editable { editable: path }
            | Self::Virtual { r#virtual: path }
            | Self::Unmanaged { unmanaged: path } => {
                write!(f, "{}+{}", self.name(), path)
            }
        }
    }
}

impl MetadataSource {
    fn name(&self) -> &str {
        match self {
            Self::Registry { .. } => "registry",
            Self::Git { .. } => "git",
            Self::Direct { .. } => "direct",
            Self::Path { .. } => "path",
            Self::Directory { .. } => "directory",
            Self::Editable { .. } => "editable",
            Self::Virtual { .. } => "virtual",
            Self::Unmanaged { .. } => "unmanaged",
        }
    }
}

impl MetadataSource {
    fn from_source(workspace_root: &PortablePathBuf, source: Source) -> Self {
        match source {
            Source::Registry(source) => match source {
                RegistrySource::Url(url) => Self::Registry {
                    registry: MetadataRegistrySource::Url(MetadataSourceUrl::new(url, None)),
                },
                RegistrySource::Path(path) => Self::Registry {
                    registry: MetadataRegistrySource::Path(normalize_workspace_relative_path(
                        workspace_root,
                        &path,
                    )),
                },
            },
            Source::Git(url, _) => Self::Git {
                git: MetadataSourceUrl::new(url, None),
            },
            Source::Direct(url, DirectSource { subdirectory }) => Self::Direct {
                url: MetadataSourceUrl::new(url, subdirectory.as_deref()),
                subdirectory: subdirectory
                    .map(|path| normalize_workspace_relative_path(workspace_root, &path)),
            },
            Source::Path(path) => Self::Path {
                path: normalize_workspace_relative_path(workspace_root, &path),
            },
            Source::Directory(path) => Self::Directory {
                directory: normalize_workspace_relative_path(workspace_root, &path),
            },
            Source::Editable(path) => Self::Editable {
                editable: normalize_workspace_relative_path(workspace_root, &path),
            },
            Source::Virtual(path) => Self::Virtual {
                r#virtual: normalize_workspace_relative_path(workspace_root, &path),
            },
        }
    }
}

fn normalize_workspace_relative_path(
    workspace_root: &PortablePathBuf,
    maybe_rel: &Path,
) -> PortablePathBuf {
    if maybe_rel.is_empty() || maybe_rel == Path::new(".") {
        // Reuse the root path without appending a trailing separator or `.`.
        workspace_root.clone()
    } else if maybe_rel.is_absolute() {
        PortablePathBuf::from(maybe_rel)
    } else {
        PortablePathBuf::from(workspace_root.as_ref().join(maybe_rel).as_path())
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
enum MetadataRegistrySource {
    /// Ex) `https://pypi.org/simple`
    Url(#[cfg_attr(feature = "schemars", schemars(with = "String"))] MetadataSourceUrl),
    /// Ex) `/path/to/local/index`
    Path(PortablePathBuf),
}

/// The locked URL used as a source address, with a digest for opaque graph references.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(transparent)]
struct MetadataSourceUrl {
    url: UrlString,
    #[serde(skip)]
    digest: Option<Box<blake3::Hash>>,
}

impl MetadataSourceUrl {
    fn new(url: UrlString, subdirectory: Option<&Path>) -> Self {
        let value = url.as_ref();
        let has_userinfo = value.contains('@')
            && !url
                .to_url()
                .is_ok_and(|url| url.username().is_empty() && url.password().is_none());
        let digest = if subdirectory.is_some() || value.contains(['?', '#']) || has_userinfo {
            let mut hasher = blake3::Hasher::new();
            hasher.update(value.as_bytes());
            if let Some(subdirectory) = subdirectory {
                // Separate the URL and archive path with a byte absent from UTF-8.
                hasher.update(&[0xff]);
                let path: std::path::PathBuf = subdirectory.components().collect();
                hasher.update(PortablePath::from(path.as_path()).to_string().as_bytes());
            }
            Some(Box::new(hasher.finalize()))
        } else {
            None
        };
        Self { url, digest }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged, rename_all = "snake_case")]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
enum MetadataSourceDist {
    Url {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: UrlString,
        #[serde(flatten)]
        metadata: MetadataSourceDistMetadata,
    },
    Path {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        path: PortablePathBuf,
        #[serde(flatten)]
        metadata: MetadataSourceDistMetadata,
    },
    Metadata {
        #[serde(flatten)]
        metadata: MetadataSourceDistMetadata,
    },
}

impl MetadataSourceDist {
    fn from_sdist(workspace_root: &PortablePathBuf, sdist: &SourceDist) -> Self {
        match sdist {
            SourceDist::Url { url, metadata } => Self::Url {
                url: url.clone(),
                metadata: MetadataSourceDistMetadata::from_sdist(metadata),
            },
            SourceDist::Path { path, metadata } => Self::Path {
                path: normalize_workspace_relative_path(workspace_root, path),
                metadata: MetadataSourceDistMetadata::from_sdist(metadata),
            },
            SourceDist::Metadata { metadata } => Self::Metadata {
                metadata: MetadataSourceDistMetadata::from_sdist(metadata),
            },
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
struct MetadataSourceDistMetadata {
    /// A hash of the source distribution.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minProperties" = 1)))]
    #[cfg_attr(feature = "schemars", schemars(with = "BTreeMap<String, Hash>"))]
    hashes: BTreeMap<HashAlgorithm, Hash>,
    /// The size of the source distribution in bytes.
    ///
    /// This is only present for source distributions that come from registries.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    size: Option<u64>,
    /// The upload time of the source distribution.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    upload_time: Option<jiff::Timestamp>,
}

/// The name of a hash algorithm ("sha256", "blake2b", "md5", etc)
type HashAlgorithm = String;
/// A hex encoded digest of the file
type Hash = String;

/// Oh you wanted a hash map? No this is the hashes map, a sorted map of hashes!
///
/// We prefer matching PEP 691 (JSON-based Simple API for Python) here for future-proofing
/// and convenience of consumption.
fn hashes_map(hash: &HashDigest) -> BTreeMap<HashAlgorithm, Hash> {
    Some((hash.algorithm().to_string(), hash.digest().to_string()))
        .into_iter()
        .collect()
}

impl MetadataSourceDistMetadata {
    fn from_sdist(sdist: &SourceDistMetadata) -> Self {
        Self {
            hashes: sdist.hash.as_ref().map(hashes_map).unwrap_or_default(),
            size: sdist.size,
            upload_time: sdist.upload_time,
        }
    }
}
/// A locked wheel. Its URL or path, when known, records the original location.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(deny_unknown_fields))]
#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
enum MetadataWheel {
    Url {
        #[cfg_attr(feature = "schemars", schemars(with = "String"))]
        url: UrlString,
        #[serde(flatten)]
        metadata: MetadataWheelMetadata,
    },
    Path {
        path: PortablePathBuf,
        #[serde(flatten)]
        metadata: MetadataWheelMetadata,
    },
    Filename {
        #[serde(flatten)]
        metadata: MetadataWheelMetadata,
    },
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
struct MetadataWheelMetadata {
    /// A hash of the built distribution.
    ///
    /// This is only present for wheels that come from registries and direct
    /// URLs. Wheels from git or path dependencies do not have hashes
    /// associated with them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    #[cfg_attr(feature = "schemars", schemars(extend("minProperties" = 1)))]
    #[cfg_attr(feature = "schemars", schemars(with = "BTreeMap<String, Hash>"))]
    hashes: BTreeMap<HashAlgorithm, Hash>,
    /// The size of the built distribution in bytes.
    ///
    /// This is only present for wheels that come from registries.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    size: Option<u64>,
    /// The upload time of the built distribution.
    ///
    /// This is only present for wheels that come from registries.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[cfg_attr(feature = "schemars", schemars(with = "Option<String>"))]
    upload_time: Option<jiff::Timestamp>,
    /// The filename of the wheel.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    filename: WheelFilename,
}

impl MetadataWheel {
    fn from_wheel(workspace_root: &PortablePathBuf, wheel: &Wheel) -> Self {
        let metadata = MetadataWheelMetadata {
            hashes: wheel.hash.as_ref().map(hashes_map).unwrap_or_default(),
            size: wheel.size,
            upload_time: wheel.upload_time,
            filename: wheel.filename.clone(),
        };
        match &wheel.url {
            WheelWireSource::Url { url } => Self::Url {
                url: url.clone(),
                metadata,
            },
            WheelWireSource::Path { path } => Self::Path {
                path: normalize_workspace_relative_path(workspace_root, path),
                metadata,
            },
            WheelWireSource::Filename { .. } => Self::Filename { metadata },
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct MetadataExtra {
    name: ExtraName,
    id: MetadataNodeIdFlat,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct MetadataGroup {
    name: GroupName,
    id: MetadataNodeIdFlat,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
struct MetadataBuildSystem {
    /// The `build-backend` specified in the pyproject.toml
    build_backend: String,
    id: MetadataNodeIdFlat,
}

/// Conflicts
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
struct MetadataConflicts {
    sets: Vec<MetadataConflictSet>,
}

impl MetadataConflicts {
    fn from_conflicts(
        members: &[MetadataWorkspaceMember],
        resolve: &BTreeMap<MetadataNodeIdFlat, MetadataNode>,
        conflicts: &Conflicts,
    ) -> Self {
        Self {
            sets: conflicts
                .iter()
                .map(|set| MetadataConflictSet::from_conflicts(members, resolve, set))
                .collect(),
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
struct MetadataConflictSet {
    items: Vec<MetadataConflictItem>,
}

impl MetadataConflictSet {
    fn from_conflicts(
        members: &[MetadataWorkspaceMember],
        resolve: &BTreeMap<MetadataNodeIdFlat, MetadataNode>,
        set: &ConflictSet,
    ) -> Self {
        Self {
            items: set
                .iter()
                .map(|item| MetadataConflictItem::from_conflicts(members, resolve, item))
                .collect(),
        }
    }
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
struct MetadataConflictItem {
    /// Name of the workspace member involved in the conflict.
    package: PackageName,
    kind: MetadataConflictKind,
    /// Key of the corresponding node in `resolution`, when present.
    id: Option<MetadataNodeIdFlat>,
}

impl MetadataConflictItem {
    fn from_conflicts(
        members: &[MetadataWorkspaceMember],
        resolve: &BTreeMap<MetadataNodeIdFlat, MetadataNode>,
        item: &ConflictItem,
    ) -> Self {
        let kind = MetadataConflictKind::from_conflicts(item.kind());
        let id = members
            .iter()
            .find(|member| &member.name == item.package())
            .and_then(|member| {
                let package_id = resolve.get(&member.id)?.id.as_package()?;
                let id = MetadataNodeId::Package(MetadataPackageNodeId {
                    kind: kind.to_node_kind(),
                    ..package_id.clone()
                });
                Some(id.to_flat())
            });
        Self {
            package: item.package().clone(),
            kind,
            id,
        }
    }
}

/// The preview metadata format represents a project conflict as `"Project"`,
/// a group as `{"Group": "name"}` and an extra as `{"Extra": "name"}`.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, serde::Serialize)]
enum MetadataConflictKind {
    Group(GroupName),
    Extra(ExtraName),
    Project,
}

impl MetadataConflictKind {
    fn from_conflicts(item: &ConflictKind) -> Self {
        match item {
            ConflictKind::Extra(name) => Self::Extra(name.clone()),
            ConflictKind::Group(name) => Self::Group(name.clone()),
            ConflictKind::Project => Self::Project,
        }
    }

    fn to_node_kind(&self) -> MetadataNodeKind {
        match self {
            Self::Group(name) => MetadataNodeKind::Group(name.clone()),
            Self::Extra(name) => MetadataNodeKind::Extra(name.clone()),
            Self::Project => MetadataNodeKind::Package,
        }
    }
}

/// The source of the metadata graph's workspace or script entry points.
#[derive(Clone, Copy)]
enum MetadataTarget<'a> {
    Workspace(&'a Path),
    Script(&'a Path),
}

impl<'a> MetadataTarget<'a> {
    fn workspace_root(self) -> &'a Path {
        match self {
            Self::Workspace(root) => root,
            Self::Script(path) => path.parent().unwrap_or_else(|| Path::new("")),
        }
    }
}

impl Metadata {
    /// Construct [`Metadata`] for a workspace from a uv lockfile.
    ///
    /// Relative package paths are resolved against `workspace_root`. Script lockfiles are treated
    /// as workspaces because they do not identify the original script.
    pub fn from_lockfile(
        workspace_root: &Path,
        lock: &Lock,
        output_version: MetadataOutputVersion,
    ) -> Self {
        Self::from_lock_target(
            MetadataTarget::Workspace(workspace_root),
            lock,
            output_version,
        )
    }

    /// Construct [`Metadata`] for a script from a uv lockfile.
    pub fn from_script(
        script_path: &Path,
        lock: &Lock,
        output_version: MetadataOutputVersion,
    ) -> Self {
        Self::from_lock_target(MetadataTarget::Script(script_path), lock, output_version)
    }

    fn from_lock_target(
        target: MetadataTarget<'_>,
        lock: &Lock,
        output_version: MetadataOutputVersion,
    ) -> Self {
        let mut resolve = BTreeMap::new();
        let workspace_root = PortablePathBuf::from(target.workspace_root());
        let workspace_packages = lock.packages().iter().filter(|package| match target {
            MetadataTarget::Workspace(_) => lock.is_workspace_member(package),
            MetadataTarget::Script(_) => false,
        });
        let reachability = metadata_reachability(&workspace_root, workspace_packages.clone(), lock);
        let members = workspace_packages
            .filter_map(|package| {
                MetadataWorkspaceMember::from_locked_package(&workspace_root, &package.id)
            })
            .collect::<Vec<_>>();

        for lock_package in lock.packages() {
            let mut meta_package = MetadataNode::from_package_id(
                &workspace_root,
                &lock_package.id,
                MetadataNodeKind::Package,
            );
            let package_reachability = reachability
                .get(&meta_package.id.to_flat())
                .copied()
                .unwrap_or(MarkerTree::FALSE);

            // Direct dependencies go on the package node
            for dependency in &lock_package.dependencies {
                meta_package.add_dependency(&workspace_root, dependency, package_reachability);
            }

            // Extras get their own nodes
            for (extra, dependencies) in &lock_package.optional_dependencies {
                let mut meta_extra = MetadataNode::from_package_id(
                    &workspace_root,
                    &lock_package.id,
                    MetadataNodeKind::Extra(extra.clone()),
                );
                let extra_reachability = reachability
                    .get(&meta_extra.id.to_flat())
                    .copied()
                    .unwrap_or(MarkerTree::FALSE);
                // Extras always depend on the base package
                meta_extra.dependencies.push(MetadataDependency {
                    id: meta_package.id.to_flat(),
                    marker: None,
                });
                for dependency in dependencies {
                    meta_extra.add_dependency(&workspace_root, dependency, extra_reachability);
                }

                meta_package.optional_dependencies.push(MetadataExtra {
                    name: extra.clone(),
                    id: meta_extra.id.to_flat(),
                });

                resolve.insert(meta_extra.id.to_flat(), meta_extra);
            }

            // Groups get their own nodes
            for (group, dependencies) in &lock_package.dependency_groups {
                let mut meta_group = MetadataNode::from_package_id(
                    &workspace_root,
                    &lock_package.id,
                    MetadataNodeKind::Group(group.clone()),
                );
                let group_reachability = reachability
                    .get(&meta_group.id.to_flat())
                    .copied()
                    .unwrap_or(MarkerTree::FALSE);
                // Groups *do not* depend on the base package, so don't add that
                for dependency in dependencies {
                    meta_group.add_dependency(&workspace_root, dependency, group_reachability);
                }

                meta_package.dependency_groups.push(MetadataGroup {
                    name: group.clone(),
                    id: meta_group.id.to_flat(),
                });

                resolve.insert(meta_group.id.to_flat(), meta_group);
            }

            // Record sdist/wheel information
            if let Some(sdist) = &lock_package.sdist {
                meta_package.sdist = Some(MetadataSourceDist::from_sdist(&workspace_root, sdist));
            }

            meta_package.set_wheels_from_package(&workspace_root, lock_package);

            resolve.insert(meta_package.id.to_flat(), meta_package);
        }

        let root = match target {
            MetadataTarget::Script(path) => {
                let path = PortablePathBuf::from(path);
                let node = MetadataNode::from_script(
                    path.clone(),
                    root_dependencies(&workspace_root, lock, lock.requirements()),
                );
                let id = node.id.to_flat();
                resolve.insert(id.clone(), node);
                MetadataRoot::Script(MetadataScript::new(path, id))
            }
            MetadataTarget::Workspace(_) => {
                let mut dependency_groups = Vec::new();
                for (group, requirements) in lock.dependency_groups() {
                    let node = MetadataNode::from_workspace_group(
                        workspace_root.clone(),
                        group.clone(),
                        root_dependencies(&workspace_root, lock, requirements),
                    );
                    let id = node.id.to_flat();
                    resolve.insert(id.clone(), node);
                    dependency_groups.push(MetadataGroup {
                        name: group.clone(),
                        id,
                    });
                }

                let node = MetadataNode::from_workspace(workspace_root.clone(), dependency_groups);
                let id = node.id.to_flat();
                resolve.insert(id.clone(), node);
                MetadataRoot::Workspace(MetadataWorkspace::new(workspace_root.clone(), id))
            }
        };
        let conflicts = MetadataConflicts::from_conflicts(&members, &resolve, &lock.conflicts);

        Self {
            schema: SchemaReport {
                version: output_version,
            },
            conflicts,
            environment: None,
            root,
            modules: BTreeMap::new(),
            workspace_root,
            requires_python: lock.requires_python.clone(),
            members,
            resolution: resolve,
        }
    }

    /// Pair distributions selected from this lockfile with their IDs in the metadata graph.
    pub fn selected_packages<'r>(
        resolution: &'r LockedResolution<'_>,
    ) -> impl Iterator<Item = (&'r ResolvedDist, String)> {
        let root = PortablePathBuf::from(resolution.install_path);
        resolution
            .distributions()
            .filter_map(move |(package, dist)| {
                if matches!(package.id.source, Source::Virtual(_)) {
                    return None;
                }
                let id =
                    MetadataNodeId::from_package_id(&root, &package.id, MetadataNodeKind::Package);
                Some((dist, id.to_flat()))
            })
    }

    /// Return the package node ID for an unmanaged distribution.
    ///
    /// Installed metadata may not identify the original source, such as the registry, so the
    /// ID uses the distribution's metadata path as its source.
    pub fn unmanaged_package_node_id(dist: &InstalledDist) -> String {
        MetadataNodeId::from_unmanaged_distribution(dist).to_flat()
    }

    #[must_use]
    pub fn with_environment(
        mut self,
        environment: &PythonEnvironment,
        packages: impl IntoIterator<Item = (String, InspectedDist)>,
        mut selected_packages: BTreeMap<PackageName, String>,
    ) -> Self {
        selected_packages.retain(|_, id| self.resolution.contains_key(id));
        let packages = packages
            .into_iter()
            .map(
                |(
                    id,
                    InspectedDist {
                        dist,
                        selection,
                        module_discovery,
                    },
                )| {
                    let selection = selected_packages.get(dist.name()).zip(selection).map(
                        |(resolution_id, relation)| MetadataInstalledSelection {
                            resolution_id: resolution_id.clone(),
                            relation,
                        },
                    );
                    (
                        id,
                        MetadataInstalledPackage::from_dist(&dist, selection, module_discovery),
                    )
                },
            )
            .collect();
        self.environment = Some(MetadataEnvironment {
            root: PortablePathBuf::from(environment.root()),
            python: PythonReport::from(environment.interpreter()),
            selected_packages,
            packages,
        });
        self
    }

    #[must_use]
    pub fn with_modules(mut self, module_owners: BTreeMap<ModuleName, Vec<String>>) -> Self {
        self.modules = module_owners
            .into_iter()
            .filter_map(|(module, owners)| {
                let owners = owners
                    .into_iter()
                    .filter(|package_id| {
                        self.environment.as_ref().is_some_and(|environment| {
                            environment.packages.contains_key(package_id)
                        })
                    })
                    .map(|package_id| MetadataModuleOwner { package_id })
                    .collect::<Vec<_>>();
                (!owners.is_empty()).then_some((module, MetadataModule { owners }))
            })
            .collect();
        self
    }

    pub fn write_json(&self, writer: impl std::io::Write) -> Result<(), MetadataError> {
        Ok(serde_json::to_writer_pretty(writer, self)?)
    }
}

/// The Python environment inspected by a command.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(serde::Serialize, Debug)]
pub struct EnvironmentReport {
    /// The path to the environment.
    #[cfg_attr(feature = "schemars", schemars(with = "String"))]
    path: PortablePathBuf,
    /// The Python interpreter for the environment.
    python: PythonReport,
}

impl From<&PythonEnvironment> for EnvironmentReport {
    fn from(env: &PythonEnvironment) -> Self {
        Self {
            python: PythonReport::from(env.interpreter()),
            path: env.root().into(),
        }
    }
}

impl EnvironmentReport {
    /// The interpreter in this environment.
    pub fn python(&self) -> &PythonReport {
        &self.python
    }

    pub fn path(&self) -> &Path {
        self.path.as_ref()
    }
    /// Set the path for this environment report.
    #[must_use]
    pub fn with_path(mut self, path: PortablePathBuf) -> Self {
        if let Ok(python_path) = self.python.path().strip_prefix(self.path) {
            let new_path = path.as_ref().to_path_buf().join(python_path);
            self.python = self.python.with_path(new_path.as_path().into());
        }
        self.path = path;
        self
    }
}
