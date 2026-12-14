use anyhow::{Context, Result, anyhow, bail};

#[derive(Debug, Clone, Copy)]
pub struct M2ArrayRef {
    pub count: u32,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct M2Header {
    pub version: u32,
    pub name: Option<String>,
    pub global_sequences: M2ArrayRef,
    pub animations: M2ArrayRef,
    pub animation_lookup: M2ArrayRef,
    pub playable_animation_lookup: M2ArrayRef,
    pub bones: M2ArrayRef,
    pub key_bone_lookup: M2ArrayRef,
    pub vertices: M2ArrayRef,
    pub views: M2ArrayRef,
    pub colors: M2ArrayRef,
    pub textures: M2ArrayRef,
    pub transparency: M2ArrayRef,
    pub texture_flipbooks: M2ArrayRef,
    pub texture_animations: M2ArrayRef,
    pub tex_replace: M2ArrayRef,
    pub render_flags: M2ArrayRef,
    pub bone_lookup_table: M2ArrayRef,
    pub texture_lookup: M2ArrayRef,
    pub texture_units: M2ArrayRef,
    pub transparency_lookup: M2ArrayRef,
    pub texture_animation_lookup: M2ArrayRef,
    pub bounding_triangles: M2ArrayRef,
    pub bounding_vertices: M2ArrayRef,
    pub bounding_normals: M2ArrayRef,
    pub attachments: M2ArrayRef,
    pub attachment_lookup: M2ArrayRef,
    pub events: M2ArrayRef,
    pub lights: M2ArrayRef,
    pub cameras: M2ArrayRef,
    pub camera_lookup: M2ArrayRef,
    pub ribbon_emitters: M2ArrayRef,
    pub particle_emitters: M2ArrayRef,
    pub unknown_v257: Option<M2ArrayRef>,
}

#[derive(Debug, Clone)]
pub struct M2Vertex {
    pub position: [f32; 3],
    pub bone_weights: [u8; 4],
    pub bone_indices: [u8; 4],
    pub normal: [f32; 3],
    pub uv0: [f32; 2],
}

/// A vanilla (pre-WotLK) animation track: one global timeline in milliseconds,
/// with `ranges[sequence_index]` giving the inclusive key range for each sequence.
#[derive(Debug, Clone, Default)]
pub struct M2Track<T> {
    pub interpolation: u16,
    pub global_sequence: i16,
    pub ranges: Vec<(u32, u32)>,
    pub times: Vec<u32>,
    pub values: Vec<T>,
}

impl<T> M2Track<T> {
    pub fn is_empty(&self) -> bool {
        self.times.is_empty() || self.values.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct M2Bone {
    pub key_bone_id: i32,
    pub flags: u32,
    pub parent_index: i16,
    pub translation: M2Track<[f32; 3]>,
    /// Float quaternions stored x, y, z, w.
    pub rotation: M2Track<[f32; 4]>,
    pub scale: M2Track<[f32; 3]>,
    pub pivot: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
pub struct M2RenderFlag {
    pub flags: u16,
    pub blend_mode: u16,
}

#[derive(Debug, Clone)]
pub struct M2Animation {
    pub id: u16,
    pub sub_id: u16,
    pub start_ms: u32,
    pub end_ms: u32,
    /// Ground speed the animation was authored for (yards per second), 0 for in-place.
    pub move_speed: f32,
}

#[derive(Debug, Clone)]
pub struct M2Attachment {
    pub id: u32,
    pub bone: u16,
    pub position: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct M2TextureDef {
    pub texture_type: u32,
    pub flags: u32,
    pub path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct M2Model {
    pub header: M2Header,
    pub vertices: Vec<M2Vertex>,
    pub bones: Vec<M2Bone>,
    pub animations: Vec<M2Animation>,
    pub global_sequences: Vec<u32>,
    pub attachments: Vec<M2Attachment>,
    pub textures: Vec<M2TextureDef>,
    pub texture_lookup: Vec<u16>,
    pub render_flags: Vec<M2RenderFlag>,
}

const M2_VERSION_CLASSIC: u32 = 256;
const M2_VERSION_CLASSIC_V257: u32 = 257;
const M2_HEADER_SIZE_V256: usize = 0x144;
const M2_HEADER_SIZE_V257: usize = 0x14C;
const MAX_BONES: usize = 256;
const VIEW_RECORD_SIZE: usize = 44;

pub fn parse_m2(bytes: &[u8]) -> Result<M2Model> {
    if bytes.len() < M2_HEADER_SIZE_V256 {
        bail!("M2 file too small: {} bytes", bytes.len());
    }
    if &bytes[0..4] != b"MD20" {
        bail!("invalid M2 signature; expected MD20");
    }

    let version = read_u32(bytes, 4)?;
    if version != M2_VERSION_CLASSIC && version != M2_VERSION_CLASSIC_V257 {
        bail!("unsupported M2 version {version}; expected 256 or 257");
    }
    let min_header = if version == M2_VERSION_CLASSIC_V257 {
        M2_HEADER_SIZE_V257
    } else {
        M2_HEADER_SIZE_V256
    };
    if bytes.len() < min_header {
        bail!(
            "M2 file too small for v{version} header: {} bytes < {}",
            bytes.len(),
            min_header
        );
    }

    let name_ref = read_array(bytes, 8)?;
    let header = M2Header {
        version,
        name: read_c_string(bytes, name_ref.offset as usize, name_ref.count as usize),
        global_sequences: read_array(bytes, 20)?,
        animations: read_array(bytes, 28)?,
        animation_lookup: read_array(bytes, 36)?,
        playable_animation_lookup: read_array(bytes, 44)?,
        bones: read_array(bytes, 52)?,
        key_bone_lookup: read_array(bytes, 60)?,
        vertices: read_array(bytes, 68)?,
        views: read_array(bytes, 76)?,
        colors: read_array(bytes, 84)?,
        textures: read_array(bytes, 92)?,
        transparency: read_array(bytes, 100)?,
        // Pre-WotLK headers carry texture flipbooks here, shifting the rest by 8.
        texture_flipbooks: read_array(bytes, 108)?,
        texture_animations: read_array(bytes, 116)?,
        tex_replace: read_array(bytes, 124)?,
        render_flags: read_array(bytes, 132)?,
        bone_lookup_table: read_array(bytes, 140)?,
        texture_lookup: read_array(bytes, 148)?,
        texture_units: read_array(bytes, 156)?,
        transparency_lookup: read_array(bytes, 164)?,
        texture_animation_lookup: read_array(bytes, 172)?,
        bounding_triangles: read_array(bytes, 236)?,
        bounding_vertices: read_array(bytes, 244)?,
        bounding_normals: read_array(bytes, 252)?,
        attachments: read_array(bytes, 260)?,
        attachment_lookup: read_array(bytes, 268)?,
        events: read_array(bytes, 276)?,
        lights: read_array(bytes, 284)?,
        cameras: read_array(bytes, 292)?,
        camera_lookup: read_array(bytes, 300)?,
        ribbon_emitters: read_array(bytes, 308)?,
        particle_emitters: read_array(bytes, 316)?,
        unknown_v257: if version == M2_VERSION_CLASSIC_V257 {
            Some(read_array(bytes, 324)?)
        } else {
            None
        },
    };

    // Validate descriptor ranges that affect export behavior.
    checked_array_bounds(bytes, header.views, VIEW_RECORD_SIZE, "view")?;

    let vertices = parse_vertices(bytes, header.vertices)?;
    let bones = parse_bones(bytes, header.bones)?;
    let animations = parse_animations(bytes, header.animations)?;
    let attachments = parse_attachments(bytes, header.attachments)?;
    let textures = parse_textures(bytes, header.textures)?;
    let texture_lookup = parse_u16_array(bytes, header.texture_lookup, "texture lookup")?;
    let global_sequences = parse_u32_array(bytes, header.global_sequences, "global sequence")?;
    let render_flags = match checked_array_bounds(bytes, header.render_flags, 4, "render flag")? {
        None => Vec::new(),
        Some((base, count)) => (0..count)
            .map(|i| {
                Ok(M2RenderFlag {
                    flags: read_u16(bytes, base + i * 4)?,
                    blend_mode: read_u16(bytes, base + i * 4 + 2)?,
                })
            })
            .collect::<Result<Vec<_>>>()?,
    };
    validate_bone_parents(&bones)?;
    validate_vertex_joint_indices(&vertices, &bones)?;

    Ok(M2Model {
        header,
        vertices,
        bones,
        animations,
        global_sequences,
        attachments,
        textures,
        texture_lookup,
        render_flags,
    })
}

fn parse_vertices(bytes: &[u8], ar: M2ArrayRef) -> Result<Vec<M2Vertex>> {
    let Some((base, count)) = checked_array_bounds(bytes, ar, 48, "vertex")? else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * 48;
        out.push(M2Vertex {
            position: [
                read_f32(bytes, off)?,
                read_f32(bytes, off + 4)?,
                read_f32(bytes, off + 8)?,
            ],
            bone_weights: [
                read_u8(bytes, off + 12)?,
                read_u8(bytes, off + 13)?,
                read_u8(bytes, off + 14)?,
                read_u8(bytes, off + 15)?,
            ],
            bone_indices: [
                read_u8(bytes, off + 16)?,
                read_u8(bytes, off + 17)?,
                read_u8(bytes, off + 18)?,
                read_u8(bytes, off + 19)?,
            ],
            normal: [
                read_f32(bytes, off + 20)?,
                read_f32(bytes, off + 24)?,
                read_f32(bytes, off + 28)?,
            ],
            uv0: [read_f32(bytes, off + 32)?, read_f32(bytes, off + 36)?],
        });
    }
    Ok(out)
}

fn parse_bones(bytes: &[u8], ar: M2ArrayRef) -> Result<Vec<M2Bone>> {
    if ar.count as usize > MAX_BONES {
        bail!("bone count {} exceeds supported max {}", ar.count, MAX_BONES);
    }
    let Some((base, count)) = checked_array_bounds(bytes, ar, 108, "bone")? else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * 108;
        let pivot_off = off + 96;
        out.push(M2Bone {
            key_bone_id: read_i32(bytes, off)?,
            flags: read_u32(bytes, off + 4)?,
            parent_index: read_i16(bytes, off + 8)?,
            translation: parse_track(bytes, off + 12, 12, |b, o| read_f32x3(b, o))
                .with_context(|| format!("bone {i} translation track"))?,
            rotation: parse_track(bytes, off + 40, 16, |b, o| {
                Ok([
                    read_f32(b, o)?,
                    read_f32(b, o + 4)?,
                    read_f32(b, o + 8)?,
                    read_f32(b, o + 12)?,
                ])
            })
            .with_context(|| format!("bone {i} rotation track"))?,
            scale: parse_track(bytes, off + 68, 12, |b, o| read_f32x3(b, o))
                .with_context(|| format!("bone {i} scale track"))?,
            pivot: [
                read_f32(bytes, pivot_off)?,
                read_f32(bytes, pivot_off + 4)?,
                read_f32(bytes, pivot_off + 8)?,
            ],
        });
    }
    Ok(out)
}

fn parse_animations(bytes: &[u8], ar: M2ArrayRef) -> Result<Vec<M2Animation>> {
    let Some((base, count)) = checked_array_bounds(bytes, ar, 68, "animation")? else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * 68;
        out.push(M2Animation {
            id: read_u16(bytes, off)?,
            sub_id: read_u16(bytes, off + 2)?,
            start_ms: read_u32(bytes, off + 4)?,
            end_ms: read_u32(bytes, off + 8)?,
            move_speed: read_f32(bytes, off + 12)?,
        });
    }
    Ok(out)
}

fn parse_attachments(bytes: &[u8], ar: M2ArrayRef) -> Result<Vec<M2Attachment>> {
    let Some((base, count)) = checked_array_bounds(bytes, ar, 48, "attachment")? else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * 48;
        out.push(M2Attachment {
            id: read_u32(bytes, off)?,
            bone: read_u16(bytes, off + 4)?,
            position: [
                read_f32(bytes, off + 8)?,
                read_f32(bytes, off + 12)?,
                read_f32(bytes, off + 16)?,
            ],
        });
    }
    Ok(out)
}

fn parse_textures(bytes: &[u8], ar: M2ArrayRef) -> Result<Vec<M2TextureDef>> {
    let Some((base, count)) = checked_array_bounds(bytes, ar, 16, "texture")? else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * 16;
        let texture_type = read_u32(bytes, off)?;
        let flags = read_u32(bytes, off + 4)?;
        let name_count = read_u32(bytes, off + 8)? as usize;
        let name_ofs = read_u32(bytes, off + 12)? as usize;
        out.push(M2TextureDef {
            texture_type,
            flags,
            path: read_c_string(bytes, name_ofs, name_count),
        });
    }
    Ok(out)
}

/// Parses a vanilla `M2TrackOld` header (28 bytes) at `offset`.
fn parse_track<T>(
    bytes: &[u8],
    offset: usize,
    value_stride: usize,
    read_value: impl Fn(&[u8], usize) -> Result<T>,
) -> Result<M2Track<T>> {
    let interpolation = read_u16(bytes, offset)?;
    let global_sequence = read_i16(bytes, offset + 2)?;
    let ranges_ref = read_array(bytes, offset + 4)?;
    let times_ref = read_array(bytes, offset + 12)?;
    let values_ref = read_array(bytes, offset + 20)?;
    let ranges = match checked_array_bounds(bytes, ranges_ref, 8, "track range")? {
        None => Vec::new(),
        Some((base, count)) => (0..count)
            .map(|i| Ok((read_u32(bytes, base + i * 8)?, read_u32(bytes, base + i * 8 + 4)?)))
            .collect::<Result<Vec<_>>>()?,
    };
    let times = parse_u32_array(bytes, times_ref, "track timestamp")?;
    let values = match checked_array_bounds(bytes, values_ref, value_stride, "track value")? {
        None => Vec::new(),
        Some((base, count)) => (0..count)
            .map(|i| read_value(bytes, base + i * value_stride))
            .collect::<Result<Vec<_>>>()?,
    };
    if times.len() != values.len() {
        bail!(
            "track has {} timestamps but {} values",
            times.len(),
            values.len()
        );
    }
    Ok(M2Track {
        interpolation,
        global_sequence,
        ranges,
        times,
        values,
    })
}

fn parse_u16_array(bytes: &[u8], ar: M2ArrayRef, label: &str) -> Result<Vec<u16>> {
    match checked_array_bounds(bytes, ar, 2, label)? {
        None => Ok(Vec::new()),
        Some((base, count)) => (0..count).map(|i| read_u16(bytes, base + i * 2)).collect(),
    }
}

fn parse_u32_array(bytes: &[u8], ar: M2ArrayRef, label: &str) -> Result<Vec<u32>> {
    match checked_array_bounds(bytes, ar, 4, label)? {
        None => Ok(Vec::new()),
        Some((base, count)) => (0..count).map(|i| read_u32(bytes, base + i * 4)).collect(),
    }
}

fn read_f32x3(bytes: &[u8], offset: usize) -> Result<[f32; 3]> {
    Ok([
        read_f32(bytes, offset)?,
        read_f32(bytes, offset + 4)?,
        read_f32(bytes, offset + 8)?,
    ])
}

fn read_array(bytes: &[u8], offset: usize) -> Result<M2ArrayRef> {
    Ok(M2ArrayRef {
        count: read_u32(bytes, offset)?,
        offset: read_u32(bytes, offset + 4)?,
    })
}

fn checked_array_bounds(
    bytes: &[u8],
    ar: M2ArrayRef,
    stride: usize,
    label: &str,
) -> Result<Option<(usize, usize)>> {
    if ar.count == 0 {
        return Ok(None);
    }
    if stride == 0 {
        bail!("{label} array cannot have zero stride");
    }
    let stride_u32 = u32::try_from(stride)
        .map_err(|_| anyhow!("{label} stride {stride} does not fit into u32 format limits"))?;
    let byte_len_u32 = ar
        .count
        .checked_mul(stride_u32)
        .ok_or_else(|| anyhow!("{label} range overflow for count={} stride={}", ar.count, stride))?;
    let end_u32 = ar.offset.checked_add(byte_len_u32).ok_or_else(|| {
        anyhow!(
            "{label} range overflow for offset={} size={}",
            ar.offset,
            byte_len_u32
        )
    })?;
    let count = ar.count as usize;
    let base = ar.offset as usize;
    let end = end_u32 as usize;
    if end > bytes.len() {
        bail!(
            "{label} block out of range: offset={} count={} stride={} bytes={}",
            base,
            count,
            stride,
            bytes.len()
        );
    }
    Ok(Some((base, count)))
}

fn validate_bone_parents(bones: &[M2Bone]) -> Result<()> {
    for (idx, bone) in bones.iter().enumerate() {
        if bone.parent_index >= 0 && usize::from(bone.parent_index as u16) >= bones.len() {
            bail!(
                "bone {idx} parent index {} is out of range for {} bones",
                bone.parent_index,
                bones.len()
            );
        }
    }
    Ok(())
}

fn validate_vertex_joint_indices(vertices: &[M2Vertex], bones: &[M2Bone]) -> Result<()> {
    if bones.is_empty() {
        return Ok(());
    }
    for (vertex_idx, vertex) in vertices.iter().enumerate() {
        for slot in 0..4 {
            if vertex.bone_weights[slot] == 0 {
                continue;
            }
            let joint = usize::from(vertex.bone_indices[slot]);
            if joint >= bones.len() {
                bail!(
                    "vertex {} joint slot {} references bone {} but only {} bones were parsed",
                    vertex_idx,
                    slot,
                    joint,
                    bones.len()
                );
            }
        }
    }
    Ok(())
}

fn read_c_string(bytes: &[u8], offset: usize, count: usize) -> Option<String> {
    if count == 0 || offset >= bytes.len() {
        return None;
    }
    let end = offset.saturating_add(count).min(bytes.len());
    let slice = &bytes[offset..end];
    let end_zero = slice.iter().position(|b| *b == 0).unwrap_or(slice.len());
    if end_zero == 0 {
        return None;
    }
    String::from_utf8(slice[..end_zero].to_vec()).ok()
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8> {
    bytes
        .get(offset)
        .copied()
        .ok_or_else(|| anyhow!("missing u8 at offset {offset}"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    let mut arr = [0u8; 2];
    arr.copy_from_slice(
        bytes
            .get(offset..offset + 2)
            .ok_or_else(|| anyhow!("missing u16 at offset {offset}"))?,
    );
    Ok(u16::from_le_bytes(arr))
}

fn read_i16(bytes: &[u8], offset: usize) -> Result<i16> {
    Ok(read_u16(bytes, offset)? as i16)
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    let mut arr = [0u8; 4];
    arr.copy_from_slice(
        bytes
            .get(offset..offset + 4)
            .ok_or_else(|| anyhow!("missing u32 at offset {offset}"))?,
    );
    Ok(u32::from_le_bytes(arr))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32> {
    Ok(read_u32(bytes, offset)? as i32)
}

fn read_f32(bytes: &[u8], offset: usize) -> Result<f32> {
    let mut arr = [0u8; 4];
    arr.copy_from_slice(
        bytes
            .get(offset..offset + 4)
            .ok_or_else(|| anyhow!("missing f32 at offset {offset}"))?,
    );
    Ok(f32::from_le_bytes(arr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_array(bytes: &mut [u8], base: usize, count: u32, offset: u32) {
        bytes[base..base + 4].copy_from_slice(&count.to_le_bytes());
        bytes[base + 4..base + 8].copy_from_slice(&offset.to_le_bytes());
    }

    fn put_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn base_fixture() -> Vec<u8> {
        let mut bytes = vec![0u8; 4096];
        bytes[0..4].copy_from_slice(b"MD20");
        bytes[4..8].copy_from_slice(&M2_VERSION_CLASSIC.to_le_bytes());
        write_array(&mut bytes, 8, 0, 0);
        write_array(&mut bytes, 20, 0, 0);
        write_array(&mut bytes, 28, 1, 1024);
        write_array(&mut bytes, 36, 0, 0);
        write_array(&mut bytes, 44, 0, 0);
        write_array(&mut bytes, 52, 1, 1200);
        write_array(&mut bytes, 60, 0, 0);
        write_array(&mut bytes, 68, 1, 1400);
        write_array(&mut bytes, 76, 2, 1600);
        write_array(&mut bytes, 84, 0, 0);
        write_array(&mut bytes, 92, 1, 1700);
        write_array(&mut bytes, 100, 0, 0);
        write_array(&mut bytes, 108, 0, 0);
        write_array(&mut bytes, 116, 0, 0);
        write_array(&mut bytes, 124, 0, 0);
        write_array(&mut bytes, 132, 0, 0);
        write_array(&mut bytes, 140, 0, 0);
        write_array(&mut bytes, 148, 0, 0);
        write_array(&mut bytes, 156, 0, 0);
        write_array(&mut bytes, 164, 0, 0);
        write_array(&mut bytes, 236, 0, 0);
        write_array(&mut bytes, 244, 0, 0);
        write_array(&mut bytes, 252, 0, 0);
        write_array(&mut bytes, 260, 1, 1800);
        write_array(&mut bytes, 268, 0, 0);
        write_array(&mut bytes, 276, 0, 0);
        write_array(&mut bytes, 284, 0, 0);
        write_array(&mut bytes, 292, 0, 0);
        write_array(&mut bytes, 300, 0, 0);
        write_array(&mut bytes, 308, 0, 0);
        write_array(&mut bytes, 316, 0, 0);

        // Animation.
        bytes[1024..1026].copy_from_slice(&4u16.to_le_bytes());
        bytes[1026..1028].copy_from_slice(&0u16.to_le_bytes());
        bytes[1028..1032].copy_from_slice(&0u32.to_le_bytes());
        bytes[1032..1036].copy_from_slice(&1600u32.to_le_bytes());

        // Bone (108 bytes).
        bytes[1200..1204].copy_from_slice(&2i32.to_le_bytes());
        bytes[1208..1210].copy_from_slice(&(-1i16).to_le_bytes());
        put_f32(&mut bytes, 1296, 10.0);
        put_f32(&mut bytes, 1300, 11.0);
        put_f32(&mut bytes, 1304, 12.0);

        // Vertex (48 bytes).
        put_f32(&mut bytes, 1400, 1.0);
        put_f32(&mut bytes, 1404, 2.0);
        put_f32(&mut bytes, 1408, 3.0);
        bytes[1412..1416].copy_from_slice(&[255, 0, 0, 0]);
        bytes[1416..1420].copy_from_slice(&[0, 0, 0, 0]);
        put_f32(&mut bytes, 1420, 0.0);
        put_f32(&mut bytes, 1424, 1.0);
        put_f32(&mut bytes, 1428, 0.0);
        put_f32(&mut bytes, 1432, 0.25);
        put_f32(&mut bytes, 1436, 0.75);

        // Texture entry and file name.
        bytes[1700..1704].copy_from_slice(&1u32.to_le_bytes());
        bytes[1704..1708].copy_from_slice(&2u32.to_le_bytes());
        bytes[1708..1712].copy_from_slice(&6u32.to_le_bytes());
        bytes[1712..1716].copy_from_slice(&1900u32.to_le_bytes());
        bytes[1900..1906].copy_from_slice(b"a.blp\0");

        // Attachment entry (48 bytes).
        bytes[1800..1804].copy_from_slice(&9u32.to_le_bytes());
        bytes[1804..1806].copy_from_slice(&3u16.to_le_bytes());
        put_f32(&mut bytes, 1808, 1.5);
        put_f32(&mut bytes, 1812, 2.5);
        put_f32(&mut bytes, 1816, 3.5);

        bytes
    }

    #[test]
    fn parse_m2_uses_canonical_offsets_and_record_sizes() {
        let mut bytes = base_fixture();
        // Old parser slots are filled with different values to prove canonical mapping.
        write_array(&mut bytes, 40, 7, 777);
        write_array(&mut bytes, 80, 13, 1313);
        write_array(&mut bytes, 184, 15, 1515); // bounding box floats, not an array

        let model = parse_m2(&bytes).expect("parse m2");
        assert_eq!(model.vertices.len(), 1);
        assert_eq!(model.vertices[0].uv0, [0.25, 0.75]);
        assert_eq!(model.bones.len(), 1);
        assert_eq!(model.bones[0].parent_index, -1);
        assert_eq!(model.bones[0].pivot, [10.0, 11.0, 12.0]);
        assert_eq!(model.animations.len(), 1);
        assert_eq!(model.animations[0].id, 4);
        assert_eq!(model.header.playable_animation_lookup.count, 777);
        assert_eq!(model.header.views.count, 2);
        assert_eq!(model.textures.len(), 1);
        assert_eq!(model.textures[0].texture_type, 1);
        assert_eq!(model.textures[0].flags, 2);
        assert_eq!(model.textures[0].path.as_deref(), Some("a.blp"));
        assert_eq!(model.attachments.len(), 1);
        assert_eq!(model.attachments[0].id, 9);
        assert_eq!(model.attachments[0].position, [1.5, 2.5, 3.5]);
    }

    #[test]
    fn parses_vanilla_bone_tracks() {
        let mut bytes = base_fixture();
        let bone = 1200usize;
        // Rotation track (M2TrackOld at bone+40): interp 1, no global sequence,
        // one range, two timestamps, two float quaternions.
        bytes[bone + 40..bone + 42].copy_from_slice(&1u16.to_le_bytes());
        bytes[bone + 42..bone + 44].copy_from_slice(&(-1i16).to_le_bytes());
        write_array(&mut bytes, bone + 44, 1, 2000);
        write_array(&mut bytes, bone + 52, 2, 2008);
        write_array(&mut bytes, bone + 60, 2, 2016);
        bytes[2000..2004].copy_from_slice(&0u32.to_le_bytes());
        bytes[2004..2008].copy_from_slice(&1u32.to_le_bytes());
        bytes[2008..2012].copy_from_slice(&0u32.to_le_bytes());
        bytes[2012..2016].copy_from_slice(&1600u32.to_le_bytes());
        for (i, v) in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.7071, 0.7071].iter().enumerate() {
            put_f32(&mut bytes, 2016 + i * 4, *v);
        }
        // Texture lookup (148) and render flags (132) use the pre-WotLK offsets.
        write_array(&mut bytes, 148, 1, 2100);
        write_array(&mut bytes, 132, 1, 2104);
        bytes[2100..2102].copy_from_slice(&0u16.to_le_bytes());
        bytes[2104..2106].copy_from_slice(&4u16.to_le_bytes());
        bytes[2106..2108].copy_from_slice(&1u16.to_le_bytes());

        let model = parse_m2(&bytes).expect("parse m2");
        let rotation = &model.bones[0].rotation;
        assert_eq!(rotation.interpolation, 1);
        assert_eq!(rotation.global_sequence, -1);
        assert_eq!(rotation.ranges, vec![(0, 1)]);
        assert_eq!(rotation.times, vec![0, 1600]);
        assert_eq!(rotation.values[1], [0.0, 0.0, 0.7071, 0.7071]);
        assert!(model.bones[0].translation.is_empty());
        assert_eq!(model.texture_lookup, vec![0]);
        assert_eq!(model.render_flags[0].flags, 4);
        assert_eq!(model.render_flags[0].blend_mode, 1);
    }

    #[test]
    fn rejects_unsupported_version() {
        let mut bytes = base_fixture();
        bytes[4..8].copy_from_slice(&42u32.to_le_bytes());
        let err = parse_m2(&bytes).expect_err("unsupported version must fail");
        assert!(err.to_string().contains("unsupported M2 version"));
    }

    #[test]
    fn rejects_out_of_range_vertex_block() {
        let mut bytes = base_fixture();
        write_array(&mut bytes, 68, 1, 4080);
        let err = parse_m2(&bytes).expect_err("truncated vertex block must fail");
        assert!(err.to_string().contains("vertex block out of range"));
    }

    #[test]
    fn rejects_overflowed_array_range() {
        let mut bytes = base_fixture();
        write_array(&mut bytes, 68, u32::MAX, 1400);
        let err = parse_m2(&bytes).expect_err("overflowed range must fail");
        assert!(err.to_string().contains("vertex range overflow"));
    }

    #[test]
    fn rejects_excessive_bone_count() {
        let mut bytes = base_fixture();
        write_array(&mut bytes, 52, 257, 1200);
        let err = parse_m2(&bytes).expect_err("too many bones must fail");
        assert!(err.to_string().contains("exceeds supported max"));
    }

    #[test]
    fn rejects_invalid_bone_parent() {
        let mut bytes = base_fixture();
        write_array(&mut bytes, 52, 2, 1200);
        bytes[1308..1312].copy_from_slice(&3i32.to_le_bytes());
        bytes[1316..1318].copy_from_slice(&7i16.to_le_bytes());
        let err = parse_m2(&bytes).expect_err("invalid parent must fail");
        assert!(err.to_string().contains("parent index"));
    }

    #[test]
    fn rejects_out_of_range_weighted_joint() {
        let mut bytes = base_fixture();
        bytes[1412..1416].copy_from_slice(&[200, 0, 0, 0]);
        bytes[1416..1420].copy_from_slice(&[9, 0, 0, 0]);
        let err = parse_m2(&bytes).expect_err("joint index must be validated");
        assert!(err.to_string().contains("references bone"));
    }
}
