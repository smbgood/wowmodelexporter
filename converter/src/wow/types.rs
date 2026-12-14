use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::config::{CharacterProfile, Sex};
use crate::wow::m2::M2Model;
use crate::wow::skin::SkinData;

#[derive(Debug, Clone, Serialize)]
pub struct ClientBuildInfo {
    pub build: u16,
    pub version_string: String,
}

#[derive(Debug, Clone)]
pub struct AppearanceRecipe {
    pub geoset_ids: Vec<u16>,
    pub body_texture_layers: Vec<String>,
    pub appearance_texture_layers: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EquipmentRecipe {
    pub model_paths: Vec<String>,
    pub texture_paths: Vec<String>,
    pub attachment: String,
    pub geoset_groups: [Option<i32>; 3],
    pub component_textures: [Option<String>; 8],
}

#[derive(Debug, Clone)]
pub struct ModelAsset {
    pub model_path: String,
    pub model: M2Model,
    pub skin: Option<SkinData>,
}

#[derive(Debug, Clone)]
pub struct EquipmentModelAsset {
    pub asset: ModelAsset,
    pub texture_path: Option<String>,
    pub texture_rgba: Option<(u32, u32, Vec<u8>)>,
    pub attachment_id: u32,
}

#[derive(Debug, Clone)]
pub struct CharacterSourceData {
    pub base_model: ModelAsset,
    pub profile: CharacterProfile,
    pub appearance: AppearanceRecipe,
    pub composited_body_rgba: Option<(u32, u32, Vec<u8>)>,
    /// Hair texture (M2 texture type 6), from the CharSections hair row's first texture.
    pub hair_rgba: Option<(String, (u32, u32, Vec<u8>))>,
    /// Skin extra texture (M2 texture type 8: tauren/undead fur), from the skin row's second texture.
    pub skin_extra_rgba: Option<(String, (u32, u32, Vec<u8>))>,
    /// Hard-coded (type 0) textures referenced by the base and item models, keyed by normalized path.
    pub model_textures: BTreeMap<String, (u32, u32, Vec<u8>)>,
    pub equipment: BTreeMap<String, EquipmentRecipe>,
    pub equipment_models: BTreeMap<String, Vec<EquipmentModelAsset>>,
    pub equipment_geoset_textures:
        BTreeMap<String, (String, (u32, u32, Vec<u8>))>,
    pub requested_animations: Vec<u16>,
    /// AnimationData.dbc names by animation id (Stand, Walk, EmoteDance, ...).
    pub animation_names: BTreeMap<u16, String>,
    pub wow_data_path: PathBuf,
    pub adapter_notes: Vec<String>,
}

impl CharacterSourceData {
    pub fn race_sex_key(&self) -> String {
        let sex = match self.profile.sex {
            Sex::Male => "male",
            Sex::Female => "female",
        };
        format!("{}_{}", self.profile.race.to_lowercase(), sex)
    }
}
