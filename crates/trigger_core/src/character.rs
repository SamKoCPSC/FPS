//! Data-driven character / class simulation registry.

use std::collections::HashMap;
use std::fmt;

use crate::weapon::{fnv1a_64, is_valid_weapon_slug, write_canon_f32, write_len_str};
use crate::{AbilityId, SimConfig, WeaponId};

pub const MAX_CHARACTERS_PER_REGISTRY: usize = 255;

/// Data-driven 1-byte character identifier assigned deterministically in sorted-slug order
/// inside [`CharacterRegistry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct CharacterId(pub u8);

impl CharacterId {
    /// Built-in default slot ID for `"soldier"`.
    pub const SOLDIER: Self = Self(0);

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        Self(raw)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterSpec {
    pub id: CharacterId,
    pub slug: String,
    pub name: String,
    pub max_health: i32,
    pub move_speed_scale: f32,
    pub capsule_scale: f32,
    pub ability: AbilityId,
    pub loadout: Vec<WeaponId>,
}

impl CharacterSpec {
    /// Built-in default arena soldier matching Trigger's baseline combat stats.
    pub fn soldier() -> Self {
        Self {
            id: CharacterId::SOLDIER,
            slug: "soldier".to_string(),
            name: "Soldier".to_string(),
            max_health: SimConfig::DEFAULT.max_health,
            move_speed_scale: 1.0,
            capsule_scale: 1.0,
            ability: AbilityId::TACTICAL_DASH,
            loadout: vec![WeaponId::ASSAULT_RIFLE, WeaponId::PISTOL, WeaponId::KNIFE],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterRegistryError {
    EmptyRegistry,
    TooManyCharacters { max: usize, actual: usize },
    InvalidSlug(String),
    DuplicateSlug(String),
    UnknownDefaultCharacter(String),
    InvalidSpec { slug: String, reason: &'static str },
}

impl fmt::Display for CharacterRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRegistry => {
                write!(f, "character registry must contain at least one character")
            }
            Self::TooManyCharacters { max, actual } => {
                write!(f, "character registry has {actual} entries (maximum is {max})")
            }
            Self::InvalidSlug(s) => write!(f, "invalid character slug `{s}`"),
            Self::DuplicateSlug(s) => write!(f, "duplicate character slug `{s}`"),
            Self::UnknownDefaultCharacter(s) => {
                write!(f, "default_character `{s}` is not registered")
            }
            Self::InvalidSpec { slug, reason } => {
                write!(f, "invalid character spec `{slug}`: {reason}")
            }
        }
    }
}

impl std::error::Error for CharacterRegistryError {}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterRegistry {
    specs: Vec<CharacterSpec>,
    slug_to_id: HashMap<String, CharacterId>,
    default_character_id: CharacterId,
    content_hash: u64,
}

impl CharacterRegistry {
    pub fn new(
        mut specs: Vec<CharacterSpec>,
        default_slug: &str,
    ) -> Result<Self, CharacterRegistryError> {
        if specs.is_empty() {
            return Err(CharacterRegistryError::EmptyRegistry);
        }
        if specs.len() > MAX_CHARACTERS_PER_REGISTRY {
            return Err(CharacterRegistryError::TooManyCharacters {
                max: MAX_CHARACTERS_PER_REGISTRY,
                actual: specs.len(),
            });
        }
        for spec in &specs {
            if !is_valid_weapon_slug(&spec.slug) {
                return Err(CharacterRegistryError::InvalidSlug(spec.slug.clone()));
            }
            validate_character_spec(spec)?;
        }
        specs.sort_by(|a, b| a.slug.cmp(&b.slug));
        let mut slug_to_id = HashMap::with_capacity(specs.len());
        for (idx, spec) in specs.iter_mut().enumerate() {
            let id = CharacterId(idx as u8);
            spec.id = id;
            if slug_to_id.insert(spec.slug.clone(), id).is_some() {
                return Err(CharacterRegistryError::DuplicateSlug(spec.slug.clone()));
            }
        }
        let default_character_id = slug_to_id
            .get(default_slug)
            .copied()
            .ok_or_else(|| CharacterRegistryError::UnknownDefaultCharacter(default_slug.to_string()))?;

        let mut reg = Self {
            specs,
            slug_to_id,
            default_character_id,
            content_hash: 0,
        };
        reg.content_hash = fnv1a_64(&reg.canonical_sim_bytes());
        Ok(reg)
    }

    pub fn builtin_default() -> Self {
        Self::new(vec![CharacterSpec::soldier()], "soldier")
            .expect("built-in character registry must be valid")
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.specs.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    #[inline]
    pub fn contains(&self, id: CharacterId) -> bool {
        usize::from(id.0) < self.specs.len()
    }

    #[inline]
    pub fn spec(&self, id: CharacterId) -> Option<&CharacterSpec> {
        self.specs.get(usize::from(id.0))
    }

    #[inline]
    pub fn spec_or_default(&self, id: CharacterId) -> &CharacterSpec {
        self.spec(id)
            .unwrap_or(&self.specs[usize::from(self.default_character_id.0)])
    }

    #[inline]
    pub fn default_character_id(&self) -> CharacterId {
        self.default_character_id
    }

    #[inline]
    pub fn default_character(&self) -> &CharacterSpec {
        &self.specs[usize::from(self.default_character_id.0)]
    }

    #[inline]
    pub fn specs(&self) -> &[CharacterSpec] {
        &self.specs
    }

    #[inline]
    pub fn id_by_slug(&self, slug: &str) -> Option<CharacterId> {
        self.slug_to_id.get(slug).copied()
    }

    #[inline]
    pub fn content_hash(&self) -> u64 {
        self.content_hash
    }

    pub fn write_canonical_sim_bytes(&self, out: &mut Vec<u8>) {
        const FORMAT_VERSION: u8 = 1;
        out.push(FORMAT_VERSION);
        out.push(self.default_character_id.0);
        out.extend_from_slice(&(self.specs.len() as u16).to_le_bytes());
        for spec in &self.specs {
            out.push(spec.id.0);
            write_len_str(out, &spec.slug);
            out.extend_from_slice(&spec.max_health.to_le_bytes());
            write_canon_f32(out, spec.move_speed_scale);
            write_canon_f32(out, spec.capsule_scale);
            out.push(spec.ability.as_u8());
            out.extend_from_slice(&(spec.loadout.len() as u16).to_le_bytes());
            for wid in &spec.loadout {
                out.push(wid.as_u8());
            }
        }
    }

    pub fn canonical_sim_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_canonical_sim_bytes(&mut out);
        out
    }
}

pub fn validate_character_spec(spec: &CharacterSpec) -> Result<(), CharacterRegistryError> {
    let err = |reason: &'static str| CharacterRegistryError::InvalidSpec {
        slug: spec.slug.clone(),
        reason,
    };
    if spec.name.trim().is_empty() {
        return Err(err("name must be non-empty"));
    }
    if !(1..=10_000).contains(&spec.max_health) {
        return Err(err("max_health must be in 1..=10000"));
    }
    if !spec.move_speed_scale.is_finite() || !(0.25..=3.0).contains(&spec.move_speed_scale) {
        return Err(err("move_speed_scale must be finite and in 0.25..=3.0"));
    }
    if !spec.capsule_scale.is_finite() || !(0.5..=2.0).contains(&spec.capsule_scale) {
        return Err(err("capsule_scale must be finite and in 0.5..=2.0"));
    }
    if spec.loadout.is_empty() || spec.loadout.len() > usize::from(u8::MAX) {
        return Err(err("loadout must contain 1..=255 weapons"));
    }
    Ok(())
}
