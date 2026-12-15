/// The changes an installation can make to packages already in the environment.
#[derive(Debug, Clone, Copy)]
pub enum Modifications {
    /// Install what's needed to satisfy the requirements, leaving retained packages untouched.
    Sufficient,
    /// Install missing requirements and mark retained direct requirements as `REQUESTED`.
    /// As in `uv pip install`, keep other packages and their existing markers.
    Additive,
    /// Remove extraneous packages and reconcile `REQUESTED` with the direct requirements.
    Exact,
}
