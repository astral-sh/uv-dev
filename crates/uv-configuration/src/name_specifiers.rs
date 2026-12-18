#[cfg(feature = "schemars")]
use std::borrow::Cow;
use std::str::FromStr;

use uv_normalize::PackageName;

/// A specifier used for (e.g.) pip's `--no-binary` flag.
///
/// This is a superset of the package name format, allowing for special values `:all:` and `:none:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageNameSpecifier {
    All,
    None,
    Package(PackageName),
}

impl FromStr for PackageNameSpecifier {
    type Err = uv_normalize::InvalidNameError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            ":all:" => Ok(Self::All),
            ":none:" => Ok(Self::None),
            _ => Ok(Self::Package(PackageName::from_str(name)?)),
        }
    }
}

impl<'de> serde::Deserialize<'de> for PackageNameSpecifier {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = PackageNameSpecifier;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a package name or `:all:` or `:none:`")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                // Accept the special values `:all:` and `:none:`.
                match value {
                    ":all:" => Ok(PackageNameSpecifier::All),
                    ":none:" => Ok(PackageNameSpecifier::None),
                    _ => {
                        // Otherwise, parse the value as a package name.
                        match PackageName::from_str(value) {
                            Ok(name) => Ok(PackageNameSpecifier::Package(name)),
                            Err(err) => Err(E::custom(err)),
                        }
                    }
                }
            }
        }

        deserializer.deserialize_str(Visitor)
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for PackageNameSpecifier {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("PackageNameSpecifier")
    }

    fn json_schema(_gen: &mut schemars::generate::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^(:none:|:all:|([a-zA-Z0-9]|[a-zA-Z0-9][a-zA-Z0-9._-]*[a-zA-Z0-9]))$",
            "description": "The name of a package, or `:all:` or `:none:` to select or omit all packages, respectively.",
        })
    }
}

/// An installation restriction, as also written to compiled requirements.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum PackageSelector {
    #[default]
    None,
    All,
    Packages(Vec<PackageName>),
}

impl From<PackageNameSpecifier> for PackageSelector {
    fn from(specifier: PackageNameSpecifier) -> Self {
        match specifier {
            PackageNameSpecifier::All => Self::All,
            PackageNameSpecifier::None => Self::None,
            PackageNameSpecifier::Package(name) => Self::Packages(vec![name]),
        }
    }
}

impl PackageSelector {
    /// In the project syntax either boolean value supersedes the package list.
    pub fn from_args(all: Option<bool>, names: Vec<PackageName>) -> Self {
        match all {
            Some(true) => Self::All,
            Some(false) => Self::None,
            None if names.is_empty() => Self::None,
            None => Self::Packages(names),
        }
    }

    /// Pip specifiers accumulate after the last reset. An independent build ban
    /// (e.g. `--no-build`) still applies after `--only-binary :none:`.
    pub fn from_pip_args(list: Vec<PackageNameSpecifier>, all: bool) -> Self {
        if all {
            return Self::All;
        }
        let mut names = Vec::new();
        for specifier in list.into_iter().rev() {
            match specifier {
                PackageNameSpecifier::None => break,
                PackageNameSpecifier::All => return Self::All,
                PackageNameSpecifier::Package(name) => names.push(name),
            }
        }
        names.reverse();
        Self::from_args(None, names)
    }

    #[must_use]
    pub fn combine(mut self, other: Self) -> Self {
        self.extend(other);
        self
    }

    /// Accumulate independent bans. Names retain their order for emission.
    pub fn extend(&mut self, other: Self) {
        match (&mut *self, other) {
            (Self::All, _) | (_, Self::None) => {}
            (_, Self::All) => *self = Self::All,
            (Self::None, Self::Packages(names)) => *self = Self::Packages(names),
            (Self::Packages(names), Self::Packages(more)) => names.extend(more),
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}
