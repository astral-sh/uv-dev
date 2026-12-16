/// Whether uv may modify an externally managed Python installation.
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(transparent)]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(transparent, inline)
)]
pub struct BreakSystemPackages(bool);

impl BreakSystemPackages {
    pub fn is_enabled(self) -> bool {
        self.0
    }
}

impl From<bool> for BreakSystemPackages {
    fn from(enabled: bool) -> Self {
        Self(enabled)
    }
}

impl std::fmt::Debug for BreakSystemPackages {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}
