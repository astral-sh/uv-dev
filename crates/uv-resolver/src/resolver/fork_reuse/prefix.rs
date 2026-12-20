//! Witness a short path to a previously solved marker region. Every
//! step must demand its package, take its highest compatible prior pin
//! and replay that version's observed transition at this exact marker.
//! Require the final closure to satisfy every term on the path.
mod routes;
use super::Region;
use crate::resolver::{
    DependencySource, Fork, PubGrubDependency, PubGrubPackage, Range, Resolution,
    ResolverEnvironment, ResolverState, VersionFork,
};
use rustc_hash::{FxHashMap, FxHashSet};
use uv_normalize::PackageName;
use uv_pep440::Version;
use uv_pep508::{CanonicalMarkerValueVersion, MarkerTree, MarkerTreeKind};
use uv_types::InstalledPackagesProvider;

type Deps = Vec<(PubGrubPackage, Range<Version>)>;
#[derive(Default)]
pub(in crate::resolver) struct Prefix {
    ancestors: routes::Ancestors,
    scopes: FxHashMap<MarkerTree, Scope>,
    pins: FxHashSet<(MarkerTree, PackageName, Version)>,
}
#[derive(Default)]
struct Scope {
    steps: FxHashMap<(PubGrubPackage, Version), Step>,
    ranked: FxHashMap<PackageName, Vec<Version>>,
    pin_count: usize,
}
enum Step {
    Select(Deps),
    Fork(Vec<(MarkerTree, Deps)>),
    Python(Vec<MarkerTree>),
}
#[derive(Clone, Copy)]
pub(in crate::resolver) enum Action<'a> {
    Select(&'a [PubGrubDependency]),
    Fork(&'a [Fork]),
    Python(&'a [VersionFork]),
}
fn flat(env: &ResolverEnvironment) -> Option<MarkerTree> {
    let k = env.fork_markers()?;
    (k.is_true() || matches!(k.kind(),MarkerTreeKind::Version(m) if m.key()==CanonicalMarkerValueVersion::PythonFullVersion && m.edges().all(|(_,v)|v.is_true() || v.is_false()))).then_some(k)
}
impl Prefix {
    #[inline(never)]
    pub(in crate::resolver) fn record<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        state: &crate::resolver::ForkState<'_>,
        v: &Version,
        action: Action<'_>,
    ) -> Option<()> {
        let package = &state.pubgrub.package_store[state.next];
        let name = package.name_no_root()?;
        let registry = matches!(
            crate::resolver::PackageSource::from_fork(
                package,
                &state.fork_urls,
                &state.fork_indexes
            ),
            crate::resolver::PackageSource::Registry(None)
        );
        if registry == s.workspace_members.contains(name) {
            return None;
        }
        let scope = self.scopes.entry(flat(&state.env)?).or_default();
        let key = (package.clone(), v.clone());
        if scope.steps.contains_key(&key) {
            return None;
        }
        // A group proxy points to a concrete package-group. Other
        // transitions used here cannot introduce a group constraint.
        let deps = |list: &[PubGrubDependency]| {
            list.iter()
                .map(|d| {
                    if d.source != DependencySource::Unspecified
                        || (d.package.group().is_some()
                            && (!package.is_proxy()
                                || package.group() != d.package.group()
                                || package.name() != d.package.name()))
                    {
                        return None;
                    }
                    Some((d.package.clone(), d.version.clone()))
                })
                .collect::<Option<Deps>>()
        };
        let step = match action {
            Action::Select(edges) => Step::Select(deps(edges)?),
            Action::Fork(children) => Step::Fork(
                children
                    .iter()
                    .map(|f| Some((flat(&f.env)?, deps(&f.dependencies)?)))
                    .collect::<Option<_>>()?,
            ),
            Action::Python(fs) => Step::Python(
                fs.iter()
                    .map(|f| {
                        if f.version.is_some() {
                            None
                        } else {
                            flat(&f.env)
                        }
                    })
                    .collect::<Option<_>>()?,
            ),
        };
        scope.steps.insert(key, step);
        self.ancestors.dirty = true;
        Some(())
    }
    pub(super) fn observed(&mut self, m: MarkerTree, r: &Resolution<'_>) {
        self.pins
            .extend(r.nodes.iter().map(|(p, v)| (m, p.name.clone(), v.clone())));
    }
}
impl Scope {
    fn prepare(&mut self, m: MarkerTree, pins: &FxHashSet<(MarkerTree, PackageName, Version)>) {
        if self.pin_count != pins.len() {
            self.ranked.clear();
            for (k, name, v) in pins {
                if !k.is_disjoint(m) {
                    self.ranked.entry(name.clone()).or_default().push(v.clone());
                }
            }
            for list in self.ranked.values_mut() {
                list.sort_unstable_by(|a, b| b.cmp(a));
                list.dedup();
            }
            self.pin_count = pins.len();
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Requirements(indexmap::IndexMap<PubGrubPackage, (Range<Version>, bool)>);
impl Requirements {
    pub(super) fn accepts<'a>(
        &self,
        mut check: impl FnMut(&PubGrubPackage) -> Option<&'a Version>,
    ) -> bool {
        self.0
            .iter()
            .all(|(q, (range, _))| check(q).is_some_and(|v| range.contains(v)))
    }
    fn require(&mut self, q: &PubGrubPackage, range: &Range<Version>) -> Option<()> {
        let (current, _) = self
            .0
            .entry(q.clone())
            .or_insert_with(|| (Range::full(), false));
        *current = current.intersection(range);
        (!current.is_empty()).then_some(())
    }
    fn include(&mut self, p: &PubGrubPackage, v: &Version, edges: &Deps) -> Option<()> {
        self.0
            .insert(p.clone(), (Range::singleton(v.clone()), true));
        for (q, range) in edges {
            self.require(q, range)?;
        }
        Some(())
    }
}
impl Prefix {
    pub(super) fn complete<I: InstalledPackagesProvider>(
        &mut self,
        s: &ResolverState<I>,
        env: &ResolverEnvironment,
        root: &[PubGrubDependency],
        regions: &mut [(MarkerTree, Region)],
    ) -> Option<Vec<Resolution<'static>>> {
        self.routes();
        let mut terms = Requirements::default();
        for dep in root {
            terms.require(&dep.package, &dep.version)?;
        }
        let mut todo = vec![(env.fork_markers()?, terms)];
        let mut out = Vec::new();
        let mut budget = 512usize;
        'next: while let Some((m, mut terms)) = todo.pop() {
            if let Some((_, r)) = regions.iter_mut().find(|(k, _)| *k == m) {
                out.push(r.derive(s, &env.at_observed_marker(m)?, &terms, root)?);
                continue 'next;
            }
            let here = self.scopes.get_mut(&m)?;
            here.prepare(m, &self.pins);
            loop {
                budget = budget.checked_sub(1)?;
                let mut best = None;
                for (q, (range, done)) in &terms.0 {
                    if *done || !self.ancestors.packages.contains(q) {
                        continue;
                    }
                    let Some(v) = here
                        .ranked
                        .get(q.name()?)
                        .and_then(|pins| pins.iter().find(|v| range.contains(v)))
                    else {
                        continue;
                    };
                    if let Some(rule) = here.steps.get(&(q.clone(), v.clone())) {
                        if matches!(rule, Step::Select(_)) {
                            best = Some((q.clone(), v, rule));
                            break;
                        }
                        best.get_or_insert_with(|| (q.clone(), v, rule));
                    }
                }
                let (p, v, rule) = best?;

                match rule {
                    Step::Select(deps) => terms.include(&p, v, deps)?,
                    Step::Fork(forks) => {
                        for (k, deps) in forks {
                            let mut next = terms.clone();
                            next.include(&p, v, deps)?;
                            todo.push((*k, next));
                        }
                        continue 'next;
                    }
                    Step::Python(forks) => {
                        // These splits require a retry in every child.
                        todo.extend(forks.iter().map(|k| (*k, terms.clone())));
                        continue 'next;
                    }
                }
            }
        }
        (!out.is_empty()).then_some(out)
    }
}
