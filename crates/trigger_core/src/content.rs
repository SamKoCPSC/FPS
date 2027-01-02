use std::fmt;

use crate::weapon::fnv1a_64;
use crate::{
    AbilityId, AbilityRegistry, CharacterRegistry, MapRegistry, ModeRegistry, SimConfig,
    SimConfigError, WeaponId, WeaponRegistry,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimContentError {
    InvalidSim(SimConfigError),
    UnknownCharacterAbility {
        character: String,
        ability_id: AbilityId,
    },
    UnknownCharacterWeapon {
        character: String,
        weapon_id: WeaponId,
    },
    UnknownMapMode {
        map_id: String,
        mode_id: u8,
    },
}

impl fmt::Display for SimContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSim(err) => write!(f, "invalid sim config: {err}"),
            Self::UnknownCharacterAbility {
                character,
                ability_id,
            } => write!(
                f,
                "character `{character}` references unregistered ability id {}",
                ability_id.as_u8()
            ),
            Self::UnknownCharacterWeapon {
                character,
                weapon_id,
            } => write!(
                f,
                "character `{character}` references unregistered weapon id {}",
                weapon_id.as_u8()
            ),
            Self::UnknownMapMode { map_id, mode_id } => {
                write!(f, "map `{map_id}` references unregistered mode id {mode_id}")
            }
        }
    }
}

impl std::error::Error for SimContentError {}

/// Unified, cross-validated simulation content registries plus a single deterministic
/// 64-bit [`Self::content_hash`] covering all gameplay-affecting configuration across
/// `sim`, `weapons`, `abilities`, `characters`, `maps`, and `modes`.
#[derive(Debug, Clone, PartialEq)]
pub struct SimContentRegistry {
    pub sim: SimConfig,
    pub weapons: WeaponRegistry,
    pub abilities: AbilityRegistry,
    pub characters: CharacterRegistry,
    pub maps: MapRegistry,
    pub modes: ModeRegistry,
    content_hash: u64,
}

impl SimContentRegistry {
    pub fn new(
        sim: SimConfig,
        weapons: WeaponRegistry,
        abilities: AbilityRegistry,
        characters: CharacterRegistry,
        maps: MapRegistry,
        modes: ModeRegistry,
    ) -> Result<Self, SimContentError> {
        sim.validate().map_err(SimContentError::InvalidSim)?;

        for character in characters.specs() {
            if abilities.spec(character.ability).is_none() {
                return Err(SimContentError::UnknownCharacterAbility {
                    character: character.slug.clone(),
                    ability_id: character.ability,
                });
            }
            for &weapon_id in &character.loadout {
                if weapons.spec(weapon_id).is_none() {
                    return Err(SimContentError::UnknownCharacterWeapon {
                        character: character.slug.clone(),
                        weapon_id,
                    });
                }
            }
        }

        for map in maps.maps() {
            for &mode_id in &map.supported_modes {
                if modes.find_by_id(mode_id).is_none() {
                    return Err(SimContentError::UnknownMapMode {
                        map_id: map.id.clone(),
                        mode_id,
                    });
                }
            }
        }

        let mut registry = Self {
            sim,
            weapons,
            abilities,
            characters,
            maps,
            modes,
            content_hash: 0,
        };
        registry.content_hash = fnv1a_64(&registry.canonical_sim_bytes());
        Ok(registry)
    }

    pub fn builtin_default() -> Self {
        Self::new(
            SimConfig::DEFAULT,
            WeaponRegistry::builtin_default(),
            AbilityRegistry::builtin_default(),
            CharacterRegistry::builtin_default(),
            MapRegistry::builtin_default(),
            ModeRegistry::builtin_default(),
        )
        .expect("built-in registries must form a valid SimContentRegistry")
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn write_canonical_sim_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"trigger.content.v1\0");
        self.sim.write_canonical_bytes(out);
        let weapon_bytes = self.weapons.canonical_sim_bytes();
        out.extend_from_slice(&(weapon_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&weapon_bytes);
        self.abilities.write_canonical_sim_bytes(out);
        self.characters.write_canonical_sim_bytes(out);
        self.maps.write_canonical_sim_bytes(out);
        self.modes.write_canonical_sim_bytes(out);
    }

    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_canonical_sim_bytes(&mut out);
        out
    }
}

/// Parses `--config-dir=<path>` from CLI arguments (last valid occurrence wins).
pub fn parse_config_dir_cli_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut found = None;
    for raw in args {
        if let Some(val) = raw.as_ref().strip_prefix("--config-dir=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                found = Some(trimmed.to_string());
            }
        }
    }
    found
}
