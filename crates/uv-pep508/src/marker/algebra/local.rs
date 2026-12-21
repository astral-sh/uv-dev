//! Scoped marker operations that don't publish new marker nodes or representations.
//!
//! Import and query existing marker trees in a temporary arena. All memory and
//! any decisions about how to represent an intermediate range remain local.

use super::{INTERNER, Interner, InternerGuard, NodeId};
use crate::{ExtraOperator, MarkerExpression, MarkerTree, MarkerValueExtra};
use std::{cell::RefCell, marker::PhantomData};
use uv_normalize::ExtraName;

type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

/// A marker in one temporary arena. It cannot be used with the global interner
/// or a different temporary arena.
///
/// ```compile_fail
/// use uv_pep508::marker::local::scope;
/// use uv_pep508::MarkerTree;
/// scope(|a| scope(|b| a.is_disjoint(a.import(MarkerTree::TRUE), b.import(MarkerTree::FALSE))));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Marker<'id>(NodeId, Brand<'id>);

impl Marker<'_> {
    /// Complement all the marker's environments.
    #[must_use]
    pub fn negate(self) -> Self {
        Self(self.0.not(), PhantomData)
    }
    /// Test if the marker is empty.
    pub fn is_false(self) -> bool {
        self.0.is_false()
    }
}

/// Boolean operations local to one invocation of [`scope`].
pub struct Arena<'id>(RefCell<Import<'id>>, Brand<'id>);

struct Import<'a> {
    guard: InternerGuard<'a>,
    map: rustc_hash::FxHashMap<NodeId, NodeId>,
}
impl Import<'_> {
    fn copy(&mut self, node: NodeId) -> NodeId {
        if node.is_complement() {
            return self.copy(node.not()).not();
        }
        if node == NodeId::TRUE || node == NodeId::FALSE {
            return node;
        }
        if let Some(&local) = self.map.get(&node) {
            return local;
        }
        let target = INTERNER.shared.node(node);
        let edges = target.children.map(node, |c| self.copy(c));
        let local = self.guard.create_node(target.var.clone(), edges);
        self.map.insert(node, local);
        local
    }
}

impl<'id> Arena<'id> {
    /// Bring an existing marker into this arena. Shared nodes are copied once.
    pub fn import(&self, tree: MarkerTree) -> Marker<'id> {
        Marker(self.0.borrow_mut().copy(tree.0), PhantomData)
    }
    /// Return the intersection, respecting the same platform exclusions as [`MarkerTree::and`].
    pub fn and(&self, a: Marker<'id>, b: Marker<'id>) -> Marker<'id> {
        let node = a.0.and_trivial(b.0).unwrap_or_else(|| {
            let guard = &mut self.0.borrow_mut().guard;
            let c = guard.and_nontrivial(a.0, b.0);
            guard.canonicalize(c)
        });
        Marker(node, PhantomData)
    }
    /// Use the same test as [`MarkerTree::is_disjoint`].
    pub fn is_disjoint(&self, a: Marker<'id>, b: Marker<'id>) -> bool {
        a.0.is_disjoint_trivial(b.0)
            .unwrap_or_else(|| self.0.borrow_mut().guard.is_disjoint_nontrivial(a.0, b.0))
    }
    /// Remove extras as in [`MarkerTree::without_extras`].
    pub fn without_extras(&self, marker: Marker<'id>) -> Marker<'id> {
        let guard = &mut self.0.borrow_mut().guard;
        let node = guard.without_extras(marker.0);
        Marker(guard.canonicalize(node), PhantomData)
    }

    /// Create a marker testing whether an extra is active.
    pub fn extra(&self, extra: ExtraName) -> Marker<'id> {
        self.expression(MarkerExpression::Extra {
            operator: ExtraOperator::Equal,
            name: MarkerValueExtra::Extra(extra),
        })
    }

    /// Build a comparison in this temporary arena.
    #[must_use]
    pub fn expression(&self, expression: MarkerExpression) -> Marker<'id> {
        Marker(
            self.0.borrow_mut().guard.expression(expression),
            PhantomData,
        )
    }
}

/// Use a fresh arena. Neither the arena nor its markers can escape the callback.
///
/// ```compile_fail
/// use uv_pep508::{marker::local::scope,MarkerTree};
/// let marker=scope(|a|a.import(MarkerTree::TRUE));
/// ```
pub fn scope<R>(callback: impl for<'id> FnOnce(Arena<'id>) -> R) -> R {
    let interner = Interner::default();
    callback(Arena(
        RefCell::new(Import {
            guard: interner.lock(),
            map: rustc_hash::FxHashMap::default(),
        }),
        PhantomData,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_global() {
        let mut markers = vec![MarkerTree::TRUE, MarkerTree::FALSE];
        for s in [
            "sys_platform == 'darwin'",
            "os_name == 'nt'",
            "platform_system == 'Linux'",
            "extra == 'foo' and (os_name in 'posix' or python_version >= '3.9')",
            "python_full_version != '3.13.0.*' and (python_full_version < '3.13.1' or python_version >= '3.14')",
            "python_full_version < '3.14' and python_full_version >= '3.13'",
        ] {
            let m = s.parse::<MarkerTree>().unwrap();
            markers.extend([m, m.negate()]);
        }
        scope(|a| {
            for &p in &markers {
                for &q in &markers {
                    let x = a.import(p);
                    let y = a.import(q);
                    assert!(a.import(p.and(q)) == a.and(x, y), "{p:?} {q:?}");
                    assert_eq!(p.is_disjoint(q), a.is_disjoint(x, y));
                    let extra = "foo".parse().unwrap();
                    let flag = a.extra(extra);
                    assert!(flag == a.import("extra == 'foo'".parse().unwrap()));
                }
            }
        });
    }
}
