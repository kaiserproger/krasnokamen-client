//! Village block-entity regression tests: chest, bell and the geometry-only
//! factories admit the real static geometry pass with authored fixture rigs and
//! textures. 26.3 has no bed block entity (beds are block models), so no bed
//! fixture lives here.
//!
//! These tests route through `Store::append_static_block_geometry`, the same
//! entry the native scene uses for geometry-only factories, so a missing rig,
//! missing texture or scene-integration skip fails here instead of rendering
//! an invisible village. Quad counts are honest authored-fixture counts, not
//! vanilla asset bytes: they prove the rig path emits nonempty geometry with
//! the correct entity texture region, without depending on ignored Mojang
//! resources.
use super::super::resources::{Bone, BoneRole};
use super::*;
use std::{collections::BTreeMap, sync::Arc};

fn quad(x: f32, y: f32, z: f32, w: f32, h: f32) -> [[f32; 5]; 4] {
    [
        [x, y, z, 0., 0.],
        [x + w, y, z, 1., 0.],
        [x + w, y + h, z, 1., 1.],
        [x, y + h, z, 0., 1.],
    ]
}

fn bone(name: &str, pivot: [f32; 3], quads: Vec<[[f32; 5]; 4]>) -> Bone {
    Bone {
        parent: None,
        pivot: Vec3::from_array(pivot),
        rotation: Vec3::ZERO,
        scale: Vec3::ONE,
        role: BoneRole::Fixed,
        name: name.into(),
        normals: vec![[0., 0., 1.]; quads.len()],
        quads,
    }
}

fn models_with(rigs: Vec<(String, Rig)>) -> Models {
    Models {
        rigs: rigs.into_iter().collect(),
        schemas: Default::default(),
        families: BTreeMap::new(),
        builtin_variants: BTreeMap::new(),
        simple_particles: Vec::new(),
        default_skins: Vec::new(),
        poses: BTreeMap::new(),
        attributes: BTreeMap::new(),
        attribute_ids: BTreeMap::new(),
        digest: String::new(),
        armor_models: BTreeMap::new(),
        motion: Default::default(),
    }
}

fn test_region(layer: u32) -> TextureRegion {
    TextureRegion {
        layer,
        uv: [0., 0., 1., 1.],
        width: 64,
        height: 64,
    }
}

/// Single-state fixture: `Content::test_cube` state 1 carries the village
/// block, its received properties and its constructor projection.
fn village_content(
    block: &str,
    entity: &str,
    props: BTreeMap<String, String>,
    textures: Vec<(&str, u32)>,
) -> Content {
    let mut content = Content::test_cube();
    content.names[1] = block.into();
    content.block_entity_names.insert(7, entity.into());
    content.insert_test_state_properties(1, props);
    content.insert_test_placement_metadata(1, serde_json::json!({"block_entity_type": entity}));
    for (name, layer) in textures {
        content.insert_test_texture(name, test_region(layer));
    }
    content
}

fn place(store: &mut super::super::Store, content: &Content, position: [i32; 3]) {
    store.ensure_block_entity(position, 1, content, 1).unwrap();
}

fn render_static(
    store: &mut super::super::Store,
    content: &Content,
    world: &World,
    origin: [f64; 3],
    camera: [f64; 3],
    partial: f32,
    out: &mut DynamicGeometry,
) -> super::super::PresentationStats {
    store
        .append_static_block_geometry(
            crate::entities::StaticBlockSceneFrame {
                content,
                world,
                origin,
                camera,
                camera_rotation: [0., 0.],
                radius: 32.,
                scoping: false,
                text_filtering: false,
                operator_overlay_visible: false,
                game_time: 0,
                partial,
                clock_environment: None,
                sample_light: &|_| Ok(Some([7., 3.])),
            },
            out,
        )
        .unwrap()
}

fn camera_for(position: [i32; 3]) -> ([f64; 3], [f64; 3]) {
    let origin = position.map(f64::from);
    let camera = [
        f64::from(position[0]) + 0.5,
        f64::from(position[1]) + 1.62,
        f64::from(position[2]) + 0.5,
    ];
    (origin, camera)
}

#[test]
fn authored_village_models_have_upright_geometry() {
    use super::super::krasnokamen_models::ModelFile;
    let world = World::new(0, 256);
    let position = [0, 64, 0];
    let (origin, camera) = camera_for(position);
    for (part, model, key, texture) in [
        (
            "single",
            include_str!("../../../assets/krasnokamen/models/entity/chest.json"),
            "minecraft:chest#main",
            "minecraft:entity/chest/normal",
        ),
        (
            "left",
            include_str!("../../../assets/krasnokamen/models/entity/double_chest_left.json"),
            "minecraft:double_chest_left#main",
            "minecraft:entity/chest/normal_left",
        ),
        (
            "right",
            include_str!("../../../assets/krasnokamen/models/entity/double_chest_right.json"),
            "minecraft:double_chest_right#main",
            "minecraft:entity/chest/normal_right",
        ),
    ] {
        for facing in ["north", "south", "east", "west"] {
            let content = village_content(
                "minecraft:chest",
                "minecraft:chest",
                BTreeMap::from([
                    ("type".into(), part.into()),
                    ("facing".into(), facing.into()),
                ]),
                vec![(texture, 3)],
            );
            let mut store = super::super::Store::new();
            store.activate_models(Arc::new(models_with(vec![(
                key.into(),
                ModelFile::parse(model).unwrap().bake().unwrap(),
            )])));
            place(&mut store, &content, position);
            let mut geometry = DynamicGeometry::default();
            render_static(
                &mut store,
                &content,
                &world,
                origin,
                camera,
                0.,
                &mut geometry,
            );
            assert_eq!(geometry.vertices.len(), 72);
            let body_y = geometry.vertices[..24]
                .iter()
                .map(|v| v.position[1])
                .sum::<f32>();
            let lid_y = geometry.vertices[24..48]
                .iter()
                .map(|v| v.position[1])
                .sum::<f32>();
            assert!(lid_y > body_y, "{part} {facing}: lid must be above base");
            let latch = &geometry.vertices[48..72];
            let center = |axis: usize| {
                latch.iter().map(|v| v.position[axis]).sum::<f32>() / latch.len() as f32
            };
            let (axis, sign) = match facing {
                "north" => (2, -1.),
                "south" => (2, 1.),
                "east" => (0, 1.),
                _ => (0, -1.),
            };
            assert!(
                (center(axis) - 0.5) * sign > 0.4,
                "{part} {facing}: latch must face outward"
            );
            assert!(
                geometry.vertices[..48]
                    .iter()
                    .all(|v| (-0.00001..=1.00001).contains(&v.position[0])
                        && (-0.00001..=1.00001).contains(&v.position[2])),
                "{part} {facing}: chest body must stay in its block"
            );
        }
    }
    for attachment in ["floor", "ceiling", "single_wall", "double_wall"] {
        let content = village_content(
            "minecraft:bell",
            "minecraft:bell",
            BTreeMap::from([
                ("attachment".into(), attachment.into()),
                ("facing".into(), "north".into()),
            ]),
            vec![("minecraft:entity/bell/bell_body", 3)],
        );
        let rig = ModelFile::parse(include_str!(
            "../../../assets/krasnokamen/models/entity/bell.json"
        ))
        .unwrap()
        .bake()
        .unwrap();
        let mut store = super::super::Store::new();
        store.activate_models(Arc::new(models_with(vec![(
            "minecraft:bell#main".into(),
            rig,
        )])));
        place(&mut store, &content, position);
        let mut geometry = DynamicGeometry::default();
        render_static(
            &mut store,
            &content,
            &world,
            origin,
            camera,
            0.,
            &mut geometry,
        );
        assert!(!geometry.vertices.is_empty());
        assert!(
            geometry
                .vertices
                .iter()
                .all(|v| (0.0..=1.0).contains(&v.position[0])
                    && (0.0..=1.0).contains(&v.position[1])
                    && (0.0..=1.0).contains(&v.position[2])),
            "{attachment}: bell must hang inside its block"
        );
        let top = geometry
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let bottom = geometry
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        assert_eq!(
            top,
            13. / 16.,
            "{attachment}: bell top must meet its support"
        );
        assert_eq!(
            bottom,
            4. / 16.,
            "{attachment}: bell rim must hang below support"
        );
    }
}

fn chest_rig() -> Rig {
    Rig {
        bones: vec![
            bone("body", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
            bone("lid", [0., 1., 0.], vec![quad(0., 1., 0., 1., 1.)]),
            bone("lock", [0., 1., 0.], vec![quad(0.4, 1., 0., 0.2, 0.5)]),
        ],
        part_by_name: BTreeMap::new(),
    }
}

#[test]
fn village_chest_single_renders_body_lid_and_lock_with_chest_texture() {
    let content = village_content(
        "minecraft:chest",
        "minecraft:chest",
        BTreeMap::from([
            ("facing".into(), "north".into()),
            ("type".into(), "single".into()),
        ]),
        vec![("minecraft:entity/chest/normal", 3)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![(
        "minecraft:chest#main".into(),
        chest_rig(),
    )])));
    let position = [258, 65, 135];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut geometry = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert_eq!(stats.block_entities, 1);
    assert!(stats.unrendered.is_empty());
    // Three authored bones, one quad each: the real emit path must carry all
    // of them, not just claim a rendered chest.
    assert_eq!(geometry.vertices.len(), 12);
    assert_eq!(
        geometry.indices[EntityMaterial::EntityCutoutCull as usize].len(),
        18
    );
    assert_eq!(stats.vertices, 12);
    assert!(geometry.vertices.iter().all(|v| v.texture_layer == 3));
    assert!(geometry.vertices.iter().all(|v| v.light == [7., 3.]));
}

#[test]
fn village_chest_lid_opens_around_hinge_while_body_stays_put() {
    let content = village_content(
        "minecraft:chest",
        "minecraft:chest",
        BTreeMap::from([
            ("facing".into(), "north".into()),
            ("type".into(), "single".into()),
        ]),
        vec![("minecraft:entity/chest/normal", 3)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![(
        "minecraft:chest#main".into(),
        chest_rig(),
    )])));
    let position = [258, 65, 135];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut closed = DynamicGeometry::default();
    render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut closed,
    );
    assert_eq!(closed.vertices.len(), 12);
    let entity = store.block_entities.get_mut(&position).unwrap();
    entity.animation.progress = 1.;
    entity.animation.previous = 1.;
    let mut open = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut open);
    assert_eq!(stats.block_entities, 1);
    assert!(stats.unrendered.is_empty());
    assert_eq!(open.vertices.len(), 12);
    // Bone emission order is body, lid, lock: the lid rotation must move the
    // lid/lock quads while the body quad stays exactly put.
    for (shut, swung) in closed.vertices.iter().zip(&open.vertices) {
        assert_eq!(shut.texture_layer, swung.texture_layer);
    }
    for (shut, swung) in closed.vertices[..4].iter().zip(&open.vertices[..4]) {
        assert_eq!(shut.position, swung.position);
    }
    let moved = open.vertices[4..]
        .iter()
        .zip(&closed.vertices[4..])
        .any(|(shut, swung)| {
            let d: [f32; 3] = std::array::from_fn(|i| shut.position[i] - swung.position[i]);
            d.iter().map(|v| v * v).sum::<f32>() > 1e-10
        });
    assert!(moved, "open lid must move lid/lock vertices");
}

#[test]
fn village_bell_body_renders_and_swing_moves_it() {
    let content = village_content(
        "minecraft:bell",
        "minecraft:bell",
        BTreeMap::new(),
        vec![("minecraft:entity/bell/bell_body", 7)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![(
        "minecraft:bell#main".into(),
        Rig {
            bones: vec![bone(
                "bell_body",
                [0., 2., 0.],
                vec![quad(0., 1., 0., 1., 1.), quad(0., 0., 0., 1., 1.)],
            )],
            part_by_name: BTreeMap::new(),
        },
    )])));
    let position = [13, 64, -20];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut rest = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut rest);
    assert_eq!(stats.block_entities, 1);
    assert!(stats.unrendered.is_empty());
    assert_eq!(rest.vertices.len(), 8);
    assert_eq!(rest.indices[EntityMaterial::EntitySolid as usize].len(), 12);
    assert!(rest.vertices.iter().all(|v| v.texture_layer == 7));
    assert!(rest.vertices.iter().all(|v| v.light == [7., 3.]));
    assert_eq!(
        [rest.vertices[0].position[0], rest.vertices[0].position[2]],
        [0.5, 0.5]
    );
    let swing = super::math::bell_angles(10.5, 2);
    assert!(
        swing[0] != 0. || swing[1] != 0.,
        "fixture swing time must actually swing"
    );
    let entity = store.block_entities.get_mut(&position).unwrap();
    entity.animation.source.bell_direction = Some(2);
    entity.animation.source.bell_ticks = 10;
    let mut swung = DynamicGeometry::default();
    render_static(
        &mut store, &content, &world, origin, camera, 0.5, &mut swung,
    );
    assert_eq!(swung.vertices.len(), 8);
    let moved = swung.vertices.iter().zip(&rest.vertices).any(|(a, b)| {
        let d: [f32; 3] = std::array::from_fn(|i| a.position[i] - b.position[i]);
        d.iter().map(|v| v * v).sum::<f32>() > 1e-10
    });
    assert!(moved, "rung bell body must swing away from rest");
}

/// Chest, trapped chest, ender chest and the festive/copper variants all select the one
/// `minecraft:chest#main` rig; the Krasnokamen-authored catalog must supply it even though the
/// activated `Models` carries no explicit entry (regression: the item bake used to demand an
/// explicit `models.rigs` entry and killed the session with "special model rig not activated").
#[test]
fn chest_item_variants_resolve_authored_rig_without_explicit_registry_entry() {
    let models = models_with(Vec::new());
    assert!(models.rigs.is_empty());
    assert!(
        models.has_authored_rig("minecraft:chest#main"),
        "authored catalog must supply the chest rig"
    );
    let authored = models.rig("minecraft:chest#main");
    assert!(!authored.is_placeholder());
    let stack = crate::inventory::Stack::default();
    for texture in ["normal", "trapped", "ender", "christmas"] {
        let mut content = Content::test_cube();
        content.insert_test_texture(&format!("minecraft:entity/chest/{texture}"), test_region(5));
        let special = serde_json::json!({
            "type": "minecraft:chest",
            "texture": format!("minecraft:{texture}"),
        });
        let model = crate::entities::special_item(&models, &content, &stack, &special, None)
            .unwrap_or_else(|e| panic!("chest item {texture}: {e}"));
        let expected: usize = authored.bones.iter().map(|b| b.quads.len()).sum();
        assert!(expected > 0);
        assert_eq!(model.quads.len(), expected, "{texture}");
        assert!(model.quads.iter().all(|q| q.texture_layer == 5));
    }
}

#[test]
fn copper_statue_states_draw_distinct_poses_in_scene_pass() {
    let position = [258, 65, 135];
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut poses = Vec::new();
    for pose in ["standing", "sitting", "running", "star"] {
        let content = village_content(
            "minecraft:copper_golem_statue",
            "minecraft:copper_golem_statue",
            BTreeMap::from([
                ("facing".into(), "south".into()),
                ("copper_golem_pose".into(), pose.into()),
            ]),
            vec![("minecraft:entity/copper_golem/copper_golem", 9)],
        );
        let mut store = super::super::Store::new();
        store.activate_models(Arc::new(models_with(vec![])));
        place(&mut store, &content, position);
        let mut geometry = DynamicGeometry::default();
        let stats = render_static(
            &mut store,
            &content,
            &world,
            origin,
            camera,
            0.,
            &mut geometry,
        );
        assert_eq!(stats.block_entities, 1, "{pose}: {:?}", stats.unrendered);
        assert!(
            stats.unrendered.is_empty(),
            "{pose}: {:?}",
            stats.unrendered
        );
        assert!(geometry.vertices.iter().all(|v| v.texture_layer == 9));
        poses.push(
            geometry
                .vertices
                .iter()
                .map(|v| v.position)
                .collect::<Vec<_>>(),
        );
    }
    for i in 0..poses.len() {
        for j in i + 1..poses.len() {
            assert_ne!(poses[i], poses[j], "statue poses {i} and {j} must differ");
        }
    }
}

#[test]
fn copper_statue_item_uses_complete_texture_resource_location() {
    let models = models_with(Vec::new());
    let stack = crate::inventory::Stack::default();
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/copper_golem/copper_golem", test_region(5));
    content.insert_test_texture(
        "minecraft:entity/copper_golem/copper_golem_oxidized",
        test_region(6),
    );
    for (name, layer) in [("copper_golem", 5), ("copper_golem_oxidized", 6)] {
        let special = serde_json::json!({
            "type": "minecraft:copper_golem_statue",
            "texture": format!("minecraft:textures/entity/copper_golem/{name}.png"),
        });
        let model =
            crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
        assert!(model.quads.iter().all(|quad| quad.texture_layer == layer));
        assert!(!model.quads.is_empty());
    }
}

#[test]
fn trident_special_item_uses_entity_texture() {
    let models = models_with(Vec::new());
    let stack = crate::inventory::Stack::default();
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/trident/trident", test_region(5));
    let special = serde_json::json!({"type":"minecraft:trident"});
    let model = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(!model.quads.is_empty());
    assert!(model.quads.iter().all(|quad| quad.texture_layer == 5));
}

#[test]
fn banner_item_bakes_colored_flag_and_patterns() {
    let models = models_with(Vec::new());
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/banner/banner_base", test_region(5));
    content.insert_test_texture("minecraft:entity/banner/base", test_region(6));
    content.insert_test_texture("minecraft:entity/banner/stripe_bottom", test_region(7));
    let mut stack = crate::inventory::Stack::default();
    stack.components = Arc::new(BTreeMap::from([(
        "minecraft:banner_patterns".into(),
        serde_json::json!([{"pattern":{"asset_id":"minecraft:stripe_bottom"},"color":"blue"}]),
    )]));
    let special = serde_json::json!({"type":"minecraft:banner","color":"red"});
    let model = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(model.quads.iter().any(|q| q.texture_layer == 5));
    let red = super::super::render_blocks::dye("red").0;
    let blue = super::super::render_blocks::dye("blue").0;
    let rgb = |v: u32| {
        [
            (v >> 16 & 255) as f32 / 255.,
            (v >> 8 & 255) as f32 / 255.,
            (v & 255) as f32 / 255.,
        ]
    };
    assert!(
        model.quads.iter().any(|q| q.texture_layer == 6
            && q.tint == crate::protocol::models::TintKind::Constant(rgb(red)))
    );
    assert!(model.quads.iter().any(|q| q.texture_layer == 7
        && q.tint == crate::protocol::models::TintKind::Constant(rgb(blue))));
    assert!(
        model
            .quads
            .iter()
            .filter(|q| q.texture_layer == 6 || q.texture_layer == 7)
            .all(|q| q.entity_material == Some(EntityMaterial::BannerPattern))
    );
    let mut geometry = DynamicGeometry::default();
    super::super::presentation::append_baked(&model, Mat4::IDENTITY, [1., 1.], &mut geometry)
        .unwrap();
    assert!(!geometry.indices[EntityMaterial::BannerPattern as usize].is_empty());
    assert!(!geometry.indices[EntityMaterial::EntitySolid as usize].is_empty());
}

#[test]
fn player_head_item_uses_listed_profile_skin() {
    let models = models_with(Vec::new());
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/player/wide/steve", test_region(5));
    let skin = TextureRegion {
        layer: 9,
        uv: [0.5, 0.5, 1., 1.],
        width: 64,
        height: 64,
    };
    let uuid = "00000000-0000-0000-0000-000000000000";
    let profiles = BTreeMap::from([(
        uuid.to_owned(),
        super::super::PlayerProfile {
            uuid: uuid.to_owned(),
            name: "Alex".into(),
            properties: Vec::new(),
            generation: 1,
            listed: true,
            latency: 0,
            game_mode: 0,
            display_name: None,
            list_order: 0,
            show_hat: true,
            chat_key: None,
            textures: Some(super::super::ProfileTextures {
                skin: Some(skin),
                cape: None,
                elytra: None,
                model: Some(super::super::PlayerModel::Wide),
                secure: true,
            }),
        },
    )]);
    let mut stack = crate::inventory::Stack::default();
    Arc::make_mut(&mut stack.components).insert(
        "minecraft:profile".into(),
        serde_json::json!({"name": "Alex"}),
    );
    let special = serde_json::json!({"type": "minecraft:player_head"});
    // A listed profile with a published skin bakes onto that skin's atlas layer.
    let model = crate::entities::special_item(&models, &content, &stack, &special, Some(&profiles))
        .unwrap();
    assert!(!model.quads.is_empty());
    assert!(
        model.quads.iter().all(|q| q.texture_layer == 9),
        "profiled head must use the published skin layer"
    );
    // No profiles snapshot, or a profile naming no listed player: Steve.
    let plain = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(plain.quads.iter().all(|q| q.texture_layer == 5));
    let mut other = stack.clone();
    Arc::make_mut(&mut other.components).insert(
        "minecraft:profile".into(),
        serde_json::json!({"name": "Nobody"}),
    );
    let unlisted =
        crate::entities::special_item(&models, &content, &other, &special, Some(&profiles))
            .unwrap();
    assert!(
        unlisted.quads.iter().all(|q| q.texture_layer == 5),
        "unlisted profile must keep Steve"
    );
}

#[test]
fn shield_item_renders_plain_and_patterned_components() {
    let models = models_with(Vec::new());
    let mut content = Content::test_cube();
    content.insert_test_texture(
        "minecraft:entity/shield/shield_base_nopattern",
        test_region(10),
    );
    content.insert_test_texture("minecraft:entity/shield/shield_base", test_region(11));
    content.insert_test_texture("minecraft:entity/shield/base", test_region(12));
    content.insert_test_texture("minecraft:entity/shield/stripe_bottom", test_region(13));
    let special = serde_json::json!({"type":"minecraft:shield"});
    let mut stack = crate::inventory::Stack::default();
    let plain = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(!plain.quads.is_empty());
    assert!(plain.quads.iter().all(|q| q.texture_layer == 10));
    stack.components = Arc::new(BTreeMap::from([
        ("minecraft:base_color".into(), serde_json::json!("red")),
        (
            "minecraft:banner_patterns".into(),
            serde_json::json!([
                {"pattern":{"asset_id":"minecraft:stripe_bottom"},"color":"blue"}
            ]),
        ),
    ]));
    let patterned =
        crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(patterned.quads.iter().any(|q| q.texture_layer == 11));
    let red = super::super::render_blocks::dye("red").0;
    let blue = super::super::render_blocks::dye("blue").0;
    let rgb = |v: u32| {
        [
            (v >> 16 & 255) as f32 / 255.,
            (v >> 8 & 255) as f32 / 255.,
            (v & 255) as f32 / 255.,
        ]
    };
    assert!(patterned.quads.iter().any(|q| q.texture_layer == 12
        && q.tint == crate::protocol::models::TintKind::Constant(rgb(red))));
    assert!(patterned.quads.iter().any(|q| q.texture_layer == 13
        && q.tint == crate::protocol::models::TintKind::Constant(rgb(blue))));
    let mut geometry = DynamicGeometry::default();
    super::super::presentation::append_baked(&patterned, Mat4::IDENTITY, [1., 1.], &mut geometry)
        .unwrap();
    assert!(!geometry.indices[EntityMaterial::BannerPattern as usize].is_empty());
    assert!(!geometry.indices[EntityMaterial::EntitySolid as usize].is_empty());
}

/// A rig that is neither activated nor authored is a logged placeholder, never an error.
#[test]
fn unknown_special_rig_falls_back_to_placeholder_instead_of_failing() {
    let models = models_with(Vec::new());
    assert!(!models.has_authored_rig("minecraft:no_such_rig#main"));
    assert!(models.rig("minecraft:no_such_rig#main").is_placeholder());
    // Every special-item family's rig key resolves to a real authored model.
    for key in [
        "minecraft:shield#main",
        "minecraft:trident#main",
        "minecraft:chest#main",
        "minecraft:shulker_box#main",
        "minecraft:conduit_shell#main",
        "minecraft:decorated_pot_base#main",
        "minecraft:standing_banner#main",
        "minecraft:skeleton_skull#main",
        "minecraft:wither_skeleton_skull#main",
        "minecraft:zombie_head#main",
        "minecraft:creeper_head#main",
        "minecraft:piglin_head#main",
        "minecraft:dragon_skull#main",
        "minecraft:player_head#main",
        "minecraft:copper_golem#main",
    ] {
        assert!(models.has_authored_rig(key), "{key}");
    }
}

#[test]
fn static_skulls_render_and_unresolved_player_heads_keep_the_default_skin() {
    for (block, key, texture_name) in [
        (
            "minecraft:zombie_head",
            "minecraft:zombie_head#main",
            "minecraft:entity/zombie/zombie",
        ),
        (
            "minecraft:dragon_wall_head",
            "minecraft:dragon_skull#main",
            "minecraft:entity/enderdragon/dragon",
        ),
        (
            "minecraft:piglin_head",
            "minecraft:piglin_head#main",
            "minecraft:entity/piglin/piglin",
        ),
        (
            "minecraft:player_head",
            "minecraft:player_head#main",
            "minecraft:entity/player/default",
        ),
    ] {
        let content = village_content(
            block,
            "minecraft:skull",
            BTreeMap::from([
                ("rotation".into(), "4".into()),
                ("facing".into(), "north".into()),
            ]),
            vec![(texture_name, 3)],
        );
        let rig = Rig {
            bones: vec![
                bone("head", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
                bone("jaw", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
                bone("left_ear", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
            ],
            part_by_name: BTreeMap::new(),
        };
        let mut models = models_with(vec![(key.into(), rig)]);
        models.default_skins = (0..7)
            .map(|_| super::super::resources::DefaultSkin {
                texture: texture_name.into(),
                model: super::super::PlayerModel::Wide,
            })
            .collect();
        let mut store = super::super::Store::new();
        store.activate_models(Arc::new(models));
        let position = [8, 64, -12];
        place(&mut store, &content, position);
        let (origin, camera) = camera_for(position);
        let world = World::new(0, 256);
        let mut geometry = DynamicGeometry::default();
        let stats = render_static(
            &mut store,
            &content,
            &world,
            origin,
            camera,
            0.,
            &mut geometry,
        );
        assert_eq!(stats.block_entities, 1, "{block}");
        assert!(
            stats.unrendered.is_empty(),
            "{block}: {:?}",
            stats.unrendered
        );
        assert_eq!(geometry.vertices.len(), 12, "{block}");
        assert_eq!(
            geometry.indices[EntityMaterial::EntityCutoutZOffset as usize].len(),
            18
        );
        let expected_origin = if block.contains("_wall_") {
            [0.5, 0.25, 0.75]
        } else {
            [0.5, 0., 0.5]
        };
        for (actual, expected) in geometry.vertices[0]
            .position
            .into_iter()
            .zip(expected_origin)
        {
            assert!((actual - expected).abs() < 1e-5, "{block}");
        }

        if block == "minecraft:dragon_wall_head" || block == "minecraft:piglin_head" {
            let first = geometry
                .vertices
                .iter()
                .map(|v| v.position)
                .collect::<Vec<_>>();
            let source = &mut store
                .block_entities
                .get_mut(&position)
                .unwrap()
                .animation
                .source;
            source.skull_ticks = 3;
            source.skull_active = true;
            let mut animated = DynamicGeometry::default();
            let stats = render_static(
                &mut store,
                &content,
                &world,
                origin,
                camera,
                0.5,
                &mut animated,
            );
            assert_eq!(stats.block_entities, 1);
            assert_ne!(
                first,
                animated
                    .vertices
                    .iter()
                    .map(|v| v.position)
                    .collect::<Vec<_>>()
            );
        }
        if block == "minecraft:player_head" {
            store.block_entities.get_mut(&position).unwrap().data =
                Arc::new(serde_json::json!({"profile":{"name":"example"}}));
            let mut profiled = DynamicGeometry::default();
            let stats = render_static(
                &mut store,
                &content,
                &world,
                origin,
                camera,
                0.,
                &mut profiled,
            );
            // An owner the client cannot resolve keeps the default skin, exactly
            // like the item path and vanilla; the head never disappears.
            assert_eq!(stats.block_entities, 1);
            assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
            assert_eq!(profiled.vertices.len(), 12);
            assert!(
                profiled.vertices.iter().all(|v| v.texture_layer == 3),
                "the unresolved owner samples the default skin"
            );
        }
    }
}

#[test]
fn listed_player_head_profile_renders_skin_with_hat_layer() {
    use super::super::profiles::{PlayerProfile, ProfileTextures};
    let content = village_content(
        "minecraft:player_head",
        "minecraft:skull",
        BTreeMap::from([("rotation".into(), "0".into())]),
        vec![("minecraft:entity/player/wide/steve", 7)],
    );
    let mut store = super::super::Store::new();
    let mut models = models_with(Vec::new());
    models.default_skins = (0..7)
        .map(|_| super::super::resources::DefaultSkin {
            texture: "entity/player/wide/steve".into(),
            model: super::super::PlayerModel::Wide,
        })
        .collect();
    store.activate_models(Arc::new(models));
    let uuid = "00000001-0000-0002-0000-000300000004";
    store.profiles.insert(
        uuid.into(),
        PlayerProfile {
            uuid: uuid.into(),
            name: "Hatted".into(),
            properties: Vec::new(),
            generation: 1,
            listed: true,
            latency: 0,
            game_mode: 0,
            display_name: None,
            list_order: 0,
            show_hat: true,
            chat_key: None,
            textures: Some(ProfileTextures {
                skin: Some(test_region(9)),
                cape: None,
                elytra: None,
                model: None,
                secure: true,
            }),
        },
    );
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    for profile in [
        serde_json::json!({"id": [1, 2, 3, 4]}),
        serde_json::json!({"name": "Hatted"}),
    ] {
        store.block_entities.get_mut(&position).unwrap().data =
            Arc::new(serde_json::json!({"profile": profile}));
        let mut geometry = DynamicGeometry::default();
        let stats = render_static(
            &mut store,
            &content,
            &world,
            origin,
            camera,
            0.,
            &mut geometry,
        );
        assert!(
            stats.unrendered.is_empty(),
            "{profile}: {:?}",
            stats.unrendered
        );
        assert_eq!(stats.block_entities, 1);
        assert!(
            geometry
                .vertices
                .iter()
                .all(|vertex| vertex.texture_layer == 9),
            "{profile}"
        );
        // Head and hat shells: 12 faces of 4 vertices and 6 indices, head first.
        assert_eq!(
            geometry.indices[EntityMaterial::EntityTranslucent as usize].len(),
            12 * 6,
            "{profile}"
        );
        let (head, hat) = geometry.vertices.split_at(24);
        assert!(
            hat.iter()
                .all(|v| (0.5..=1.).contains(&v.uv[0]) && (0. ..=0.25).contains(&v.uv[1])),
            "the hat samples the skin overlay region"
        );
        let width = |vertices: &[crate::api::Vertex]| {
            let xs = vertices.iter().map(|v| v.position[0]);
            xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min)
        };
        assert!(width(hat) > width(head), "the hat encloses the head");
    }
    store.block_entities.get_mut(&position).unwrap().data =
        Arc::new(serde_json::json!({"profile": {"name": "Offline"}}));
    let mut offline = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut offline,
    );
    // An unlisted owner keeps the default skin: the placed head stays visible
    // (head and hat shells) instead of disappearing behind a resolution error.
    assert!(
        stats.unrendered.is_empty(),
        "unresolved profile: {:?}",
        stats.unrendered
    );
    assert_eq!(stats.block_entities, 1);
    assert_eq!(offline.vertices.len(), 12 * 4);
    assert!(
        offline.vertices.iter().all(|v| v.texture_layer == 7),
        "the fallback samples the default skin"
    );
}

#[test]
fn static_banner_renders_standing_and_wall_with_patterns_and_world_time() {
    for (block, key, props) in [
        (
            "minecraft:white_banner",
            "minecraft:standing_banner",
            BTreeMap::from([("rotation".into(), "0".into())]),
        ),
        (
            "minecraft:red_wall_banner",
            "minecraft:wall_banner",
            BTreeMap::from([("facing".into(), "south".into())]),
        ),
    ] {
        let mut content = village_content(
            block,
            "minecraft:banner",
            props,
            vec![
                ("minecraft:entity/banner/banner_base", 3),
                ("minecraft:entity/banner/base", 4),
                ("minecraft:entity/banner/stripe_bottom", 5),
            ],
        );
        content.set_registries(BTreeMap::from([(
            "minecraft:banner_pattern".into(),
            vec![(
                "minecraft:stripe_bottom".into(),
                serde_json::json!({"asset_id": "minecraft:stripe_bottom"}),
            )],
        )]));
        let mut store = super::super::Store::new();
        store.activate_models(Arc::new(models_with(vec![(
            format!("{key}#main"),
            Rig {
                bones: vec![
                    bone("pole", [0., 0., 0.], vec![quad(3., 0., 0., 1., 1.)]),
                    bone("flag", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
                ],
                part_by_name: BTreeMap::new(),
            },
        )])));
        let position = [8, 64, -12];
        place(&mut store, &content, position);
        store.block_entities.get_mut(&position).unwrap().data = Arc::new(
            serde_json::json!({"patterns": [{"pattern": "minecraft:stripe_bottom", "color": "blue"}]}),
        );
        let (origin, camera) = camera_for(position);
        let world = World::new(0, 256);
        let mut first = DynamicGeometry::default();
        let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut first);
        assert_eq!(stats.block_entities, 1, "{block}: {:?}", stats.unrendered);
        assert!(stats.unrendered.is_empty());
        assert_eq!(first.vertices.len(), 16);
        assert_eq!(
            first
                .vertices
                .iter()
                .filter(|v| v.texture_layer == 5)
                .count(),
            4
        );
        for i in 0..4 {
            assert_eq!(
                first.vertices[4 + i].position,
                first.vertices[8 + i].position
            );
            assert_eq!(
                first.vertices[4 + i].position,
                first.vertices[12 + i].position
            );
            assert_ne!(first.vertices[i].position, first.vertices[8 + i].position);
        }
        let mut later = DynamicGeometry::default();
        let stats = store
            .append_static_block_geometry(
                crate::entities::StaticBlockSceneFrame {
                    content: &content,
                    world: &world,
                    origin,
                    camera,
                    camera_rotation: [0., 0.],
                    radius: 32.,
                    scoping: false,
                    text_filtering: false,
                    operator_overlay_visible: false,
                    game_time: 25,
                    partial: 0.,
                    clock_environment: None,
                    sample_light: &|_| Ok(Some([7., 3.])),
                },
                &mut later,
            )
            .unwrap();
        assert_eq!(stats.block_entities, 1);
        assert_ne!(first.vertices[6].position, later.vertices[6].position);
    }
}

#[test]
fn static_shulker_box_renders_and_opening_moves_lid() {
    let content = village_content(
        "minecraft:shulker_box",
        "minecraft:shulker_box",
        BTreeMap::from([("facing".into(), "up".into())]),
        vec![("minecraft:entity/shulker/shulker", 7)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![(
        "minecraft:shulker_box#main".into(),
        Rig {
            bones: vec![
                bone("base", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
                bone("lid", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]),
            ],
            part_by_name: BTreeMap::new(),
        },
    )])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut closed = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut closed,
    );
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(closed.vertices.len(), 8);
    assert!(
        closed
            .vertices
            .iter()
            .all(|vertex| vertex.texture_layer == 7)
    );
    let animation = &mut store.block_entities.get_mut(&position).unwrap().animation;
    animation.progress = 1.;
    animation.previous = 1.;
    let mut opened = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut opened,
    );
    assert_eq!(stats.block_entities, 1);
    assert_eq!(closed.vertices[0].position, opened.vertices[0].position);
    assert_ne!(closed.vertices[5].position, opened.vertices[5].position);
}

#[test]
fn static_decorated_pot_uses_received_sherd_textures() {
    let content = village_content(
        "minecraft:decorated_pot",
        "minecraft:decorated_pot",
        BTreeMap::from([("facing".into(), "north".into())]),
        vec![
            ("minecraft:entity/decorated_pot/decorated_pot_base", 1),
            ("minecraft:entity/decorated_pot/decorated_pot_side", 2),
            ("minecraft:entity/decorated_pot/angler_pottery_pattern", 3),
            ("minecraft:entity/decorated_pot/skull_pottery_pattern", 4),
        ],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![
        (
            "minecraft:decorated_pot_base#main".into(),
            Rig {
                bones: vec![bone("base", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)])],
                part_by_name: BTreeMap::new(),
            },
        ),
        (
            "minecraft:decorated_pot_sides#main".into(),
            Rig {
                bones: ["back", "left", "right", "front"]
                    .into_iter()
                    .map(|name| bone(name, [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)]))
                    .collect(),
                part_by_name: BTreeMap::new(),
            },
        ),
    ])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    store.block_entities.get_mut(&position).unwrap().data =
        Arc::new(serde_json::json!({"sherds": {
            "back": {"id": "minecraft:angler_pottery_sherd"},
            "left": {"id": "minecraft:brick"},
            "right": {"id": "minecraft:brick"},
            "front": {"id": "minecraft:skull_pottery_sherd"}
        }}));
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut geometry = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(geometry.vertices.len(), 20);
    assert!(
        geometry.vertices[4..8]
            .iter()
            .all(|vertex| vertex.texture_layer == 3)
    );
    assert!(
        geometry.vertices[8..16]
            .iter()
            .all(|vertex| vertex.texture_layer == 2)
    );
    assert!(
        geometry.vertices[16..20]
            .iter()
            .all(|vertex| vertex.texture_layer == 4)
    );
    // 26.3 PotDecorations sides are ItemStackTemplates whose codec takes the bare
    // item id as well as the `{id}` record; a pot placed from an item arrives with
    // the bare form, and it must not fall back to plain brick.
    store.block_entities.get_mut(&position).unwrap().data =
        Arc::new(serde_json::json!({"sherds": {
            "back": "minecraft:angler_pottery_sherd",
            "left": "minecraft:brick",
            "right": "minecraft:brick",
            "front": "minecraft:skull_pottery_sherd"
        }}));
    let mut bare = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut bare);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(bare.vertices.len(), 20);
    assert!(
        bare.vertices[4..8]
            .iter()
            .all(|vertex| vertex.texture_layer == 3),
        "the bare item id selects the back sherd texture"
    );
    assert!(
        bare.vertices[8..16]
            .iter()
            .all(|vertex| vertex.texture_layer == 2)
    );
    assert!(
        bare.vertices[16..20]
            .iter()
            .all(|vertex| vertex.texture_layer == 4),
        "the bare item id selects the front sherd texture"
    );
}

#[test]
fn static_enchanting_table_renders_animated_book() {
    let content = village_content(
        "minecraft:enchanting_table",
        "minecraft:enchanting_table",
        BTreeMap::new(),
        vec![("minecraft:entity/enchantment/enchanting_table_book", 3)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![(
        "minecraft:book#main".into(),
        Rig {
            bones: vec![bone(
                "left_lid",
                [0., 0., 0.],
                vec![quad(0., 0., 0., 1., 1.)],
            )],
            part_by_name: BTreeMap::new(),
        },
    )])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut first = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut first);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(first.vertices.len(), 4);
    assert!(
        first
            .vertices
            .iter()
            .all(|vertex| vertex.texture_layer == 3)
    );
    store
        .block_entities
        .get_mut(&position)
        .unwrap()
        .animation
        .source
        .ticks = 10;
    let mut later = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut later);
    assert_eq!(stats.block_entities, 1);
    assert_ne!(first.vertices[0].position, later.vertices[0].position);
}

#[test]
fn static_conduit_switches_shell_to_active_eye_and_faces_camera() {
    let content = village_content(
        "minecraft:conduit",
        "minecraft:conduit",
        BTreeMap::from([("waterlogged".into(), "false".into())]),
        vec![
            ("minecraft:entity/conduit/base", 1),
            ("minecraft:entity/conduit/cage", 2),
            ("minecraft:entity/conduit/wind", 3),
            ("minecraft:entity/conduit/wind_vertical", 3),
            ("minecraft:entity/conduit/closed_eye", 4),
            ("minecraft:entity/conduit/open_eye", 5),
        ],
    );
    let rig = || Rig {
        bones: vec![bone("part", [0., 0., 0.], vec![quad(0., 0., 0., 1., 1.)])],
        part_by_name: BTreeMap::new(),
    };
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(
        ["shell", "cage", "wind", "eye"]
            .into_iter()
            .map(|part| (format!("minecraft:conduit#{part}"), rig()))
            .collect(),
    )));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut inactive = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut inactive,
    );
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(inactive.vertices.len(), 4);
    assert!(
        inactive
            .vertices
            .iter()
            .all(|vertex| vertex.texture_layer == 1)
    );
    let source = &mut store
        .block_entities
        .get_mut(&position)
        .unwrap()
        .animation
        .source;
    source.conduit_active = true;
    source.conduit_hunting = true;
    let mut active = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut active,
    );
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_eq!(active.vertices.len(), 16);
    assert!(
        active.vertices[12..]
            .iter()
            .all(|vertex| vertex.texture_layer == 5)
    );
    let mut turned = DynamicGeometry::default();
    let stats = store
        .append_static_block_geometry(
            crate::entities::StaticBlockSceneFrame {
                content: &content,
                world: &world,
                origin,
                camera,
                camera_rotation: [90., 0.],
                radius: 32.,
                scoping: false,
                text_filtering: false,
                operator_overlay_visible: false,
                game_time: 0,
                partial: 0.,
                clock_environment: None,
                sample_light: &|_| Ok(Some([7., 3.])),
            },
            &mut turned,
        )
        .unwrap();
    assert_eq!(stats.block_entities, 1);
    assert_ne!(active.vertices[13].position, turned.vertices[13].position);
}

#[test]
fn static_campfire_reports_unavailable_observed_item() {
    let content = village_content(
        "minecraft:campfire",
        "minecraft:campfire",
        BTreeMap::from([("facing".into(), "south".into())]),
        vec![],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    store.block_entities.get_mut(&position).unwrap().data = Arc::new(serde_json::json!({
        "Items": [{"Slot": 0, "id": "test:missing_food", "count": 1}]
    }));
    let (origin, camera) = camera_for(position);
    let mut out = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &World::new(0, 256),
        origin,
        camera,
        0.,
        &mut out,
    );
    assert!(stats.unrendered["minecraft:campfire"].contains("test:missing_food"));
}

#[test]
fn campfire_painter_places_each_received_slot() {
    let content = village_content(
        "minecraft:campfire",
        "minecraft:campfire",
        BTreeMap::from([("facing".into(), "south".into())]),
        vec![],
    );
    let mut store = super::super::Store::new();
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let block = store.block_entities.get_mut(&position).unwrap();
    block.data = Arc::new(serde_json::json!({
        "Items": [
            {"Slot": 0, "id": "test:food", "count": 1},
            {"Slot": 1, "id": "test:food", "count": 1},
            {"Slot": 2, "id": "test:food", "count": 1},
            {"Slot": 3, "id": "test:food", "count": 1}
        ]
    }));
    let mut placements = Vec::new();
    let mut painter = |_: &Value,
                       context: &str,
                       seed: i32,
                       matrix: Mat4,
                       light: [f32; 2],
                       _: &mut DynamicGeometry| {
        placements.push((
            context.to_owned(),
            seed,
            matrix.transform_point3(Vec3::ZERO),
            light,
        ));
        Ok(())
    };
    items::campfire(
        block,
        &content,
        Mat4::IDENTITY,
        [7., 3.],
        &mut painter,
        &mut DynamicGeometry::default(),
    )
    .unwrap();
    assert_eq!(placements.len(), 4);
    assert!(
        placements
            .iter()
            .all(|(context, _, _, light)| context == "fixed" && *light == [7., 3.])
    );
    for i in 0..4 {
        assert_eq!(
            placements[i].1,
            (crate::protocol::pack_pos(position) as i32).wrapping_add(i as i32)
        );
        for j in 0..i {
            assert!((placements[i].2 - placements[j].2).length() > 0.1);
        }
    }
}

#[test]
fn static_campfire_paints_received_food_and_reports_model_errors() {
    let mut content = village_content(
        "minecraft:campfire",
        "minecraft:campfire",
        BTreeMap::from([("facing".into(), "south".into())]),
        vec![],
    );
    content.item_names.insert(1, "test:food".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:food"),
            ),
        ]),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    store
        .items
        .insert_test_model("test:food", Content::test_cube().models[0].clone());
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut empty = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut empty);
    assert!(stats.unrendered.is_empty());
    assert!(empty.vertices.is_empty());
    store.block_entities.get_mut(&position).unwrap().data = Arc::new(serde_json::json!({
        "Items": [
            {"Slot": 0, "id": "test:food", "count": 1},
            {"Slot": 1, "id": "test:food", "count": 1},
            {"Slot": 2, "id": "test:food", "count": 1},
            {"Slot": 3, "id": "test:food", "count": 1}
        ]
    }));
    let mut filled = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut filled,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert_eq!(stats.block_entities, 1);
    assert_eq!(filled.vertices.len(), 4 * content.models[0].quads.len() * 4);
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:missing_model"),
            ),
        ]),
    );
    let mut fresh = super::super::Store::new();
    fresh.activate_models(Arc::new(models_with(vec![])));
    place(&mut fresh, &content, position);
    fresh.block_entities.get_mut(&position).unwrap().data =
        store.block_entities[&position].data.clone();
    let stats = render_static(
        &mut fresh,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut DynamicGeometry::default(),
    );
    assert!(
        stats.unrendered.contains_key("minecraft:campfire"),
        "{:?}",
        stats.unrendered
    );
}

#[test]
fn static_vault_scene_follows_received_display_item_and_clear() {
    let mut content = village_content(
        "minecraft:vault",
        "minecraft:vault",
        BTreeMap::new(),
        vec![],
    );
    content.item_names.insert(1, "test:reward".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:reward"),
            ),
        ]),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    store
        .items
        .insert_test_model("test:reward", Content::test_cube().models[0].clone());
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);

    let mut empty = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut empty);
    assert_eq!(stats.block_entities, 0);
    assert!(empty.vertices.is_empty());

    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "shared_data": {"display_item": {"id": "test:reward", "count": 1}}
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let mut displayed = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.5,
        &mut displayed,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert_eq!(stats.block_entities, 1);
    assert!(!displayed.vertices.is_empty());

    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "shared_data": {}
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            3,
        )
        .unwrap();
    let mut cleared = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut cleared,
    );
    assert_eq!(stats.block_entities, 0);
    assert!(stats.unrendered.is_empty());
    assert!(cleared.vertices.is_empty());
}

#[test]
fn every_factory_block_entity_reaches_the_static_scene() {
    // model-review-sonnet-continuation-20261103 §D1: the production scene drew 22
    // of 27 factory types and silently skipped shelf, brushable_block,
    // structure_block and test_instance_block. The scene filter now derives from
    // the factory list, so a new factory cannot miss the pass again.
    for name in [
        "minecraft:sign",
        "minecraft:hanging_sign",
        "minecraft:mob_spawner",
        "minecraft:chest",
        "minecraft:ender_chest",
        "minecraft:trapped_chest",
        "minecraft:enchanting_table",
        "minecraft:lectern",
        "minecraft:end_portal",
        "minecraft:end_gateway",
        "minecraft:beacon",
        "minecraft:skull",
        "minecraft:banner",
        "minecraft:structure_block",
        "minecraft:test_instance_block",
        "minecraft:shulker_box",
        "minecraft:conduit",
        "minecraft:bell",
        "minecraft:campfire",
        "minecraft:brushable_block",
        "minecraft:decorated_pot",
        "minecraft:trial_spawner",
        "minecraft:vault",
        "minecraft:copper_golem_statue",
        "minecraft:shelf",
    ] {
        assert!(
            super::draws_static(name),
            "{name} has a factory but the static scene skips it"
        );
    }
    // The moving piston's block entity comes only from received motion, and a
    // factory-less type is never drawn by this pass.
    assert!(!super::draws_static("minecraft:piston"));
    assert!(!super::draws_static("minecraft:furnace"));
}

#[test]
fn static_shelf_renders_and_clears_received_item_slots() {
    let mut content = village_content(
        "minecraft:oak_shelf",
        "minecraft:shelf",
        BTreeMap::from([("facing".into(), "north".into())]),
        vec![],
    );
    content.item_names.insert(1, "test:food".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:food"),
            ),
        ]),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    store
        .items
        .insert_test_model("test:food", Content::test_cube().models[0].clone());
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut centers = Vec::new();
    for slot in [0, 2] {
        store
            .apply_block_entity(
                position,
                7,
                Arc::new(serde_json::json!({
                    "Items": [{"Slot": slot, "id": "test:food", "count": 1}]
                })),
                Arc::from(&[10, 0][..]),
                None,
                &content,
                slot + 2,
            )
            .unwrap();
        let mut out = DynamicGeometry::default();
        let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut out);
        assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
        assert_eq!(out.vertices.len(), content.models[0].quads.len() * 4);
        assert!(out.vertices.iter().all(|vertex| vertex.light == [7., 3.]));
        centers.push(
            out.vertices.iter().map(|v| v.position[0]).sum::<f32>() / out.vertices.len() as f32,
        );
    }
    assert!((centers[0] - centers[1]).abs() > 0.5);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({"Items": []})),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            5,
        )
        .unwrap();
    let mut cleared = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut cleared,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert!(cleared.vertices.is_empty());
}

#[test]
fn shelf_clock_uses_received_world_time_at_the_block() {
    use crate::ui::item_dynamic::ItemWorldContext;
    use crate::ui::items::ItemContext;
    use std::cell::Cell;

    let mut content = village_content(
        "minecraft:oak_shelf",
        "minecraft:shelf",
        BTreeMap::from([("facing".into(), "north".into())]),
        vec![],
    );
    content.item_names.insert(1, "minecraft:clock".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("minecraft:clock"),
            ),
        ]),
    );
    let graph = serde_json::json!({
        "type": "minecraft:range_dispatch", "property": "minecraft:time", "source": "daytime",
        "fallback": {"type": "minecraft:model", "model": "test:early"},
        "entries": [{"threshold": 0.125, "model": {"type": "minecraft:model", "model": "test:late"}}]
    });
    content.insert_test_resource(
        "assets/minecraft/items/clock.json",
        serde_json::json!({"model": graph.clone()})
            .to_string()
            .as_bytes(),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    for (name, layer) in [("test:early", 11), ("test:late", 22)] {
        let mut model = content.models[0].clone();
        for quad in &mut model.quads {
            quad.texture_layer = layer;
        }
        store.items.insert_test_model(name, model);
    }
    store.items.insert_test_graph("minecraft:clock", graph);
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "Items": [{"Slot": 1, "id": "minecraft:clock", "count": 1}]
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut context = ItemContext {
        world: Some(ItemWorldContext {
            dimension: "minecraft:overworld".into(),
            position: [0.; 3],
            yaw: 0.,
            game_tick: 0,
            sun_angle: 0.,
            moon_phase: 0.,
            spawn: None,
            death: None,
            needles: Arc::default(),
        }),
        ..Default::default()
    };
    let angle = Cell::new(0.);
    let at = |point| {
        assert_eq!(point, [8.5, 64.5, -11.5]);
        Ok((angle.get(), 0.))
    };
    let mut render = |context: &ItemContext| {
        let mut out = DynamicGeometry::default();
        let stats = store
            .append_static_block_geometry(
                StaticBlockSceneFrame {
                    content: &content,
                    world: &world,
                    origin,
                    camera,
                    camera_rotation: [0.; 2],
                    radius: 32.,
                    scoping: false,
                    text_filtering: false,
                    operator_overlay_visible: false,
                    game_time: 0,
                    partial: 0.,
                    clock_environment: Some((context, &at)),
                    sample_light: &|_| Ok(Some([15.; 2])),
                },
                &mut out,
            )
            .unwrap();
        assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
        out.vertices
            .iter()
            .map(|vertex| vertex.texture_layer)
            .collect::<Vec<_>>()
    };
    let before = render(&context);
    assert!(!before.is_empty() && before.iter().all(|&layer| layer == 11));
    angle.set(90.);
    for tick in 1..=100 {
        context.world.as_mut().unwrap().game_tick = tick;
        render(&context);
    }
    let after = render(&context);
    assert!(!after.is_empty() && after.iter().all(|&layer| layer == 22));
}

#[test]
fn shelf_compass_points_from_the_block_to_received_spawn() {
    use crate::ui::item_dynamic::{GlobalPos, ItemWorldContext};
    use crate::ui::items::ItemContext;

    let mut content = village_content(
        "minecraft:oak_shelf",
        "minecraft:shelf",
        BTreeMap::from([("facing".into(), "north".into())]),
        vec![],
    );
    content.item_names.insert(1, "minecraft:compass".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("minecraft:compass"),
            ),
        ]),
    );
    let graph = serde_json::json!({
        "type": "minecraft:range_dispatch", "property": "minecraft:compass",
        "target": "spawn", "wobble": false,
        "fallback": {"type": "minecraft:model", "model": "test:west"},
        "entries": [{"threshold": 0.5, "model": {"type": "minecraft:model", "model": "test:east"}}]
    });
    content.insert_test_resource(
        "assets/minecraft/items/compass.json",
        serde_json::json!({"model": graph.clone()})
            .to_string()
            .as_bytes(),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    for (name, layer) in [("test:west", 11), ("test:east", 22)] {
        let mut model = content.models[0].clone();
        for quad in &mut model.quads {
            quad.texture_layer = layer;
        }
        store.items.insert_test_model(name, model);
    }
    store.items.insert_test_graph("minecraft:compass", graph);
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "Items": [{"Slot": 1, "id": "minecraft:compass", "count": 1}]
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut context = ItemContext {
        world: Some(ItemWorldContext {
            dimension: "minecraft:overworld".into(),
            position: [100.; 3],
            yaw: 0.,
            game_tick: 0,
            sun_angle: 0.,
            moon_phase: 0.,
            spawn: Some(GlobalPos {
                dimension: "minecraft:overworld".into(),
                pos: [18, 64, -12],
            }),
            death: None,
            needles: Arc::default(),
        }),
        ..Default::default()
    };
    let at = |point| {
        assert_eq!(point, [8.5, 64.5, -11.5]);
        Ok((0., 0.))
    };
    let mut render = |context: &ItemContext| {
        let mut out = DynamicGeometry::default();
        let stats = store
            .append_static_block_geometry(
                StaticBlockSceneFrame {
                    content: &content,
                    world: &world,
                    origin,
                    camera,
                    camera_rotation: [0.; 2],
                    radius: 32.,
                    scoping: false,
                    text_filtering: false,
                    operator_overlay_visible: false,
                    game_time: 0,
                    partial: 0.,
                    clock_environment: Some((context, &at)),
                    sample_light: &|_| Ok(Some([15.; 2])),
                },
                &mut out,
            )
            .unwrap();
        assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
        out.vertices
            .iter()
            .map(|vertex| vertex.texture_layer)
            .collect::<Vec<_>>()
    };
    let east = render(&context);
    assert!(!east.is_empty() && east.iter().all(|&layer| layer == 11));
    context.world.as_mut().unwrap().spawn.as_mut().unwrap().pos[0] = -2;
    let west = render(&context);
    assert!(!west.is_empty() && west.iter().all(|&layer| layer == 22));
}

#[test]
fn static_brushable_renders_received_item_with_adjacent_light_and_clears() {
    let mut content = village_content(
        "minecraft:suspicious_sand",
        "minecraft:brushable_block",
        BTreeMap::from([("dusted".into(), "1".into())]),
        vec![],
    );
    content.item_names.insert(1, "test:food".into());
    content.insert_test_item_components(
        1,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:food"),
            ),
        ]),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    store
        .items
        .insert_test_model("test:food", Content::test_cube().models[0].clone());
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut empty = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut empty);
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert!(empty.vertices.is_empty());
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "hit_direction": 1, "item": {"id": "test:food", "count": 1}
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let mut out = DynamicGeometry::default();
    let stats = store
        .append_static_block_geometry(
            crate::entities::StaticBlockSceneFrame {
                content: &content,
                world: &world,
                origin,
                camera,
                camera_rotation: [0., 0.],
                radius: 32.,
                scoping: false,
                text_filtering: false,
                operator_overlay_visible: false,
                game_time: 0,
                partial: 0.,
                clock_environment: None,
                sample_light: &|point| {
                    Ok(Some(if point == [8., 65., -12.] {
                        [11., 4.]
                    } else {
                        [7., 3.]
                    }))
                },
            },
            &mut out,
        )
        .unwrap();
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert_eq!(out.vertices.len(), content.models[0].quads.len() * 4);
    assert!(out.vertices.iter().all(|vertex| vertex.light == [11., 4.]));
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({"hit_direction": 1})),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            3,
        )
        .unwrap();
    let mut cleared = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut cleared,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert!(cleared.vertices.is_empty());
}

#[test]
fn static_beacon_scene_renders_active_beam_but_not_unpowered_or_pending() {
    let content = village_content(
        "minecraft:beacon",
        "minecraft:beacon",
        BTreeMap::new(),
        vec![("minecraft:entity/beacon/beacon_beam", 7)],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    let position = [0, 64, 0];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let mut geometry = DynamicGeometry::default();

    // A valid scan with no pyramid must not paint a beam.
    {
        let source = &mut store
            .block_entities
            .get_mut(&position)
            .unwrap()
            .animation
            .source;
        source
            .beam_sections
            .push(crate::entities::blocks::BeamSection {
                color: 0xffffff,
                height: 1,
            });
    }
    let hidden = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert_eq!(hidden.block_entities, 0);
    assert!(geometry.vertices.is_empty());

    {
        let source = &mut store
            .block_entities
            .get_mut(&position)
            .unwrap()
            .animation
            .source;
        source.beacon_levels = 1;
        source
            .beam_sections
            .push(crate::entities::blocks::BeamSection {
                color: 0xff0000,
                height: 1,
            });
        source.pending_world = true;
    }
    let pending = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert_eq!(pending.lighting_pending, 1);
    assert!(geometry.vertices.is_empty());

    store
        .block_entities
        .get_mut(&position)
        .unwrap()
        .animation
        .source
        .pending_world = false;
    let visible = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert!(visible.unrendered.is_empty(), "{:?}", visible.unrendered);
    assert_eq!(visible.block_entities, 1);
    assert_eq!(geometry.vertices.len(), 64);
    assert!(!geometry.indices[EntityMaterial::BeaconBeamOpaque as usize].is_empty());
    assert!(!geometry.indices[EntityMaterial::BeaconBeamTranslucent as usize].is_empty());

    // The beam extends high above its source, so vertical distance from the
    // beacon must not cull it; horizontal distance still obeys the radius.
    let mut high = DynamicGeometry::default();
    let high_camera = [camera[0], camera[1] + 128., camera[2]];
    let high_stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        high_camera,
        0.,
        &mut high,
    );
    assert_eq!(high_stats.block_entities, 1);
    assert_eq!(high.vertices.len(), 64);
    let mut far = DynamicGeometry::default();
    let far_camera = [camera[0] + 40., camera[1], camera[2]];
    let far_stats = render_static(
        &mut store, &content, &world, origin, far_camera, 0., &mut far,
    );
    assert_eq!(far_stats.block_entities, 0);
    assert!(far.vertices.is_empty());
}

#[test]
fn static_portal_gateway_scene_emits_surfaces_and_respects_world() {
    use crate::protocol::world::{Chunk, Palette, Section, SurfaceHeightmap};

    let position = [8, 8, 8];
    let (origin, camera) = camera_for(position);
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    let portal = village_content(
        "minecraft:end_portal",
        "minecraft:end_portal",
        BTreeMap::new(),
        vec![("minecraft:environment/end_sky", 3)],
    );
    place(&mut store, &portal, position);
    let mut geometry = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &portal,
        &World::new(0, 16),
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert_eq!(stats.block_entities, 1);
    assert_eq!(
        geometry.indices[EntityMaterial::EndPortal as usize].len(),
        12
    );
    assert!(
        geometry
            .vertices
            .iter()
            .all(|vertex| vertex.texture_layer == 3)
    );

    let gateway = village_content(
        "minecraft:end_gateway",
        "minecraft:end_gateway",
        BTreeMap::new(),
        vec![
            ("minecraft:environment/end_sky", 3),
            ("minecraft:entity/end_portal/end_gateway_beam", 7),
        ],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    place(&mut store, &gateway, position);
    store
        .block_entities
        .get_mut(&position)
        .unwrap()
        .animation
        .source
        .gateway_age = 100;
    let mut pending_geometry = DynamicGeometry::default();
    let pending = render_static(
        &mut store,
        &gateway,
        &World::new(0, 16),
        origin,
        camera,
        0.,
        &mut pending_geometry,
    );
    assert_eq!(pending.lighting_pending, 1);
    assert!(pending_geometry.vertices.is_empty());

    let uniform = |size| Palette {
        bits: 0,
        values: vec![0],
        words: Vec::new(),
        size,
    };
    let mut world = World::new(0, 16);
    world
        .insert(
            [0, 0],
            Chunk {
                sections: vec![Arc::new(Section {
                    blocks: uniform(4096),
                    biomes: uniform(64),
                    non_empty_block_count: 0,
                })],
                sky: BTreeMap::new(),
                block: BTreeMap::new(),
                block_entities: crate::protocol::world::empty_block_entities(),
                surface_heightmap: Arc::new(SurfaceHeightmap::new(16).unwrap()),
                surface_heightmap_received: false,
            },
        )
        .unwrap();
    let mut active = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &gateway,
        &world,
        origin,
        camera,
        0.,
        &mut active,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert_eq!(stats.block_entities, 1);
    assert_eq!(
        active.indices[EntityMaterial::EndGateway as usize].len(),
        36
    );
    assert!(!active.indices[EntityMaterial::BeaconBeamOpaque as usize].is_empty());
    let mut high = DynamicGeometry::default();
    let high_stats = render_static(
        &mut store,
        &gateway,
        &world,
        origin,
        [camera[0], camera[1] + 128., camera[2]],
        0.,
        &mut high,
    );
    assert_eq!(high_stats.block_entities, 1);
    assert!(!high.indices[EntityMaterial::BeaconBeamOpaque as usize].is_empty());
    let mut extended = DynamicGeometry::default();
    let extended_stats = render_static(
        &mut store,
        &gateway,
        &world,
        origin,
        [camera[0] + 200., camera[1], camera[2]],
        0.,
        &mut extended,
    );
    assert_eq!(extended_stats.block_entities, 1);
    let mut far = DynamicGeometry::default();
    let far_stats = render_static(
        &mut store,
        &gateway,
        &world,
        origin,
        [camera[0] + 257., camera[1], camera[2]],
        0.,
        &mut far,
    );
    assert_eq!(far_stats.block_entities, 0);
    assert!(far.vertices.is_empty());

    store
        .block_entities
        .get_mut(&position)
        .unwrap()
        .animation
        .source
        .gateway_age = 200;
    world.set([8, 7, 8], 1, |state| Ok(state == 0)).unwrap();
    let mut occluded = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &gateway,
        &world,
        origin,
        camera,
        0.,
        &mut occluded,
    );
    assert_eq!(stats.block_entities, 1);
    assert_eq!(
        occluded.indices[EntityMaterial::EndGateway as usize].len(),
        30
    );
    assert!(occluded.indices[EntityMaterial::BeaconBeamOpaque as usize].is_empty());

    for y in [0, 15] {
        let boundary = [8, y, 8];
        let (boundary_origin, boundary_camera) = camera_for(boundary);
        let mut boundary_store = super::super::Store::new();
        boundary_store.activate_models(Arc::new(models_with(vec![])));
        place(&mut boundary_store, &gateway, boundary);
        boundary_store
            .block_entities
            .get_mut(&boundary)
            .unwrap()
            .animation
            .source
            .gateway_age = 200;
        let mut out = DynamicGeometry::default();
        let stats = render_static(
            &mut boundary_store,
            &gateway,
            &world,
            boundary_origin,
            boundary_camera,
            0.,
            &mut out,
        );
        assert_eq!(stats.block_entities, 1, "boundary {y}");
        assert_eq!(
            out.indices[EntityMaterial::EndGateway as usize].len(),
            36,
            "boundary {y}"
        );
    }
    let edge = [0, 8, 8];
    let (edge_origin, edge_camera) = camera_for(edge);
    let mut edge_store = super::super::Store::new();
    edge_store.activate_models(Arc::new(models_with(vec![])));
    place(&mut edge_store, &gateway, edge);
    let mut edge_out = DynamicGeometry::default();
    let stats = render_static(
        &mut edge_store,
        &gateway,
        &world,
        edge_origin,
        edge_camera,
        0.,
        &mut edge_out,
    );
    assert_eq!(stats.lighting_pending, 1);
    assert!(edge_out.vertices.is_empty());
}

#[test]
fn static_trial_spawner_uses_received_entity_and_rejects_unsupported_data() {
    use super::super::resources::Family;
    let (mut models, _) = super::super::animation_tests::fixture();
    let schema = models.schemas.get_mut("minecraft:pig").unwrap();
    schema.accessors.insert("DATA_BABY_ID".into(), [16, 8]);
    schema.accessors.insert("DATA_VARIANT_ID".into(), [19, 28]);
    models.families.insert(
        "minecraft:pig".into(),
        Family {
            rig: "test:pig#main".into(),
            texture: Some("test:pig".into()),
            baby_rig: Some("test:pig_baby#main".into()),
            textures: vec![],
            renderer_class: None,
            materials: BTreeMap::new(),
        },
    );
    for (key, width) in [
        ("test:pig#main", 1.),
        ("test:pig_baby#main", 0.4),
        ("minecraft:warm_pig#main", 0.8),
    ] {
        models.rigs.insert(
            key.into(),
            Rig {
                bones: vec![bone(
                    "body",
                    [0., 0., 0.],
                    vec![quad(0., 0., 0., width, 1.)],
                )],
                part_by_name: BTreeMap::from([("body".into(), 0)]),
            },
        );
    }
    let mut content = village_content(
        "minecraft:trial_spawner",
        "minecraft:trial_spawner",
        BTreeMap::from([("trial_spawner_state".into(), "active".into())]),
        vec![("test:pig", 3), ("test:warm", 8)],
    );
    content.entity_names.insert(1, "minecraft:pig".into());
    let mut store = super::super::Store::new();
    store
        .configure_registry(
            "minecraft:pig_variant",
            &[
                (
                    "minecraft:temperate".into(),
                    serde_json::json!({"model":"temperate","asset_id":"test:pig"}),
                ),
                (
                    "minecraft:warm".into(),
                    serde_json::json!({"model":"warm","asset_id":"test:warm"}),
                ),
            ],
        )
        .unwrap();
    store.activate_models(Arc::new(models));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let update = |store: &mut super::super::Store, entity: Value, tick| {
        store
            .apply_block_entity(
                position,
                7,
                Arc::new(serde_json::json!({"spawn_data":{"entity":entity}})),
                Arc::from(&[10, 0][..]),
                None,
                &content,
                tick,
            )
            .unwrap();
    };
    update(&mut store, serde_json::json!({"id":"minecraft:pig"}), 2);
    let mut adult = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut adult);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert!(
        adult
            .vertices
            .iter()
            .all(|vertex| vertex.texture_layer == 3)
    );
    assert!(!adult.vertices.is_empty());

    update(
        &mut store,
        serde_json::json!({"id":"minecraft:pig","Age":-1}),
        3,
    );
    let mut baby = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut baby);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert_ne!(adult.vertices[1].position, baby.vertices[1].position);

    update(
        &mut store,
        serde_json::json!({"id":"minecraft:pig","variant":"minecraft:warm"}),
        4,
    );
    let mut warm = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut warm);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert!(warm.vertices.iter().all(|vertex| vertex.texture_layer == 8));

    update(
        &mut store,
        serde_json::json!({"id":"minecraft:pig","unhandled_visual":1}),
        5,
    );
    let mut unsupported = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut unsupported,
    );
    assert!(stats.unrendered["minecraft:trial_spawner"].contains("unhandled_visual"));
    assert!(unsupported.vertices.is_empty());
    content.insert_test_state_properties(
        1,
        BTreeMap::from([("trial_spawner_state".into(), "cooldown".into())]),
    );
    let mut hidden = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut hidden,
    );
    assert_eq!(stats.block_entities, 0);
    assert!(stats.unrendered.is_empty());
    assert!(hidden.vertices.is_empty());
    content.insert_test_state_properties(
        1,
        BTreeMap::from([("trial_spawner_state".into(), "active".into())]),
    );
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({"spawn_data":{}})),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            6,
        )
        .unwrap();
    let mut cleared = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut cleared,
    );
    assert_eq!(stats.block_entities, 0);
    assert!(stats.unrendered.is_empty());
    assert!(cleared.vertices.is_empty());
    store.unload_chunk([position[0].div_euclid(16), position[2].div_euclid(16)]);
    assert!(store.preview_cache.is_empty());
}

#[test]
fn static_spawner_preview_renders_received_equipment_with_shared_painter() {
    use super::super::resources::Family;
    let (mut models, _) = super::super::animation_tests::fixture();
    let schema = models.schemas.remove("minecraft:pig").unwrap();
    models.schemas.insert("minecraft:zombie".into(), schema);
    models.families.insert(
        "minecraft:zombie".into(),
        Family {
            rig: "test:zombie#main".into(),
            texture: Some("test:zombie".into()),
            baby_rig: None,
            textures: vec![],
            renderer_class: None,
            materials: BTreeMap::new(),
        },
    );
    let mut arm = bone("right_arm", [0., 0., 0.], vec![quad(0., 0., 0., 0.3, 1.)]);
    arm.role = BoneRole::RightArm;
    models.rigs.insert(
        "test:zombie#main".into(),
        Rig {
            bones: vec![arm],
            part_by_name: BTreeMap::from([("right_arm".into(), 0)]),
        },
    );
    let mut content = village_content(
        "minecraft:trial_spawner",
        "minecraft:trial_spawner",
        BTreeMap::from([("trial_spawner_state".into(), "active".into())]),
        vec![("test:zombie", 3)],
    );
    content.entity_names.insert(1, "minecraft:zombie".into());
    content.item_names.insert(2, "test:weapon".into());
    content.insert_test_item_components(
        2,
        BTreeMap::from([
            ("minecraft:max_stack_size".into(), serde_json::json!(64)),
            (
                "minecraft:item_model".into(),
                serde_json::json!("test:weapon"),
            ),
        ]),
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models));
    store
        .items
        .insert_test_model("test:weapon", Content::test_cube().models[0].clone());
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "spawn_data":{"entity":{"id":"minecraft:zombie"}}
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let mut bare = DynamicGeometry::default();
    let stats = render_static(&mut store, &content, &world, origin, camera, 0., &mut bare);
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "spawn_data":{"entity":{"id":"minecraft:zombie","equipment":{
                    "mainhand":{"id":"test:weapon","count":1}
                }}}
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            3,
        )
        .unwrap();
    let mut equipped = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &world,
        origin,
        camera,
        0.,
        &mut equipped,
    );
    assert_eq!(stats.block_entities, 1, "{:?}", stats.unrendered);
    assert!(equipped.vertices.len() > bare.vertices.len());
}

#[test]
fn structure_box_tracks_viewer_and_received_mode_and_size() {
    let content = village_content(
        "minecraft:structure_block",
        "minecraft:structure_block",
        BTreeMap::from([("mode".into(), "save".into())]),
        vec![],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let render = |store: &mut super::super::Store, visible: bool| {
        let mut out = DynamicGeometry::default();
        let stats = store
            .append_static_block_geometry(
                StaticBlockSceneFrame {
                    content: &content,
                    world: &world,
                    origin,
                    camera,
                    camera_rotation: [0., 0.],
                    radius: 32.,
                    scoping: false,
                    text_filtering: false,
                    operator_overlay_visible: visible,
                    game_time: 0,
                    partial: 0.,
                    clock_environment: None,
                    sample_light: &|_| Ok(Some([7., 3.])),
                },
                &mut out,
            )
            .unwrap();
        assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
        out
    };
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "mode": "SAVE", "posX": 2, "posY": 1, "posZ": -2,
                "sizeX": 3, "sizeY": 4, "sizeZ": 2
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    assert!(render(&mut store, false).vertices.is_empty());
    let shown = render(&mut store, true);
    assert_eq!(shown.indices[EntityMaterial::Lines as usize].len(), 72);
    assert!(shown.vertices.iter().any(|v| v.position == [2., 1., -2.]));
    assert!(shown.vertices.iter().any(|v| v.position == [5., 5., 0.]));
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "mode": "LOAD", "showboundingbox": 0, "sizeX": 3, "sizeY": 4, "sizeZ": 2
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            3,
        )
        .unwrap();
    assert!(render(&mut store, true).vertices.is_empty());
}

#[test]
fn test_instance_scene_tracks_received_status_box_and_errors() {
    let mut content = village_content(
        "minecraft:test_instance_block",
        "minecraft:test_instance_block",
        BTreeMap::new(),
        vec![("minecraft:entity/beacon/beacon_beam", 9)],
    );
    content.set_registries(BTreeMap::from([(
        "minecraft:test_instance".into(),
        vec![(
            "test:optional".into(),
            serde_json::json!({"required": false, "padding": 2, "rotation": "clockwise_90"}),
        )],
    )]));
    content.insert_test_font("minecraft:default", &serde_json::json!({"providers":[]}));
    content.insert_test_resource("assets/minecraft/lang/en_us.json", b"{}");
    let mut store = super::super::Store::new();
    store.set_text_renderer(std::rc::Rc::new(TextRenderer::load(&content).unwrap()));
    store.activate_models(Arc::new(models_with(vec![])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    let render = |store: &mut super::super::Store, visible: bool| {
        let mut out = DynamicGeometry::default();
        let stats = store
            .append_static_block_geometry(
                StaticBlockSceneFrame {
                    content: &content,
                    world: &world,
                    origin,
                    camera,
                    camera_rotation: [0., 0.],
                    radius: 32.,
                    scoping: false,
                    text_filtering: false,
                    operator_overlay_visible: visible,
                    game_time: 0,
                    partial: 0.,
                    clock_environment: None,
                    sample_light: &|_| Ok(Some([7., 3.])),
                },
                &mut out,
            )
            .unwrap();
        assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
        out
    };
    let update =
        |store: &mut super::super::Store, status: &str, error: Value, errors: Value, revision| {
            store
                .apply_block_entity(
                    position,
                    7,
                    Arc::new(serde_json::json!({
                        "data": {"test": "test:optional", "size": [3, 4, 5],
                                 "rotation": "none", "status": status, "error_message": error},
                        "errors": errors,
                    })),
                    Arc::from(&[10, 0][..]),
                    None,
                    &content,
                    revision,
                )
                .unwrap();
        };
    update(&mut store, "cleared", Value::Null, serde_json::json!([]), 2);
    assert!(render(&mut store, false).vertices.is_empty());
    let boxed = render(&mut store, true);
    assert_eq!(boxed.indices[EntityMaterial::Lines as usize].len(), 72);
    assert!(boxed.vertices.iter().any(|v| v.position == [2., 3., 3.]));
    assert!(boxed.vertices.iter().any(|v| v.position == [7., 7., 6.]));
    update(&mut store, "running", Value::Null, serde_json::json!([]), 3);
    let running = render(&mut store, false);
    assert!(!running.indices[EntityMaterial::BeaconBeamOpaque as usize].is_empty());
    assert!(
        running
            .vertices
            .iter()
            .any(|v| v.texture_layer == 9 && v.color == [128. / 255.; 3])
    );
    assert!(running.indices[EntityMaterial::Lines as usize].is_empty());
    update(
        &mut store,
        "finished",
        serde_json::json!("failed"),
        serde_json::json!([
            {"pos": [9, 65, -12], "text": "failure"}
        ]),
        4,
    );
    let failed = render(&mut store, false);
    assert!(
        failed
            .vertices
            .iter()
            .any(|v| v.texture_layer == 9 && v.color == [1., 128. / 255., 0.])
    );
    assert!(!failed.indices[EntityMaterial::DebugFilledBox as usize].is_empty());
    assert!(!failed.indices[EntityMaterial::TextSeeThrough as usize].is_empty());
}

/// The operator overlay is real product geometry that only some viewers ever see: the structure
/// block's wire box (spectators, or a level-2 creative operator) and a test instance's red error
/// cube. `wire`/`cube` used to stamp `u32::MAX` as the texture layer, which the presentation stream
/// validator rejects, so the first overlay frame hard-failed the client with
/// `invalid_mesh_vertex_or_texture_layer` and killed the session
/// (CLIENT-OPERATOR-OVERLAY-HARD-FAIL). Both producers must pass the validation `sync_scene` runs
/// before upload, against the ordinary atlas page count.
#[test]
fn operator_overlay_geometry_passes_the_presentation_stream_validator() {
    // The atlas page count of a loaded 26.3 content set; `layers` only bounds `texture_layer`.
    const ATLAS_LAYERS: u32 = 10;
    let validate = |geometry: &DynamicGeometry, what: &str| {
        let layers = geometry.indices.each_ref().map(Vec::as_slice);
        crate::render::validate_dynamic_stream(&geometry.vertices, &layers, ATLAS_LAYERS)
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        assert!(
            geometry
                .vertices
                .iter()
                .all(|v| v.texture_layer < ATLAS_LAYERS),
            "{what}: an untextured vertex carries an atlas layer the validator only tolerates \
             because it is in range"
        );
    };
    let content = village_content(
        "minecraft:structure_block",
        "minecraft:structure_block",
        BTreeMap::from([("mode".into(), "save".into())]),
        vec![],
    );
    let mut store = super::super::Store::new();
    store.activate_models(Arc::new(models_with(vec![])));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    let (origin, camera) = camera_for(position);
    let world = World::new(0, 256);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "mode": "SAVE", "posX": 2, "posY": 1, "posZ": -2,
                "sizeX": 3, "sizeY": 4, "sizeZ": 2
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let mut boxed = DynamicGeometry::default();
    store
        .append_static_block_geometry(
            StaticBlockSceneFrame {
                content: &content,
                world: &world,
                origin,
                camera,
                camera_rotation: [0., 0.],
                radius: 32.,
                scoping: false,
                text_filtering: false,
                operator_overlay_visible: true,
                game_time: 0,
                partial: 0.,
                clock_environment: None,
                sample_light: &|_| Ok(Some([7., 3.])),
            },
            &mut boxed,
        )
        .unwrap();
    assert_eq!(boxed.indices[EntityMaterial::Lines as usize].len(), 72);
    validate(&boxed, "structure overlay");

    // A failed test instance draws its error cube for every viewer, not only the overlay viewer.
    let mut content = village_content(
        "minecraft:test_instance_block",
        "minecraft:test_instance_block",
        BTreeMap::new(),
        vec![("minecraft:entity/beacon/beacon_beam", 9)],
    );
    content.set_registries(BTreeMap::from([(
        "minecraft:test_instance".into(),
        vec![(
            "test:optional".into(),
            serde_json::json!({"required": false, "padding": 2, "rotation": "clockwise_90"}),
        )],
    )]));
    content.insert_test_font("minecraft:default", &serde_json::json!({"providers":[]}));
    content.insert_test_resource("assets/minecraft/lang/en_us.json", b"{}");
    let mut store = super::super::Store::new();
    store.set_text_renderer(std::rc::Rc::new(TextRenderer::load(&content).unwrap()));
    store.activate_models(Arc::new(models_with(vec![])));
    place(&mut store, &content, position);
    store
        .apply_block_entity(
            position,
            7,
            Arc::new(serde_json::json!({
                "data": {"test": "test:optional", "size": [3, 4, 5],
                         "rotation": "none", "status": "finished", "error_message": "failed"},
                "errors": [{"pos": [9, 65, -12], "text": "failure"}],
            })),
            Arc::from(&[10, 0][..]),
            None,
            &content,
            2,
        )
        .unwrap();
    let mut failed = DynamicGeometry::default();
    store
        .append_static_block_geometry(
            StaticBlockSceneFrame {
                content: &content,
                world: &world,
                origin,
                camera,
                camera_rotation: [0., 0.],
                radius: 32.,
                scoping: false,
                text_filtering: false,
                operator_overlay_visible: false,
                game_time: 0,
                partial: 0.,
                clock_environment: None,
                sample_light: &|_| Ok(Some([7., 3.])),
            },
            &mut failed,
        )
        .unwrap();
    assert!(!failed.indices[EntityMaterial::DebugFilledBox as usize].is_empty());
    validate(&failed, "test instance error marker");
}

#[test]
fn skull_parity_dragon_model_and_static_jaw() {
    // 26.3 DragonHeadModel.createHeadLayer / PartPose.scaled / setupAnim.
    let models = models_with(Vec::new());
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/enderdragon/dragon", test_region(5));
    let rig = models.rig("minecraft:dragon_skull#main");
    let head = &rig.bones[rig.part_by_name["head"]];
    assert!((head.pivot - Vec3::new(0., -5.99 / 16., 0.)).length() < 1e-6);
    assert_eq!(head.scale, Vec3::splat(0.75));
    let upper = &head.quads[6..12];
    let span =
        upper
            .iter()
            .flatten()
            .fold(([f32::MAX; 5], [f32::MIN; 5]), |(mut lo, mut hi), v| {
                for i in 0..5 {
                    lo[i] = lo[i].min(v[i]);
                    hi[i] = hi[i].max(v[i]);
                }
                (lo, hi)
            });
    assert_eq!(&span.0[..3], &[-0.5, -0.5, -10. / 16.]);
    assert_eq!(&span.1[..3], &[0.5, 0.5, 6. / 16.]);
    assert_eq!(&span.0[3..], &[112. / 256., 30. / 256.]);
    assert_eq!(&span.1[3..], &[176. / 256., 62. / 256.]);
    let jaw = &rig.bones[rig.part_by_name["jaw"]];
    assert_eq!(jaw.parent, Some(rig.part_by_name["head"]));
    assert_eq!(jaw.pivot, Vec3::new(0., 4. / 16., -8. / 16.));
    let item = crate::entities::special_item(
        &models,
        &content,
        &Default::default(),
        &serde_json::json!({"type":"minecraft:head", "kind":"dragon"}),
        None,
    )
    .unwrap();
    let jaw_transform = Mat4::from_translation(head.pivot)
        * Mat4::from_scale(Vec3::splat(0.75))
        * Mat4::from_translation(jaw.pivot)
        * Mat4::from_rotation_x(0.2);
    assert_eq!(item.quads.len(), 42);
    for (actual, local) in item.quads[36..].iter().zip(&jaw.quads) {
        for (actual, local) in actual.positions.iter().zip(local) {
            let expected = jaw_transform.transform_point3(Vec3::new(local[0], local[1], local[2]));
            assert!((Vec3::from_array(*actual) - expected).length() < 1e-6);
        }
    }
}

#[test]
fn skull_parity_piglin_ear_geometry_and_static_pose() {
    // AbstractPiglinModel.addHead and PiglinHeadModel.setupAnim(0): +/-0.7 radians.
    let models = models_with(Vec::new());
    let mut content = Content::test_cube();
    content.insert_test_texture("minecraft:entity/piglin/piglin", test_region(5));
    let rig = models.rig("minecraft:piglin_head#main");
    let item = crate::entities::special_item(
        &models,
        &content,
        &Default::default(),
        &serde_json::json!({"type":"minecraft:head", "kind":"piglin"}),
        None,
    )
    .unwrap();
    assert_eq!(item.quads.len(), 36);
    for (name, x, angle, start, uv_x) in [
        ("right_ear", -4.5, 0.7, 24, 39.),
        ("left_ear", 4.5, -0.7, 30, 51.),
    ] {
        let bone = &rig.bones[rig.part_by_name[name]];
        let pivot = Vec3::new(x, -6., 0.) / 16.;
        assert_eq!(bone.pivot, pivot);
        let lo = bone
            .quads
            .iter()
            .flatten()
            .fold([f32::MAX; 5], |mut lo, v| {
                for i in 0..5 {
                    lo[i] = lo[i].min(v[i]);
                }
                lo
            });
        assert_eq!(
            &lo[..3],
            &[if x < 0. { -1. / 16. } else { 0. }, 0., -2. / 16.]
        );
        assert_eq!(&lo[3..], &[uv_x / 64., 6. / 64.]);
        let transform = Mat4::from_translation(pivot) * Mat4::from_rotation_z(angle);
        for (actual, local) in item.quads[start..start + 6].iter().zip(&bone.quads) {
            for (actual, local) in actual.positions.iter().zip(local) {
                let expected = transform.transform_point3(Vec3::new(local[0], local[1], local[2]));
                assert!(
                    (Vec3::from_array(*actual) - expected).length() < 1e-6,
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn skull_parity_unlisted_property_reaches_items_and_placed_heads() {
    let content = village_content(
        "minecraft:player_head",
        "minecraft:skull",
        BTreeMap::from([("rotation".into(), "0".into())]),
        vec![("minecraft:entity/player/wide/steve", 5)],
    );
    let mut store = super::super::Store::new();
    let models = Arc::new(models_with(Vec::new()));
    store.activate_models(Arc::clone(&models));
    let profile = serde_json::json!({"name":"NotListed", "properties":[
        {"name":"textures","value":"eyJ0ZXh0dXJlcyI6e319"}
    ]});
    let mut stack = crate::inventory::Stack::default();
    Arc::make_mut(&mut stack.components).insert("minecraft:profile".into(), profile.clone());
    let special = serde_json::json!({"type":"minecraft:player_head"});
    let pending = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert!(pending.quads.iter().all(|q| q.texture_layer == 5));
    let request = content
        .head_textures
        .pop_request()
        .expect("unlisted property must be queued");
    assert!(!request.require_secure, "skulls accept unsigned properties");
    assert!(request.property.signature.is_none());
    let crate::entities::ProfileTextureTarget::Head(key) = request.target else {
        panic!("head target");
    };
    assert!(
        content
            .head_textures
            .publish(&key, request.generation, test_region(9))
    );
    let item = crate::entities::special_item(&models, &content, &stack, &special, None).unwrap();
    assert_eq!(item.quads.len(), 12);
    assert!(item.quads.iter().all(|q| q.texture_layer == 9));
    let position = [8, 64, -12];
    place(&mut store, &content, position);
    store.block_entities.get_mut(&position).unwrap().data =
        Arc::new(serde_json::json!({"profile":profile}));
    let (origin, camera) = camera_for(position);
    let mut geometry = DynamicGeometry::default();
    let stats = render_static(
        &mut store,
        &content,
        &World::new(0, 256),
        origin,
        camera,
        0.,
        &mut geometry,
    );
    assert!(stats.unrendered.is_empty(), "{:?}", stats.unrendered);
    assert_eq!(geometry.vertices.len(), 48);
    assert!(geometry.vertices.iter().all(|v| v.texture_layer == 9));
    assert!(
        content.head_textures.pop_request().is_none(),
        "all surfaces share one request"
    );
}
