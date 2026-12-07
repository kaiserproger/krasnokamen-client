//! Submitted sign-board geometry against an extracted vanilla resource pack.

use super::*;
use crate::protocol::content::{ResourceLimits, ResourceSource};
use crate::protocol::models::Baker;
use serde_json::Value;
use std::path::Path;

fn json(root: &Path, path: &str) -> Value {
    let path = root.join("assets/minecraft").join(path);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

fn numbers<const N: usize>(value: &Value) -> [f32; N] {
    let array = value.as_array().expect("resource coordinate array");
    assert_eq!(array.len(), N);
    std::array::from_fn(|i| array[i].as_f64().expect("resource coordinate") as f32)
}

fn submitted_north_face(root: &Path, block: &str, template: &str, texture: &str) {
    let source = ResourceSource::new(vec![root.to_path_buf()], None, ResourceLimits::default())
        .expect("open resource root");
    let blockstate = json(root, &format!("blockstates/{block}.json"));
    let template = json(root, &format!("models/block/{template}.json"));
    let board = &template["elements"][0];
    let min: [f32; 3] = numbers(&board["from"]);
    let max: [f32; 3] = numbers(&board["to"]);
    let uv: [f32; 4] = numbers(&board["faces"]["north"]["uv"]);

    let mut baker = Baker::new(&source);
    let model_index = baker
        .state(
            &format!("minecraft:{block}"),
            &serde_json::json!({"facing": "south"}),
            &blockstate,
        )
        .expect("resolve sign blockstate");
    let raw = baker.into_models().into_iter().nth(model_index).unwrap();
    let sprite = TextureRegion {
        uv: [0.125, 0.25, 0.625, 0.75],
        layer: 7,
        width: 32,
        height: 32,
    };
    let sprite_name = format!("minecraft:block/{texture}");
    let model = raw
        .finish(
            &BTreeMap::from([(sprite_name.clone(), sprite)]),
            &BTreeMap::from([(sprite_name, RenderLayer::Cutout)]),
        )
        .expect("bake sign atlas coordinates");

    let mut content = fixture_content();
    content.models[0] = model;
    let mut world = World::new(0, 16);
    world
        .insert([0, 0], lit_chunk(&[[8, 8, 8]], 1, 16))
        .unwrap();
    let built = build_with(&content, &world, [0, 0, 0]);
    let vertices = &built.geometry.vertices;
    let indices = &built.geometry.indices[RenderLayer::Cutout as usize];

    // Match position to UV independently of the mesher's triangle ordering.
    let [x0, y0, z0] = min.map(|v| 8. + v / 16.);
    let [x1, y1, _] = max.map(|v| 8. + v / 16.);
    let expected_positions = [[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]];
    let [u0, v0, u1, v1] = uv;
    let atlas = |u: f32, v: f32| [0.125 + u / 32., 0.25 + v / 32.];
    let expected_uv = [atlas(u0, v0), atlas(u0, v1), atlas(u1, v1), atlas(u1, v0)];
    let near = |a: f32, b: f32| (a - b).abs() < 0.0001;
    let matching = indices
        .chunks_exact(6)
        .filter(|quad| {
            expected_positions.iter().zip(expected_uv).all(|(pos, uv)| {
                quad.iter().any(|&index| {
                    let vertex = &vertices[index as usize];
                    vertex.texture_layer == 7
                        && (0..3).all(|axis| near(vertex.position[axis], pos[axis]))
                        && (0..2).all(|axis| near(vertex.uv[axis], uv[axis]))
                })
            })
        })
        .count();
    assert_eq!(
        matching, 1,
        "submitted north board face must preserve resource geometry and atlas UVs for {block}"
    );
}

#[test]
#[ignore = "requires SOLARIS_SIGN_ORACLE_RESOURCE_ROOT with extracted vanilla resources"]
fn wall_sign_board_faces_reach_submitted_terrain_geometry() {
    let root = std::env::var_os("SOLARIS_SIGN_ORACLE_RESOURCE_ROOT")
        .expect("set SOLARIS_SIGN_ORACLE_RESOURCE_ROOT");
    let root = Path::new(&root);
    submitted_north_face(root, "oak_wall_sign", "template_wall_sign", "oak_sign");
    submitted_north_face(
        root,
        "oak_wall_hanging_sign",
        "template_wall_hanging_sign",
        "oak_hanging_sign",
    );
}
