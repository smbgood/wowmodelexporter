use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::{ExportConfig, Sex};
use crate::wow::archive::ArchiveSet;
use crate::wow::blp::decode_blp_rgba;
use crate::wow::dbc::{
    CharSectionRecord, CharacterFacialHairStyleRecord, ItemDisplayInfoRecord,
    decode_char_hair_geosets, decode_char_sections, decode_character_facial_hair_styles,
    decode_item_display_info, normalize_model_path, normalize_texture_path, parse_dbc_table,
};
use crate::wow::m2::parse_m2;
use crate::wow::skin::{parse_embedded_skin, parse_skin};
use crate::wow::types::{
    AppearanceRecipe, CharacterSourceData, ClientBuildInfo, EquipmentModelAsset, EquipmentRecipe,
    ModelAsset,
};
use crate::wow::{WowDataAdapter, WowDataSummary};

pub const BENILLA_PINNED_COMMIT: &str = "samwhosung/benilla@d1a6f67";
const SUPPORTED_BUILD: u16 = 5875;
const EQUIPMENT_TEXTURE_DIRS: [&str; 8] = [
    "ArmUpperTexture",
    "ArmLowerTexture",
    "HandTexture",
    "TorsoUpperTexture",
    "TorsoLowerTexture",
    "LegUpperTexture",
    "LegLowerTexture",
    "FootTexture",
];
const EQUIPMENT_LAYER_PRIORITY: [[i8; 8]; 8] = [
    [0, 0, -1, 0, 0, -1, -1, -1],
    [1, 1, -1, 1, 1, 1, 1, -1],
    [-1, -1, -1, -1, -1, 2, -1, -1],
    [-1, -1, -1, -1, -1, 0, 0, -1],
    [-1, -1, -1, -1, -1, -1, 2, 0],
    [-1, 2, -1, -1, -1, -1, -1, -1],
    [-1, 3, 0, -1, -1, -1, -1, -1],
    [-1, -1, -1, 3, 4, -1, -1, -1],
];

pub struct BenillaAdapter {
    data_path: PathBuf,
    archives: OnceCell<ArchiveSet>,
}

#[derive(Debug, Clone)]
struct ResolvedProfile {
    normalized_race: String,
    canonical_race: String,
    race_id: i32,
    gender_id: i32,
    sex: Sex,
    base_model_path: String,
    notes: Vec<String>,
}

impl BenillaAdapter {
    pub fn new(data_path: &Path) -> Self {
        Self {
            data_path: data_path.to_path_buf(),
            archives: OnceCell::new(),
        }
    }

    fn open_archives(&self) -> Result<&ArchiveSet> {
        if self.archives.get().is_none() {
            let archives = ArchiveSet::open(&self.data_path)?;
            self.archives
                .set(archives)
                .map_err(|_| anyhow::anyhow!("failed to initialize MPQ archive set"))?;
        }
        self.archives
            .get()
            .ok_or_else(|| anyhow::anyhow!("MPQ archive set was not initialized"))
    }

    fn read_file_from_archives(&self, file_path: &str) -> Result<Vec<u8>> {
        self.open_archives()?.read_file(file_path)
    }

    fn read_dbc_table(&self, dbc_name: &str) -> Result<crate::wow::dbc::DbcTable> {
        let path = format!("DBFilesClient\\{dbc_name}.dbc");
        let bytes = self.read_file_from_archives(&path)?;
        parse_dbc_table(&bytes).with_context(|| format!("parse {}", path))
    }

    fn read_model_asset(&self, m2_path: &str) -> Result<ModelAsset> {
        let bytes = match self.read_file_from_archives(m2_path) {
            Ok(bytes) => bytes,
            Err(primary_error) => {
                let Some(base) = m2_path
                    .strip_suffix(".m2")
                    .or_else(|| m2_path.strip_suffix(".M2"))
                else {
                    return Err(primary_error);
                };
                let fallback_path = format!("{base}.mdx");
                self.read_file_from_archives(&fallback_path).map_err(|fallback_error| {
                    anyhow::anyhow!(
                        "failed to read model as {m2_path} ({primary_error:#}) or {fallback_path} ({fallback_error:#})"
                    )
                })?
            }
        };
        let model = parse_m2(&bytes).with_context(|| format!("parse {}", m2_path))?;
        let mut skin = None;
        for i in 0..4 {
            let skin_path = if let Some(base) = m2_path.strip_suffix(".m2") {
                format!("{base}{i:02}.skin")
            } else {
                format!("{m2_path}{i:02}.skin")
            };
            if let Ok(bytes) = self.read_file_from_archives(&skin_path)
                && let Ok(parsed) = parse_skin(&bytes)
            {
                skin = Some(parsed);
                break;
            }
        }
        if skin.is_none() && model.header.views.count > 0 {
            skin = Some(
                parse_embedded_skin(&bytes, model.header.views.offset)
                    .with_context(|| format!("parse embedded skin profile in {}", m2_path))?,
            );
        }
        Ok(ModelAsset {
            model_path: normalize_model_path(m2_path),
            model,
            skin,
        })
    }

    fn resolve_profile(&self, cfg: &ExportConfig) -> Result<ResolvedProfile> {
        let normalized = cfg
            .profile
            .race
            .to_lowercase()
            .replace([' ', '_', '-'], "");
        let sex = cfg.profile.sex.clone();
        let gender_id = match sex {
            Sex::Male => 0,
            Sex::Female => 1,
        };
        let sex_label = match sex {
            Sex::Male => "Male",
            Sex::Female => "Female",
        };

        let (canonical_race, race_id, race_folder, race_model, alias_note) = match normalized.as_str()
        {
            "human" => ("human", 1, "Human", "Human", None),
            "orc" => ("orc", 2, "Orc", "Orc", None),
            "dwarf" => ("dwarf", 3, "Dwarf", "Dwarf", None),
            "nightelf" => ("nightelf", 4, "NightElf", "NightElf", None),
            "undead" => ("undead", 5, "Scourge", "Scourge", None),
            "tauren" => ("tauren", 6, "Tauren", "Tauren", None),
            "gnome" => ("gnome", 7, "Gnome", "Gnome", None),
            "troll" => ("troll", 8, "Troll", "Troll", None),
            "highelf" => (
                "nightelf",
                4,
                "NightElf",
                "NightElf",
                Some("high elf alias currently mapped to night elf assets"),
            ),
            _ => {
                bail!(
                    "unsupported race '{}'; expected one of human/orc/dwarf/nightelf/undead/tauren/gnome/troll or highelf alias",
                    cfg.profile.race
                )
            }
        };

        let base_model_path =
            format!("Character/{race_folder}/{sex_label}/{race_model}{sex_label}.m2");
        let mut notes = vec![
            format!("vanilla profile route active for race={canonical_race} sex={sex_label}"),
            "character customization assembled from CharSections/Hair/FacialHair tables"
                .to_string(),
        ];
        if let Some(note) = alias_note {
            notes.push(note.to_string());
        }
        Ok(ResolvedProfile {
            normalized_race: normalized,
            canonical_race: canonical_race.to_string(),
            race_id,
            gender_id,
            sex,
            base_model_path,
            notes,
        })
    }

    fn attachment_for_slot(slot: &str) -> &str {
        match slot {
            "head" => "helmet",
            "shoulder" => "shoulder",
            "chest" => "chest",
            "hands" => "hands",
            "mainhand" => "right_hand",
            "offhand" => "left_hand",
            _ => "generic",
        }
    }

    fn pick_section<'a>(
        sections: &'a [CharSectionRecord],
        race_id: i32,
        gender_id: i32,
        section_type: i32,
        preferred_color: i32,
        preferred_variation: i32,
    ) -> Option<&'a CharSectionRecord> {
        let mut candidates: Vec<&CharSectionRecord> = sections
            .iter()
            .filter(|row| {
                row.race == race_id && row.gender == gender_id && row.section_type == section_type
            })
            .collect();
        candidates.sort_by_key(|row| (row.color, row.variation, row.id));

        candidates
            .iter()
            .copied()
            .find(|row| row.color == preferred_color && row.variation == preferred_variation)
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .find(|row| row.variation == preferred_variation)
            })
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .find(|row| row.color == preferred_color)
            })
            .or_else(|| candidates.first().copied())
    }

    fn pick_item_assets(
        display: &ItemDisplayInfoRecord,
        slot: &str,
        helmet_suffix: &str,
    ) -> Vec<(String, Option<String>, u32)> {
        let directory = match slot {
            "head" => "Head",
            "shoulder" => "Shoulder",
            "mainhand" | "offhand" | "ranged" => "Weapon",
            _ => "",
        };
        let qualify = |name: &str, directory: &str| {
            if directory.is_empty() || name.contains('/') || name.contains('\\') {
                name.to_string()
            } else {
                format!("Item/ObjectComponents/{directory}/{name}")
            }
        };
        let make_asset = |model: Option<&str>, texture: Option<&str>, attachment_id| {
            let model = model.filter(|v| !v.trim().is_empty())?;
            let model_directory = if slot == "offhand"
                && model.to_ascii_lowercase().contains("shield")
            {
                "Shield"
            } else {
                directory
            };
            let mut model_path = normalize_model_path(&qualify(model, model_directory));
            if slot == "head" && !helmet_suffix.is_empty() {
                if let Some(base) = model_path
                    .strip_suffix(".m2")
                    .or_else(|| model_path.strip_suffix(".M2"))
                {
                    model_path = format!("{base}_{helmet_suffix}.m2");
                }
            }
            let texture_path = texture
                .filter(|v| !v.trim().is_empty())
                .map(|value| normalize_texture_path(&qualify(value, model_directory)));
            Some((model_path, texture_path, attachment_id))
        };

        if slot == "shoulder" {
            return [
                make_asset(
                    display.model_name_1.as_deref(),
                    display.texture_1.as_deref(),
                    5,
                ),
                make_asset(
                    display.model_name_2.as_deref(),
                    display.texture_2.as_deref(),
                    6,
                ),
            ]
            .into_iter()
            .flatten()
            .collect();
        }

        let is_shield = display
            .model_name_1
            .as_deref()
            .or(display.model_name_2.as_deref())
            .is_some_and(|name| name.to_ascii_lowercase().contains("shield"));
        let attachment_id = match slot {
            "mainhand" | "ranged" => 1,
            "offhand" if is_shield => 0,
            "offhand" => 2,
            "head" => 11,
            "back" => 12,
            _ => return Vec::new(),
        };
        let (model, texture) = if slot == "offhand" {
            (
                display.model_name_2.as_deref().or(display.model_name_1.as_deref()),
                display.texture_2.as_deref().or(display.texture_1.as_deref()),
            )
        } else {
            (
                display.model_name_1.as_deref().or(display.model_name_2.as_deref()),
                display.texture_1.as_deref().or(display.texture_2.as_deref()),
            )
        };
        make_asset(model, texture, attachment_id)
            .into_iter()
            .collect()
    }

    fn read_blp_rgba(&self, texture_path: &str) -> Option<(u32, u32, Vec<u8>)> {
        let bytes = self.read_file_from_archives(texture_path).ok()?;
        let img = decode_blp_rgba(&bytes).ok()?;
        Some((img.width, img.height, img.rgba))
    }

    fn helmet_suffix(race_id: i32, gender_id: i32) -> &'static str {
        match (race_id, gender_id) {
            (1, 0) => "HuM",
            (1, 1) => "HuF",
            (2, 0) => "OrM",
            (2, 1) => "OrF",
            (3, 0) => "DwM",
            (3, 1) => "DwF",
            (4, 0) => "NiM",
            (4, 1) => "NiF",
            (5, 0) => "ScM",
            (5, 1) => "ScF",
            (6, 0) => "TaM",
            (6, 1) => "TaF",
            (7, 0) => "GnM",
            (7, 1) => "GnF",
            (8, 0) => "TrM",
            (8, 1) => "TrF",
            _ => "",
        }
    }

    fn read_equipment_component(
        &self,
        layer: usize,
        name: &str,
        sex: &Sex,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let name = name
            .trim_end_matches(".blp")
            .trim_end_matches(".BLP");
        let letter = match sex {
            Sex::Male => 'M',
            Sex::Female => 'F',
        };
        for suffix in [format!("_{letter}"), "_U".to_string(), String::new()] {
            let path = format!(
                "Item/TextureComponents/{}/{}{}.blp",
                EQUIPMENT_TEXTURE_DIRS[layer], name, suffix
            );
            if let Some(image) = self.read_blp_rgba(&path) {
                return Some(image);
            }
        }
        None
    }
}

fn body_slot_index(slot: &str) -> Option<usize> {
    match slot {
        "shirt" => Some(0),
        "chest" => Some(1),
        "waist" => Some(2),
        "legs" => Some(3),
        "feet" => Some(4),
        "wrist" => Some(5),
        "hands" => Some(6),
        "tabard" => Some(7),
        _ => None,
    }
}

fn resolve_hair_geoset(
    rows: &[crate::wow::dbc::CharHairGeosetRecord],
    race_id: i32,
    gender_id: i32,
    variation: i32,
) -> u16 {
    rows.iter()
        .find(|r| r.race == race_id && r.gender == gender_id && r.variation == variation)
        .map(|r| r.geoset.max(0) as u16)
        .unwrap_or(1)
}

fn resolve_facial_geosets(
    rows: &[CharacterFacialHairStyleRecord],
    race_id: i32,
    gender_id: i32,
    variation: i32,
) -> [u16; 3] {
    rows.iter()
        .find(|r| r.race == race_id && r.gender == gender_id && r.variation == variation)
        .map(|r| {
            [
                (r.geosets[0].max(0) as u16).saturating_add(100),
                (r.geosets[1].max(0) as u16).saturating_add(300),
                (r.geosets[2].max(0) as u16).saturating_add(200),
            ]
        })
        .unwrap_or([101, 301, 201])
}

/// Regions of the 256x256 vanilla character skin atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRegion {
    ArmUpper,
    ArmLower,
    Hand,
    FaceUpper,
    FaceLower,
    TorsoUpper,
    TorsoLower,
    LegUpper,
    LegLower,
    Foot,
}

impl BodyRegion {
    /// Equipment component layers, in ItemDisplayInfo texture order.
    pub(crate) const EQUIPMENT: [BodyRegion; 8] = [
        BodyRegion::ArmUpper,
        BodyRegion::ArmLower,
        BodyRegion::Hand,
        BodyRegion::TorsoUpper,
        BodyRegion::TorsoLower,
        BodyRegion::LegUpper,
        BodyRegion::LegLower,
        BodyRegion::Foot,
    ];

    /// (x, y, width, height) in a 256x256 atlas.
    pub(crate) fn rect(self) -> (u32, u32, u32, u32) {
        match self {
            BodyRegion::ArmUpper => (0, 0, 128, 64),
            BodyRegion::ArmLower => (0, 64, 128, 64),
            BodyRegion::Hand => (0, 128, 128, 32),
            BodyRegion::FaceUpper => (0, 160, 128, 32),
            BodyRegion::FaceLower => (0, 192, 128, 64),
            BodyRegion::TorsoUpper => (128, 0, 128, 64),
            BodyRegion::TorsoLower => (128, 64, 128, 32),
            BodyRegion::LegUpper => (128, 96, 128, 64),
            BodyRegion::LegLower => (128, 160, 128, 64),
            BodyRegion::Foot => (128, 224, 128, 32),
        }
    }
}

/// Alpha-blends `overlay` into `region` of the body atlas. The region is scaled to the
/// atlas size (for skins larger than 256x256) and the overlay is resampled nearest-neighbour
/// to fill it, so mismatched component sizes still land in the right place.
pub(crate) fn blit_region(
    target: &mut (u32, u32, Vec<u8>),
    overlay: &(u32, u32, Vec<u8>),
    region: BodyRegion,
) {
    let (rx, ry, rw, rh) = region.rect();
    let sx = target.0 as f32 / 256.0;
    let sy = target.1 as f32 / 256.0;
    let tx = (rx as f32 * sx) as u32;
    let ty = (ry as f32 * sy) as u32;
    let tw = ((rw as f32 * sx) as u32).min(target.0.saturating_sub(tx));
    let th = ((rh as f32 * sy) as u32).min(target.1.saturating_sub(ty));
    if overlay.0 == 0 || overlay.1 == 0 || tw == 0 || th == 0 {
        return;
    }
    for y in 0..th {
        let oy = (y * overlay.1 / th).min(overlay.1 - 1);
        for x in 0..tw {
            let ox = (x * overlay.0 / tw).min(overlay.0 - 1);
            let src = ((oy * overlay.0 + ox) * 4) as usize;
            let dst = (((ty + y) * target.0 + tx + x) * 4) as usize;
            if src + 4 > overlay.2.len() || dst + 4 > target.2.len() {
                continue;
            }
            let alpha = u32::from(overlay.2[src + 3]);
            if alpha == 0 {
                continue;
            }
            let inverse = 255 - alpha;
            for channel in 0..3 {
                target.2[dst + channel] = ((u32::from(overlay.2[src + channel]) * alpha
                    + u32::from(target.2[dst + channel]) * inverse
                    + 127)
                    / 255) as u8;
            }
            target.2[dst + 3] =
                (alpha + (u32::from(target.2[dst + 3]) * inverse + 127) / 255).min(255) as u8;
        }
    }
}

impl WowDataAdapter for BenillaAdapter {
    fn source_label(&self) -> &'static str {
        BENILLA_PINNED_COMMIT
    }

    fn validate_client(&self) -> Result<ClientBuildInfo> {
        if !self.data_path.exists() {
            bail!("WoW data path does not exist: {}", self.data_path.display());
        }
        let archives = self.open_archives()?;
        if !archives.has_mpq_hint() {
            bail!(
                "expected Vanilla MPQ files in {}, such as patch.MPQ/common.MPQ",
                self.data_path.display()
            );
        }
        Ok(ClientBuildInfo {
            build: SUPPORTED_BUILD,
            version_string: "1.12.1".to_string(),
        })
    }

    fn summarize_data(&self) -> Result<WowDataSummary> {
        Ok(WowDataSummary {
            adapter: self.source_label().to_string(),
            tables: vec![
                "CharSections.dbc".to_string(),
                "CharHairGeosets.dbc".to_string(),
                "CharacterFacialHairStyles.dbc".to_string(),
                "ItemDisplayInfo.dbc".to_string(),
                "HelmetGeosetVisData.dbc".to_string(),
            ],
            notes: vec![
                "uses real MPQ archive reads with full DBC row decoding for CharSections and ItemDisplayInfo"
                    .to_string(),
                "build guard enforced for WoW 1.12.1 (5875)".to_string(),
                "high elf currently aliases to night elf female until a dedicated dataset is integrated"
                    .to_string(),
            ],
        })
    }

    fn load_character_source(&self, cfg: &ExportConfig) -> Result<CharacterSourceData> {
        let resolved = self.resolve_profile(cfg)?;
        let base_model = self.read_model_asset(&resolved.base_model_path)?;
        let char_sections_table = self.read_dbc_table("CharSections")?;
        let hair_geosets_table = self.read_dbc_table("CharHairGeosets")?;
        let facial_styles_table = self.read_dbc_table("CharacterFacialHairStyles")?;
        let item_display_table = self.read_dbc_table("ItemDisplayInfo")?;
        // AnimationData: field 0 id, field 1 name.
        let animation_names = self
            .read_dbc_table("AnimationData")
            .map(|table| {
                table
                    .rows()
                    .iter()
                    .filter_map(|row| {
                        Some((
                            u16::try_from(table.get_u32(row, 0)?).ok()?,
                            table.get_string(row, 1)?,
                        ))
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let sections = decode_char_sections(&char_sections_table);
        let hair_geosets = decode_char_hair_geosets(&hair_geosets_table);
        let facial_styles = decode_character_facial_hair_styles(&facial_styles_table);
        let item_displays = decode_item_display_info(&item_display_table);

        let hair_geoset = resolve_hair_geoset(
            &hair_geosets,
            resolved.race_id,
            resolved.gender_id,
            i32::from(cfg.profile.hair_style_index),
        );
        let facial_geosets = resolve_facial_geosets(
            &facial_styles,
            resolved.race_id,
            resolved.gender_id,
            i32::from(cfg.profile.facial_hair_index),
        );

        let skin_row = Self::pick_section(
            &sections,
            resolved.race_id,
            resolved.gender_id,
            0,
            i32::from(cfg.profile.skin_index),
            0,
        );
        let face_row = Self::pick_section(
            &sections,
            resolved.race_id,
            resolved.gender_id,
            1,
            i32::from(cfg.profile.skin_index),
            i32::from(cfg.profile.face_index),
        );
        let hair_row = Self::pick_section(
            &sections,
            resolved.race_id,
            resolved.gender_id,
            3,
            i32::from(cfg.profile.hair_color_index),
            i32::from(cfg.profile.hair_style_index),
        );
        let facial_row = Self::pick_section(
            &sections,
            resolved.race_id,
            resolved.gender_id,
            2,
            i32::from(cfg.profile.hair_color_index),
            i32::from(cfg.profile.facial_hair_index),
        );

        let underwear_row = Self::pick_section(
            &sections,
            resolved.race_id,
            resolved.gender_id,
            4,
            i32::from(cfg.profile.skin_index),
            0,
        );

        // Section texture paths, by role. CharSections rows hold up to three textures:
        // skin: base, extra (fur); face: lower, upper; facial hair: lower, upper;
        // hair: hair, scalp lower, scalp upper; underwear: pelvis, torso.
        let tex = |row: Option<&CharSectionRecord>, i: usize| -> Option<String> {
            let row = row?;
            [&row.texture_1, &row.texture_2, &row.texture_3][i]
                .as_ref()
                .filter(|v| !v.trim().is_empty())
                .map(|v| normalize_texture_path(v))
        };
        let Some(skin_path) = tex(skin_row, 0) else {
            bail!(
                "no CharSections skin texture resolved for race_id={} gender_id={}",
                resolved.race_id,
                resolved.gender_id
            );
        };
        let mut composited_body_rgba = self.read_blp_rgba(&skin_path);
        let body_overlays: [(Option<String>, BodyRegion); 8] = [
            (tex(face_row, 0), BodyRegion::FaceLower),
            (tex(face_row, 1), BodyRegion::FaceUpper),
            (tex(facial_row, 0), BodyRegion::FaceLower),
            (tex(facial_row, 1), BodyRegion::FaceUpper),
            (tex(hair_row, 1), BodyRegion::FaceLower),
            (tex(hair_row, 2), BodyRegion::FaceUpper),
            (tex(underwear_row, 0), BodyRegion::LegUpper),
            (tex(underwear_row, 1), BodyRegion::TorsoUpper),
        ];
        let mut body_textures = vec![skin_path.clone()];
        if let Some(body) = &mut composited_body_rgba {
            for (path, region) in &body_overlays {
                let Some(path) = path else { continue };
                if let Some(overlay) = self.read_blp_rgba(path) {
                    blit_region(body, &overlay, *region);
                    body_textures.push(path.clone());
                }
            }
        }
        let hair_rgba = tex(hair_row, 0)
            .and_then(|path| self.read_blp_rgba(&path).map(|rgba| (path, rgba)));
        let skin_extra_rgba = tex(skin_row, 1)
            .and_then(|path| self.read_blp_rgba(&path).map(|rgba| (path, rgba)));
        let appearance_textures = hair_rgba
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();

        let mut geoset_ids = vec![hair_geoset];
        geoset_ids.extend(facial_geosets);

        let mut equipment = BTreeMap::new();
        let mut equipment_models = BTreeMap::new();
        let mut equipment_geoset_textures = BTreeMap::new();
        let mut equipment_asset_notes = Vec::new();
        for (slot, display_id) in &cfg.equipment_display_ids {
            if *display_id == 0 {
                continue;
            }
            let Some(display) = item_displays.get(display_id) else {
                continue;
            };
            let item_assets = Self::pick_item_assets(
                display,
                slot,
                Self::helmet_suffix(resolved.race_id, resolved.gender_id),
            );
            let geoset_texture_path = if slot == "back" {
                display
                    .texture_1
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| {
                        normalize_texture_path(&format!(
                            "Item/ObjectComponents/Cape/{value}"
                        ))
                    })
            } else {
                None
            };
            let mut texture_paths = item_assets
                .iter()
                .filter_map(|(_, texture_path, _)| texture_path.clone())
                .collect::<Vec<_>>();
            if let Some(texture_path) = &geoset_texture_path {
                texture_paths.push(texture_path.clone());
            }
            equipment.insert(
                slot.clone(),
                EquipmentRecipe {
                    model_paths: item_assets
                        .iter()
                        .map(|(model_path, _, _)| model_path.clone())
                        .collect(),
                    texture_paths,
                    attachment: Self::attachment_for_slot(slot).to_string(),
                    geoset_groups: [
                        display.geoset_group_1,
                        display.geoset_group_2,
                        display.geoset_group_3,
                    ],
                    component_textures: display.component_textures.clone(),
                },
            );
            let mut loaded_assets = Vec::new();
            for (model_path, texture_path, attachment_id) in item_assets {
                match self.read_model_asset(&model_path) {
                    Ok(asset) => {
                        let texture_rgba = texture_path
                            .as_deref()
                            .and_then(|path| self.read_blp_rgba(path));
                        loaded_assets.push(EquipmentModelAsset {
                            asset,
                            texture_path,
                            texture_rgba,
                            attachment_id,
                        });
                    }
                    Err(error) => equipment_asset_notes.push(format!(
                        "equipment_model_failed={slot}:{model_path}:{error:#}"
                    )),
                }
            }
            if !loaded_assets.is_empty() {
                equipment_models.insert(slot.clone(), loaded_assets);
            }
            if let Some(texture_path) = geoset_texture_path
                && let Some(texture) = self.read_blp_rgba(&texture_path)
            {
                equipment_geoset_textures.insert(slot.clone(), (texture_path, texture));
            }
        }
        let mut equipment_component_layers_loaded = 0usize;
        if let Some(body) = &mut composited_body_rgba {
            for layer in 0..8 {
                let mut contributions = equipment
                    .iter()
                    .filter_map(|(slot, recipe)| {
                        let body_slot = body_slot_index(slot)?;
                        let priority = EQUIPMENT_LAYER_PRIORITY[body_slot][layer];
                        let texture = recipe.component_textures[layer].as_deref()?;
                        (priority >= 0).then_some((priority, texture))
                    })
                    .collect::<Vec<_>>();
                contributions.sort_by_key(|(priority, _)| *priority);
                for (_, texture) in contributions {
                    if let Some(overlay) =
                        self.read_equipment_component(layer, texture, &cfg.profile.sex)
                    {
                        blit_region(body, &overlay, BodyRegion::EQUIPMENT[layer]);
                        equipment_component_layers_loaded += 1;
                    } else {
                        equipment_asset_notes.push(format!(
                            "equipment_component_missing={}/{texture}",
                            EQUIPMENT_TEXTURE_DIRS[layer]
                        ));
                    }
                }
            }
        }
        let mut model_textures = BTreeMap::new();
        let hardcoded_paths = base_model
            .model
            .textures
            .iter()
            .chain(
                equipment_models
                    .values()
                    .flatten()
                    .flat_map(|asset: &EquipmentModelAsset| asset.asset.model.textures.iter()),
            )
            .filter(|texture| texture.texture_type == 0)
            .filter_map(|texture| texture.path.as_deref())
            .filter(|path| !path.trim().is_empty())
            .map(normalize_texture_path)
            .collect::<Vec<_>>();
        for path in hardcoded_paths {
            if !model_textures.contains_key(&path)
                && let Some(rgba) = self.read_blp_rgba(&path)
            {
                model_textures.insert(path, rgba);
            }
        }
        let equipment_rows_resolved = equipment.len();
        let equipment_models_loaded = equipment_models.values().map(Vec::len).sum::<usize>();
        geoset_ids.sort_unstable();
        geoset_ids.dedup();
        let base_version = base_model.model.header.version;
        let base_anim_count = base_model.model.animations.len();
        let base_bone_count = base_model.model.bones.len();
        let base_vert_count = base_model.model.vertices.len();
        let base_view_count = base_model.model.header.views.count;

        let appearance = AppearanceRecipe {
            geoset_ids,
            body_texture_layers: body_textures,
            appearance_texture_layers: appearance_textures,
        };

        Ok(CharacterSourceData {
            base_model,
            profile: cfg.profile.clone(),
            appearance,
            composited_body_rgba,
            hair_rgba,
            skin_extra_rgba,
            model_textures,
            equipment,
            equipment_models,
            equipment_geoset_textures,
            requested_animations: cfg.animation_ids.clone(),
            animation_names,
            wow_data_path: cfg.wow_data_path.clone(),
            adapter_notes: vec![
                format!(
                    "resolved_profile={}::{:?}",
                    resolved.canonical_race, resolved.sex
                ),
                format!("requested_profile={}", resolved.normalized_race),
                format!("build={SUPPORTED_BUILD}"),
                format!(
                    "m2_header=path:{} version:{} animations:{} bones:{} vertices:{} views:{}",
                    resolved.base_model_path,
                    base_version,
                    base_anim_count,
                    base_bone_count,
                    base_vert_count,
                    base_view_count,
                ),
                format!(
                    "dbc_records=CharSections:{} CharHairGeosets:{} CharacterFacialHairStyles:{} ItemDisplayInfo:{}",
                    char_sections_table.header.record_count,
                    hair_geosets_table.header.record_count,
                    facial_styles_table.header.record_count,
                    item_display_table.header.record_count
                ),
                format!(
                    "dbc_layout=CharSections(fields:{} recSize:{} strSize:{})",
                    char_sections_table.header.field_count,
                    char_sections_table.header.record_size,
                    char_sections_table.header.string_block_size
                ),
                format!(
                    "section_flags=skin:{:?} face:{:?} hair:{:?} facial:{:?}",
                    skin_row.and_then(|r| r.flags),
                    face_row.and_then(|r| r.flags),
                    hair_row.and_then(|r| r.flags),
                    facial_row.and_then(|r| r.flags)
                ),
                format!("equipment_rows_resolved={}", equipment_rows_resolved),
                format!("equipment_models_loaded={equipment_models_loaded}"),
                format!(
                    "equipment_component_layers_loaded={equipment_component_layers_loaded}"
                ),
            ]
            .into_iter()
            .chain(equipment_asset_notes)
            .chain(resolved.notes)
            .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::config::{CharacterProfile, Sex};

    fn sample_cfg(race: &str, sex: Sex) -> ExportConfig {
        ExportConfig {
            wow_data_path: PathBuf::from("B:\\raven\\RavenCraft\\Data"),
            output_path: PathBuf::from("out.glb"),
            profile: CharacterProfile {
                race: race.to_string(),
                sex,
                skin_index: 2,
                face_index: 1,
                hair_style_index: 4,
                hair_color_index: 3,
                facial_hair_index: 0,
            },
            equipment_display_ids: BTreeMap::from([("head".to_string(), 111u32)]),
            animation_ids: vec![0, 4, 5],
            sequence_files: Vec::new(),
        }
    }

    #[test]
    fn supports_vanilla_profiles() {
        let cfg = sample_cfg("human", Sex::Male);
        let adapter = BenillaAdapter::new(&cfg.wow_data_path);
        let source = adapter.resolve_profile(&cfg).expect("human male profile");
        assert!(source.base_model_path.contains("HumanMale"));
    }

    #[test]
    fn aliases_high_elf_to_night_elf_female() {
        let cfg = sample_cfg("high elf", Sex::Female);
        let adapter = BenillaAdapter::new(&cfg.wow_data_path);
        let source = adapter.resolve_profile(&cfg).expect("alias profile");
        assert!(source
            .notes
            .iter()
            .any(|note| note.contains("high elf alias")));
    }

    #[test]
    fn rejects_unsupported_profile() {
        let cfg = sample_cfg("bloodelf", Sex::Female);
        let adapter = BenillaAdapter::new(&cfg.wow_data_path);
        let err = adapter.resolve_profile(&cfg).expect_err("should fail");
        assert!(err.to_string().contains("unsupported race"));
    }

    #[test]
    fn shoulders_resolve_both_models_and_attachment_points() {
        let display = ItemDisplayInfoRecord {
            id: 1,
            model_name_1: Some("right.mdx".to_string()),
            model_name_2: Some("left.mdx".to_string()),
            texture_1: Some("right".to_string()),
            texture_2: Some("left".to_string()),
            icon_1: None,
            icon_2: None,
            geoset_group_1: None,
            geoset_group_2: None,
            geoset_group_3: None,
            flags: None,
            component_textures: std::array::from_fn(|_| None),
        };

        let assets = BenillaAdapter::pick_item_assets(&display, "shoulder", "NiF");

        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].2, 5);
        assert_eq!(assets[1].2, 6);
        assert!(assets[0].0.ends_with("right.m2"));
        assert!(assets[1].0.ends_with("left.m2"));
    }
}
