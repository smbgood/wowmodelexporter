use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn unique_temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock went backwards")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("wowmodelexport_real_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn glb_json_chunk(bytes: &[u8]) -> Value {
    assert!(bytes.len() >= 20, "glb too small for JSON header");
    assert_eq!(&bytes[0..4], b"glTF", "invalid glb magic");
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("json length")) as usize;
    let json_tag = u32::from_le_bytes(bytes[16..20].try_into().expect("json tag"));
    assert_eq!(json_tag, 0x4E4F534A, "first chunk is not JSON");
    let json_start = 20usize;
    let json_end = json_start + json_len;
    let json_text = std::str::from_utf8(&bytes[json_start..json_end]).expect("utf8 glb json");
    serde_json::from_str(json_text.trim_end()).expect("parse gltf json")
}

#[test]
fn exports_glb_with_real_client_data_when_enabled() {
    let Ok(wow_data) = std::env::var("WME_WOW_DATA") else {
        eprintln!("skipping: WME_WOW_DATA is not set");
        return;
    };
    let wow_data_path = PathBuf::from(&wow_data);
    if !wow_data_path.exists() {
        eprintln!("skipping: WME_WOW_DATA does not exist: {}", wow_data);
        return;
    }

    let temp = unique_temp_dir();
    let output = temp.join("character.glb");
    let config_path = temp.join("config.json");
    let config = serde_json::json!({
        "wow_data_path": wow_data_path,
        "output_path": output,
        "profile": {
            "race": "human",
            "sex": "female",
            "skin_index": 0,
            "face_index": 0,
            "hair_style_index": 0,
            "hair_color_index": 0,
            "facial_hair_index": 0
        },
        "equipment_display_ids": {
            "head": 0,
            "shoulder": 0,
            "chest": 0,
            "hands": 0,
            "mainhand": 0,
            "offhand": 0
        },
        "animation_ids": [0, 4, 5]
    });
    fs::write(
        &config_path,
        serde_json::to_vec_pretty(&config).expect("serialize config"),
    )
    .expect("write config");

    let binary = env!("CARGO_BIN_EXE_wowmodelexport-converter");
    let validate = Command::new(binary)
        .args(["validate", "--config"])
        .arg(&config_path)
        .output()
        .expect("validate command");
    assert!(
        validate.status.success(),
        "validate failed: {}",
        String::from_utf8_lossy(&validate.stderr)
    );

    let export = Command::new(binary)
        .args(["export", "--config"])
        .arg(&config_path)
        .output()
        .expect("export command");
    assert!(
        export.status.success(),
        "export failed: {}",
        String::from_utf8_lossy(&export.stderr)
    );
    assert!(output.exists(), "expected GLB output");
    let bytes = fs::read(&output).expect("read glb");
    assert!(bytes.len() > 20, "glb too small");
    assert_eq!(&bytes[0..4], &[0x67, 0x6C, 0x54, 0x46], "invalid glb magic");

    let gltf = glb_json_chunk(&bytes);
    let nodes = gltf["nodes"].as_array().expect("nodes array");
    assert!(!nodes.is_empty(), "character pass should emit model nodes");
    let joints = gltf["skins"][0]["joints"].as_array().expect("character skin joints");
    assert!(joints.len() > 50, "expected the real M2 skeleton, got {} joints", joints.len());
    let clips = gltf["animations"].as_array().expect("animations array");
    let names = clips.iter().filter_map(|c| c["name"].as_str()).collect::<Vec<_>>();
    assert!(names.contains(&"Stand"), "expected a Stand clip, got {names:?}");
    for clip in clips {
        assert!(!clip["channels"].as_array().expect("channels").is_empty());
    }
    let meshes = gltf["meshes"].as_array().expect("meshes array");
    assert!(!meshes.is_empty(), "character pass should emit meshes");
    // Body meshes are skinned to the character rig.
    assert!(
        meshes
            .iter()
            .any(|mesh| mesh["primitives"][0]["attributes"].get("JOINTS_0").is_some())
    );
}
