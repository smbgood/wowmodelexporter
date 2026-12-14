use std::collections::BTreeMap;

use anyhow::{Result, bail};
use glam::{Mat4, Quat, Vec3};
use serde::Serialize;

use crate::wow::m2::{M2Animation, M2Bone, M2Model, M2Track, M2Vertex};
use crate::wow::skin::SkinData;
use crate::wow::types::{CharacterSourceData, EquipmentRecipe, ModelAsset};

/// Texture keys shared between materials and `embedded_textures`.
pub const TEX_BODY: &str = "body";
pub const TEX_HAIR: &str = "hair";
pub const TEX_SKIN_EXTRA: &str = "skin_extra";
pub const TEX_CAPE: &str = "cape";

/// A skeleton joint. All positions are in WoW model space (Z up, X forward);
/// the exporter converts to glTF space.
#[derive(Debug, Clone, Serialize)]
pub struct Bone {
    pub name: String,
    pub parent_index: Option<usize>,
    /// Model-space pivot; the joint's rest position.
    pub pivot: [f32; 3],
    /// Rest translation relative to the parent joint (`pivot - parent.pivot`).
    pub rest_translation: [f32; 3],
}

#[derive(Debug, Clone, Serialize)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct CharacterPrimitive {
    pub name: String,
    pub material: String,
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    /// Bound to the character skeleton (body geometry). Item geometry is not.
    pub skinned: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum NodeParent {
    Root,
    Node(usize),
    Bone(usize),
}

#[derive(Debug, Clone, Serialize)]
pub struct CharacterNode {
    pub name: String,
    pub parent: NodeParent,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub attached_primitive: Option<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlphaMode {
    Opaque,
    Mask,
    Blend,
}

#[derive(Debug, Clone, Serialize)]
pub struct CharacterMaterial {
    pub name: String,
    /// Key into `AssembledCharacter::embedded_textures`.
    pub texture: Option<String>,
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
    pub unlit: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Channel<T> {
    pub times_sec: Vec<f32>,
    pub values: Vec<T>,
    pub step: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BoneTrack {
    pub bone_index: usize,
    pub translation: Option<Channel<[f32; 3]>>,
    pub rotation: Option<Channel<[f32; 4]>>,
    pub scale: Option<Channel<[f32; 3]>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnimationClip {
    pub name: String,
    pub animation_id: u16,
    pub duration_sec: f32,
    /// Authored ground speed (model units per second); 0 for in-place animations.
    pub move_speed: f32,
    pub tracks: Vec<BoneTrack>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssembledCharacter {
    pub id: String,
    pub geosets: Vec<u16>,
    pub body_texture_layers: Vec<String>,
    pub equipment: BTreeMap<String, EquipmentRecipe>,
    pub bones: Vec<Bone>,
    pub materials: Vec<CharacterMaterial>,
    #[serde(skip)]
    pub embedded_textures: BTreeMap<String, (u32, u32, Vec<u8>)>,
    pub primitives: Vec<CharacterPrimitive>,
    pub nodes: Vec<CharacterNode>,
    pub animations: Vec<AnimationClip>,
    pub notes: Vec<String>,
}

pub struct CharacterAssembler;

/// How a model's replaceable textures (M2 texture types) resolve to texture keys.
struct TextureContext<'a> {
    embedded: &'a BTreeMap<String, (u32, u32, Vec<u8>)>,
    /// Key for M2 texture type 2 (cape on the body, the item skin on items).
    object_skin: Option<String>,
}

impl TextureContext<'_> {
    fn resolve(&self, model: &M2Model, combo_index: u16) -> Option<String> {
        let texture_index = *model.texture_lookup.get(usize::from(combo_index))?;
        let def = model.textures.get(usize::from(texture_index))?;
        let key = match def.texture_type {
            0 => format!(
                "path:{}",
                crate::wow::dbc::normalize_texture_path(def.path.as_deref()?)
            ),
            1 => TEX_BODY.to_string(),
            2 => self.object_skin.clone()?,
            6 => TEX_HAIR.to_string(),
            8 => TEX_SKIN_EXTRA.to_string(),
            _ => return None,
        };
        self.embedded.contains_key(&key).then_some(key)
    }
}

impl CharacterAssembler {
    /// Builds the rigged, geared character: body geometry skinned to the real M2
    /// skeleton, materials from the model's texture units, gear parented to
    /// attachment bones, and the requested animation sequences as clips.
    pub fn assemble(source: CharacterSourceData) -> Result<AssembledCharacter> {
        let base = &source.base_model;
        if base.model.vertices.is_empty() {
            bail!("base model has no vertices: {}", base.model_path);
        }
        let id = source.race_sex_key();
        let skin = base.skin.as_ref().ok_or_else(|| {
            anyhow::anyhow!("base model is missing its SKIN topology: {}", base.model_path)
        })?;

        let mut selected_geosets = select_base_model_geosets(skin)?;
        apply_appearance_geosets(&mut selected_geosets, &source.appearance.geoset_ids, skin);
        apply_equipment_geosets(&mut selected_geosets, &source.equipment, skin);

        let mut embedded_textures = BTreeMap::new();
        if let Some(body) = &source.composited_body_rgba {
            embedded_textures.insert(TEX_BODY.to_string(), body.clone());
        }
        if let Some((_, hair)) = &source.hair_rgba {
            embedded_textures.insert(TEX_HAIR.to_string(), hair.clone());
        }
        if let Some((_, extra)) = &source.skin_extra_rgba {
            embedded_textures.insert(TEX_SKIN_EXTRA.to_string(), extra.clone());
        }
        if let Some((_, cape)) = source.equipment_geoset_textures.get("back") {
            embedded_textures.insert(TEX_CAPE.to_string(), cape.clone());
        }
        for (path, rgba) in &source.model_textures {
            embedded_textures.insert(format!("path:{path}"), rgba.clone());
        }
        for (slot, assets) in &source.equipment_models {
            for (i, asset) in assets.iter().enumerate() {
                if let Some(rgba) = &asset.texture_rgba {
                    embedded_textures.insert(format!("item:{slot}_{i}"), rgba.clone());
                }
            }
        }

        let mut notes = Vec::new();
        let mut materials = Vec::new();
        let mut primitives = Vec::new();
        let mut nodes = Vec::new();

        let body_ctx = TextureContext {
            embedded: &embedded_textures,
            object_skin: embedded_textures
                .contains_key(TEX_CAPE)
                .then(|| TEX_CAPE.to_string()),
        };
        let body_batches = build_model_batches(
            base,
            Some(&selected_geosets),
            &body_ctx,
            Some(TEX_BODY),
            &mut notes,
        )?;
        if body_batches.is_empty() {
            bail!("base model has no drawable triangles: {}", base.model_path);
        }
        for batch in body_batches {
            let material = intern_material(&mut materials, &id, batch.material);
            let primitive_index = primitives.len();
            primitives.push(compact_primitive(
                &base.model.vertices,
                &batch.indices,
                format!("{id}_{material}"),
                material.clone(),
                true,
            ));
            nodes.push(CharacterNode {
                name: format!("{id}_{material}"),
                parent: NodeParent::Root,
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                attached_primitive: Some(primitive_index),
            });
        }

        let bones = build_skeleton(&base.model.bones);
        for (slot, assets) in &source.equipment_models {
            for (asset_index, equipment_asset) in assets.iter().enumerate() {
                let item_key = format!("item:{slot}_{asset_index}");
                let ctx = TextureContext {
                    embedded: &embedded_textures,
                    object_skin: embedded_textures
                        .contains_key(&item_key)
                        .then(|| item_key.clone()),
                };
                let batches = build_model_batches(
                    &equipment_asset.asset,
                    None,
                    &ctx,
                    ctx.object_skin.as_deref(),
                    &mut notes,
                )?;
                if batches.is_empty() {
                    notes.push(format!(
                        "equipment_no_geometry={slot}:{}",
                        equipment_asset.asset.model_path
                    ));
                    continue;
                }
                let attachment = base
                    .model
                    .attachments
                    .iter()
                    .find(|a| a.id == equipment_asset.attachment_id);
                let (parent, translation) = match attachment {
                    Some(a) if usize::from(a.bone) < bones.len() => {
                        let pivot = Vec3::from(bones[usize::from(a.bone)].pivot);
                        (
                            NodeParent::Bone(usize::from(a.bone)),
                            (Vec3::from(a.position) - pivot).to_array(),
                        )
                    }
                    _ => {
                        notes.push(format!(
                            "attachment_missing={slot}:{}",
                            equipment_asset.attachment_id
                        ));
                        (NodeParent::Root, [0.0; 3])
                    }
                };
                let attach_node = nodes.len();
                nodes.push(CharacterNode {
                    name: format!("{slot}_{asset_index}_attach"),
                    parent,
                    translation,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    attached_primitive: None,
                });
                for (batch_index, batch) in batches.into_iter().enumerate() {
                    let material = intern_material(
                        &mut materials,
                        &format!("{slot}_{asset_index}"),
                        batch.material,
                    );
                    let primitive_index = primitives.len();
                    let name = format!("{slot}_{asset_index}_{batch_index}");
                    primitives.push(compact_primitive(
                        &equipment_asset.asset.model.vertices,
                        &batch.indices,
                        name.clone(),
                        material,
                        false,
                    ));
                    nodes.push(CharacterNode {
                        name,
                        parent: NodeParent::Node(attach_node),
                        translation: [0.0; 3],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        scale: [1.0; 3],
                        attached_primitive: Some(primitive_index),
                    });
                }
            }
        }

        let grips = Grips {
            right: source.equipment_models.contains_key("mainhand"),
            left: source.equipment_models.contains_key("offhand"),
        };
        let animations = build_animations(
            &base.model,
            &bones,
            &source.requested_animations,
            &source.animation_names,
            grips,
            &mut notes,
        );

        Ok(AssembledCharacter {
            id,
            geosets: selected_geosets,
            body_texture_layers: source.appearance.body_texture_layers.clone(),
            equipment: source.equipment,
            bones,
            materials,
            embedded_textures,
            primitives,
            nodes,
            animations,
            notes,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct MaterialKey {
    texture: Option<String>,
    alpha_mode: AlphaMode,
    double_sided: bool,
    unlit: bool,
}

struct Batch {
    material: MaterialKey,
    indices: Vec<u32>,
}

/// Groups a model's triangles by material, following its texture units (batches).
/// Submeshes outside `enabled_geosets` are skipped, as are batches whose replaceable
/// texture is not available (an unequipped cape, for example). Submeshes with no
/// texture unit fall back to `fallback_texture`.
fn build_model_batches(
    asset: &ModelAsset,
    enabled_geosets: Option<&[u16]>,
    ctx: &TextureContext,
    fallback_texture: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Vec<Batch>> {
    let Some(skin) = &asset.skin else {
        bail!("model is missing its SKIN topology: {}", asset.model_path);
    };
    let model = &asset.model;
    let mut grouped = BTreeMap::<MaterialKey, Vec<u32>>::new();
    let mut covered = vec![false; skin.submeshes.len()];

    let mut units = skin.texture_units.iter().collect::<Vec<_>>();
    units.sort_by_key(|unit| (unit.submesh_index, unit.material_layer));
    for unit in units {
        let submesh_index = usize::from(unit.submesh_index);
        let Some(submesh) = skin.submeshes.get(submesh_index) else {
            continue;
        };
        if covered[submesh_index] {
            // Only the base layer of each submesh; extra layers are effects (env maps, glows).
            continue;
        }
        if enabled_geosets.is_some_and(|enabled| !enabled.contains(&submesh.geoset_id)) {
            continue;
        }
        covered[submesh_index] = true;
        let Some(texture) = ctx.resolve(model, unit.texture_combo_index) else {
            notes.push(format!(
                "batch_skipped_no_texture={}:geoset{}",
                asset.model_path, submesh.geoset_id
            ));
            continue;
        };
        let render_flag = model
            .render_flags
            .get(usize::from(unit.render_flag_index))
            .copied();
        let (flags, blend) = render_flag.map_or((0, 0), |r| (r.flags, r.blend_mode));
        let key = MaterialKey {
            texture: Some(texture),
            alpha_mode: match blend {
                0 => AlphaMode::Opaque,
                1 => AlphaMode::Mask,
                _ => AlphaMode::Blend,
            },
            double_sided: flags & 0x4 != 0,
            unlit: flags & 0x1 != 0,
        };
        grouped
            .entry(key)
            .or_default()
            .extend(submesh_indices(skin, submesh_index));
    }

    // Submeshes no texture unit covers (rare): draw with the fallback texture.
    for (submesh_index, submesh) in skin.submeshes.iter().enumerate() {
        if covered[submesh_index]
            || enabled_geosets.is_some_and(|enabled| !enabled.contains(&submesh.geoset_id))
        {
            continue;
        }
        let texture = fallback_texture
            .filter(|key| ctx.embedded.contains_key(*key))
            .map(str::to_string);
        if texture.is_none() {
            continue;
        }
        grouped
            .entry(MaterialKey {
                texture,
                alpha_mode: AlphaMode::Mask,
                double_sided: false,
                unlit: false,
            })
            .or_default()
            .extend(submesh_indices(skin, submesh_index));
    }

    let mut out = Vec::new();
    for (material, indices) in grouped {
        if let Some(index) = indices
            .iter()
            .copied()
            .find(|index| *index as usize >= model.vertices.len())
        {
            bail!(
                "SKIN index {index} exceeds vertex count {}: {}",
                model.vertices.len(),
                asset.model_path
            );
        }
        if indices.len() >= 3 {
            out.push(Batch { material, indices });
        }
    }
    Ok(out)
}

fn intern_material(materials: &mut Vec<CharacterMaterial>, prefix: &str, key: MaterialKey) -> String {
    if let Some(existing) = materials.iter().find(|m| {
        m.texture == key.texture
            && m.alpha_mode == key.alpha_mode
            && m.double_sided == key.double_sided
            && m.unlit == key.unlit
    }) {
        return existing.name.clone();
    }
    let texture_label = key
        .texture
        .as_deref()
        .map(|t| t.rsplit(['/', ':']).next().unwrap_or(t).trim_end_matches(".blp"))
        .unwrap_or("untextured");
    let name = format!("{prefix}_{texture_label}_{}", materials.len());
    materials.push(CharacterMaterial {
        name: name.clone(),
        texture: key.texture,
        alpha_mode: key.alpha_mode,
        double_sided: key.double_sided,
        unlit: key.unlit,
    });
    name
}

/// Keeps only the vertices `indices` reference, remapping indices to match.
fn compact_primitive(
    vertices: &[M2Vertex],
    indices: &[u32],
    name: String,
    material: String,
    skinned: bool,
) -> CharacterPrimitive {
    let mut remap = vec![u32::MAX; vertices.len()];
    let mut out_vertices = Vec::new();
    let mut out_indices = Vec::with_capacity(indices.len());
    for &index in indices {
        let slot = &mut remap[index as usize];
        if *slot == u32::MAX {
            *slot = out_vertices.len() as u32;
            out_vertices.push(convert_vertex(&vertices[index as usize]));
        }
        out_indices.push(*slot);
    }
    CharacterPrimitive {
        name,
        material,
        vertices: out_vertices,
        indices: out_indices,
        skinned,
    }
}

fn select_base_model_geosets(skin: &SkinData) -> Result<Vec<u16>> {
    // Vanilla initializes these 16 character regions before customization and
    // equipment are applied. Many "none" variants do not physically exist in a
    // race model, so include only IDs actually present in this SKIN profile.
    // 1702 is the night elf eye glow, a separate geoset in patched models.
    const REGION_BASES: [u16; 17] = [
        1, 101, 201, 301, 401, 501, 601, 702, 801, 901, 1001, 1101, 1201, 1301, 1401,
        1501, 1702,
    ];

    if !skin.submeshes.iter().any(|submesh| submesh.geoset_id == 0) {
        bail!("base model has no core geoset 0");
    }

    let mut selected = vec![0];
    selected.extend(
        REGION_BASES
            .into_iter()
            .filter(|id| skin.submeshes.iter().any(|submesh| submesh.geoset_id == *id)),
    );
    Ok(selected)
}

fn apply_appearance_geosets(
    selected: &mut Vec<u16>,
    appearance_geosets: &[u16],
    skin: &SkinData,
) {
    for id in appearance_geosets {
        if !skin.submeshes.iter().any(|submesh| submesh.geoset_id == *id) {
            continue;
        }
        let region = if *id < 100 { 0 } else { *id / 100 };
        if region <= 3 {
            selected.retain(|selected_id| {
                if *selected_id == 0 {
                    return true;
                }
                let selected_region = if *selected_id < 100 {
                    0
                } else {
                    *selected_id / 100
                };
                selected_region != region
            });
        }
        if !selected.contains(id) {
            selected.push(*id);
        }
    }
    selected.sort_unstable();
}

fn apply_equipment_geosets(
    selected: &mut Vec<u16>,
    equipment: &BTreeMap<String, EquipmentRecipe>,
    skin: &SkinData,
) {
    let group = |slot: &str, index: usize| {
        equipment
            .get(slot)
            .and_then(|recipe| recipe.geoset_groups[index])
            .filter(|value| *value > 0)
            .map(|value| value as u16)
    };
    let remove_range = |selected: &mut Vec<u16>, start: u16, end: u16| {
        selected.retain(|id| *id < start || *id > end);
    };
    let add_present = |selected: &mut Vec<u16>, id: u16| {
        if skin.submeshes.iter().any(|submesh| submesh.geoset_id == id)
            && !selected.contains(&id)
        {
            selected.push(id);
        }
    };

    if let Some(value) = group("hands", 0) {
        remove_range(selected, 401, 499);
        add_present(selected, 401 + value);
    } else if let Some(value) = group("chest", 0) {
        add_present(selected, 801 + value);
    }
    if !equipment.contains_key("chest")
        && let Some(value) = group("shirt", 0)
    {
        add_present(selected, 801 + value);
    }

    let robe = group("chest", 2).or_else(|| group("legs", 2));
    if let Some(value) = robe {
        for (start, end) in [(501, 599), (902, 999), (1100, 1199), (1300, 1399)] {
            remove_range(selected, start, end);
        }
        add_present(selected, 1301 + value);
    } else if let Some(value) = group("feet", 0) {
        add_present(selected, 501 + value);
    } else if let Some(value) = group("legs", 1) {
        add_present(selected, 901 + value);
    }

    if robe.is_none()
        && let Some(value) = group("tabard", 0)
    {
        add_present(selected, 1201 + value);
    }
    if let Some(value) = group("shirt", 1) {
        add_present(selected, 1001 + value);
    }
    if robe.is_none()
        && let Some(value) = group("legs", 0)
    {
        add_present(selected, 1102 + value);
    }
    if let Some(value) = group("back", 0) {
        remove_range(selected, 1500, 1599);
        add_present(selected, 1501 + value);
    }

    selected.sort_unstable();
}

/// Triangle-list vertex indices for one submesh, resolved through the SKIN vertex lookup.
fn submesh_indices(skin: &SkinData, submesh_index: usize) -> Vec<u32> {
    let Some(sub) = skin.submeshes.get(submesh_index) else {
        return Vec::new();
    };
    let start = sub.index_start();
    let end = start
        .saturating_add(usize::from(sub.triangle_count))
        .min(skin.triangles.len());
    let mut out = Vec::with_capacity(end.saturating_sub(start));
    if start < end {
        for tri in &skin.triangles[start..end] {
            if let Some(vertex_idx) = skin.indices.get(usize::from(*tri)) {
                out.push(u32::from(*vertex_idx));
            }
        }
    }
    out.truncate(out.len() - out.len() % 3);
    out
}

/// Joint names for the M2 key-bone ids (`key_bone_id`).
fn key_bone_name(key_bone_id: i32) -> Option<&'static str> {
    Some(match key_bone_id {
        0 => "ArmL",
        1 => "ArmR",
        2 => "ShoulderL",
        3 => "ShoulderR",
        4 => "SpineLow",
        5 => "Waist",
        6 => "Head",
        7 => "Jaw",
        8 => "IndexFingerR",
        9 => "MiddleFingerR",
        10 => "PinkyFingerR",
        11 => "RingFingerR",
        12 => "ThumbR",
        13 => "IndexFingerL",
        14 => "MiddleFingerL",
        15 => "PinkyFingerL",
        16 => "RingFingerL",
        17 => "ThumbL",
        18 => "BTH",
        19 => "CSR",
        20 => "CSL",
        21 => "Breath",
        22 => "Name",
        23 => "NameMount",
        24 => "CHD",
        25 => "CCH",
        26 => "Root",
        _ => return None,
    })
}

fn build_skeleton(bones: &[M2Bone]) -> Vec<Bone> {
    bones
        .iter()
        .enumerate()
        .map(|(idx, bone)| {
            let parent_index = (bone.parent_index >= 0).then_some(bone.parent_index as usize);
            let parent_pivot = parent_index.map_or(Vec3::ZERO, |p| Vec3::from(bones[p].pivot));
            Bone {
                name: match key_bone_name(bone.key_bone_id) {
                    Some(name) => format!("{name}_{idx:03}"),
                    None => format!("Bone_{idx:03}"),
                },
                parent_index,
                pivot: bone.pivot,
                rest_translation: (Vec3::from(bone.pivot) - parent_pivot).to_array(),
            }
        })
        .collect()
}

/// Inverse bind matrix for a joint in WoW space: the rest pose is a pure translation to the pivot.
pub fn inverse_bind_matrix(bone: &Bone) -> Mat4 {
    Mat4::from_translation(-Vec3::from(bone.pivot))
}

fn convert_vertex(v: &M2Vertex) -> MeshVertex {
    MeshVertex {
        position: v.position,
        normal: v.normal,
        uv: v.uv0,
        joints: v.bone_indices.map(u16::from),
        weights: normalize_weights(v.bone_weights),
    }
}

fn normalize_weights(weights: [u8; 4]) -> [f32; 4] {
    let sum: u32 = weights.iter().map(|w| u32::from(*w)).sum();
    if sum == 0 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    weights.map(|w| f32::from(w) / sum as f32)
}

/// Which hands hold an item. The client closes a holding hand by playing
/// HandsClosed (animation 15) on its finger bones over whatever else plays.
#[derive(Debug, Clone, Copy, Default)]
struct Grips {
    right: bool,
    left: bool,
}

const ANIM_HANDS_CLOSED: u16 = 15;

/// Bones whose key bone is a finger of the gripping hand(s), plus their descendants.
fn grip_bones(model: &M2Model, grips: Grips) -> Vec<bool> {
    let mut gripped = model
        .bones
        .iter()
        .map(|b| {
            (grips.right && (8..=12).contains(&b.key_bone_id))
                || (grips.left && (13..=17).contains(&b.key_bone_id))
        })
        .collect::<Vec<_>>();
    // Parents precede children in M2 bone order, so one forward pass reaches descendants.
    for i in 0..model.bones.len() {
        let parent = model.bones[i].parent_index;
        if parent >= 0 && gripped[parent as usize] {
            gripped[i] = true;
        }
    }
    gripped
}

/// Holds the first key of `channel` across `duration_sec`.
fn hold_first<T: Copy>(channel: &Channel<T>, duration_sec: f32) -> Channel<T> {
    let value = channel.values[0];
    Channel {
        times_sec: vec![0.0, duration_sec],
        values: vec![value, value],
        step: false,
    }
}

fn build_animations(
    model: &M2Model,
    bones: &[Bone],
    requested: &[u16],
    animation_names: &BTreeMap<u16, String>,
    grips: Grips,
    notes: &mut Vec<String>,
) -> Vec<AnimationClip> {
    let mut clips = build_clips(model, bones, requested, animation_names, notes);
    if !(grips.right || grips.left) {
        return clips;
    }
    let Some(hands_closed) = build_clips(model, bones, &[ANIM_HANDS_CLOSED], animation_names, notes).pop() else {
        return clips;
    };
    let gripped = grip_bones(model, grips);
    for clip in &mut clips {
        clip.tracks.retain(|t| !gripped[t.bone_index]);
        for track in hands_closed.tracks.iter().filter(|t| gripped[t.bone_index]) {
            clip.tracks.push(BoneTrack {
                bone_index: track.bone_index,
                translation: track.translation.as_ref().map(|c| hold_first(c, clip.duration_sec)),
                rotation: track.rotation.as_ref().map(|c| hold_first(c, clip.duration_sec)),
                scale: track.scale.as_ref().map(|c| hold_first(c, clip.duration_sec)),
            });
        }
        clip.tracks.sort_by_key(|t| t.bone_index);
    }
    clips
}

fn build_clips(
    model: &M2Model,
    bones: &[Bone],
    requested: &[u16],
    animation_names: &BTreeMap<u16, String>,
    notes: &mut Vec<String>,
) -> Vec<AnimationClip> {
    let ids = if requested.is_empty() {
        vec![0]
    } else {
        requested.to_vec()
    };
    let mut clips = Vec::new();
    for id in ids {
        let Some((seq_index, seq)) = model
            .animations
            .iter()
            .enumerate()
            .filter(|(_, anim)| anim.id == id)
            .min_by_key(|(_, anim)| anim.sub_id)
        else {
            notes.push(format!("animation_missing={id}"));
            continue;
        };
        let duration_ms = seq.end_ms.saturating_sub(seq.start_ms).max(1);
        let mut tracks = Vec::new();
        for (bone_index, bone) in model.bones.iter().enumerate() {
            let rest = Vec3::from(bones[bone_index].rest_translation);
            let translation = sample_track(
                &bone.translation,
                seq_index,
                seq,
                &model.global_sequences,
                duration_ms,
            )
            .map(|ch| map_channel(ch, |t| (rest + Vec3::from(t)).to_array()));
            let rotation = sample_track(
                &bone.rotation,
                seq_index,
                seq,
                &model.global_sequences,
                duration_ms,
            )
            .map(|mut ch| {
                let mut previous: Option<Quat> = None;
                for value in &mut ch.values {
                    let mut q = Quat::from_array(*value).normalize();
                    if !q.is_finite() {
                        q = Quat::IDENTITY;
                    }
                    if let Some(prev) = previous
                        && prev.dot(q) < 0.0
                    {
                        q = -q;
                    }
                    previous = Some(q);
                    *value = q.to_array();
                }
                ch
            });
            let scale = sample_track(
                &bone.scale,
                seq_index,
                seq,
                &model.global_sequences,
                duration_ms,
            );
            if translation.is_some() || rotation.is_some() || scale.is_some() {
                tracks.push(BoneTrack {
                    bone_index,
                    translation,
                    rotation,
                    scale,
                });
            }
        }
        clips.push(AnimationClip {
            name: animation_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("Anim{id}")),
            animation_id: id,
            duration_sec: duration_ms as f32 / 1000.0,
            move_speed: seq.move_speed,
            tracks,
        });
    }
    clips
}

fn map_channel<T, U>(channel: Channel<T>, f: impl Fn(T) -> U) -> Channel<U> {
    Channel {
        times_sec: channel.times_sec,
        values: channel.values.into_iter().map(f).collect(),
        step: channel.step,
    }
}

/// Extracts one sequence's keys from a vanilla track, rebased to start at 0, with keys
/// at 0 and at the clip end so the clip holds its pose across its whole length.
/// Tracks on a global sequence loop on their own clock across the clip.
fn sample_track<T: Copy>(
    track: &M2Track<T>,
    seq_index: usize,
    seq: &M2Animation,
    global_sequences: &[u32],
    duration_ms: u32,
) -> Option<Channel<T>> {
    if track.is_empty() {
        return None;
    }
    let mut keys: Vec<(u32, T)> = Vec::new();
    if track.global_sequence >= 0 {
        let length = global_sequences
            .get(track.global_sequence as usize)
            .copied()
            .unwrap_or(0);
        let cycle: Vec<(u32, T)> = track
            .times
            .iter()
            .copied()
            .zip(track.values.iter().copied())
            .filter(|(t, _)| length == 0 || *t <= length)
            .collect();
        if length == 0 || cycle.len() < 2 {
            keys.push((0, *cycle.first().map(|(_, v)| v)?));
        } else {
            let mut offset = 0u32;
            'cycles: loop {
                for (t, v) in &cycle {
                    let time = offset + t;
                    if time > duration_ms {
                        break 'cycles;
                    }
                    keys.push((time, *v));
                }
                offset += length;
            }
        }
    } else {
        keys.extend(
            track
                .times
                .iter()
                .copied()
                .zip(track.values.iter().copied())
                .filter(|(t, _)| (seq.start_ms..=seq.end_ms).contains(t))
                .map(|(t, v)| (t - seq.start_ms, v)),
        );
        if keys.is_empty() {
            // No keys inside the sequence: a single-key range means a constant value.
            let (first, last) = *track.ranges.get(seq_index)?;
            if first != last {
                return None;
            }
            keys.push((0, *track.values.get(first as usize)?));
        }
    }

    keys.dedup_by_key(|(t, _)| *t);
    let first = keys[0];
    if first.0 > 0 {
        keys.insert(0, (0, first.1));
    }
    let last = *keys.last()?;
    if last.0 < duration_ms {
        keys.push((duration_ms, last.1));
    }
    Some(Channel {
        times_sec: keys.iter().map(|(t, _)| *t as f32 / 1000.0).collect(),
        values: keys.into_iter().map(|(_, v)| v).collect(),
        step: track.interpolation == 0,
    })
}

/// A bone's local pose: translation, rotation, scale.
type Pose = (Vec3, Quat, Vec3);

fn sample_vec3(channel: &Channel<[f32; 3]>, t: f32) -> Vec3 {
    let (i, f) = segment(&channel.times_sec, t, channel.step);
    let a = Vec3::from(channel.values[i]);
    match channel.values.get(i + 1) {
        Some(b) if f > 0.0 => a.lerp(Vec3::from(*b), f),
        _ => a,
    }
}

fn sample_quat(channel: &Channel<[f32; 4]>, t: f32) -> Quat {
    let (i, f) = segment(&channel.times_sec, t, channel.step);
    let a = Quat::from_array(channel.values[i]);
    match channel.values.get(i + 1) {
        Some(b) if f > 0.0 => a.slerp(Quat::from_array(*b), f),
        _ => a,
    }
}

/// Key index at or before `t`, and the fraction towards the next key (0 for step channels).
fn segment(times: &[f32], t: f32, step: bool) -> (usize, f32) {
    let i = times.partition_point(|k| *k <= t).saturating_sub(1);
    if step || i + 1 >= times.len() {
        return (i, 0.0);
    }
    let span = times[i + 1] - times[i];
    let f = if span > 0.0 { ((t - times[i]) / span).clamp(0.0, 1.0) } else { 0.0 };
    (i, f)
}

/// Pose of every bone in `clip` at `t` seconds, looping; bones without a track rest.
fn clip_pose(clip: &AnimationClip, bones: &[Bone], t: f32) -> Vec<Pose> {
    let t = if clip.duration_sec > 0.0 { t.rem_euclid(clip.duration_sec) } else { 0.0 };
    let mut pose = bones
        .iter()
        .map(|b| (Vec3::from(b.rest_translation), Quat::IDENTITY, Vec3::ONE))
        .collect::<Vec<_>>();
    for track in &clip.tracks {
        let p = &mut pose[track.bone_index];
        if let Some(c) = &track.translation {
            p.0 = sample_vec3(c, t);
        }
        if let Some(c) = &track.rotation {
            p.1 = sample_quat(c, t).normalize();
        }
        if let Some(c) = &track.scale {
            p.2 = sample_vec3(c, t);
        }
    }
    pose
}

/// Bakes `spec` into one clip: each step plays its animation (looping) for its seconds,
/// crossfading from the previous step over `blend_sec`, keyed on every bone at `fps`.
pub fn bake_sequence(
    character: &AssembledCharacter,
    spec: &crate::config::SequenceSpec,
) -> Result<AnimationClip> {
    let mut steps = Vec::new();
    let mut start = 0.0f32;
    for step in &spec.steps {
        let clip = character
            .animations
            .iter()
            .find(|c| c.animation_id == step.animation)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "sequence {} needs animation {} but the model has no such clip",
                    spec.name,
                    step.animation
                )
            })?;
        steps.push((start, step.seconds, clip));
        start += step.seconds;
    }
    let duration = start;
    let frames = (duration * spec.fps).round() as usize;
    let bones = &character.bones;
    let mut keyed = vec![Vec::<Pose>::with_capacity(frames + 1); bones.len()];
    let mut times = Vec::with_capacity(frames + 1);
    for frame in 0..=frames {
        let t = (frame as f32 / spec.fps).min(duration);
        times.push(t);
        let index = steps
            .iter()
            .rposition(|(s, _, _)| *s <= t)
            .unwrap_or(0);
        let (s, _, clip) = steps[index];
        let local = t - s;
        let mut pose = clip_pose(clip, bones, local);
        if index > 0 && spec.blend_sec > 0.0 && local < spec.blend_sec {
            let (ps, _, prev_clip) = steps[index - 1];
            let prev = clip_pose(prev_clip, bones, t - ps);
            let w = local / spec.blend_sec;
            let w = w * w * (3.0 - 2.0 * w);
            for (cur, old) in pose.iter_mut().zip(prev) {
                cur.0 = old.0.lerp(cur.0, w);
                cur.1 = old.1.slerp(cur.1, w).normalize();
                cur.2 = old.2.lerp(cur.2, w);
            }
        }
        for (bone, p) in pose.into_iter().enumerate() {
            keyed[bone].push(p);
        }
    }
    let tracks = keyed
        .into_iter()
        .enumerate()
        .map(|(bone_index, poses)| {
            let mut rotations = poses.iter().map(|p| p.1).collect::<Vec<_>>();
            for i in 1..rotations.len() {
                if rotations[i - 1].dot(rotations[i]) < 0.0 {
                    rotations[i] = -rotations[i];
                }
            }
            BoneTrack {
                bone_index,
                translation: Some(Channel {
                    times_sec: times.clone(),
                    values: poses.iter().map(|p| p.0.to_array()).collect(),
                    step: false,
                }),
                rotation: Some(Channel {
                    times_sec: times.clone(),
                    values: rotations.iter().map(|q| q.to_array()).collect(),
                    step: false,
                }),
                scale: Some(Channel {
                    times_sec: times.clone(),
                    values: poses.iter().map(|p| p.2.to_array()).collect(),
                    step: false,
                }),
            }
        })
        .collect();
    Ok(AnimationClip {
        name: spec.name.clone(),
        animation_id: u16::MAX,
        duration_sec: duration,
        move_speed: 0.0,
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wow::skin::{SkinArrayRef, SkinHeader, SkinSubmesh};

    fn arr(count: u32, offset: u32) -> SkinArrayRef {
        SkinArrayRef { count, offset }
    }

    fn test_skin() -> SkinData {
        SkinData {
            header: SkinHeader {
                indices: arr(0, 0),
                triangles: arr(0, 0),
                submeshes: arr(0, 0),
                texture_units: arr(0, 0),
            },
            indices: vec![10, 11, 12, 13],
            triangles: vec![0, 1, 2, 1, 2, 3],
            submeshes: vec![
                SkinSubmesh {
                    geoset_id: 500,
                    level: 0,
                    start_vertex: 0,
                    vertex_count: 0,
                    start_triangle: 0,
                    triangle_count: 3,
                },
                SkinSubmesh {
                    geoset_id: 700,
                    level: 0,
                    start_vertex: 0,
                    vertex_count: 0,
                    start_triangle: 3,
                    triangle_count: 3,
                },
            ],
            texture_units: Vec::new(),
        }
    }

    fn bone(parent: i16, pivot: [f32; 3]) -> M2Bone {
        M2Bone {
            key_bone_id: -1,
            flags: 0,
            parent_index: parent,
            translation: M2Track::default(),
            rotation: M2Track::default(),
            scale: M2Track::default(),
            pivot,
        }
    }

    #[test]
    fn weights_are_normalized() {
        let w = normalize_weights([10, 10, 0, 0]);
        assert!((w[0] - 0.5).abs() < 0.001);
        assert!((w[1] - 0.5).abs() < 0.001);
    }

    #[test]
    fn skin_indices_use_lookup_indirection() {
        let skin = test_skin();
        assert_eq!(submesh_indices(&skin, 0), vec![10, 11, 12]);
        assert_eq!(submesh_indices(&skin, 1), vec![11, 12, 13]);
    }

    #[test]
    fn submesh_level_extends_index_start() {
        let mut sub = test_skin().submeshes[0].clone();
        sub.start_triangle = 4;
        sub.level = 1;
        assert_eq!(sub.index_start(), 65536 + 4);
    }

    #[test]
    fn compaction_keeps_only_referenced_vertices() {
        let vertex = |x: f32| M2Vertex {
            position: [x, 0.0, 0.0],
            bone_weights: [255, 0, 0, 0],
            bone_indices: [0; 4],
            normal: [0.0, 0.0, 1.0],
            uv0: [0.0, 0.0],
        };
        let vertices = (0..6).map(|i| vertex(i as f32)).collect::<Vec<_>>();
        let primitive = compact_primitive(&vertices, &[5, 3, 4, 3, 4, 5], "p".into(), "m".into(), true);
        assert_eq!(primitive.vertices.len(), 3);
        assert_eq!(primitive.indices, vec![0, 1, 2, 1, 2, 0]);
        assert_eq!(primitive.vertices[0].position[0], 5.0);
    }

    #[test]
    fn rest_pose_chain_reaches_each_pivot() {
        let bones = build_skeleton(&[
            bone(-1, [0.0, 0.0, 1.0]),
            bone(0, [0.5, 0.0, 1.5]),
            bone(1, [0.5, 0.25, 2.0]),
        ]);
        let mut world = Vec3::ZERO;
        let mut index = Some(2usize);
        let mut chain = Vec::new();
        while let Some(i) = index {
            chain.push(i);
            index = bones[i].parent_index;
        }
        for i in chain.into_iter().rev() {
            world += Vec3::from(bones[i].rest_translation);
        }
        assert_eq!(world.to_array(), [0.5, 0.25, 2.0]);
        // Joint world (translation to pivot) times inverse bind is identity at rest.
        let joint_world = Mat4::from_translation(world);
        assert!(
            (joint_world * inverse_bind_matrix(&bones[2]))
                .abs_diff_eq(Mat4::IDENTITY, 1e-6)
        );
    }

    #[test]
    fn track_sampling_windows_and_rebases_a_sequence() {
        let track = M2Track {
            interpolation: 1,
            global_sequence: -1,
            ranges: vec![(0, 1), (2, 4)],
            times: vec![0, 500, 1000, 1500, 2000],
            values: vec![1.0f32, 2.0, 3.0, 4.0, 5.0],
        };
        let seq = M2Animation {
            id: 69,
            sub_id: 0,
            start_ms: 1000,
            end_ms: 2200,
            move_speed: 0.0,
        };
        let channel = sample_track(&track, 1, &seq, &[], 1200).expect("channel");
        assert_eq!(channel.times_sec, vec![0.0, 0.5, 1.0, 1.2]);
        assert_eq!(channel.values, vec![3.0, 4.0, 5.0, 5.0]);
        assert!(!channel.step);
    }

    #[test]
    fn baked_sequence_switches_clips_and_blends() {
        let bones = build_skeleton(&[bone(-1, [0.0, 0.0, 1.0])]);
        let clip = |id: u16, x: f32| AnimationClip {
            name: format!("A{id}"),
            animation_id: id,
            duration_sec: 1.0,
            move_speed: 0.0,
            tracks: vec![BoneTrack {
                bone_index: 0,
                translation: Some(Channel {
                    times_sec: vec![0.0, 1.0],
                    values: vec![[x, 0.0, 1.0], [x, 0.0, 1.0]],
                    step: false,
                }),
                rotation: None,
                scale: None,
            }],
        };
        let character = AssembledCharacter {
            id: "t".into(),
            geosets: Vec::new(),
            body_texture_layers: Vec::new(),
            equipment: BTreeMap::new(),
            bones,
            materials: Vec::new(),
            embedded_textures: BTreeMap::new(),
            primitives: Vec::new(),
            nodes: Vec::new(),
            animations: vec![clip(0, 0.0), clip(4, 2.0)],
            notes: Vec::new(),
        };
        let spec = crate::config::SequenceSpec {
            name: "Demo".into(),
            fps: 10.0,
            blend_sec: 0.2,
            steps: vec![
                crate::config::SequenceStep { animation: 0, seconds: 1.0 },
                crate::config::SequenceStep { animation: 4, seconds: 1.0 },
            ],
        };
        let baked = bake_sequence(&character, &spec).expect("bake");
        let x = |frame: usize| baked.tracks[0].translation.as_ref().unwrap().values[frame][0];
        assert_eq!(baked.duration_sec, 2.0);
        assert_eq!(x(5), 0.0);
        assert!((x(11) - 1.0).abs() < 1e-5, "halfway through the blend");
        assert_eq!(x(15), 2.0);
    }

    #[test]
    fn track_without_keys_in_sequence_is_skipped() {
        let track = M2Track {
            interpolation: 1,
            global_sequence: -1,
            ranges: vec![(0, 1), (0, 1)],
            times: vec![0, 500],
            values: vec![1.0f32, 2.0],
        };
        let seq = M2Animation {
            id: 4,
            sub_id: 0,
            start_ms: 3000,
            end_ms: 4000,
            move_speed: 0.0,
        };
        assert!(sample_track(&track, 1, &seq, &[], 1000).is_none());
    }

    #[test]
    fn base_model_selection_uses_only_present_default_regions() {
        let mut skin = test_skin();
        skin.submeshes[0].geoset_id = 0;
        skin.submeshes[1].geoset_id = 1301;
        skin.submeshes.push(SkinSubmesh {
            geoset_id: 1302,
            level: 0,
            start_vertex: 0,
            vertex_count: 0,
            start_triangle: 0,
            triangle_count: 3,
        });

        assert_eq!(
            select_base_model_geosets(&skin).expect("base geosets"),
            vec![0, 1301]
        );
    }

    #[test]
    fn appearance_replaces_the_default_customization_region() {
        let mut skin = test_skin();
        skin.submeshes[0].geoset_id = 4;
        let mut selected = vec![0, 1, 401];

        apply_appearance_geosets(&mut selected, &[4, 999], &skin);

        assert_eq!(selected, vec![0, 4, 401]);
    }

    #[test]
    fn equipment_replaces_the_default_glove_region() {
        let mut skin = test_skin();
        skin.submeshes[0].geoset_id = 402;
        let equipment = BTreeMap::from([(
            "hands".to_string(),
            EquipmentRecipe {
                model_paths: Vec::new(),
                texture_paths: Vec::new(),
                attachment: "hands".to_string(),
                geoset_groups: [Some(1), None, None],
                component_textures: std::array::from_fn(|_| None),
            },
        )]);
        let mut selected = vec![0, 401];

        apply_equipment_geosets(&mut selected, &equipment, &skin);

        assert_eq!(selected, vec![0, 402]);
    }
}
