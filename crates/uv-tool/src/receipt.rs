use std::path::Path;

use serde::Deserialize;

use uv_configuration::GitLfsSetting;

use crate::Tool;
use crate::tool::ToolWire;

/// A `uv-receipt.toml` file tracking the installation of a tool.
#[derive(Debug, Clone)]
pub(crate) struct ToolReceipt {
    pub(crate) tool: Tool,
}

impl ToolReceipt {
    /// Parse the receipt, applying the Git default only to legacy PEP 508 requirements.
    pub(crate) fn from_string(
        raw: &str,
        path: &Path,
        git_lfs: &GitLfsSetting,
    ) -> Result<Self, crate::Error> {
        #[derive(Deserialize)]
        struct Receipt {
            tool: ToolWire,
        }
        let receipt: Receipt = toml::from_str(raw)
            .map_err(|err| crate::Error::ReceiptRead(path.to_owned(), Box::new(err)))?;
        Ok(Self {
            tool: Tool::from_wire(receipt.tool, git_lfs)?,
        })
    }

    /// Read a [`ToolReceipt`] from the given path.
    pub(crate) fn from_path(path: &Path, git_lfs: &GitLfsSetting) -> Result<Self, crate::Error> {
        let contents = fs_err::read_to_string(path)?;
        Self::from_string(&contents, path, git_lfs)
    }

    /// Returns the TOML representation of this receipt.
    pub(crate) fn to_toml(&self) -> Result<String, toml_edit::ser::Error> {
        // We construct a TOML document manually instead of going through Serde to enable
        // the use of inline tables.
        let mut doc = toml_edit::DocumentMut::new();
        doc.insert("tool", toml_edit::Item::Table(self.tool.to_toml()?));

        Ok(doc.to_string())
    }
}

impl From<Tool> for ToolReceipt {
    fn from(tool: Tool) -> Self {
        Self { tool }
    }
}
