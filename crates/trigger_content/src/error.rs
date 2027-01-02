use std::fmt;
use std::io;
use std::path::PathBuf;

use trigger_core::WeaponRegistryError;

#[derive(Debug)]
pub enum ContentError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    TomlParse {
        path: PathBuf,
        message: String,
    },
    Validation {
        path: PathBuf,
        message: String,
    },
    ArchetypeNotFound {
        weapon_path: PathBuf,
        extends: String,
    },
    ArchetypeChainingNotAllowed {
        path: PathBuf,
        extends: String,
    },
    SlugFilenameMismatch {
        path: PathBuf,
        expected_slug: String,
        declared_id: String,
    },
    Registry(WeaponRegistryError),
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "failed to read '{}': {source}", path.display())
            }
            Self::TomlParse { path, message } => {
                write!(f, "invalid TOML in '{}': {message}", path.display())
            }
            Self::Validation { path, message } => {
                write!(f, "invalid config in '{}': {message}", path.display())
            }
            Self::ArchetypeNotFound {
                weapon_path,
                extends,
            } => write!(
                f,
                "weapon '{}' extends unknown archetype '{extends}'",
                weapon_path.display()
            ),
            Self::ArchetypeChainingNotAllowed { path, extends } => write!(
                f,
                "archetype '{}' cannot extend '{extends}' (only 1-hop archetype inheritance is allowed)",
                path.display()
            ),
            Self::SlugFilenameMismatch {
                path,
                expected_slug,
                declared_id,
            } => write!(
                f,
                "weapon '{}' declares id = '{declared_id}' which does not match filename stem '{expected_slug}'",
                path.display()
            ),
            Self::Registry(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ContentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Registry(err) => Some(err),
            _ => None,
        }
    }
}

impl From<WeaponRegistryError> for ContentError {
    fn from(value: WeaponRegistryError) -> Self {
        Self::Registry(value)
    }
}
