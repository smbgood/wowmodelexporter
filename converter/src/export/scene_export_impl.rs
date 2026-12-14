use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result};
use glam::{Mat3, Mat4, Vec3};
use serde_json::{Value, json};

use crate::character::{
    AlphaMode, AnimationClip, AssembledCharacter, Channel, CharacterPrimitive, NodeParent,
    inverse_bind_matrix,
};

pub struct GlbExporter;

impl GlbExporter {
    /// Writes the character as a binary glTF. Node order: character nodes, then the
    /// `Armature` root, then one node per bone.
    pub fn export(character: &AssembledCharacter, output_path: &Path) -> Result<()> {
        let mut bin = Vec::<u8>::new();
        let mut views = Vec::<Value>::new();
        let mut accessors = Vec::<Value>::new();

        let has_skeleton = !character.bones.is_empty();
        let armature_index = character.nodes.len();
        let bone_base = armature_index + 1;

        let ibm_accessor = has_skeleton.then(|| {
            let matrices = character
                .bones
                .iter()
                .map(|bone| wow_to_gltf_mat(inverse_bind_matrix(bone)).to_cols_array())
                .collect::<Vec<_>>();
            let slice = append_f32x(&mut bin, &matrices);
            push_accessor_f32(&mut accessors, &mut views, slice, 16, matrices.len())
        });

        // Images are shared: one per texture key.
        let mut image_defs = Vec::<Value>::new();
        let mut texture_defs = Vec::<Value>::new();
        let mut texture_index_by_key = BTreeMap::<String, usize>::new();
        let mut material_defs = Vec::<Value>::new();
        for material in &character.materials {
            let texture_key = material
                .texture
                .clone()
                .unwrap_or_else(|| format!("debug:{}", material.name));
            let texture_index = match texture_index_by_key.get(&texture_key) {
                Some(index) => *index,
                None => {
                    let png = match character.embedded_textures.get(&texture_key) {
                        Some((w, h, rgba)) => encode_png(*w, *h, rgba),
                        None => material_debug_png(&material.name),
                    };
                    let slice = append_u8(&mut bin, &png);
                    let view = push_view(&mut views, slice);
                    let index = image_defs.len();
                    image_defs.push(json!({
                        "name": texture_key,
                        "mimeType": "image/png",
                        "bufferView": view
                    }));
                    texture_defs.push(json!({ "name": texture_key, "source": index }));
                    texture_index_by_key.insert(texture_key, index);
                    index
                }
            };
            let mut def = json!({
                "name": material.name,
                "pbrMetallicRoughness": {
                    "baseColorTexture": { "index": texture_index },
                    "metallicFactor": 0.0,
                    "roughnessFactor": 1.0
                },
                "doubleSided": material.double_sided
            });
            match material.alpha_mode {
                AlphaMode::Opaque => {}
                AlphaMode::Mask => {
                    def["alphaMode"] = json!("MASK");
                    def["alphaCutoff"] = json!(0.5);
                }
                AlphaMode::Blend => def["alphaMode"] = json!("BLEND"),
            }
            if material.unlit {
                def["extensions"] = json!({ "KHR_materials_unlit": {} });
            }
            material_defs.push(def);
        }

        let mut meshes = Vec::new();
        for primitive in &character.primitives {
            meshes.push(build_mesh(
                primitive,
                &character.materials,
                &mut bin,
                &mut views,
                &mut accessors,
                has_skeleton,
            ));
        }

        let mut node_defs = Vec::<Value>::new();
        let mut parents = Vec::<Option<usize>>::new();
        for node in &character.nodes {
            let parent = match node.parent {
                NodeParent::Root => None,
                NodeParent::Node(index) => Some(index),
                NodeParent::Bone(index) if has_skeleton => Some(bone_base + index),
                NodeParent::Bone(_) => None,
            };
            parents.push(parent);
            let mut out = json!({
                "name": node.name,
                "translation": wow_to_gltf(node.translation),
                "rotation": wow_to_gltf_quat(node.rotation),
                "scale": wow_to_gltf_scale(node.scale),
            });
            if let Some(mesh) = node.attached_primitive {
                out["mesh"] = json!(mesh);
                if has_skeleton && character.primitives[mesh].skinned {
                    out["skin"] = json!(0);
                }
            }
            node_defs.push(out);
        }
        parents.push(None);
        node_defs.push(json!({ "name": "Armature" }));
        for bone in &character.bones {
            parents.push(Some(bone.parent_index.map_or(armature_index, |p| bone_base + p)));
            node_defs.push(json!({
                "name": bone.name,
                "translation": wow_to_gltf(bone.rest_translation),
            }));
        }
        let mut children = vec![Vec::<usize>::new(); node_defs.len()];
        for (index, parent) in parents.iter().enumerate() {
            if let Some(parent) = parent {
                children[*parent].push(index);
            }
        }
        for (index, list) in children.iter().enumerate() {
            if !list.is_empty() {
                node_defs[index]["children"] = json!(list);
            }
        }
        let scene_roots = parents
            .iter()
            .enumerate()
            .filter(|(index, parent)| parent.is_none() && (*index != armature_index || has_skeleton))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        let animations = character
            .animations
            .iter()
            .map(|clip| build_animation(clip, bone_base, &mut bin, &mut views, &mut accessors))
            .collect::<Vec<_>>();

        let mut gltf = json!({
            "asset": { "version": "2.0", "generator": "wowmodelexport-converter" },
            "scenes": [{ "name": character.id, "nodes": scene_roots }],
            "scene": 0,
            "nodes": node_defs,
            "meshes": meshes,
            "materials": material_defs,
            "images": image_defs,
            "textures": texture_defs,
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": views,
            "accessors": accessors
        });
        if !animations.is_empty() {
            gltf["animations"] = json!(animations);
        }
        if character.materials.iter().any(|m| m.unlit) {
            gltf["extensionsUsed"] = json!(["KHR_materials_unlit"]);
        }
        if let Some(ibm_accessor) = ibm_accessor {
            gltf["skins"] = json!([{
                "name": "CharacterRig",
                "inverseBindMatrices": ibm_accessor,
                "joints": (0..character.bones.len()).map(|i| bone_base + i).collect::<Vec<_>>(),
                "skeleton": armature_index
            }]);
        }

        write_glb(output_path, &gltf, &bin)
    }
}

/// WoW model space (X forward, Y left, Z up) to glTF (Y up, +Z front). A proper
/// rotation (determinant +1), so handedness and triangle winding are preserved.
pub fn wow_to_gltf(v: [f32; 3]) -> [f32; 3] {
    [v[1], v[2], v[0]]
}

/// Quaternion counterpart of `wow_to_gltf`: the vector part permutes like a vector.
pub fn wow_to_gltf_quat(q: [f32; 4]) -> [f32; 4] {
    [q[1], q[2], q[0], q[3]]
}

pub fn wow_to_gltf_scale(s: [f32; 3]) -> [f32; 3] {
    [s[1], s[2], s[0]]
}

fn basis() -> Mat3 {
    Mat3::from_cols(Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0))
}

/// Re-expresses a WoW-space transform in glTF space: `B * M * B^-1`.
fn wow_to_gltf_mat(m: Mat4) -> Mat4 {
    let b = Mat4::from_mat3(basis());
    b * m * b.inverse()
}

fn build_mesh(
    primitive: &CharacterPrimitive,
    materials: &[crate::character::CharacterMaterial],
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
    has_skeleton: bool,
) -> Value {
    let pos = primitive
        .vertices
        .iter()
        .map(|v| wow_to_gltf(v.position))
        .collect::<Vec<_>>();
    let norm = primitive
        .vertices
        .iter()
        .map(|v| {
            let n = Vec3::from(wow_to_gltf(v.normal)).normalize_or_zero();
            if n == Vec3::ZERO { [0.0, 1.0, 0.0] } else { n.to_array() }
        })
        .collect::<Vec<_>>();
    let uv = primitive.vertices.iter().map(|v| v.uv).collect::<Vec<_>>();

    let idx_slice = append_u32(bin, &primitive.indices);
    let idx_accessor =
        push_accessor_u32_scalar(accessors, views, idx_slice, primitive.indices.len());
    let pos_slice = append_f32x(bin, &pos);
    let pos_accessor = push_accessor_f32_vec3(accessors, views, pos_slice, &pos);
    let norm_slice = append_f32x(bin, &norm);
    let norm_accessor = push_accessor_f32(accessors, views, norm_slice, 3, norm.len());
    let uv_slice = append_f32x(bin, &uv);
    let uv_accessor = push_accessor_f32(accessors, views, uv_slice, 2, uv.len());

    let mut attributes = json!({
        "POSITION": pos_accessor,
        "NORMAL": norm_accessor,
        "TEXCOORD_0": uv_accessor
    });
    if has_skeleton && primitive.skinned {
        let joints = primitive.vertices.iter().map(|v| v.joints).collect::<Vec<_>>();
        let weights = primitive.vertices.iter().map(|v| v.weights).collect::<Vec<_>>();
        let joint_slice = append_u16x4(bin, &joints);
        attributes["JOINTS_0"] = json!(push_accessor_u16_vec4(
            accessors,
            views,
            joint_slice,
            joints.len()
        ));
        let weight_slice = append_f32x(bin, &weights);
        attributes["WEIGHTS_0"] =
            json!(push_accessor_f32(accessors, views, weight_slice, 4, weights.len()));
    }
    let material = materials
        .iter()
        .position(|m| m.name == primitive.material)
        .unwrap_or(0);
    json!({
        "name": primitive.name,
        "primitives": [{
            "attributes": attributes,
            "indices": idx_accessor,
            "material": material
        }]
    })
}

fn build_animation(
    clip: &AnimationClip,
    bone_base: usize,
    bin: &mut Vec<u8>,
    views: &mut Vec<Value>,
    accessors: &mut Vec<Value>,
) -> Value {
    let mut samplers = Vec::<Value>::new();
    let mut channels = Vec::<Value>::new();
    let mut push = |channel_values: (&Channel<()>, Vec<f32>, usize), node: usize, path: &str| {
        let (channel, flat, lanes) = channel_values;
        let t_slice = append_f32(bin, &channel.times_sec);
        let input = push_accessor_f32_scalar(accessors, views, t_slice, &channel.times_sec);
        let v_slice = append_f32(bin, &flat);
        let output = push_accessor_f32(accessors, views, v_slice, lanes, flat.len() / lanes);
        samplers.push(json!({
            "input": input,
            "output": output,
            "interpolation": if channel.step { "STEP" } else { "LINEAR" }
        }));
        channels.push(json!({
            "sampler": samplers.len() - 1,
            "target": { "node": node, "path": path }
        }));
    };
    for track in &clip.tracks {
        let node = bone_base + track.bone_index;
        if let Some(ch) = &track.translation {
            let flat = ch.values.iter().flat_map(|v| wow_to_gltf(*v)).collect();
            push((&shape(ch), flat, 3), node, "translation");
        }
        if let Some(ch) = &track.rotation {
            let flat = ch.values.iter().flat_map(|v| wow_to_gltf_quat(*v)).collect();
            push((&shape(ch), flat, 4), node, "rotation");
        }
        if let Some(ch) = &track.scale {
            let flat = ch.values.iter().flat_map(|v| wow_to_gltf_scale(*v)).collect();
            push((&shape(ch), flat, 3), node, "scale");
        }
    }
    json!({
        "name": clip.name,
        "samplers": samplers,
        "channels": channels,
        "extras": { "wowAnimationId": clip.animation_id, "moveSpeed": clip.move_speed }
    })
}

/// The timing half of a channel (its values are passed separately, flattened).
fn shape<T>(channel: &Channel<T>) -> Channel<()> {
    Channel {
        times_sec: channel.times_sec.clone(),
        values: Vec::new(),
        step: channel.step,
    }
}

#[derive(Copy, Clone)]
struct DataSlice {
    byte_offset: usize,
    byte_length: usize,
}

fn align4(buffer: &mut Vec<u8>) {
    while !buffer.len().is_multiple_of(4) {
        buffer.push(0);
    }
}

fn append_u8(buffer: &mut Vec<u8>, values: &[u8]) -> DataSlice {
    align4(buffer);
    let offset = buffer.len();
    buffer.extend_from_slice(values);
    DataSlice {
        byte_offset: offset,
        byte_length: values.len(),
    }
}

fn append_u32(buffer: &mut Vec<u8>, values: &[u32]) -> DataSlice {
    align4(buffer);
    let offset = buffer.len();
    for v in values {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    DataSlice {
        byte_offset: offset,
        byte_length: values.len() * 4,
    }
}

fn append_u16x4(buffer: &mut Vec<u8>, values: &[[u16; 4]]) -> DataSlice {
    align4(buffer);
    let offset = buffer.len();
    for v in values {
        for n in v {
            buffer.extend_from_slice(&n.to_le_bytes());
        }
    }
    DataSlice {
        byte_offset: offset,
        byte_length: values.len() * 8,
    }
}

fn append_f32(buffer: &mut Vec<u8>, values: &[f32]) -> DataSlice {
    align4(buffer);
    let offset = buffer.len();
    for v in values {
        buffer.extend_from_slice(&v.to_le_bytes());
    }
    DataSlice {
        byte_offset: offset,
        byte_length: values.len() * 4,
    }
}

fn append_f32x<const N: usize>(buffer: &mut Vec<u8>, values: &[[f32; N]]) -> DataSlice {
    align4(buffer);
    let offset = buffer.len();
    for v in values {
        for n in v {
            buffer.extend_from_slice(&n.to_le_bytes());
        }
    }
    DataSlice {
        byte_offset: offset,
        byte_length: values.len() * N * 4,
    }
}

fn push_view(views: &mut Vec<Value>, slice: DataSlice) -> usize {
    views.push(json!({
        "buffer": 0,
        "byteOffset": slice.byte_offset,
        "byteLength": slice.byte_length
    }));
    views.len() - 1
}

fn push_accessor_u32_scalar(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    slice: DataSlice,
    count: usize,
) -> usize {
    let view = push_view(views, slice);
    accessors.push(json!({
        "bufferView": view,
        "componentType": 5125,
        "count": count,
        "type": "SCALAR"
    }));
    accessors.len() - 1
}

fn push_accessor_u16_vec4(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    slice: DataSlice,
    count: usize,
) -> usize {
    let view = push_view(views, slice);
    accessors.push(json!({
        "bufferView": view,
        "componentType": 5123,
        "count": count,
        "type": "VEC4"
    }));
    accessors.len() - 1
}

fn push_accessor_f32_scalar(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    slice: DataSlice,
    values: &[f32],
) -> usize {
    let view = push_view(views, slice);
    let min = values.iter().copied().fold(f32::INFINITY, f32::min);
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    accessors.push(json!({
        "bufferView": view,
        "componentType": 5126,
        "count": values.len(),
        "type": "SCALAR",
        "min": [min],
        "max": [max]
    }));
    accessors.len() - 1
}

fn push_accessor_f32(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    slice: DataSlice,
    lanes: usize,
    count: usize,
) -> usize {
    let view = push_view(views, slice);
    let kind = match lanes {
        2 => "VEC2",
        3 => "VEC3",
        4 => "VEC4",
        16 => "MAT4",
        _ => "SCALAR",
    };
    accessors.push(json!({
        "bufferView": view,
        "componentType": 5126,
        "count": count,
        "type": kind
    }));
    accessors.len() - 1
}

fn push_accessor_f32_vec3(
    accessors: &mut Vec<Value>,
    views: &mut Vec<Value>,
    slice: DataSlice,
    values: &[[f32; 3]],
) -> usize {
    let view = push_view(views, slice);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in values {
        for i in 0..3 {
            min[i] = min[i].min(v[i]);
            max[i] = max[i].max(v[i]);
        }
    }
    accessors.push(json!({
        "bufferView": view,
        "componentType": 5126,
        "count": values.len(),
        "type": "VEC3",
        "min": min,
        "max": max
    }));
    accessors.len() - 1
}

fn material_debug_png(seed: &str) -> Vec<u8> {
    let hash = seed
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(33).wrapping_add(u32::from(b)));
    let color = [
        (hash & 0xFF) as u8,
        ((hash >> 8) & 0xFF) as u8,
        ((hash >> 16) & 0xFF) as u8,
        255u8,
    ];

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(Cursor::new(&mut out), 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&color);
    }
    out
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(Cursor::new(&mut out), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(rgba);
    }
    out
}

fn write_glb(path: &Path, gltf: &Value, bin: &[u8]) -> Result<()> {
    let mut json_bytes = serde_json::to_vec(gltf).context("serialize glTF JSON")?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let mut bin_bytes = bin.to_vec();
    while !bin_bytes.len().is_multiple_of(4) {
        bin_bytes.push(0);
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin_bytes.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&0x46546C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&bin_bytes);

    fs::write(path, out).with_context(|| format!("failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::character::{
        AssembledCharacter, Bone, BoneTrack, CharacterMaterial, CharacterNode, MeshVertex,
    };

    fn unique_temp_file(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock went backwards")
            .as_nanos();
        std::env::temp_dir().join(format!("wowmodelexport_{name}_{nanos}.glb"))
    }

    fn glb_json_chunk(bytes: &[u8]) -> Value {
        assert!(bytes.len() >= 20, "GLB too small");
        assert_eq!(&bytes[0..4], b"glTF", "invalid GLB magic");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("json len")) as usize;
        let json_tag = u32::from_le_bytes(bytes[16..20].try_into().expect("json tag"));
        assert_eq!(json_tag, 0x4E4F534A, "missing JSON chunk");
        let json_text = std::str::from_utf8(&bytes[20..20 + json_len]).expect("utf8 json");
        serde_json::from_str(json_text.trim_end()).expect("parse gltf json")
    }

    fn vertex(position: [f32; 3]) -> MeshVertex {
        MeshVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            joints: [1, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
    }

    fn material() -> CharacterMaterial {
        CharacterMaterial {
            name: "BodyMaterial".to_string(),
            texture: None,
            alpha_mode: AlphaMode::Opaque,
            double_sided: false,
            unlit: false,
        }
    }

    fn primitive(name: &str, skinned: bool) -> CharacterPrimitive {
        CharacterPrimitive {
            name: name.to_string(),
            material: "BodyMaterial".to_string(),
            vertices: vec![vertex([0.0; 3]), vertex([1.0, 0.0, 0.0]), vertex([0.0, 1.0, 0.0])],
            indices: vec![0, 1, 2],
            skinned,
        }
    }

    fn node(name: &str, parent: NodeParent, mesh: Option<usize>) -> CharacterNode {
        CharacterNode {
            name: name.to_string(),
            parent,
            translation: [0.0, 0.0, 0.25],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            attached_primitive: mesh,
        }
    }

    fn rigged_character() -> AssembledCharacter {
        AssembledCharacter {
            id: "test".to_string(),
            geosets: Vec::new(),
            body_texture_layers: Vec::new(),
            equipment: BTreeMap::new(),
            bones: vec![
                Bone {
                    name: "Root".to_string(),
                    parent_index: None,
                    pivot: [0.0, 0.0, 1.0],
                    rest_translation: [0.0, 0.0, 1.0],
                },
                Bone {
                    name: "Hand".to_string(),
                    parent_index: Some(0),
                    pivot: [0.0, 0.5, 1.0],
                    rest_translation: [0.0, 0.5, 0.0],
                },
            ],
            materials: vec![material()],
            embedded_textures: BTreeMap::new(),
            primitives: vec![primitive("body", true), primitive("sword", false)],
            nodes: vec![
                node("body", NodeParent::Root, Some(0)),
                node("sword_attach", NodeParent::Bone(1), None),
                node("sword", NodeParent::Node(1), Some(1)),
            ],
            animations: vec![AnimationClip {
                name: "EmoteDance".to_string(),
                animation_id: 69,
                duration_sec: 1.0,
                move_speed: 0.0,
                tracks: vec![BoneTrack {
                    bone_index: 1,
                    translation: None,
                    rotation: Some(Channel {
                        times_sec: vec![0.0, 1.0],
                        values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.7071, 0.7071]],
                        step: false,
                    }),
                    scale: None,
                }],
            }],
            notes: Vec::new(),
        }
    }

    #[test]
    fn coordinate_transform_is_a_rotation_to_y_up() {
        // WoW up (Z) becomes glTF up (Y); WoW forward (X) becomes glTF front (+Z).
        assert_eq!(wow_to_gltf([0.0, 0.0, 1.0]), [0.0, 1.0, 0.0]);
        assert_eq!(wow_to_gltf([1.0, 0.0, 0.0]), [0.0, 0.0, 1.0]);
        assert_eq!(wow_to_gltf([1.0, 2.0, 3.0]), [2.0, 3.0, 1.0]);
        assert!((basis().determinant() - 1.0).abs() < 1e-6, "must not mirror");
        let p = Vec3::new(0.3, -1.2, 2.0);
        assert_eq!(basis() * p, Vec3::from(wow_to_gltf(p.to_array())));
    }

    #[test]
    fn quaternion_conversion_matches_matrix_conversion() {
        let q = glam::Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0).normalize(), 0.8);
        let m = wow_to_gltf_mat(Mat4::from_quat(q));
        let converted = glam::Quat::from_array(wow_to_gltf_quat(q.to_array()));
        assert!(m.abs_diff_eq(Mat4::from_quat(converted), 1e-5));
    }

    #[test]
    fn export_rigs_body_and_parents_gear_to_bones() {
        let output_path = unique_temp_file("rig");
        let character = rigged_character();
        GlbExporter::export(&character, &output_path).expect("export glb");
        let gltf = glb_json_chunk(&fs::read(&output_path).expect("read glb"));
        let nodes = gltf["nodes"].as_array().expect("nodes");
        // 3 character nodes, Armature, 2 bones.
        assert_eq!(nodes.len(), 6);
        assert_eq!(nodes[3]["name"], "Armature");
        let skin = &gltf["skins"][0];
        assert_eq!(skin["joints"], json!([4, 5]));
        assert_eq!(skin["skeleton"], json!(3));
        // Body is skinned, the sword is not.
        assert_eq!(nodes[0]["skin"], json!(0));
        assert!(nodes[2].get("skin").is_none());
        let sword_attrs = &gltf["meshes"][1]["primitives"][0]["attributes"];
        assert!(sword_attrs.get("JOINTS_0").is_none());
        // Gear hangs off the hand bone; the hand hangs off the root bone, under the Armature.
        assert_eq!(nodes[5]["children"], json!([1]));
        assert_eq!(nodes[4]["children"], json!([5]));
        assert_eq!(nodes[3]["children"], json!([4]));
        assert_eq!(gltf["scenes"][0]["nodes"], json!([0, 3]));
        // Rest translation is converted to glTF space.
        assert_eq!(nodes[4]["translation"], json!([0.0, 1.0, 0.0]));
        // Animation targets the bone node.
        let channel = &gltf["animations"][0]["channels"][0];
        assert_eq!(channel["target"]["node"], json!(5));
        assert_eq!(channel["target"]["path"], json!("rotation"));
        assert_eq!(gltf["animations"][0]["name"], json!("EmoteDance"));
        let _ = fs::remove_file(output_path);
    }

    #[test]
    fn export_without_bones_is_an_unskinned_mesh() {
        let output_path = unique_temp_file("unskinned");
        let mut character = rigged_character();
        character.bones.clear();
        character.animations.clear();
        character.nodes.truncate(1);
        character.primitives.truncate(1);
        GlbExporter::export(&character, &output_path).expect("export glb");
        let gltf = glb_json_chunk(&fs::read(&output_path).expect("read glb"));
        assert!(gltf.get("skins").is_none());
        assert!(gltf["nodes"][0].get("skin").is_none());
        let attributes = &gltf["meshes"][0]["primitives"][0]["attributes"];
        assert!(attributes.get("JOINTS_0").is_none());
        assert_eq!(gltf["scenes"][0]["nodes"], json!([0]));
        let _ = fs::remove_file(output_path);
    }
}
