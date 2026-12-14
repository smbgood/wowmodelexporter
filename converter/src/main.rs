use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde_json::json;
use wowmodelexport_converter::character::{CharacterAssembler, bake_sequence};
use wowmodelexport_converter::config::{ExportConfig, SequenceSpec};
use wowmodelexport_converter::export::GlbExporter;
use wowmodelexport_converter::snapshots::{ImportSnapshotsOptions, import_snapshots, list_snapshots};
use wowmodelexport_converter::wow::DataPipeline;
use wowmodelexport_converter::wow::archive::ArchiveSet;
use wowmodelexport_converter::wow::dbc::parse_dbc_table;
use wowmodelexport_converter::wow::m2::parse_m2;
use wowmodelexport_converter::wow::blp::{decode_blp_rgba, parse_blp};
use wowmodelexport_converter::wow::skin::parse_embedded_skin;

#[derive(Parser)]
#[command(author, version, about = "WoW 1.12 character exporter for Blender")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Validate {
        #[arg(short, long)]
        config: PathBuf,
    },
    Export {
        #[arg(short, long)]
        config: PathBuf,
    },
    SmokeTest {
        #[arg(short, long)]
        config: PathBuf,
    },
    /// Debug: print rows of a client DBC table whose fields contain `--filter` (as number or string).
    DumpDbc {
        #[arg(long)]
        wow_data_path: PathBuf,
        #[arg(long)]
        table: String,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Debug: summarize an M2's textures, texture units, attachments and animations.
    InspectM2 {
        #[arg(long)]
        wow_data_path: PathBuf,
        #[arg(long)]
        model: String,
    },
    /// Debug: decode a BLP from the archives, report its header, optionally write a PNG.
    DecodeBlp {
        #[arg(long)]
        wow_data_path: PathBuf,
        #[arg(long)]
        texture: String,
        #[arg(long)]
        png: Option<PathBuf>,
    },
    ImportSnapshots {
        #[arg(long)]
        saved_variables: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
        #[arg(long)]
        wow_data_path: PathBuf,
        #[arg(long)]
        output_glb_dir: PathBuf,
        #[arg(long)]
        snapshot_id: Option<usize>,
        #[arg(long)]
        list: bool,
        #[arg(long)]
        use_item_ids_as_display_ids: bool,
        #[arg(long)]
        item_display_lookup: Option<PathBuf>,
        #[arg(long)]
        db_export_lookup: Option<PathBuf>,
    },
}

fn main() {
    if let Err(err) = run() {
        eprintln!(
            "{}",
            json!({
                "ok": false,
                "error": err.to_string(),
            })
        );
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Validate { config } => validate_cmd(&config),
        Commands::Export { config } => export_cmd(&config),
        Commands::SmokeTest { config } => smoke_test_cmd(&config),
        Commands::DumpDbc {
            wow_data_path,
            table,
            filter,
            limit,
        } => dump_dbc_cmd(&wow_data_path, &table, filter.as_deref(), limit),
        Commands::InspectM2 { wow_data_path, model } => inspect_m2_cmd(&wow_data_path, &model),
        Commands::DecodeBlp {
            wow_data_path,
            texture,
            png,
        } => decode_blp_cmd(&wow_data_path, &texture, png.as_ref()),
        Commands::ImportSnapshots {
            saved_variables,
            output_dir,
            wow_data_path,
            output_glb_dir,
            snapshot_id,
            list,
            use_item_ids_as_display_ids,
            item_display_lookup,
            db_export_lookup,
        } => import_snapshots_cmd(
            &saved_variables,
            &output_dir,
            &wow_data_path,
            &output_glb_dir,
            snapshot_id,
            list,
            use_item_ids_as_display_ids,
            item_display_lookup.as_ref(),
            db_export_lookup.as_ref(),
        ),
    }
}

fn validate_cmd(config_path: &PathBuf) -> Result<()> {
    let cfg = ExportConfig::from_json_file(config_path)?;
    let pipeline = DataPipeline::for_config(&cfg);
    let build = pipeline.validate_client()?;
    let summary = pipeline.summarize_data()?;
    println!(
        "{}",
        json!({
            "ok": true,
            "command": "validate",
            "build": build,
            "summary": summary,
        })
    );
    Ok(())
}

fn export_cmd(config_path: &PathBuf) -> Result<()> {
    let mut cfg = ExportConfig::from_json_file(config_path)?;
    let sequences = cfg
        .sequence_files
        .iter()
        .map(|path| SequenceSpec::from_json_file(path))
        .collect::<Result<Vec<_>>>()?;
    for step in sequences.iter().flat_map(|s| &s.steps) {
        if !cfg.animation_ids.contains(&step.animation) {
            cfg.animation_ids.push(step.animation);
        }
    }
    let pipeline = DataPipeline::for_config(&cfg);
    let build = pipeline.validate_client()?;
    let source = pipeline.load_character_source(&cfg)?;
    let adapter_notes = source.adapter_notes.clone();
    let available_base_geosets = source
        .base_model
        .skin
        .as_ref()
        .map(|skin| {
            let mut counts = BTreeMap::<u16, usize>::new();
            for submesh in &skin.submeshes {
                *counts.entry(submesh.geoset_id).or_default() +=
                    usize::from(submesh.triangle_count);
            }
            counts
        })
        .unwrap_or_default();
    let mut assembled = CharacterAssembler::assemble(source)?;
    for spec in &sequences {
        let baked = bake_sequence(&assembled, spec)?;
        assembled.animations.push(baked);
    }
    GlbExporter::export(&assembled, &cfg.output_path)?;
    let size = fs::metadata(&cfg.output_path)
        .with_context(|| format!("failed to inspect {}", cfg.output_path.display()))?
        .len();
    println!(
        "{}",
        json!({
            "ok": true,
            "command": "export",
            "build": build,
            "output_path": cfg.output_path,
            "output_size_bytes": size,
            "export_pass": "rigged_body_gear_animations",
            "bone_count": assembled.bones.len(),
            "material_count": assembled.materials.len(),
            "animations": assembled.animations.iter().map(|clip| json!({
                "name": clip.name,
                "id": clip.animation_id,
                "duration_sec": clip.duration_sec,
                "move_speed": clip.move_speed,
                "animated_bones": clip.tracks.len(),
            })).collect::<Vec<_>>(),
            "assembly_notes": assembled.notes,
            "available_base_geosets": available_base_geosets,
            "selected_geosets": assembled.geosets,
            "geoset_count": assembled.geosets.len(),
            "equipment_count": assembled.equipment.len(),
            "mesh_count": assembled.primitives.len(),
            "node_names": assembled.nodes.iter().map(|node| node.name.as_str()).collect::<Vec<_>>(),
            "adapter_notes": adapter_notes,
        })
    );
    Ok(())
}

fn dump_dbc_cmd(data: &PathBuf, table: &str, filter: Option<&str>, limit: usize) -> Result<()> {
    let archives = ArchiveSet::open(data)?;
    let bytes = archives.read_file(&format!("DBFilesClient\\{table}.dbc"))?;
    let dbc = parse_dbc_table(&bytes)?;
    let mut rows = Vec::new();
    for row in dbc.rows() {
        let fields = (0..row.len())
            .map(|i| match dbc.get_string_start(row, i) {
                Some(text) if row[i] > 16 => text,
                _ => (row[i] as i32).to_string(),
            })
            .collect::<Vec<_>>();
        if let Some(filter) = filter
            && !fields.iter().any(|f| f == filter || (f.len() > 8 && f.to_ascii_lowercase().contains(&filter.to_ascii_lowercase())))
        {
            continue;
        }
        rows.push(fields);
        if rows.len() >= limit {
            break;
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "table": table,
            "field_count": dbc.header.field_count,
            "record_count": dbc.header.record_count,
            "rows": rows,
        }))?
    );
    Ok(())
}

fn inspect_m2_cmd(data: &PathBuf, model_path: &str) -> Result<()> {
    let archives = ArchiveSet::open(data)?;
    let bytes = archives.read_file(model_path)?;
    let model = parse_m2(&bytes)?;
    let skin = parse_embedded_skin(&bytes, model.header.views.offset)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "version": model.header.version,
            "vertices": model.vertices.len(),
            "bones": model.bones.len(),
            "animated_bones": model.bones.iter().filter(|b| !b.rotation.is_empty() || !b.translation.is_empty()).count(),
            "textures": model.textures.iter().map(|t| json!([t.texture_type, t.flags, t.path])).collect::<Vec<_>>(),
            "texture_lookup": model.texture_lookup,
            "render_flags": model.render_flags.iter().map(|r| [r.flags, r.blend_mode]).collect::<Vec<_>>(),
            "submeshes": skin.submeshes.iter().map(|s| json!([s.geoset_id, s.level, s.start_triangle, s.triangle_count])).collect::<Vec<_>>(),
            "texture_units": skin.texture_units.iter().map(|u| json!({
                "submesh": u.submesh_index, "layer": u.material_layer, "flags": u.flags, "shader": u.shader_id,
                "render_flag": u.render_flag_index, "tex_count": u.texture_count, "tex_combo": u.texture_combo_index
            })).collect::<Vec<_>>(),
            "attachments": model.attachments.iter().map(|a| json!([a.id, a.bone, a.position])).collect::<Vec<_>>(),
            "animations": model.animations.iter().map(|a| json!([a.id, a.sub_id, a.start_ms, a.end_ms])).collect::<Vec<_>>(),
            "global_sequences": model.global_sequences,
        }))?
    );
    Ok(())
}

fn decode_blp_cmd(data: &PathBuf, texture: &str, png_path: Option<&PathBuf>) -> Result<()> {
    let archives = ArchiveSet::open(data)?;
    let bytes = archives.read_file(texture)?;
    let header = parse_blp(&bytes)?;
    let decoded = decode_blp_rgba(&bytes);
    if let (Ok(image), Some(png_path)) = (&decoded, png_path) {
        let file = fs::File::create(png_path)?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&image.rgba)?;
    }
    println!(
        "{}",
        json!({
            "texture": texture,
            "bytes": bytes.len(),
            "magic": String::from_utf8_lossy(&bytes[0..4]),
            "header": format!("{header:?}"),
            "decoded": decoded.as_ref().map(|i| format!("{}x{}", i.width, i.height)).map_err(|e| format!("{e:#}")),
        })
    );
    Ok(())
}

fn smoke_test_cmd(config_path: &PathBuf) -> Result<()> {
    export_cmd(config_path)?;
    let cfg = ExportConfig::from_json_file(config_path)?;
    let bytes = fs::read(&cfg.output_path)
        .with_context(|| format!("failed to read {}", cfg.output_path.display()))?;
    let valid_glb = bytes.len() > 12 && bytes[0..4] == [0x67, 0x6C, 0x54, 0x46];
    println!(
        "{}",
        json!({
            "ok": valid_glb,
            "command": "smoke-test",
            "output_path": cfg.output_path,
            "detected_magic": if bytes.len() >= 4 { &bytes[0..4] } else { &[] },
            "output_size_bytes": bytes.len(),
        })
    );
    if !valid_glb {
        anyhow::bail!("smoke test failed: invalid glb header");
    }
    Ok(())
}

fn import_snapshots_cmd(
    saved_variables: &PathBuf,
    output_dir: &PathBuf,
    wow_data_path: &PathBuf,
    output_glb_dir: &PathBuf,
    snapshot_id: Option<usize>,
    list_only: bool,
    use_item_ids_as_display_ids: bool,
    item_display_lookup: Option<&PathBuf>,
    db_export_lookup: Option<&PathBuf>,
) -> Result<()> {
    if list_only {
        let snapshots = list_snapshots(saved_variables)?;
        println!(
            "{}",
            json!({
                "ok": true,
                "command": "import-snapshots",
                "mode": "list",
                "found": snapshots.len(),
                "snapshots": snapshots,
            })
        );
        return Ok(());
    }

    let opts = ImportSnapshotsOptions {
        saved_variables_path: saved_variables.clone(),
        output_dir: output_dir.clone(),
        wow_data_path: wow_data_path.clone(),
        output_glb_dir: output_glb_dir.clone(),
        snapshot_id,
        use_item_ids_as_display_ids,
        item_display_lookup_path: item_display_lookup.cloned(),
        db_export_lookup_path: db_export_lookup.cloned(),
    };

    let result = import_snapshots(&opts)?;
    println!(
        "{}",
        json!({
            "ok": true,
            "command": "import-snapshots",
            "mode": "generate",
            "found": result.found,
            "generated": result.generated,
            "resolved_slots": result.resolved_slots,
            "unresolved_slots": result.unresolved_slots,
        })
    );
    Ok(())
}
