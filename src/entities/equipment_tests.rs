mod wearables {
    use super::*;
    use crate::protocol::{Reader, Writer};
    use serde_json::json;

    fn region(layer: u32) -> TextureRegion {
        TextureRegion {
            layer,
            uv: [0.1, 0.2, 0.8, 0.9],
            width: 64,
            height: 32,
        }
    }

    fn equip(store: &mut crate::entities::Store, content: &Content, slot: u8, id: i32) {
        let mut packet = Writer::default();
        packet.var(4);
        packet.byte(slot);
        packet.var(1);
        packet.var(id);
        packet.var(0);
        packet.var(0);
        store
            .apply(
                crate::protocol::packet_ids::play::clientbound::SET_EQUIPMENT,
                &mut Reader::new(&packet.0),
                content,
                3,
            )
            .unwrap();
    }

    #[test]
    fn unsupported_animal_equipment_is_still_reported_unrendered() {
        let (mut store, models, mut content, mut cache) = humanoid_fixture("minecraft:cow");
        content.item_names.insert(5, "test:saddle".into());
        content.insert_test_item_components(
            5,
            BTreeMap::from([(
                "minecraft:equippable".into(),
                json!({"slot":"saddle", "asset_id":"minecraft:saddle"}),
            )]),
        );
        equip(&mut store, &content, 7, 5);
        let entity = store.get(4).unwrap();
        let rig = models.rig("minecraft:cow#main");
        let mut transforms = Vec::new();
        p::evaluate_rig(rig, entity, &models, &crate::protocol::content::Content::test_cube(), 3, 0., Mat4::IDENTITY, &mut transforms);
        let mut stats = p::PresentationStats::default();
        let mut items = crate::ui::items::ItemModels::new();
        p::append_equipment(
            p::EquipmentPose { item_context: None, entity,
            rig,
            transforms: &transforms, },
            &mut items,
            &mut cache,
            Frame {
                models: &models,
                content: &content,
                root: Mat4::IDENTITY,
                tick: 3,
                partial: 0.,
                light: [15.; 2],
            },
            &mut DynamicGeometry::default(),
            &mut stats,
        )
        .unwrap();
        assert!(stats.unrendered.contains_key("minecraft:cow:equipment:7"));
    }

    #[test]
    fn player_back_uses_wings_asset_profile_priority_gliding_and_cape_exclusion() {
        let (mut store, mut models, mut content, mut cache) = humanoid_fixture("minecraft:player");
        models
            .schemas
            .get_mut("minecraft:player")
            .unwrap()
            .accessors
            .insert("DATA_SHARED_FLAGS_ID".into(), [1, 0]);
        content.item_names.insert(5, "test:wings".into());
        content.insert_test_item_components(
            5,
            BTreeMap::from([(
                "minecraft:equippable".into(),
                json!({"slot":"chest", "asset_id":"test:wings"}),
            )]),
        );
        content.insert_test_resource(
            "assets/test/equipment/wings.json",
            br#"{"layers":{"wings":[{"texture":"test:wings","use_player_texture":true}]}}"#,
        );
        content.insert_test_texture("test:entity/equipment/wings/wings", region(20));
        let frame = Frame {
            models: &models,
            content: &content,
            root: Mat4::IDENTITY,
            tick: 3,
            partial: 0.,
            light: [15.; 2],
        };
        let profile = super::super::super::profiles::ProfileTextures {
            skin: None,
            cape: Some(region(21)),
            elytra: Some(region(22)),
            model: None,
            secure: true,
        };
        let mut absent = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), None, frame, &mut absent)
            .unwrap();
        assert!(absent.vertices.is_empty());
        let mut cape = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), Some(profile), frame, &mut cape)
            .unwrap();
        assert!(!cape.vertices.is_empty());
        assert!(cape.vertices.iter().all(|v| v.texture_layer == 21));
        equip(&mut store, &content, 4, 5);
        let mut folded = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), Some(profile), frame, &mut folded)
            .unwrap();
        assert!(!folded.vertices.is_empty());
        assert!(folded.vertices.iter().all(|v| v.texture_layer == 22));
        let mut no_profile = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), None, frame, &mut no_profile)
            .unwrap();
        assert!(no_profile.vertices.iter().all(|v| v.texture_layer == 20));
        let mut cape_wings = DynamicGeometry::default();
        cache
            .append_player_back(
                store.get(4).unwrap(),
                Some(super::super::super::profiles::ProfileTextures {
                    elytra: None,
                    ..profile
                }),
                frame,
                &mut cape_wings,
            )
            .unwrap();
        assert!(cape_wings.vertices.iter().all(|v| v.texture_layer == 21));
        store
            .get_mut(4)
            .unwrap()
            .metadata
            .insert(1, crate::entities::Metadata::Byte(-128));
        let mut gliding = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), Some(profile), frame, &mut gliding)
            .unwrap();
        let width = |out: &DynamicGeometry| {
            out.vertices
                .iter()
                .map(|v| v.position[0].abs())
                .fold(0., f32::max)
        };
        assert!(width(&gliding) > width(&folded) + 0.2);
        store
            .apply(
                crate::protocol::packet_ids::play::clientbound::SET_EQUIPMENT,
                &mut Reader::new(&[4, 4, 0]),
                &content,
                4,
            )
            .unwrap();
        let mut stripped = DynamicGeometry::default();
        cache
            .append_player_back(store.get(4).unwrap(), Some(profile), frame, &mut stripped)
            .unwrap();
        assert_eq!(stripped.vertices.len(), cape.vertices.len());
        assert!(stripped.vertices.iter().all(|v| v.texture_layer == 21));
    }
}
