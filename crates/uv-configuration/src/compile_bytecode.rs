/// Whether to compile Python files to bytecode after installation.
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(transparent, inline)
)]
pub struct CompileBytecode(bool);

impl CompileBytecode {
    pub fn is_enabled(self) -> bool {
        self.0
    }
}

impl From<bool> for CompileBytecode {
    fn from(enabled: bool) -> Self {
        Self(enabled)
    }
}

impl std::fmt::Debug for CompileBytecode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}
