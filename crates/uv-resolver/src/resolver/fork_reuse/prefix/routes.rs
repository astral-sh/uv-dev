//! Only decisions that can lead to a split are worth taking early. This
//! approximation combines scopes. Callers must still check each transition
//! in the scope where they use it.
use super::{Prefix, PubGrubPackage, Step};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub(super) struct Ancestors {
    pub(super) packages: FxHashSet<PubGrubPackage>,
    pub(super) dirty: bool,
}
impl Prefix {
    pub(super) fn routes(&mut self) {
        if !self.ancestors.dirty {
            return;
        }
        self.ancestors.dirty = false;
        let keep = &mut self.ancestors.packages;
        keep.clear();
        let mut incoming = FxHashMap::<_, Vec<_>>::default();
        let mut work = Vec::new();
        for scope in self.scopes.values() {
            for ((p, _), step) in &scope.steps {
                if let Step::Select(deps) = step {
                    for (q, _) in deps {
                        incoming.entry(q).or_default().push(p);
                    }
                } else {
                    work.push(p);
                }
            }
        }
        while let Some(q) = work.pop() {
            if keep.insert(q.clone()) {
                work.extend(incoming.remove(&q).into_iter().flatten());
            }
        }
    }
}
