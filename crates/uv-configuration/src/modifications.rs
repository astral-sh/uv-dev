/// The changes an installation can make to packages already in the environment.
#[derive(Debug, Clone, Copy)]
pub enum Modifications {
    /// Satisfy the requirements and mark direct requirements as `REQUESTED`.
    /// Keep other packages and their existing markers.
    Sufficient,
    /// Remove extraneous packages and reconcile `REQUESTED` with the direct requirements.
    Exact,
}
