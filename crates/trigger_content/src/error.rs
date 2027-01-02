use std::fmt;
use std::io;
use std::path::PathBuf;

use trigger_core::{
    AbilityRegistryError, CharacterRegistryError, MapRegistryError, ModeRegistryError,
    SimConfigError, SimContentError, WeaponRegistryError,
};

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
    SimConfig(SimConfigError),
    AbilityRegistry(AbilityRegistryError),
    CharacterRegistry(CharacterRegistryError),
    MapRegistry(MapRegistryError),
    ModeRegistry(ModeRegistryError),
    SimContent(SimContentError),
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
                "config '{}' declares id = '{declared_id}' which does not match filename stem '{expected_slug}'",
                path.display()
            ),
            Self::Registry(err) => write!(f, "{err}"),
            Self::SimConfig(err) => write!(f, "{err}"),
            Self::AbilityRegistry(err) => write!(f, "{err}"),
            Self::CharacterRegistry(err) => write!(f, "{err}"),
            Self::MapRegistry(err) => write!(f, "{err}"),
            Self::ModeRegistry(err) => write!(f, "{err}"),
            Self::SimContent(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ContentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Registry(err) => Some(err),
            Self::SimConfig(err) => Some(err),
            Self::AbilityRegistry(err) => Some(err),
            Self::CharacterRegistry(err) => Some(err),
            Self::MapRegistry(err) => Some(err),
            Self::ModeRegistry(err) => Some(err),
            Self::SimContent(err) => Some(err),
            _ => None,
        }
    }
}

impl From<WeaponRegistryError> for ContentError {
    fn from(value: WeaponRegistryError) -> Self {
        Self::Registry(value)
    }
}

impl From<SimConfigError> for ContentError {
    fn from(value: SimConfigError) -> Self {
        Self::SimConfig(value)
    }
}

impl From<AbilityRegistryError> for ContentError {
    fn from(value: AbilityRegistryError) -> Self {
        Self::AbilityRegistry(value)
    }
}

impl From<CharacterRegistryError> for ContentError {
    fn from(value: CharacterRegistryError) -> Self {
        Self::CharacterRegistry(value)
    }
}

impl From<MapRegistryError> for ContentError {
    fn from(value: MapRegistryError) -> Self {
        Self::MapRegistry(value)
    }
}

impl From<ModeRegistryError> for ContentError {
    fn from(value: ModeRegistryError) -> Self {
        Self::ModeRegistry(value)
    }
}

impl From<SimContentError> for ContentError {
    fn from(value: SimContentError) -> Self {
        Self::SimContent(value)
    }
}
