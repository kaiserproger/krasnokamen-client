use super::*;
use crate::{
    environment::{CameraMedium, PlayerEnvironmentFacts},
    inventory::{MenuKind, Stack},
    player::Hit,
    protocol::content::FluidKind,
    ui::{HudState, UiPresentation},
};
impl Session {
    pub fn capture_terrain_metrics(&self) -> Value {
        self.terrain
            .as_ref()
            .map_or(Value::Null, Terrain::capture_metrics)
    }
    pub(crate) fn terrain_wait_epochs(&self) -> (u64, u64, u64) {
        (
            self.connection_epoch,
            self.dimension_epoch,
            self.resource_epoch,
        )
    }
    pub(crate) fn terrain_settled_revisions(&self, keys: &[[i32; 3]]) -> Option<Vec<u64>> {
        let terrain = self.terrain.as_ref()?;
        keys.iter()
            .map(|key| {
                let revision = terrain.settled_revision(*key)?;
                (self.scene.chunks.get(key)?.revision == revision).then_some(revision)
            })
            .collect()
    }
    pub fn minecraft_observation(&self) -> Value {
        let screen = self
            .ui
            .as_ref()
            .map(|ui| ui.source_screen_metadata(&self.inventory))
            .transpose();
        let screen = match screen {
            Ok(Some(Some((class, title)))) => json!({"open":true,"class":class,"title":title}),
            Ok(_) => json!({"open":false,"class":"none","title":""}),
            Err(error) => json!({"open":true,"class":null,"title":null,"error":error}),
        };
        let recent_chat = self
            .ui
            .as_ref()
            .map(|ui| {
                let text = ui.text_renderer();
                ui.chat()
                    .iter()
                    .rev()
                    .take(20)
                    .map(|line| {
                        text.language
                            .plain(&line.component)
                            .map(Value::String)
                            .unwrap_or_else(|error| json!({"error":error}))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let recent_chat_components = self
            .ui
            .as_ref()
            .map(|ui| {
                let text = ui.text_renderer();
                ui.chat()
                    .iter()
                    .rev()
                    .take(20)
                    .map(|line| chat_component_projection(&text.language, &line.component))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // `in_play` means a visible playable world, not just received bytes:
        // the spawn-neighborhood GPU latch (epoch tuple, bypassed headless/dead)
        // must also hold, else automation acts behind the Loading overlay.
        let world_ready = self.play_world_presentation_ready();
        let presented = self.spawn_meshes_presented();
        let in_play = self.phase == "play" && world_ready && presented;
        let mut value = json!({"in_play":in_play,"screen":screen,"overlay":{"open":false,"class":"none"},"recent_chat":recent_chat,
            "recent_chat_components":recent_chat_components,
            "debug_overlay":self.debug_overlay_pending,"state_version":self.state_version,"client_tick":self.client_tick,"origin":"received_state_and_explicit_local_player_prediction"});
        value["loading_readiness"] = json!({
            "phase": self.phase,
            "world_ready": world_ready,
            "spawn_meshes_ready": self.spawn_meshes_ready(),
            "spawn_meshes_presented": presented,
        });
        value["inputs"] = json!({"held": self.keys});
        value["boat_ground_scan"] = json!(self.player.boat_ground_scan);
        // CLIENT-HELD-DROP-KEY-DOUBLE-DROP: the serverbound view of the drop path, which
        // `minecraft_observe` publishes. Monotonic for the session; a scene diffs it around
        // one physical press (the dropped item entity and `packet_counts` cannot show it).
        value["sent_actions"] = self.sent_actions_value();
        // The permission level the server granted this player: an operator's `@s` selector resolves
        // only when the client knows its own level, and a scene can assert the value it received
        // (COMMAND-SELECTOR-PERMISSION-SYNC). `null` until the join/permission packet arrives.
        value["command"] = json!({"permission_level": self.player.permission_level});
        value["using"] = self
            .player
            .using_observation(self.client_tick)
            .unwrap_or(Value::Null);
        value["loader"] = self.loader.observation();
        value["far_terrain"] = self.far.metrics();
        value["screen_audio"] = self.screen_audio_observation();
        value["screen_sharing"] = json!({
            "registered": self.screen_relay.registered,
            "decoded_frames": crate::computer::relay::stats::RX_DECODED.load(std::sync::atomic::Ordering::Relaxed),
            // Viewer side: every FRAME the server relayed here, decodable or not.
            "received_frames": crate::computer::relay::stats::RX_FRAMES.load(std::sync::atomic::Ordering::Relaxed),
            "permission_answers": {
                "allowed": self.screen_relay.permission_answers[0],
                "denied": self.screen_relay.permission_answers[1],
            },
            "cancelled_grants_left": self.screen_relay.cancelled_grants_left,
            "screens": self.screen_relay.active.iter().map(|(id, remote)| json!({
                "block": id.face.block, "side": id.face.side, "dimension": id.dimension,
                "frame_pending": remote.frame.is_some()
            })).collect::<Vec<_>>()
        });
        value["voice"] = json!({
            "registered": self.voice_net.registered,
            "server_enabled": self.voice_net.enabled,
            "listening": self.voice_net.listening
        });
        if let Some(error) = &self.error {
            value["disconnect_reason"] = json!(error);
        }
        // Title screen state (pre-play): field text + error line so the
        // windowed Title proof can assert typed values and the disconnect
        // reason through the ordinary observation path.
        if let Some(ui) = &self.ui {
            value["dialog"] = ui.dialog_observation();
            if ui.screen() == crate::ui::Screen::Title {
                value["title_server"] = json!(ui.title_field("title/server"));
                value["title_username"] = json!(ui.title_field("title/username"));
                value["title_error"] = json!(ui.title_error_text());
            }
            if matches!(
                ui.screen(),
                crate::ui::Screen::Singleplayer | crate::ui::Screen::SingleplayerStarting
            ) {
                value["singleplayer"] = json!({
                    "status": if ui.screen() == crate::ui::Screen::SingleplayerStarting {
                        Some(ui.local_status.as_str())
                    } else {
                        None
                    },
                    "error": ui.title_error_text(),
                });
            }
        }
        if let (Some(ui), Some(content)) = (&self.ui, &self.content) {
            value["statistics"] = ui
                .statistics()
                .observation(content)
                .unwrap_or_else(|error| json!({"error":error}));
        }
        if !in_play {
            return value;
        }
        // Local mining progress (same stage formula as the crack overlay):
        // lets automation screenshot mid-break cracks without wall-clock sleeps.
        if let Some(breaking) = self.player.breaking_observation() {
            value["breaking"] = breaking;
        }
        // Windowed-proof seams: F3/Options assertions read these (nodes carry
        // debug/line/* text and settings/* row labels; settings carries
        // applied values like fov).
        if let Some(ui) = &self.ui {
            value["ui_nodes"] = json!(ui.observed_nodes());
            value["client_settings"] = json!(ui.observed_settings());
            value["client_settings"]["render_distance"] = json!(self.render_distance);
        }
        let player = &self.player;
        value["dimension"] = json!(self.dimension);
        value["player"] = json!({"entity_id":player.entity_id,"entity_uuid":player.uuid,"entity_type":"minecraft:player",
            "x":player.position[0],"y":player.position[1],"z":player.position[2],"yaw":player.yaw,"pitch":player.pitch,
            "on_ground":player.grounded,"horizontal_collision":player.horizontal_collision,
            "velocity":vector(player.velocity),"health":player.health,"max_health":player.attributes.get("minecraft:max_health").map(|attribute| attribute.value),
            "food":player.food,"saturation":player.saturation,"experience_level":player.experience_level,
            "experience_progress":player.experience_progress,"total_experience":player.experience_total,
            "selected_hotbar_slot":self.inventory.selected_slot,"pose":player.pose,
            "hurt_tilt_deg":player.hurt_tilt_deg(self.client_tick,0.,self.damage_tilt_strength),
            "hurt_direction":player.hurt_direction,"hurt_tick":player.hurt_tick.map(|tick|tick.to_string()),
            "server_position":player.server_position,"origin":"locally_predicted_reconciled_by_server",
            // The local prediction the renderer and the physics use, named separately from
            // `server_position` so a gate can tell "the client never adopted the authoritative
            // position" from "the server keeps snapping it back", and `pose_known` so a held
            // loading gate is visible without inferring it from `world_ready`.
            "local_position":player.position,"pose_known":player.pose_known,
            // The two samples `Player::predict` gates on: when either is absent the
            // prediction waits for terrain and the player never steps or grounds.
            // A spectator or flying player never grounds and ignores walking input, so a
            // "player is not standing" gate must show the mode before it blames terrain.
            "game_mode":player.game_mode,
            "abilities_flying":player.abilities.flying,"terrain_waits":player.terrain_waits,"predict_ticks":player.predict_ticks,
            // A server that refuses the local move and teleports the player back every tick resets
            // `grounded` and `velocity` on each acknowledgement, which looks exactly like a client
            // that never moves; the reconciliation counters tell the two apart.
            "corrections":player.corrections,"last_correction_distance":player.last_correction_distance,
            // The branch `predict` takes decides whether gravity, buoyancy or nothing at all
            // reaches `wanted`; a still, ungrounded player needs this before anyone reads the
            // collision code.
            "gliding":player.gliding,"swimming":player.swimming,"last_branch":player.last_branch,"last_stage":player.last_stage,
            "feet_block_loaded":self.world.block(player.position.map(|v|v.floor() as i32)).is_some(),
            "below_block_loaded":self.world.block([player.position[0].floor() as i32,
                (player.position[1]-0.5000001).floor() as i32,
                player.position[2].floor() as i32]).is_some()});
        // Tick-path state: a physics step that never runs (an early return before `player.tick`)
        // leaves `tick_detail_ms[5]` at zero while the client keeps ticking.
        value["tick_path"] = json!({
            "world_tick": self.world_tick,
            "server_frozen": self.server_frozen,
            "step_ticks": self.step_ticks,
            "detail_ms": self.tick_detail_ms,
        });
        // Raw server metadata, not the locally predicted pose. The local player
        // normally has no AddEntity row; SetEntityData is retained separately.
        value["player"]["received_metadata"] = json!(
            self.entities
                .get(player.entity_id)
                .map(|entity| &entity.metadata)
                .unwrap_or(&self.entities.own_metadata)
        );
        value["player"]["motion"] = player.visual_motion_observation();
        // Vanilla Entity.getAirSupply is only ever *received* for the local player; a server
        // that never sends DATA_AIR_SUPPLY_ID leaves it null. `eye_medium` is derived from the
        // received world so submersion is always observable, not only the server's air count.
        value["player"]["air_supply"] = json!(self.local_air_supply());
        value["player"]["max_air_supply"] = json!(300);
        value["player"]["eye_medium"] = match self
            .content
            .as_ref()
            .map(|content| player.eye_medium(&self.world, content))
        {
            Some(Ok(crate::player::EyeMedium::Fluid(FluidKind::Water))) => json!("water"),
            Some(Ok(crate::player::EyeMedium::Fluid(FluidKind::Lava))) => json!("lava"),
            Some(Ok(crate::player::EyeMedium::Air)) => json!("air"),
            _ => Value::Null,
        };
        value["player"]["camera_roll_deg"] = json!(self.scene.roll_deg);
        value["player"]["camera_position"] = json!(self.scene.camera_position);
        value["player"]["block_motions"] = json!(self.block_motion.len());
        value["player"]["entity_motion"] = self.entities.motion_observation();
        value["selected_item"] = self.item_value(
            self.inventory
                .received_player_slot(36 + u16::from(self.inventory.selected_slot))
                .ok()
                .flatten(),
        );
        for (key, slot) in [
            ("selected_map", 36 + u16::from(self.inventory.selected_slot)),
            ("offhand_map", 45),
        ] {
            let map = self
                .inventory
                .received_player_slot(slot)
                .ok()
                .flatten()
                .and_then(|stack| stack.component("minecraft:map_id"))
                .and_then(Value::as_i64)
                .and_then(|id| i32::try_from(id).ok())
                .and_then(|id| self.ui.as_ref()?.maps().get(&id));
            value[key] = map.map_or(Value::Null, |map| {
                json!({
                    "id": map.id, "revision": map.revision, "visible_pixels": map.visible_pixels(),
                    "visible_pixel_runs": map.visible_pixel_runs(), "origin": "received_map_packets"
                })
            });
        }
        let mut inventory = Vec::new();
        for slot in 0..43u16 {
            let wire = match slot {
                0..=8 => 36 + slot,
                9..=35 => slot,
                36..=39 => 44 - slot,
                40 => 45,
                _ => slot + 5,
            };
            let stack = self.inventory.received_player_slot(wire).ok().flatten();
            if stack.is_some_and(Stack::empty) {
                continue;
            }
            let mut item = self.item_value(stack);
            item["slot"] = json!(slot);
            item["selected"] = json!(slot == u16::from(self.inventory.selected_slot));
            inventory.push(item);
        }
        value["inventory"] = json!(inventory);
        let menu = self.inventory.received_menu();
        let slots = menu
            .slots
            .iter()
            .enumerate()
            .filter(|(_, stack)| !stack.as_ref().is_some_and(Stack::empty))
            .map(|(slot, stack)| {
                let mut item = self.item_value(stack.as_ref());
                item["slot"] = json!(slot);
                item
            })
            .collect::<Vec<_>>();
        value["container"] = json!({"container_id":menu.id,"container_state_id":menu.state_id,"menu_class":menu_class(menu.kind),"slot_count":menu.slots.len(),"slots":slots,"carried":self.item_value(self.inventory.received_cursor())});
        if let Some(trades) = &menu.trades {
            value["container"]["trades"] = self.trades_value(trades);
        }
        value["target"] = match self
            .content
            .as_ref()
            .map(|content| player.raycast(&self.world, content, &self.entities, self.world_tick))
        {
            Some(Ok(Some(Hit::Block(hit)))) => {
                json!({"type":"block","location":vector(hit.point),"x":hit.position[0],"y":hit.position[1],"z":hit.position[2],"face":(["down","up","north","south","west","east"][hit.face as usize]),"block_id":self.content.as_ref().and_then(|content| content.name(hit.state))})
            }
            Some(Ok(Some(Hit::Entity { handle, point, .. }))) => {
                match self.entities.resolve(handle) {
                    Ok(entity) => {
                        json!({"type":"entity","location":vector(point),"entity_id":handle.network_id,"entity_uuid":entity.uuid,"entity_type":entity.type_name})
                    }
                    Err(error) => json!({"type":"unknown","error":error}),
                }
            }
            Some(Err(error)) => json!({"type":"unknown","error":error}),
            _ => json!({"type":"none"}),
        };
        value["time"] = json!({"game_time":self.environment.game_time(),"clock_time":self.environment.default_clock_time(),"day":self.environment.default_clock_time()/24000});
        if let Some(content) = &self.content {
            match content.registry_tag("minecraft:fluid", "minecraft:water") {
                Ok(tag) => {
                    value["water_tag_entries"] = json!(tag.len());
                    value["water_tag_fluids"] = json!(
                        tag.iter()
                            .map(|holder| content.registry_name("minecraft:fluid", *holder))
                            .collect::<Result<Vec<_>>>()
                            .ok()
                    );
                }
                Err(error) => {
                    value["water_tag_entries"] = Value::Null;
                    value["water_tag_fluids"] = json!({"error":error});
                }
            }
        }
        value
    }
    /// Server-sent air supply of the local player (ticks; 300 is full).
    pub(crate) fn local_air_supply(&self) -> Option<i32> {
        self.entities
            .get(self.player.entity_id)
            .and_then(|entity| {
                let models = self.entities.models_ref()?;
                let index = models.accessor(&entity.type_name, "DATA_AIR_SUPPLY_ID")?;
                entity.metadata.get(&index)?.int()
            })
            .or_else(|| self.entities.own_metadata_int("DATA_AIR_SUPPLY_ID"))
    }
    /// Received MerchantOffers: `buy_a.count` is the effective price (demand and special
    /// price applied, as the vanilla trade button shows); `base_count` is the listed cost.
    pub(crate) fn trades_value(&self, trades: &crate::inventory::Trades) -> Value {
        let cost = |cost: &crate::inventory::ItemCost, count: Option<i32>| {
            let mut value = self.item_value(Some(&cost.stack));
            value["base_count"] = json!(cost.stack.count);
            if let Some(count) = count {
                value["count"] = json!(count);
            }
            value
        };
        let offers = trades
            .offers
            .iter()
            .enumerate()
            .map(|(index, offer)| {
                json!({"index":index,
                    "buy_a":cost(&offer.buy_a, offer.cost_a().ok()),
                    "buy_b":offer.buy_b.as_ref().map(|buy| cost(buy, None)),
                    "sell":self.item_value(Some(&offer.sell)),
                    "out_of_stock":offer.out_of_stock,"uses":offer.uses,"max_uses":offer.max_uses,
                    "available":!offer.out_of_stock && offer.uses < offer.max_uses,
                    "xp":offer.xp,"special_price":offer.special_price,
                    "price_multiplier":offer.price_multiplier,"demand":offer.demand})
            })
            .collect::<Vec<_>>();
        json!({"offers":offers,"villager_level":trades.level,"villager_xp":trades.xp,
            "show_progress":trades.show_progress,"can_restock":trades.can_restock,"selected":trades.selected})
    }
    fn item_value(&self, stack: Option<&Stack>) -> Value {
        let Some(stack) = stack else {
            return json!({"state":"unknown","item_id":null,"count":null,"origin":"server_observed"});
        };
        if stack.empty() {
            return json!({"item_id":"minecraft:air","count":0,"enchantments":[],"origin":"server_observed"});
        }
        let content = self.content.as_ref();
        let name = content
            .and_then(|content| crate::ui::text::item_name_component(content, stack).ok())
            .and_then(|component| {
                self.ui
                    .as_ref()
                    .and_then(|ui| ui.text_renderer().language.plain(&component).ok())
            });
        let enchantments = stack
            .component("minecraft:enchantments")
            .and_then(Value::as_object)
            .map(|entries| {
                entries
                    .iter()
                    .map(|(id, level)| json!({"id":id,"level":level}))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let foil = stack
            .component("minecraft:enchantment_glint_override")
            .and_then(Value::as_bool)
            .unwrap_or(!enchantments.is_empty());
        json!({"item_id":content.and_then(|content| content.item_names.get(&stack.id)),"count":stack.count,"name":name,
            "damage":stack.component("minecraft:damage").and_then(Value::as_i64).unwrap_or(0),"max_damage":stack.component("minecraft:max_damage").and_then(Value::as_i64).unwrap_or(0),"foil":foil,"enchantments":enchantments,"origin":"server_observed"})
    }
    /// PLAYER_ACTION ordinals this session handed to the network writer at flush, by wire ordinal,
    /// plus the two drop kinds vanilla distinguishes (4 the whole stack, 5 one item;
    /// `write_action` sends `action + 1`). Monotonic for the session: a scene diffs it around one
    /// physical press (CLIENT-HELD-DROP-KEY-DOUBLE-DROP).
    pub(crate) fn sent_actions_value(&self) -> Value {
        let by_ordinal: std::collections::BTreeMap<String, u64> = self
            .sent_player_actions
            .iter()
            .map(|(ordinal, count)| (ordinal.to_string(), *count))
            .collect();
        let count = |ordinal: u8| self.sent_player_actions.get(&ordinal).copied().unwrap_or(0);
        json!({"player_action":by_ordinal,"drop_stack":count(4),"drop_item":count(5)})
    }
    pub fn observation(&self) -> Observation {
        let entities =
            self.entities
                .observation(None, 512, self.world_tick, self.presentation_partial);
        let blocks = self.nearby_blocks();
        let truncated = blocks.len() > 128 || entities["truncated"].as_bool().unwrap_or(false);
        let data = json!({"phase":self.phase,"error":self.error,"server_status":self.status,
            "minecraft":self.minecraft_observation(),"player":{"position":self.player.position,"server_position":self.player.server_position,"yaw":self.player.yaw,"pitch":self.player.pitch,"on_ground":self.player.grounded,"velocity":self.player.velocity,"pose_known":self.player.pose_known,"entity_id":self.player.entity_id,"game_mode":self.player.game_mode,"health":self.player.health,"food":self.player.food,"origin":"locally_predicted_reconciled_by_server"},
            "inventory":self.inventory.observation(),"entities":entities,"loaded_blocks":blocks.into_iter().take(128).collect::<Vec<_>>(),"loaded_chunks":self.world.chunk_count(),
            "camera":{"hurt_tilt_deg":self.player.hurt_tilt_deg(self.client_tick,0.,self.damage_tilt_strength),
                "hurt_direction":self.player.hurt_direction,"damage_tilt_strength":self.damage_tilt_strength,
                "roll_deg":self.scene.roll_deg,"position":self.scene.camera_position,
                "motion":self.player.visual_motion_observation(),"block_motions":self.block_motion.len()},
            "inputs":{"held":self.keys},"screen":self.screen(),"breaking":self.player.breaking_observation(),"using":self.player.using_observation(self.client_tick),"events":self.events,
            "presentation_available":self.presentation,"packets":{"counts":self.packet_counts,"unsupported_presentation":self.ignored_presentation},"audio":self.audio.as_ref().map(Audio::observation),"terrain":self.terrain.as_ref().map(Terrain::metrics),"movement_blocked":self.player.movement_blocked,
            "far_terrain":self.far.metrics(),
            "corrections":self.player.corrections,"last_correction_distance":self.player.last_correction_distance,"state_version":self.state_version});
        self.observation_envelope(data, truncated)
    }

    /// Shared transport state is execution context, not an unsolicited full
    /// world query. Canonical observations run on demand on the session owner.
    pub(crate) fn execution_observation(&self) -> Observation {
        self.observation_envelope(
            json!({
                "snapshot_kind": "execution_context",
                "phase": self.phase,
                "error": self.error,
                "presentation_available": self.presentation,
                "state_version": self.state_version,
            }),
            false,
        )
    }

    fn observation_envelope(&self, data: Value, truncated: bool) -> Observation {
        Observation {
            instance_id: self.instance_id.clone(),
            connection_epoch: self.connection_epoch.to_string(),
            dimension_epoch: self.dimension_epoch.to_string(),
            state_revision: self.revision.to_string(),
            last_applied_packet_sequence: self.packet_sequence.to_string(),
            client_tick: self.client_tick.to_string(),
            server_tick: None,
            resource_epoch: self.resource_epoch.to_string(),
            captured_frame_id: None,
            origin: "server_observed_and_explicit_local_prediction".into(),
            truncated,
            next_cursor: None,
            data,
        }
    }
    fn nearby_blocks(&self) -> Vec<Value> {
        let mut result = Vec::new();
        let Some(content) = &self.content else {
            return result;
        };
        let base = self
            .player
            .position
            .map(|coordinate| coordinate.floor() as i32);
        for y in base[1] - 3..=base[1] + 3 {
            for z in base[2] - 4..=base[2] + 4 {
                for x in base[0] - 4..=base[0] + 4 {
                    let position = [x, y, z];
                    if let Some(state) = self.received_block(position)
                        && content.block_is_air(state).ok() == Some(false)
                    {
                        result.push(json!({"position":position,"state_id":state,"block":content.name(state),"origin":"server_observed"}));
                        if result.len() == 129 {
                            return result;
                        }
                    }
                }
            }
        }
        result
    }
    pub(crate) fn spawn_meshes_ready(&self) -> bool {
        self.phase == "play"
            && self.play_world_presentation_ready()
            && self
                .terrain
                .as_ref()
                .is_some_and(|terrain| terrain.spawn_meshes_ready(self.player.eye_position()))
    }
    pub(crate) fn note_renderer_scene_confirmation(
        &mut self,
        connection: u64,
        dimension: u64,
        revision: u64,
    ) {
        if (connection, dimension) == self.context_epochs()
            && self
                .renderer_scene_confirmation
                .is_none_or(|(c, d, _)| (c, d) != (connection, dimension))
        {
            self.renderer_scene_confirmation = Some((connection, dimension, revision));
            self.changed_state();
        }
    }
    pub(crate) fn spawn_meshes_presented(&self) -> bool {
        !self.presentation
            || self.player.death_message.is_some()
            || self.player.health.is_some_and(|health| health <= 0.)
            || self
                .renderer_scene_confirmation
                .is_some_and(|(connection, dimension, _)| {
                    (connection, dimension) == self.context_epochs()
                })
    }
    pub(crate) fn play_world_presentation_ready(&self) -> bool {
        // Vanilla enters play once the level exists and the player is placed; a refused or
        // not-yet-received chunk — including the camera's own — is a hole in the world, not a
        // reason to hold the loading screen forever (NATIVE-INPLAY-BLOCKED-BY-MISSING-CHUNK,
        // SP-PREPARING-TERRAIN-STUCK-SLOW-MACHINE). Requiring the camera block and its light, or
        // the biome-neighbour chunks, kept the client out of play beside a refused chunk, and
        // even "one received chunk" kept it out when a restart refused every chunk around the
        // player. Absent columns stay unknown to the lightmap and the environment blend, and a
        // terrain section that never arrives leaves its meshes absent rather than blocking
        // (`terrain::spawn_meshes_ready` tolerates missing sections).
        self.player.pose_known && self.dimension.is_some()
    }
    fn sync_ui_state(&mut self, world_ready: bool) -> Result<()> {
        let player_dead = self.player.death_message.is_some()
            || self.player.health.is_some_and(|health| health <= 0.);
        let loading = match self.phase.as_str() {
            "loading_resources" => Some("Loading resources"),
            "status" | "login" | "configuration" => Some("Connecting"),
            "play" if !player_dead && (!world_ready || !self.spawn_meshes_presented()) => {
                Some("Preparing terrain and light")
            }
            _ => None,
        }
        .map(str::to_owned);
        let local_air = self.local_air_supply();
        let scoping = self.first_person_scoping();
        if let Some(ui) = &mut self.ui {
            // armor: LivingEntity.getArmorValue floors minecraft:armor.
            let armor = self
                .player
                .attributes
                .get("minecraft:armor")
                .map(|attribute| attribute.value.floor() as i32);
            // air: Entity DATA_AIR_SUPPLY_ID on the local player's own entity
            // row; max is the vanilla Entity.getMaxAirSupply constant (300).
            // Neither vanilla SetHealth nor UpdateAttributes carries air, so
            // without an observed local-player metadata row both stay None and
            // the bubbles row stays hidden.
            let (air, max_air) = (local_air, local_air.map(|_| 300));
            let absorption = self
                .entities
                .get(self.player.entity_id)
                .and_then(|entity| {
                    let models = self.entities.models_ref()?;
                    let index = models.accessor(&entity.type_name, "DATA_PLAYER_ABSORPTION_ID")?;
                    entity.metadata.get(&index).and_then(|value| match value {
                        crate::entities::Metadata::Float(amount) => Some(*amount),
                        _ => None,
                    })
                })
                .unwrap_or(0.);
            let hunger = self.player.effects.contains_key("minecraft:hunger");
            let player_list_visible = self.phase == "play"
                && ui.screen() == crate::ui::Screen::Game
                && self.keys.contains("player_list");
            let players = if player_list_visible {
                let board = &ui.network_hud.scoreboard;
                let mut profiles: Vec<_> = self
                    .entities
                    .player_profiles()
                    .filter(|p| p.listed)
                    .collect();
                // 26.3 PlayerTabOverlay static comparator, javap -c -p: negated
                // order, spectator last, team name, then compareToIgnoreCase.
                profiles.sort_by(|a, b| {
                    a.list_order
                        .wrapping_neg()
                        .cmp(&b.list_order.wrapping_neg())
                        .then_with(|| (a.game_mode == 3).cmp(&(b.game_mode == 3)))
                        .then_with(|| {
                            board
                                .membership
                                .get(&a.name)
                                .map_or("", String::as_str)
                                .encode_utf16()
                                .cmp(
                                    board
                                        .membership
                                        .get(&b.name)
                                        .map_or("", String::as_str)
                                        .encode_utf16(),
                                )
                        })
                        .then_with(|| crate::ui::UiState::compare_player_names(&a.name, &b.name))
                });
                profiles
                    .into_iter()
                    .take(80)
                    .map(|p| crate::ui::PlayerListEntry {
                        id: p.uuid.clone(),
                        name: p.display_name.clone().unwrap_or_else(|| {
                            board.formatted_name(&p.name, None).as_ref().clone()
                        }),
                        latency: p.latency,
                        game_mode: p.game_mode,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            ui.set_presentation(UiPresentation {
                hud: HudState {
                    health: self.player.health,
                    max_health: self
                        .player
                        .attributes
                        .get("minecraft:max_health")
                        .map(|attribute| attribute.value as f32),
                    food: self.player.food,
                    armor,
                    air,
                    max_air,
                    absorption,
                    hunger,
                    experience: Some(self.player.experience_progress),
                    level: Some(self.player.experience_level),
                    player_tick: Some(self.client_tick as i32),
                    attack: Some(self.player.attack_strength(0.)),
                    vignette: if world_ready {
                        self.environment.vignette()
                    } else {
                        0.
                    },
                    players,
                    player_list_visible,
                    scoping,
                    ..Default::default()
                },
                loading,
                death: self.player.death_message.clone(),
                can_respawn: self.player.health.is_some_and(|health| health <= 0.),
                editor: None,
                can_edit_operator_blocks: self
                    .player
                    .permission_level
                    .is_some_and(|level| level >= 2),
            })?;
            if self.presentation
                && self.inventory.screen_open
                && self.inventory.menu().kind == MenuKind::Inventory
            {
                let textures = self
                    .player
                    .uuid
                    .as_deref()
                    .and_then(|uuid| self.entities.player_profile(uuid))
                    .and_then(|profile| profile.textures);
                ui.set_player_preview(
                    self.content.as_ref().ok_or("content unavailable")?,
                    self.player.uuid.as_deref(),
                    textures,
                )?;
            }
            if ui.screen() != crate::ui::Screen::Loader {
                self.loader.clear_view(None)?;
            }
        }
        if self
            .ui
            .as_mut()
            .is_some_and(|ui| std::mem::take(&mut ui.release_pending))
        {
            self.keys.clear();
            self.player.release_all(&mut self.commands)?;
        }
        Ok(())
    }
    pub(super) fn refresh_scene(&mut self) -> Result<bool> {
        self.refresh_scene_mode(false)
    }

    fn far_column_ready(&self, column: [i32; 2]) -> bool {
        self.world.chunk(column).is_some_and(|chunk| {
            chunk.sections.iter().enumerate().all(|(index, section)| {
                section.non_empty_block_count == 0
                    || self.scene.chunks.contains_key(&[
                        column[0],
                        self.world.min_y.div_euclid(16) + index as i32,
                        column[1],
                    ])
            })
        })
    }

    /// Choose far-terrain tiles around the camera, send the server requests
    /// they need and publish changed tiles. True when the draw list changed.
    fn refresh_far(&mut self) -> bool {
        // Coverage only moves where a column arrived or left or one of its
        // sections gained or lost a draw; re-evaluate just those columns.
        // Rescanning every loaded column on each refresh cost milliseconds
        // per call at a 32-chunk view.
        let changes = self
            .terrain
            .as_mut()
            .and_then(Terrain::take_coverage_changes);
        let mut coverage_changed = false;
        match changes {
            Some(columns) => {
                for column in columns {
                    let ready = self.far_column_ready(column);
                    let covered = &mut self.scene.far.covered_columns;
                    match covered.binary_search(&column) {
                        Ok(index) if !ready => {
                            covered.remove(index);
                            coverage_changed = true;
                        }
                        Err(index) if ready => {
                            covered.insert(index, column);
                            coverage_changed = true;
                        }
                        _ => {}
                    }
                }
            }
            None => {
                // World columns are stored in key order, so the rebuilt list
                // stays sorted for the binary searches above and below.
                let mut covered = std::mem::take(&mut self.scene.far.covered_columns);
                let previous = covered.clone();
                covered.clear();
                covered.extend(
                    self.world
                        .chunks()
                        .map(|(&column, _)| column)
                        .filter(|&column| self.far_column_ready(column)),
                );
                coverage_changed = covered != previous;
                self.scene.far.covered_columns = covered;
            }
        }
        let covered = &self.scene.far.covered_columns;
        let requests = self.far.update(
            self.scene.camera_position,
            self.world
                .chunk_lifecycle_revision()
                .wrapping_add(self.scene.revision),
            &|column| covered.binary_search(&column).is_ok(),
        );
        for payload in requests {
            if let Err(error) = self.send_custom("krasnokamen:lod/request", &payload) {
                self.event(json!({"type":"far_terrain_request_failed","error":error}));
                break;
            }
        }
        if let Some(content) = self.content.as_ref()
            && let Err(error) = self.far.poll_generated(content)
        {
            self.event(json!({"type":"far_terrain_generation_failed","error":error}));
        }
        self.far.scene(&mut self.scene.far) || coverage_changed
    }

    pub(super) fn refresh_scene_mode(&mut self, animation_only: bool) -> Result<bool> {
        self.camera();
        // Filming mode keeps the HUD hidden in play (as F1 would), with no keyboard input.
        if self.hidden_hud_keeps_hand
            && self.phase == "play"
            && let Some(ui) = &mut self.ui
            && ui.setting("hide_hud").and_then(Value::as_bool) != Some(true)
        {
            ui.apply_setting("hide_hud", json!(true))?;
        }
        let world_ready = self.play_world_presentation_ready();
        if !animation_only {
            self.sync_ui_state(world_ready)?;
        }
        if !self.presentation {
            return Ok(false);
        }
        // Title screen is pre-play (no dimension/terrain): still render the
        // UI overlay so windowed Title captures show the real screen, not
        // the stale 3D scene behind it.
        if self.dimension.is_none() {
            if self.scene_state_revision == self.revision {
                return Ok(false);
            }
            self.scene.overlay.vertices.clear();
            for indices in &mut self.scene.overlay.indices {
                indices.clear();
            }
            for indices in &mut self.scene.overlay.overlay_blends {
                indices.clear();
            }
            if let Some(ui) = &mut self.ui {
                let content = self.content.as_ref().ok_or("content unavailable")?;
                ui.render(content, &self.inventory, &mut self.scene.overlay)?;
            }
            self.scene_state_revision = self.revision;
            self.scene.revision += 1;
            return Ok(true);
        }
        // Early v2 login may deliver player state before the spawn chunk and
        // its light. Do not submit known-lit meshes until the causal lightmap
        // can be built; that is a loading state, not a fatal renderer error.
        let terrain_start = self
            .profile_scene_ms
            .as_ref()
            .map(|_| std::time::Instant::now());
        let mesh_changed = if !animation_only && (world_ready || self.scene.lightmap.is_some()) {
            self.terrain.as_mut().ok_or("terrain unavailable")?.update(
                &self.world,
                self.scene.camera_position,
                self.render_distance,
                &mut self.scene.chunks,
            )?
        } else {
            false
        };
        if let (Some(start), Some(times)) = (terrain_start, &mut self.profile_scene_ms) {
            times[0] += start.elapsed().as_secs_f64() * 1000.;
        }
        let far_changed = !animation_only && world_ready && self.refresh_far();
        let state_changed = self.scene_state_revision != self.revision;
        if !animation_only
            && !state_changed
            && !mesh_changed
            && !far_changed
            && (self.scene.lightmap.is_some() || !world_ready)
        {
            return Ok(false);
        }
        if !animation_only && !state_changed && self.scene.lightmap.is_some() {
            self.scene.revision += 1;
            return Ok(true);
        }
        let item_context = if world_ready {
            let (sun_angle, moon_phase) = self
                .environment
                .item_time_attributes(&self.world, self.player.position)?;
            let dimension = self
                .dimension
                .as_ref()
                .ok_or("item dimension unavailable")?
                .clone();
            crate::ui::items::ItemContext {
                dimension: dimension.clone(),
                world: Some(crate::ui::item_dynamic::ItemWorldContext {
                    dimension,
                    position: self.player.position,
                    yaw: self.player.yaw,
                    game_tick: self.environment.game_time(),
                    sun_angle,
                    moon_phase,
                    spawn: self.item_spawn.clone(),
                    death: self.item_death.clone(),
                    needles: Arc::clone(&self.item_needles),
                }),
                ..Default::default()
            }
        } else {
            crate::ui::items::ItemContext::default()
        };
        if self.entities.profiles_revision != self.profiles_synced {
            let profiles = Arc::new(self.entities.profiles.clone());
            self.entities
                .items
                .set_entity_profiles(Arc::clone(&profiles));
            self.player.set_visual_profiles(Arc::clone(&profiles));
            if let Some(ui) = &mut self.ui {
                ui.set_entity_profiles(Arc::clone(&profiles));
            }
            self.profiles_synced = self.entities.profiles_revision;
        }
        if let Some(ui) = &mut self.ui {
            ui.set_item_context(item_context.clone());
        }
        self.scene.origin = [
            (self.player.position[0] / 256.).floor() * 256.,
            0.,
            (self.player.position[2] / 256.).floor() * 256.,
        ];
        // A frame-driven session rebuilds the animated geometry in `prepare_frame` before
        // every draw (same predicate there); a state refresh leaves it to that frame rather
        // than extracting every entity twice.
        let dynamic = animation_only
            || !(self.frame_driven && self.phase == "play" && self.player.pose_known);
        if dynamic {
            self.scene.dynamic.vertices.clear();
            for indices in &mut self.scene.dynamic.indices {
                indices.clear();
            }
            self.scene.first_person.vertices.clear();
            for indices in &mut self.scene.first_person.indices {
                indices.clear();
            }
            self.scene.entity_presentation = Default::default();
        }
        if !animation_only {
            self.scene.overlay.vertices.clear();
            for indices in &mut self.scene.overlay.indices {
                indices.clear();
            }
            for indices in &mut self.scene.overlay.overlay_blends {
                indices.clear();
            }
        }
        if world_ready {
            self.entities.sync_local_avatar(
                &self.player,
                &self.inventory,
                &self.world,
                self.content.as_ref().ok_or("content unavailable")?,
                (self.client_tick, self.environment.game_time()),
            )?;
            self.entities.set_local_visible(self.camera_mode != 0);
            if !animation_only {
                let medium = match self.player.eye_medium(
                    &self.world,
                    self.content.as_ref().ok_or("content unavailable")?,
                )? {
                    crate::player::EyeMedium::Fluid(FluidKind::Water) => CameraMedium::Water,
                    crate::player::EyeMedium::Fluid(FluidKind::Lava) => CameraMedium::Lava,
                    crate::player::EyeMedium::Air | crate::player::EyeMedium::Unloaded => {
                        CameraMedium::Atmospheric
                    }
                };
                let facts = PlayerEnvironmentFacts {
                    medium,
                    spectator: self.player.game_mode == 3,
                    fire_resistance: self
                        .player
                        .effect_duration("minecraft:fire_resistance", self.client_tick)
                        .is_some(),
                    night_vision_duration: self
                        .player
                        .effect_duration("minecraft:night_vision", self.client_tick),
                    blindness_duration: self
                        .player
                        .effect_duration("minecraft:blindness", self.client_tick),
                    darkness_present: self
                        .player
                        .effect_duration("minecraft:darkness", self.client_tick)
                        .is_some(),
                    water_vision: self.player.water_vision,
                    conduit_power: self
                        .player
                        .effect_duration("minecraft:conduit_power", self.client_tick)
                        .is_some(),
                    entity_tick: self.world_tick,
                    flat_world: self.flat_world,
                    gamma: self.gamma,
                    ..Default::default()
                };
                self.scene.environment = self.environment.evaluate(
                    &self.world,
                    self.content.as_ref().ok_or("content unavailable")?,
                    self.scene.camera_position,
                    self.player.yaw,
                    self.player.pitch,
                    self.effective_render_distance(),
                    &facts,
                )?;
                self.scene.lightmap = self.environment.lightmap_texture();
                self.scene.shader_game_time =
                    Some((self.environment.game_time().rem_euclid(24000) as f32) / 24000.);
            }
        }
        if world_ready && dynamic {
            super::weather::append(
                &self.world,
                self.content.as_ref().ok_or("content unavailable")?,
                self.scene.camera_position,
                self.scene.origin,
                self.scene.environment.rain,
                self.world_tick as f64 + f64::from(self.presentation_partial),
                &mut self.scene.dynamic,
            )?;
            self.clouds.append(
                self.content.as_ref().ok_or("content unavailable")?,
                &super::clouds::View {
                    epoch: self.resource_epoch,
                    camera: self.scene.camera_position,
                    origin: self.scene.origin,
                    ticks: self.world_tick as f64 + f64::from(self.presentation_partial),
                },
                &self.scene.environment,
                &mut self.scene.dynamic,
            )?;
            let entity_start = self
                .profile_scene_ms
                .as_ref()
                .map(|_| std::time::Instant::now());
            {
                let content = self.content.as_ref().ok_or("content unavailable")?;
                let world = &self.world;
                let sample_light = |point: [f64; 3]| {
                    let [sky, block] =
                        world.light_levels(point.map(|coordinate| coordinate.floor() as i32));
                    Ok(sky
                        .zip(block)
                        .map(|(sky, block)| [f32::from(sky), f32::from(block)]))
                };
                let item_time_at = |point| self.environment.item_time_attributes(world, point);
                let terrain = self
                    .terrain
                    .as_ref()
                    .ok_or("entity tint terrain unavailable")?;
                let tint_source = |tint, position| terrain.sample_tint(world, tint, position);
                // The entity pass appends into the same `scene.dynamic` as the clouds, so its own
                // index counts are the delta per material from here to the end of the shadows.
                let entity_material_bases: [usize; crate::api::EntityMaterial::COUNT] =
                    std::array::from_fn(|material| self.scene.dynamic.indices[material].len());
                self.scene.entity_presentation = self.entities.append_geometry(
                    crate::entities::EntityRenderFrame {
                        content,
                        origin: self.scene.origin,
                        camera: self.scene.camera_position,
                        camera_rotation: [self.scene.yaw, self.scene.pitch],
                        radius: self.render_distance as f32 * 16.,
                        tick: self.world_tick,
                        partial: self.presentation_partial,
                        game_time: self.environment.game_time(),
                        clock_environment: Some((&item_context, &item_time_at)),
                        maps: self
                            .ui
                            .as_ref()
                            .ok_or("entity map UI state unavailable")?
                            .map_render_view(),
                        tint_source: &tint_source,
                        light: &sample_light,
                        bed_direction: &|position| {
                            let state = world.block(position)?;
                            if !content.name(state)?.ends_with("_bed") {
                                return None;
                            }
                            match content.state_properties(state)?.get("facing")?.as_str() {
                                "north" => Some([0, -1]),
                                "south" => Some([0, 1]),
                                "west" => Some([-1, 0]),
                                "east" => Some([1, 0]),
                                _ => None,
                            }
                        },
                    },
                    &mut self.scene.dynamic,
                )?;
                self.entities.append_shadow_geometry(
                    content,
                    world,
                    self.scene.origin,
                    self.scene.camera_position,
                    self.world_tick,
                    self.presentation_partial,
                    &mut self.scene.dynamic,
                )?;
                let entity_indices = self
                    .scene
                    .dynamic
                    .indices
                    .iter()
                    .map(Vec::len)
                    .sum::<usize>();
                self.scene.entity_presentation.entity_indices = entity_indices;
                // Nothing is built here: store where the pass began and ended (two fixed-size
                // arrays) and let capture derive both the per-material counts and the per-layer
                // bounds, so a rendered frame allocates nothing for the summary. The end is taken
                // after the shadow pass: block entities, the outline and nameplates append to the
                // same `scene.dynamic` from here on and must not enter the entity summary.
                let entity_material_ends: [usize; crate::api::EntityMaterial::COUNT] =
                    std::array::from_fn(|material| self.scene.dynamic.indices[material].len());
                self.scene.entity_presentation.entity_material_bases = Some(entity_material_bases);
                self.scene.entity_presentation.entity_material_ends = Some(entity_material_ends);
                self.scene
                    .entity_presentation
                    .entity_indices_by_material
                    .clear();
                self.scene.entity_presentation.entity_layer_geometry.clear();
                let blocks = self.entities.append_static_block_geometry(
                    crate::entities::StaticBlockSceneFrame {
                        content,
                        world,
                        origin: self.scene.origin,
                        camera: self.scene.camera_position,
                        camera_rotation: [self.scene.yaw, self.scene.pitch],
                        radius: self.render_distance as f32 * 16.,
                        scoping: self.player.is_scoping(content),
                        // Match the filtering preference sent by client_information.
                        text_filtering: false,
                        operator_overlay_visible: self.player.game_mode == 3
                            || (self.player.game_mode == 1
                                && self.player.permission_level.is_some_and(|level| level >= 2)),
                        game_time: self.environment.game_time(),
                        partial: self.presentation_partial,
                        clock_environment: Some((&item_context, &item_time_at)),
                        sample_light: &sample_light,
                    },
                    &mut self.scene.dynamic,
                )?;
                self.scene.portal_sprites = portal_sprites(content, &self.scene.dynamic)?;
                self.scene.entity_presentation.block_entity_indices = self
                    .scene
                    .dynamic
                    .indices
                    .iter()
                    .map(Vec::len)
                    .sum::<usize>()
                    - entity_indices;
                self.scene.entity_presentation.block_entities += blocks.block_entities;
                self.scene.entity_presentation.vertices += blocks.vertices;
                self.scene.entity_presentation.lighting_pending += blocks.lighting_pending;
                self.scene
                    .entity_presentation
                    .unrendered
                    .extend(blocks.unrendered);
                let hit = self
                    .player
                    .raycast(world, content, &self.entities, self.world_tick)?;
                if let Some(Hit::Block(block)) = &hit {
                    super::block_outline::append(
                        content,
                        block.state,
                        block.position,
                        self.scene.origin,
                        &mut self.scene.dynamic,
                    )?;
                }
                if let Some(ui) = &self.ui {
                    let crosshair = match &hit {
                        Some(Hit::Entity { handle, .. }) => Some(*handle),
                        _ => None,
                    };
                    let nameplates = self.entities.append_nameplate_geometry(
                        content,
                        self.scene.origin,
                        self.scene.camera_position,
                        [self.scene.yaw, self.scene.pitch],
                        self.render_distance as f32 * 16.,
                        self.world_tick,
                        self.presentation_partial,
                        &crate::entities::NameplateView {
                            crosshair,
                            // The Set Camera entity's own name is hidden, as vanilla.
                            camera_entity: Some(
                                self.player.camera_entity.unwrap_or(self.player.entity_id),
                            ),
                            viewer_name: self.username.as_deref(),
                            viewer_spectator: self.player.game_mode == 3,
                            render_names: !ui
                                .setting("hide_hud")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            scoreboard: ui.scoreboard(),
                            background_opacity: ui.text_background_opacity(0.25),
                        },
                        &sample_light,
                        &mut self.scene.dynamic,
                    )?;
                    self.scene.entity_presentation.vertices += nameplates.vertices;
                    self.scene.entity_presentation.lighting_pending += nameplates.lighting_pending;
                    self.scene
                        .entity_presentation
                        .unrendered
                        .extend(nameplates.unrendered);
                }
                // The bodies' gathered entities served shadows and nameplates; a later pass
                // gathers its own.
                self.entities.end_entity_frame();
                if self.camera_mode == 0
                    && !self.first_person_scoping()
                    && !self
                        .ui
                        .as_ref()
                        .and_then(|ui| ui.setting("hide_hud"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    && let Some(light) = sample_light(self.player.eye_position())?
                {
                    let result = self.player.append_first_person(
                        content,
                        &self.inventory,
                        &mut self.entities,
                        &mut self.scene,
                        crate::player::FirstPersonFrame {
                            partial: self.local_partial,
                            light,
                            item_context: &item_context,
                            ui: self.ui.as_ref(),
                        },
                    );
                    if let Err(reason) = result {
                        self.scene
                            .entity_presentation
                            .unrendered
                            .insert("local:first_person".into(), reason);
                    }
                }
            }
            if let (Some(start), Some(times)) = (entity_start, &mut self.profile_scene_ms) {
                times[1] += start.elapsed().as_secs_f64() * 1000.;
            }
            self.append_destruction_overlays()?;
            self.torch_particles.append(
                &self.world,
                self.content.as_ref().ok_or("content unavailable")?,
                self.scene.origin,
                [self.player.yaw, self.player.pitch],
                self.presentation_partial,
                &mut self.scene.dynamic,
            )?;
            self.block_effects.append(
                &self.world,
                self.scene.origin,
                self.player.yaw,
                self.player.pitch,
                self.presentation_partial,
                &mut self.scene.dynamic,
            )?;
            if let Some(terrain) = &self.terrain {
                let now = (self.world_tick as f64 + f64::from(self.presentation_partial)) * 0.05;
                self.block_motion.append(
                    terrain,
                    &self.world,
                    self.scene.origin,
                    now,
                    &mut self.scene.dynamic,
                )?;
            }
        }
        // This frame's crowd instances (none when the entity pass did not run).
        self.entities.take_crowd(&mut self.scene.crowd);
        let ui_start = self
            .profile_scene_ms
            .as_ref()
            .map(|_| std::time::Instant::now());
        if !animation_only && let Some(ui) = &mut self.ui {
            let content = self.content.as_ref().ok_or("content unavailable")?;
            ui.render(content, &self.inventory, &mut self.scene.overlay)?;
        }
        if let (Some(start), Some(times)) = (ui_start, &mut self.profile_scene_ms) {
            times[2] += start.elapsed().as_secs_f64() * 1000.;
        }
        self.scene_state_revision = self.revision;
        self.scene.revision += 1;
        Ok(true)
    }
}
impl Session {
    /// MCP seam for `minecraft_toggle_debug_overlay`: the App owner holds the
    /// flag (lib.rs), but the tool executes on the session. These bridge the
    /// two: read back the session-part lines (XYZ/facing/chunk/biome/
    /// entities/day/phase; fps/draws need the renderer's metrics and appear
    /// on the next observe). The flag itself is set by the App intercept in
    /// drain_requests before dispatch reaches the session.
    pub fn debug_overlay_lines_for_mcp(&self) -> Vec<String> {
        self.debug_lines(&serde_json::Value::Null)
    }
    /// F3 debug overlay lines (vanilla subset, real sources only).
    /// `render` is the `observation.data["render"]` object the renderer owns
    /// via `Renderer::update_metrics` (src/render/metrics.rs); missing keys
    /// are omitted, never fabricated. Capped at 16 lines.
    pub fn debug_lines(&self, render: &Value) -> Vec<String> {
        let mut lines = Vec::new();
        // The renderer owns the windowed submission rate. Until its first
        // complete window, omit FPS rather than showing a bursty reciprocal.
        if let Some(fps) = render
            .get("fps")
            .and_then(Value::as_f64)
            .filter(|fps| fps.is_finite())
        {
            let mut line = format!("{} fps", fps.round() as u64);
            if let Some(wall) = render.get("frame_wall_ms").and_then(Value::as_f64)
                && wall.is_finite()
            {
                line.push_str(&format!(" ({wall:.2} ms)"));
            }
            lines.push(line);
        }
        if let (Some(draws), Some(indices)) = (
            render.get("draw_calls").and_then(Value::as_u64),
            render.get("index_count").and_then(Value::as_u64),
        ) {
            lines.push(format!("draws: {draws} indices: {indices}"));
        }
        // xyz (session.player.position, 3 decimals).
        let [x, y, z] = self.player.position;
        lines.push(format!("XYZ: {x:.3} / {y:.3} / {z:.3}"));
        // Facing: yaw convention from render/frame.rs (forward =
        // [-sin(yaw)cos(pitch), -sin(pitch), cos(yaw)cos(pitch)]): yaw 0 ->
        // +Z (south), yaw 180 -> -Z (north), yaw -90 -> +X (east).
        let yaw = f64::from(self.player.yaw).rem_euclid(360.);
        let compass = ((yaw + 22.5).rem_euclid(360.) / 45.) as usize % 8;
        let name = ["S", "SW", "W", "NW", "N", "NE", "E", "SE"][compass];
        lines.push(format!(
            "Facing: {name} (yaw {:.1} / pitch {:.1})",
            self.player.yaw, self.player.pitch
        ));
        // Chunk + loaded chunk count (World::chunk_count).
        let cx = (x.floor() as i32).div_euclid(16);
        let cz = (z.floor() as i32).div_euclid(16);
        lines.push(format!(
            "Chunk: {cx} {cz} (loaded: {})",
            self.world.chunk_count()
        ));
        // Biome: World::biome -> Content registry name; unknown when no
        // column data or no registry entry.
        let block = [x.floor() as i32, y.floor() as i32, z.floor() as i32];
        let biome = self
            .world
            .biome(block)
            .ok_or(())
            .and_then(|id| {
                self.content.as_ref().ok_or(()).and_then(|c| {
                    c.registry_name("minecraft:worldgen/biome", id as i32)
                        .map_err(|_| ())
                })
            })
            .map(str::to_owned)
            .unwrap_or_else(|_| "unknown".into());
        lines.push(format!("Biome: {biome}"));
        // Entities: scene.entity_presentation (known/eligible/submitted) with
        // store.len() fallback before the first scene build.
        let stats = &self.scene.entity_presentation;
        if stats.known > 0 || stats.eligible > 0 || stats.submitted > 0 {
            lines.push(format!(
                "Entities: {} known / {} eligible / {} submitted",
                stats.known, stats.eligible, stats.submitted
            ));
        } else {
            lines.push(format!("Entities: {} known", self.entities.len()));
        }
        // Game time/day (Environment::game_time).
        let time = self.environment.game_time();
        lines.push(format!("Day {} ({time})", time.div_euclid(24000)));
        lines.push(format!("Phase {} tick {}", self.phase, self.client_tick));
        lines.truncate(16);
        lines
    }
}

#[cfg(test)]
mod debug_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn observing_boat_ground_scan_twice_does_not_change_world() {
        let mut session = crate::session::mining_start_tests::session();
        session.player.boat_ground_scan = Some(crate::player::vehicle::GroundScanObservation::new(
            [1, 2, 3],
            [4, 5, 6],
        ));
        let blocks = session.world.block_revision();
        let lifecycle = session.world.chunk_lifecycle_revision();
        let chunks: Vec<_> = session
            .world
            .chunks()
            .map(|(pos, chunk)| (*pos, chunk.clone()))
            .collect();
        let first = session.minecraft_observation();
        let second = session.minecraft_observation();
        assert_eq!(first["boat_ground_scan"], second["boat_ground_scan"]);
        assert_eq!(first["boat_ground_scan"]["min"], json!([1, 2, 3]));
        assert_eq!(first["boat_ground_scan"]["max_exclusive"], json!([4, 5, 6]));
        assert_eq!(session.world.block_revision(), blocks);
        assert_eq!(session.world.chunk_lifecycle_revision(), lifecycle);
        assert_eq!(session.world.chunk_count(), chunks.len());
        for (pos, before) in chunks {
            let after = session
                .world
                .chunks()
                .find(|(key, _)| **key == pos)
                .unwrap()
                .1;
            assert!(std::sync::Arc::ptr_eq(&before, after));
        }
    }
    #[test]
    fn fps_formats_from_render_metrics_and_missing_keys_omit() {
        let session = Session::new_mode("f3-test".into(), false);
        let full = session.debug_lines(&json!({
            "fps": 60.0,
            "frame_wall_ms": 5.125,
            "draw_calls": 42,
            "index_count": 1000,
        }));
        assert!(full[0].starts_with("60 fps"), "fps line: {full:?}");
        assert!(full[0].contains("5.12 ms"), "frame ms: {full:?}");
        // The windowed average wins over one (bursty) frame interval.
        let averaged = session.debug_lines(&json!({
            "fps": 143.6, "submitted_frame_interval_ms": 3.0, "frame_wall_ms": 2.0,
        }));
        assert!(averaged[0].starts_with("144 fps"), "fps line: {averaged:?}");
        assert!(
            full.iter().any(|l| l == "draws: 42 indices: 1000"),
            "{full:?}"
        );
        assert!(full.iter().any(|l| l.starts_with("XYZ: ")), "{full:?}");
        assert!(
            full.iter().any(|l| l.starts_with("Biome: unknown")),
            "{full:?}"
        );
        let bare = session.debug_lines(&json!({}));
        assert!(
            bare.iter().all(|l| !l.contains("fps")),
            "no fabricated fps: {bare:?}"
        );
        let initial = session.debug_lines(&json!({"submitted_frame_interval_ms": 3.0}));
        assert!(
            initial.iter().all(|line| !line.contains("fps")),
            "{initial:?}"
        );
        assert!(bare.iter().all(|l| !l.starts_with("draws:")), "{bare:?}");
        assert!(bare.iter().any(|l| l.starts_with("XYZ: ")), "{bare:?}");
        assert!(bare.len() <= 16, "{bare:?}");
    }
    #[test]
    fn rc1_tab_roster_packet_visibility_and_release() {
        use crate::api::InputIntent;
        use crate::protocol::{Writer, network::Phase, packet_ids::play::clientbound as cb};

        let mut session = Session::new_mode("tab-test".into(), false);
        let mut content = crate::protocol::content::Content::test_cube();
        content.creative_tabs_report = std::sync::Arc::from(br#"{"tabs":[]}"#.as_slice());
        // Authored empty-provider font exercises real missing-glyph layout without
        // depending on Mojang assets (the same fixture as render_nameplates).
        content.insert_test_font("minecraft:default", &serde_json::json!({"providers":[]}));
        content.insert_test_resource("assets/minecraft/lang/en_us.json", b"{}");
        session.ui = Some(crate::ui::UiState::new(&content).unwrap());
        session.content = Some(content);
        session.phase = "play".into();
        session.player.pose_known = true;
        let mut add = Writer::default();
        add.byte(0x09); // add player, update listed
        add.var(2);
        for (id, name) in [(1u8, "WWWWWWWWWWWWWWWW"), (2, "Alice")] {
            add.0.extend([id; 16]);
            add.string(name);
            add.var(0);
            add.byte(1);
        }
        session
            .apply(Phase::Play, cb::PLAYER_INFO_UPDATE, &add.0)
            .unwrap();
        let mut header = Writer::default();
        for text in ["Roster header\nSecond line", "Roster footer\nSecond line"] {
            header.byte(8); // network NBT string component
            header.0.extend((text.len() as u16).to_be_bytes());
            header.0.extend(text.as_bytes());
        }
        session.apply(Phase::Play, cb::TAB_LIST, &header.0).unwrap();
        session.sync_ui_state(true).unwrap();
        assert!(!session.ui.as_ref().unwrap().hud.player_list_visible);
        assert!(matches!(
            crate::minecraft::start(
                &mut session,
                "minecraft_press_inputs",
                &json!({"keys":["key.keyboard.tab"],"ticks":1,"hold":true})
            )
            .unwrap(),
            crate::minecraft::Outcome::Complete(_)
        ));
        session.sync_ui_state(true).unwrap();
        let ui = session.ui.as_mut().unwrap();
        assert!(ui.hud.player_list_visible);
        assert_eq!(ui.hud.players.len(), 2);
        ui.rebuild_for_test(&session.inventory, session.content.as_ref().unwrap())
            .unwrap();
        let nodes = &ui.nodes;
        let header = nodes.iter().find(|n| n.id == "tab/header").unwrap();
        let footer = nodes.iter().find(|n| n.id == "tab/footer").unwrap();
        assert_eq!(header.label, "Roster header\nSecond line");
        assert_eq!(footer.label, "Roster footer\nSecond line");
        let names: Vec<_> = nodes
            .iter()
            .filter(|n| n.id.starts_with("tab/player/"))
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(names, ["Alice 0ms", "WWWWWWWWWWWWWWWW 0ms"]);
        let long = nodes
            .iter()
            .find(|n| n.label == "WWWWWWWWWWWWWWWW 0ms")
            .unwrap();
        let natural_width = ui
            .text
            .layout(long.component.as_ref().unwrap(), f32::MAX)
            .unwrap()
            .width;
        assert!(long.bounds[2] >= natural_width);
        assert!((long.bounds[0] + long.bounds[2] / 2. - ui.width / 2.).abs() < 0.01);
        let alice = nodes.iter().find(|n| n.label == "Alice 0ms").unwrap();
        assert!(alice.bounds[1] + alice.bounds[3] <= long.bounds[1]);
        assert!(header.bounds[1] + header.bounds[3] + 2. <= alice.bounds[1]);
        assert!(long.bounds[1] + long.bounds[3] + 2. <= footer.bounds[1]);
        assert!(header.bounds[3] > 12. && footer.bounds[3] > 12.);
        // Local 26.3 d263 ClientboundPlayerInfoUpdatePacket.java:135-140:
        // UPDATE_LISTED=3, UPDATE_DISPLAY_NAME=5 (nullable component).
        let mut update = Writer::default();
        update.byte(0x28);
        update.var(1);
        update.0.extend([1u8; 16]);
        update.byte(0);
        update.byte(1);
        update.byte(8);
        update.0.extend(5u16.to_be_bytes());
        update.0.extend(b"Alias");
        session
            .apply(Phase::Play, cb::PLAYER_INFO_UPDATE, &update.0)
            .unwrap();
        session.sync_ui_state(true).unwrap();
        assert_eq!(session.ui.as_ref().unwrap().hud.players.len(), 1);
        let mut relist = Writer::default();
        relist.byte(0x08);
        relist.var(1);
        relist.0.extend([1u8; 16]);
        relist.byte(1);
        session
            .apply(Phase::Play, cb::PLAYER_INFO_UPDATE, &relist.0)
            .unwrap();
        session.sync_ui_state(true).unwrap();
        let ui = session.ui.as_mut().unwrap();
        ui.rebuild_for_test(&session.inventory, session.content.as_ref().unwrap())
            .unwrap();
        assert!(
            ui.nodes
                .iter()
                .any(|n| n.id.starts_with("tab/player/") && n.label == "Alias 0ms")
        );
        assert!(matches!(
            crate::minecraft::start(
                &mut session,
                "minecraft_press_inputs",
                &json!({"keys":["key.keyboard.tab"],"ticks":1,"hold":false})
            )
            .unwrap(),
            crate::minecraft::Outcome::Complete(_)
        ));
        session.sync_ui_state(true).unwrap();
        assert!(!session.ui.as_ref().unwrap().hud.player_list_visible);
        session
            .input(InputIntent::Key {
                key: "player_list".into(),
                pressed: true,
            })
            .unwrap();
        session.input(InputIntent::ReleaseAll).unwrap();
        session.sync_ui_state(true).unwrap();
        assert!(!session.ui.as_ref().unwrap().hud.player_list_visible);
        let ui = session.ui.as_mut().unwrap();
        ui.rebuild_for_test(&session.inventory, session.content.as_ref().unwrap())
            .unwrap();
        assert!(!ui.nodes.iter().any(|n| n.id.starts_with("tab/")));
        session
            .input(InputIntent::Key {
                key: "player_list".into(),
                pressed: true,
            })
            .unwrap();
        let mut remove = Writer::default();
        remove.var(1);
        remove.0.extend([2u8; 16]);
        session
            .apply(Phase::Play, cb::PLAYER_INFO_REMOVE, &remove.0)
            .unwrap();
        session.sync_ui_state(true).unwrap();
        assert_eq!(session.ui.as_ref().unwrap().hud.players.len(), 1);
    }
    #[test]
    fn synchronous_release_does_not_clear_replacement_input_on_ui_sync() {
        use crate::api::InputIntent;

        let mut session = Session::new_mode("replacement-input".into(), false);
        let mut content = crate::protocol::content::Content::test_cube();
        content.creative_tabs_report = std::sync::Arc::from(br#"{"tabs":[]}"#.as_slice());
        content.insert_test_font("minecraft:default", &json!({"providers":[]}));
        content.insert_test_resource("assets/minecraft/lang/en_us.json", b"{}");
        session.ui = Some(crate::ui::UiState::new(&content).unwrap());
        session.content = Some(content);
        session.phase = "play".into();
        session.player.pose_known = true;
        session.sync_ui_state(true).unwrap();

        session
            .input(InputIntent::Key {
                key: "sneak".into(),
                pressed: true,
            })
            .unwrap();
        session.input(InputIntent::ReleaseAll).unwrap();
        session
            .input(InputIntent::Key {
                key: "forward".into(),
                pressed: true,
            })
            .unwrap();
        session.sync_ui_state(true).unwrap();
        assert_eq!(
            session.minecraft_observation()["inputs"]["held"],
            json!(["forward"])
        );
        session.sync_ui_state(true).unwrap();
        assert_eq!(
            session.minecraft_observation()["inputs"]["held"],
            json!(["forward"])
        );

        // UI-originated releases still reach the gameplay owner.
        session.ui.as_mut().unwrap().release_all();
        session.sync_ui_state(true).unwrap();
        assert_eq!(session.minecraft_observation()["inputs"]["held"], json!([]));
    }
    #[test]
    fn singleplayer_start_observation_reports_progress_and_failure() {
        let mut session = Session::new_mode("local-start-observation".into(), false);
        let mut content = crate::protocol::content::Content::test_cube();
        content.creative_tabs_report = std::sync::Arc::from(br#"{"tabs":[]}"#.as_slice());
        let mut ui = crate::ui::UiState::new_state(&content).unwrap();
        ui.begin_local_start("Loading spawn");
        session.ui = Some(ui);
        assert_eq!(
            session.minecraft_observation()["singleplayer"],
            json!({
                "status": "Loading spawn", "error": null
            })
        );
        session
            .ui
            .as_mut()
            .unwrap()
            .local_start_ended(Some("failed".into()));
        assert_eq!(
            session.minecraft_observation()["singleplayer"],
            json!({
                "status": null, "error": "failed"
            })
        );
    }
    #[test]
    fn play_observation_waits_for_received_spawn_world() {
        let mut session = Session::new_mode("world-readiness-test".into(), false);
        session.phase = "play".into();
        let mut content = crate::protocol::content::Content::test_cube();
        content.creative_tabs_report = std::sync::Arc::from(br#"{"tabs":[]}"#.as_slice());
        session.ui =
            Some(crate::ui::UiState::new_state(&content).expect("state-only UI must construct"));
        session.player.pose_known = true;
        session.keys.insert("forward".into());
        assert!(!session.play_world_presentation_ready());
        session
            .sync_ui_state(false)
            .expect("unready world must show loading");
        assert!(session.keys.is_empty(), "loading must release held input");
        assert_eq!(
            session.minecraft_observation()["in_play"].as_bool(),
            Some(false)
        );
        assert_eq!(
            session.minecraft_observation()["loading_readiness"],
            json!({
                "phase": "play",
                "world_ready": false,
                "spawn_meshes_ready": false,
                "spawn_meshes_presented": true,
            })
        );
    }
    #[test]
    fn renderer_confirmation_is_required_and_invalidated_by_epochs() {
        let mut session = Session::new_mode("mesh-readiness-test".into(), true);
        assert!(!session.spawn_meshes_presented());
        assert_eq!(
            session.minecraft_observation()["loading_readiness"]["spawn_meshes_presented"],
            false
        );
        let epochs = session.context_epochs();
        session.note_renderer_scene_confirmation(epochs.0 + 1, epochs.1, 1);
        assert!(
            !session.spawn_meshes_presented(),
            "stale renderer receipt must not release loading"
        );
        session.note_renderer_scene_confirmation(epochs.0, epochs.1, 1);
        assert!(session.spawn_meshes_presented());
        assert_eq!(
            session.minecraft_observation()["loading_readiness"]["spawn_meshes_presented"],
            true
        );
        session.scene.revision += 1;
        assert!(
            session.spawn_meshes_presented(),
            "later UI frames must not relock loading"
        );
        session.dimension_epoch += 1;
        assert!(
            !session.spawn_meshes_presented(),
            "respawn needs a fresh presented frame"
        );
        session.presentation = false;
        assert!(
            session.spawn_meshes_presented(),
            "headless paths have no renderer"
        );
    }
}
impl Session {
    /// Block-break crack overlays (vanilla `LevelRenderer.destroyingBlocks` +
    /// `CrumblingOverlay` equivalent). Merges server `ClientboundBlockDestruction`
    /// stages with the local mining stage: remote breakers on one position merge
    /// by greatest stage, the local mining stage wins on its own position.
    /// Re-renders each target block's baked quads into
    /// `EntityMaterial::Crumbling` with the `minecraft:block/destroy_stage_N`
    /// texture. Missing stage textures skip without error (one `event` per newly
    /// missing stage); air/unknown blocks are lazily skipped and pruned here.
    /// Cap: 64 blocks/frame. Safe `&mut self` method: `Content` is re-borrowed
    /// from `self.content` per lookup and never aliased against `&mut self`.
    pub(super) fn append_destruction_overlays(&mut self) -> Result<()> {
        let mut stages: BTreeMap<[i32; 3], u8> = BTreeMap::new();
        for crack in self.destruction.values() {
            stages
                .entry(crack.position)
                .and_modify(|kept| *kept = (*kept).max(crack.stage))
                .or_insert(crack.stage);
        }
        if let Some((position, stage)) = self.player.breaking_crack()
            && (0..=9).contains(&stage)
        {
            stages.insert(position, stage as u8);
        }
        if stages.is_empty() {
            return Ok(());
        }
        let origin = self.scene.origin;
        // Face outward step per baked-quad face id (matches DIRECTIONS order).
        const FACE_STEP: [[i32; 3]; 6] = [
            [0, -1, 0],
            [0, 1, 0],
            [0, 0, -1],
            [0, 0, 1],
            [-1, 0, 0],
            [1, 0, 0],
        ];
        let mut missing: Vec<u8> = Vec::new();
        let mut gone: Vec<[i32; 3]> = Vec::new();
        for (position, stage) in stages.iter().take(64) {
            let stage = *stage;
            let Some(state) = self.world.block(*position) else {
                gone.push(*position);
                continue;
            };
            let content = self.content.as_ref().ok_or("content unavailable")?;
            if content.block_is_air(state).unwrap_or(true) {
                gone.push(*position);
                continue;
            }
            let name = format!("minecraft:block/destroy_stage_{stage}");
            let Some(region) = content.texture(&name) else {
                if !missing.contains(&stage) {
                    missing.push(stage);
                }
                continue;
            };
            let Some(model) = content.model_for(state)? else {
                continue;
            };
            let offset = content.render_offset(state, *position);
            let emission = content
                .info(state)
                .map(|info| info.light_emission)
                .unwrap_or(0);
            // Crack lighting must match the lit outside of the solid block,
            // never its dark interior: sample the outward-neighbor cell of the
            // quad's own face (vanilla terrain samples the adjacent cell for
            // boundary faces), floored by the block cell with emission.
            let own = {
                let [sky, block] = self.world.light_levels(*position);
                match sky.zip(block) {
                    Some((sky, block)) => [f32::from(sky), f32::from(block.max(emission))],
                    None => continue,
                }
            };
            let mut failed: Option<String> = None;
            let dynamic = &mut self.scene.dynamic;
            let world = &self.world;
            model.for_each_quad(*position, |quad| {
                if failed.is_some() {
                    return;
                }
                let uv = crack_quad_uv(&quad.uv, region.uv);
                let step = FACE_STEP[usize::from(quad.face.min(5))];
                let at = [
                    position[0] + step[0],
                    position[1] + step[1],
                    position[2] + step[2],
                ];
                let [sky, block] = world.light_levels(at);
                let light = sky.zip(block).map_or(own, |(sky, block)| {
                    [own[0].max(f32::from(sky)), own[1].max(f32::from(block))]
                });
                let positions = quad.positions.map(|p| {
                    [
                        (p[0] + position[0] as f32 + offset[0]) - origin[0] as f32,
                        (p[1] + position[1] as f32 + offset[1]) - origin[1] as f32,
                        (p[2] + position[2] as f32 + offset[2]) - origin[2] as f32,
                    ]
                });
                if let Err(error) = crate::entities::presentation_emit(
                    positions,
                    uv,
                    [1.; 3],
                    region.layer,
                    crate::api::EntityMaterial::Crumbling,
                    1.,
                    light,
                    dynamic,
                ) {
                    failed = Some(error);
                }
            });
            if let Some(error) = failed {
                return Err(error);
            }
        }
        for stage in missing {
            self.event(
                json!({"type":"destruction_texture_missing","stage":stage,"origin":"verified_packs"}),
            );
        }
        if !gone.is_empty() {
            let gone_set: std::collections::BTreeSet<[i32; 3]> = gone.into_iter().collect();
            self.destruction
                .retain(|_, crack| !gone_set.contains(&crack.position));
            self.changed_state();
        }
        Ok(())
    }
}

fn portal_sprites(
    content: &Content,
    geometry: &crate::api::DynamicGeometry,
) -> Result<Option<[crate::api::ShaderSprite; 2]>> {
    if ![
        crate::api::EntityMaterial::EndPortal,
        crate::api::EntityMaterial::EndGateway,
    ]
    .into_iter()
    .any(|material| !geometry.indices[material as usize].is_empty())
    {
        return Ok(None);
    }
    let sprite = |name: &str| {
        let texture = content
            .texture(name)
            .ok_or_else(|| format!("missing mandatory portal texture {name}"))?;
        Ok::<_, String>(crate::api::ShaderSprite {
            uv: texture.uv,
            layer: texture.layer,
        })
    };
    Ok(Some([
        sprite("minecraft:environment/end_sky")?,
        sprite("minecraft:entity/end_portal/end_portal")?,
    ]))
}

/// Maps a baked quad's atlas-space UVs into a destroy-stage region: normalize
/// into the quad's own sprite 0..1 range, then into `stage_uv`. Axes stay
/// independent (the old fold destructured `([umin, umax], [vmin, vmax])` while
/// accumulating `([umin, vmin], [umax, vmax])`, crossing axes on non-square
/// UV bounds).
fn crack_quad_uv(quad_uv: &[[f32; 2]; 4], stage_uv: [f32; 4]) -> [[f32; 2]; 4] {
    let (mut umin, mut umax) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut vmin, mut vmax) = (f32::INFINITY, f32::NEG_INFINITY);
    for [u, v] in quad_uv {
        umin = umin.min(*u);
        umax = umax.max(*u);
        vmin = vmin.min(*v);
        vmax = vmax.max(*v);
    }
    quad_uv.map(|[u, v]| {
        let tu = if umax - umin < f32::EPSILON {
            0.5
        } else {
            (u - umin) / (umax - umin)
        };
        let tv = if vmax - vmin < f32::EPSILON {
            0.5
        } else {
            (v - vmin) / (vmax - vmin)
        };
        [
            stage_uv[0] + tu * (stage_uv[2] - stage_uv[0]),
            stage_uv[1] + tv * (stage_uv[3] - stage_uv[1]),
        ]
    })
}

#[cfg(test)]
mod destruction_tests {
    use super::*;
    use crate::protocol::content::TextureRegion;
    use std::sync::Arc;

    /// Regression (NATIVE-INPLAY-BLOCKED-BY-MISSING-CHUNK, SP-PREPARING-TERRAIN-STUCK): the client
    /// enters play as soon as the level exists and the player is placed. A refused or missing chunk
    /// under the camera is a hole in the world, as it is for a vanilla client, not a permanent
    /// loading screen — and neither is a restart that refused every chunk around the player.
    #[test]
    fn a_hole_under_the_camera_does_not_hold_the_play_loading_screen() {
        let mut session = crate::session::mining_start_tests::session();
        assert!(
            !session.play_world_presentation_ready(),
            "a session without a known dimension is not play-ready"
        );
        session.dimension = Some("minecraft:overworld".into());
        assert!(
            session.play_world_presentation_ready(),
            "a placed player in a live level is play-ready whatever has arrived around it"
        );
        session.player.position = [40.5, 4., 4.5];
        let camera = session.player.eye_position();
        let block = camera.map(|coordinate| coordinate.floor() as i32);
        assert!(
            session.world.block(block).is_none(),
            "the camera must stand over an absent chunk for this regression"
        );
        assert!(
            session.play_world_presentation_ready(),
            "a hole under the camera must not hold loading"
        );
        session.player.pose_known = false;
        assert!(
            !session.play_world_presentation_ready(),
            "an unplaced player still holds the loading screen"
        );
    }

    /// The fixture content carries no `minecraft:block` registry, and a survival prediction asks it
    /// for block tags (`climbable`, `trapdoors`); without the registry every tick stops with
    /// `"unknown registry minecraft:block"` before the movement math, which is why a test that
    /// accepted any `movement_blocked` could not tell a refusal from the scan under test. Two
    /// holders match the fixture's two states and no tag lists them.
    fn with_block_registry(session: &mut Session) {
        session
            .content
            .as_mut()
            .expect("content")
            .set_registries(BTreeMap::from([(
                "minecraft:block".into(),
                vec![
                    ("test:air".into(), Value::Null),
                    ("test:cube".into(), Value::Null),
                ],
            )]));
    }

    /// A survival session on a delivered floor at y = 3, with the body standing at `x` beside the
    /// column x = 16 that no chunk holds: the fixture world is one 16-cube chunk, exactly the
    /// scene's geometry (a body standing on loaded ground one step from the quarantined column, so
    /// the scan's one-cell margin `lo = floor(min) - 1` reaches it).
    fn session_beside_an_unheld_column(x: f64) -> Session {
        let mut session = crate::session::mining_start_tests::session();
        with_block_registry(&mut session);
        assert!(
            session.world.block([16, 4, 8]).is_none(),
            "the scene needs a column no chunk holds at x = 16"
        );
        for z in 0..16 {
            for cell_x in 0..16 {
                session
                    .world
                    .set([cell_x, 3, z], 1, |state| Ok(state == 0))
                    .unwrap();
            }
        }
        // Survival: spectator skips the collision solve and `choose_pose` altogether.
        session.player.set_mode(0).unwrap();
        session
            .player
            .correct([x, 4.0, 8.5], [0.; 3], 0., 0., 0)
            .unwrap();
        session
    }

    /// CLIENT-NO-GROUND-BESIDE-QUARANTINED-CHUNK, placement leg: a player on a delivered floor
    /// beside the quarantined column grounds and keeps predicting. The server's own sampler
    /// resolves a cell of an unheld chunk as `BlockMaterial::Solid`, so the client must produce a
    /// full cube and stand on the loaded ground instead of refusing the whole prediction (which
    /// leaves the player ungrounded for good).
    ///
    /// CLIENT-NO-GROUND-BESIDE-QUARANTINED-CHUNK, pose leg: the scan's one-cell margin reaches
    /// that column, and `choose_pose` reads an empty collider list as "this pose fits". A margin
    /// cube that is not filtered by `intersects(bounds)` therefore freezes the pose beside the
    /// column: the player can never sneak. A still player cannot show this in the scene, so it is
    /// asserted here.
    #[test]
    fn a_player_beside_an_unheld_column_grounds_and_can_sneak() {
        let mut session = session_beside_an_unheld_column(15.5);
        let content = session.content.take().expect("content");
        let mut out = Vec::new();
        let mut tick = |session: &mut Session, held: &[&str], tick: u64| {
            let keys: BTreeSet<String> = held.iter().map(|key| (*key).to_string()).collect();
            session
                .player
                .tick(
                    crate::player::InteractionWorld {
                        world: &session.world,
                        content: &content,
                        inventory: &session.inventory,
                        entities: &session.entities,
                    },
                    &keys,
                    tick,
                    tick,
                    &mut out,
                )
                .unwrap();
        };
        for step in 0..3 {
            tick(&mut session, &[], step);
        }
        assert!(
            session.player.movement_blocked.is_none(),
            "an unheld margin cell is no reason to abandon the prediction, got {:?}",
            session.player.movement_blocked
        );
        assert!(
            session.player.grounded,
            "a player on a delivered floor beside an unheld column grounds, y {} velocity {:?}",
            session.player.position[1], session.player.velocity
        );
        assert_eq!(session.player.pose, crate::player::Pose::Standing);
        tick(&mut session, &["sneak"], 3);
        assert_eq!(
            session.player.pose,
            crate::player::Pose::Crouching,
            "sneaking beside the unheld column must choose the crouching pose (x {})",
            session.player.position[0]
        );
        assert!(session.player.movement_blocked.is_none());
    }

    /// CLIENT-NO-GROUND-BESIDE-QUARANTINED-CHUNK, walk leg: a step toward the quarantined column is
    /// predicted and stopped by its face — a solid cube, neither a refused scan (the pre-fix
    /// `"unloaded_collision_neighborhood"`, which froze the body at its start) nor air (which would
    /// walk into the column). The body stops one half-width from the column edge and stays grounded.
    #[test]
    fn an_unheld_cell_is_solid_in_the_collision_scan() {
        let mut session = session_beside_an_unheld_column(15.0);
        let content = session.content.take().expect("content");
        let mut out = Vec::new();
        let mut tick = |session: &mut Session, tick: u64| {
            // `HeldInput::strafe` is left - right, so "left" walks toward +x at yaw 0.
            let keys: BTreeSet<String> = ["left"].iter().map(|key| key.to_string()).collect();
            session
                .player
                .tick(
                    crate::player::InteractionWorld {
                        world: &session.world,
                        content: &content,
                        inventory: &session.inventory,
                        entities: &session.entities,
                    },
                    &keys,
                    tick,
                    tick,
                    &mut out,
                )
                .unwrap();
        };
        for step in 0..20 {
            tick(&mut session, step);
        }
        assert!(
            session.player.movement_blocked.is_none(),
            "an unheld cell must not refuse the prediction, got {:?}",
            session.player.movement_blocked
        );
        assert!(
            (session.player.position[0] - 15.7).abs() < 0.05,
            "the body stops at the unheld column's face (16.0 - half width 0.3), x {}",
            session.player.position[0]
        );
        assert!(
            session.player.grounded,
            "walking into the column must not lift the player off the floor, y {}",
            session.player.position[1]
        );
    }

    /// The observation names the local prediction and the tick path: a gate that reads only the
    /// reported position cannot tell "the client never adopted the authoritative position" from
    /// "the server keeps snapping it back", and a physics step that never runs leaves
    /// `tick_detail_ms[5]` at zero while the client keeps ticking
    /// (CLIENT-NO-GROUND-BESIDE-QUARANTINED-CHUNK).
    #[test]
    fn observation_reports_the_local_prediction_and_the_tick_path() {
        let mut session = crate::session::mining_start_tests::session();
        // The player block is only reported in play (the tool payload early-returns otherwise).
        session.phase = "play".into();
        session.dimension = Some("minecraft:overworld".into());
        session.player.pose_known = true;
        session.player.position = [192.5, 77.0, -447.5];
        session.player.server_position = Some([192.5, 77.0, -447.5]);
        session.world_tick = 7;
        let observation = session.minecraft_observation();
        assert_eq!(
            observation["player"]["local_position"],
            json!([192.5, 77.0, -447.5])
        );
        assert_eq!(observation["player"]["x"], json!(192.5));
        assert!(
            observation["player"]["pose_known"].is_boolean(),
            "pose_known must be reported as a boolean, not inferred from world_ready"
        );
        assert!(
            observation["player"]["last_branch"].is_u64(),
            "the branch predict took must be reported, not inferred"
        );
        assert!(
            observation["player"]["predict_ticks"].is_u64()
                && observation["player"]["terrain_waits"].is_u64(),
            "the terrain wait counter must be reported, not inferred from a still player"
        );
        assert_eq!(
            observation["player"]["abilities_flying"],
            json!(session.player.abilities.flying)
        );
        assert!(
            observation["player"]["feet_block_loaded"].is_boolean()
                && observation["player"]["below_block_loaded"].is_boolean(),
            "the predict gate samples must be reported, not inferred"
        );
        assert_eq!(
            observation["player"]["server_position"],
            json!([192.5, 77.0, -447.5])
        );
        assert_eq!(observation["tick_path"]["world_tick"], json!(7));
        assert!(observation["tick_path"]["detail_ms"].is_array());
        assert!(observation["tick_path"]["server_frozen"].is_boolean());
    }

    /// Regression (P5): the server's `krasnokamen:lod/hello` offer is accepted and
    /// the client asks for tiles instead of ignoring the service.
    #[test]
    fn server_lod_offer_makes_the_client_request_tiles() {
        let mut session = ready_presentation_session();
        assert_eq!(session.far.metrics()["requests_sent"], json!(0));
        session.far.enter_dimension("minecraft:overworld", None);
        let mut offer = vec![1, 0];
        offer.extend(2048u32.to_be_bytes());
        offer.extend(4u16.to_be_bytes());
        for value in [0i32, 16, 8, 1] {
            offer.extend(value.to_be_bytes());
        }
        session.far.hello(&offer).unwrap();
        assert_eq!(session.far.metrics()["server_offer"], json!(true));
        session.refresh_scene().unwrap();
        let metrics = session.far.metrics();
        assert!(
            metrics["requests_sent"].as_u64().unwrap_or(0) > 0,
            "an accepted offer must produce lod/request writes: {metrics}"
        );
        assert!(session.scene.far.distance > 0.);
    }

    #[test]
    fn portal_scene_binds_required_atlas_sprites_only_for_portal_geometry() {
        let mut content = Content::test_cube();
        let mut geometry = crate::api::DynamicGeometry::default();
        assert!(portal_sprites(&content, &geometry).unwrap().is_none());
        geometry.indices[crate::api::EntityMaterial::EndGateway as usize].push(0);
        assert!(portal_sprites(&content, &geometry).is_err());
        for (name, layer) in [
            ("minecraft:environment/end_sky", 3),
            ("minecraft:entity/end_portal/end_portal", 7),
        ] {
            content.insert_test_texture(
                name,
                TextureRegion {
                    uv: [0., 0., 1., 1.],
                    layer,
                    width: 16,
                    height: 16,
                },
            );
        }
        let sprites = portal_sprites(&content, &geometry).unwrap().unwrap();
        assert_eq!([sprites[0].layer, sprites[1].layer], [3, 7]);
    }

    fn session_with_cube(position: [i32; 3], light: bool) -> Session {
        let mut session = Session::new_mode("destruction-test".into(), false);
        session.content = Some(Content::test_cube());
        session.world = World::new(0, 16);
        let uniform = |size| crate::protocol::world::Palette {
            bits: 0,
            values: vec![0],
            words: Vec::new(),
            size,
        };
        let mut sky = BTreeMap::new();
        let mut block = BTreeMap::new();
        if light {
            // light_levels indexes layer (section + 1) with 2048 packed nibbles.
            sky.insert(1, Arc::new(vec![0xFF; 2048]));
            block.insert(1, Arc::new(vec![0xFF; 2048]));
        }
        session
            .world
            .insert(
                [position[0].div_euclid(16), position[2].div_euclid(16)],
                crate::protocol::world::Chunk {
                    sections: vec![Arc::new(crate::protocol::world::Section {
                        blocks: uniform(4096),
                        biomes: uniform(64),
                        non_empty_block_count: 0,
                    })],
                    sky,
                    block,
                    block_entities: crate::protocol::world::empty_block_entities(),
                    surface_heightmap: Arc::new(
                        crate::protocol::world::SurfaceHeightmap::new(16).unwrap(),
                    ),
                    surface_heightmap_received: false,
                },
            )
            .unwrap();
        session
            .world
            .set(position, 1, |state| Ok(state == 0))
            .unwrap();
        session
    }

    #[test]
    fn far_terrain_stays_visible_until_column_mesh_is_ready() {
        let mut session = session_with_cube([0, 0, 0], true);
        assert!(!session.far_column_ready([0, 0]));
        session.scene.chunks.insert(
            [0, 0, 0],
            crate::api::ChunkDraw {
                revision: 1,
                origin: [0.; 3],
                bounds_min: [0.; 3],
                bounds_max: [16.; 3],
                visibility: 0,
                geometry: None,
                fade_duration_ms: Some(0),
            },
        );
        assert!(session.far_column_ready([0, 0]));
    }

    fn ready_presentation_session() -> Session {
        let mut session = session_with_cube([0, 0, 0], true);
        session.entities = crate::session::mining_start_tests::session().entities;
        let chunk = session.world.chunk([0, 0]).unwrap().clone();
        for x in -1..=1 {
            for z in -1..=1 {
                session.world.insert([x, z], chunk.clone()).unwrap();
            }
        }
        session.presentation = true;
        session.player.position = [8., 2., 8.];
        session.player.pose_known = true;
        session.dimension = Some("minecraft:overworld".into());
        session
            .environment
            .configure_registry(
                "minecraft:worldgen/biome",
                &[(
                    "minecraft:plains".into(),
                    json!({"has_precipitation":false}),
                )],
            )
            .unwrap();
        session
            .environment
            .activate_dimension(
                "minecraft:overworld",
                &json!({"min_y":0,"height":16,"has_skylight":false,
                "has_ceiling":true,"skybox":"none"}),
                0,
            )
            .unwrap();
        let content = session.content.as_mut().unwrap();
        for state in [0, 1] {
            content.insert_test_placement_metadata(
                state,
                json!({"fluid_overlay":false,"block_entity_type":null}),
            );
        }
        for texture in [
            "water_still",
            "water_flow",
            "water_overlay",
            "lava_still",
            "lava_flow",
        ] {
            content.insert_test_texture(
                &format!("minecraft:block/{texture}"),
                TextureRegion {
                    uv: [0., 0., 1., 1.],
                    layer: 0,
                    width: 16,
                    height: 16,
                },
            );
        }
        content.set_registries(BTreeMap::from([(
            "minecraft:worldgen/biome".into(),
            vec![(
                "minecraft:plains".into(),
                json!({
                    "temperature":0.5,"downfall":0.5,
                    "effects":{"water_color":"#507090"},"attributes":{},
                }),
            )],
        )]));
        content.creative_tabs_report = Arc::from(br#"{"tabs":[]}"#.as_slice());
        session.ui = Some(UiState::new_state(content).unwrap());
        let mut terrain = Terrain::new(Arc::new(|| {})).unwrap();
        terrain
            .activate(session.content.as_ref().unwrap(), [0; 3])
            .unwrap();
        terrain
            .set_render_rules([1.; 6], false, 0, Some(0))
            .unwrap();
        session.terrain = Some(terrain);
        assert!(session.play_world_presentation_ready());
        session
    }

    #[test]
    fn unloaded_eye_keeps_play_frames_and_waits_for_terrain() {
        let mut session = ready_presentation_session();
        session.phase = "play".into();
        session.frame_driven = true;
        let (connection, dimension) = session.context_epochs();
        session.note_renderer_scene_confirmation(connection, dimension, session.scene.revision);
        session
            .player
            .correct([1000.5, 6., 1000.5], [0.; 3], 0., 0., 0)
            .unwrap();
        session.player.velocity = [1., -1., 1.];
        session.player.eye_in_water = true;
        session.player.water_vision = 1.;
        let content = session.content.as_ref().unwrap();
        assert_eq!(
            session.player.eye_medium(&session.world, content).unwrap(),
            crate::player::EyeMedium::Unloaded
        );
        let mut commands = Vec::new();
        session
            .player
            .tick(
                crate::player::InteractionWorld {
                    world: &session.world,
                    content,
                    inventory: &session.inventory,
                    entities: &session.entities,
                },
                &BTreeSet::new(),
                1,
                1,
                &mut commands,
            )
            .unwrap();
        assert_eq!(session.player.position, [1000.5, 6., 1000.5]);
        assert_eq!(session.player.velocity, [0.; 3]);
        assert!(!session.player.eye_in_water);
        assert_eq!(session.player.water_vision, 0.);
        assert!(session.player.movement_blocked.is_none());
        session.revision += 1;
        assert!(session.refresh_scene().unwrap());
        assert_eq!(session.phase, "play");
        assert!(session.minecraft_observation()["player"]["eye_medium"].is_null());

        // The same session resumes on received terrain; invalid received state
        // still errors instead of being mistaken for an unloaded block.
        let chunk = session.world.chunk([0, 0]).unwrap().clone();
        session.world.insert([62, 62], chunk).unwrap();
        let eye = session
            .player
            .eye_position()
            .map(|value| value.floor() as i32);
        session
            .world
            .set(eye, u32::MAX, |state| Ok(state == 0))
            .unwrap();
        assert!(
            session
                .player
                .eye_medium(&session.world, session.content.as_ref().unwrap())
                .is_err()
        );
        session.world.set(eye, 0, |state| Ok(state == 0)).unwrap();
        session.revision += 1;
        assert!(session.refresh_scene().unwrap());
        assert_eq!(session.phase, "play");
        assert_eq!(
            session.minecraft_observation()["player"]["eye_medium"],
            "air"
        );

        // Terrain received after teleport can contain water. It must activate
        // submersion instead of leaving the temporary atmospheric view latched.
        session.content.as_mut().unwrap().states[0].fluid =
            Some(crate::protocol::content::FluidState {
                kind: FluidKind::Water,
                amount: 8,
                falling: false,
                waterlogged: false,
            });
        session.player.set_mode(3).unwrap();
        let tick = |session: &mut Session| {
            session
                .player
                .tick(
                    crate::player::InteractionWorld {
                        world: &session.world,
                        content: session.content.as_ref().unwrap(),
                        inventory: &session.inventory,
                        entities: &session.entities,
                    },
                    &BTreeSet::new(),
                    2,
                    2,
                    &mut Vec::new(),
                )
                .unwrap();
        };
        session.player.velocity = [0.1, 0., 0.];
        tick(&mut session);
        assert!(session.player.position[0] > 1000.5);
        assert!(session.player.eye_in_water);
        assert!(session.player.water_vision > 0.);
        assert_eq!(
            session.minecraft_observation()["player"]["eye_medium"],
            "water"
        );
        session.revision += 1;
        assert!(session.refresh_scene().unwrap());

        // A neighbour the client has not received is a solid cube, exactly as the server's own
        // sampler resolves it (`BlockMaterial::Solid` → `FULL_BLOCK`, a floor as well as a wall),
        // so the step is predicted and stopped by that cell instead of the whole tick being
        // refused; an unknown neighbour is still never replaced with air, so it invents no current.
        // Survival: spectator returns before the collision solve (`game_mode == 3`), which would
        // pass this leg without any collision at all.
        with_block_registry(&mut session);
        session.player.set_mode(0).unwrap();
        session
            .player
            .correct([1007.4, 6., 1000.5], [0.1, 0., 0.], 0., 0., 0)
            .unwrap();
        for _ in 0..10 {
            tick(&mut session);
        }
        assert!(
            session.player.position[0] > 1007.4,
            "the step toward the unheld column is predicted, not refused, x {}",
            session.player.position[0]
        );
        assert!(
            (session.player.position[0] - 1007.7).abs() < 0.01,
            "the unheld cell is solid: the body stops one half width from its face at 1008.0, x {}",
            session.player.position[0]
        );
        assert!(
            session.player.movement_blocked.is_none(),
            "an unheld cell is not a reason to abandon the prediction"
        );
        let chunk = session.world.chunk([62, 62]).unwrap().clone();
        session.world.insert([63, 62], chunk).unwrap();
        session.player.velocity = [0.1, 0., 0.];
        tick(&mut session);
        assert!(
            session.player.position[0] > 1007.7,
            "with the column received the same step continues, x {}",
            session.player.position[0]
        );
        assert!(session.player.movement_blocked.is_none());
        assert!(session.player.eye_in_water);
    }

    #[test]
    fn replay_settling_admits_received_terrain_without_a_fade() {
        let mut session = ready_presentation_session();
        session.phase = "play".into();
        session.replaying = true;
        session
            .terrain
            .as_mut()
            .unwrap()
            .set_render_rules([1.; 6], false, 0, Some(750))
            .unwrap();
        assert!(
            session.settle_replay_geometry().unwrap(),
            "one cube fits the CPU mesh budget"
        );
        assert!(
            session.scene.chunks.values().any(|chunk| {
                chunk.geometry.as_ref().is_some_and(|geometry| {
                    geometry.indices.iter().any(|indices| !indices.is_empty())
                })
            }),
            "the received cube must produce drawable terrain",
        );
        for chunk in session.scene.chunks.values() {
            assert_eq!(
                chunk.fade_duration_ms,
                Some(0),
                "zero duration admits a replay mesh immediately; None is unknown, not no fade",
            );
        }
    }

    #[test]
    fn far_offer_does_not_extend_environment_fog_range() {
        let mut session = ready_presentation_session();
        session.refresh_scene().unwrap();
        let without_far = session.scene.environment.clone();
        let mut offer = vec![1, 0];
        offer.extend(2048u32.to_be_bytes());
        offer.extend(4u16.to_be_bytes());
        for value in [0i32, 16, 8, 1] {
            offer.extend(value.to_be_bytes());
        }
        session.far.enter_dimension("minecraft:overworld", None);
        session.far.hello(&offer).unwrap();
        assert!(session.far.active_distance() as f32 > without_far.render_fog_end);
        session.revision += 1;
        session.refresh_scene().unwrap();
        assert_eq!(
            (
                session.scene.environment.render_fog_start,
                session.scene.environment.render_fog_end
            ),
            (without_far.render_fog_start, without_far.render_fog_end),
            "a far-terrain offer must not push the environment-owned haze away",
        );
    }

    /// A state refresh (tick, packets) of a frame-driven session leaves the animated
    /// geometry to `prepare_frame`, which rebuilds it before every draw; without frames the
    /// state refresh still builds it.
    #[test]
    fn state_refresh_leaves_animated_geometry_to_the_frame() {
        let mut session = ready_presentation_session();
        session.phase = "play".into();
        let mark = |session: &mut Session| {
            session.scene.dynamic.vertices.push(crate::api::Vertex {
                position: [1e9; 3],
                ..bytemuck::Zeroable::zeroed()
            });
        };
        let marked = |session: &Session| {
            session
                .scene
                .dynamic
                .vertices
                .iter()
                .any(|v| v.position[0] == 1e9)
        };
        mark(&mut session);
        session.revision += 1;
        assert!(session.refresh_scene().unwrap());
        assert!(
            !marked(&session),
            "without frames the state refresh builds the animated geometry"
        );
        session.prepare_frame(0.5).unwrap();
        mark(&mut session);
        session.revision += 1;
        assert!(session.refresh_scene().unwrap());
        assert!(
            marked(&session),
            "a frame-driven state refresh leaves the animated geometry to the frame"
        );
        session.prepare_frame(0.5).unwrap();
        assert!(!marked(&session), "the frame rebuilds it");
    }

    fn with_stage_texture(session: &mut Session, stage: u8) {
        session.content.as_mut().unwrap().insert_test_texture(
            &format!("minecraft:block/destroy_stage_{stage}"),
            TextureRegion {
                uv: [0., 0., 1., 1.],
                layer: 0,
                width: 16,
                height: 16,
            },
        );
    }

    fn overlay(session: &mut Session) -> Result<()> {
        session.append_destruction_overlays()
    }

    fn crumbling_vertices(session: &Session) -> Vec<crate::api::Vertex> {
        let family = crate::api::EntityMaterial::Crumbling as usize;
        let indices = &session.scene.dynamic.indices[family];
        // Emit order per quad is [first, first+1, first+2, first+2, first+3,
        // first]; gather the four unique vertices via [0, 1, 2, 4].
        indices
            .chunks(6)
            .flat_map(|quad| {
                [quad[0], quad[1], quad[2], quad[4]]
                    .into_iter()
                    .map(|index| session.scene.dynamic.vertices[index as usize])
            })
            .collect()
    }

    #[test]
    fn remote_crack_expires_on_world_clock_after_last_progress_packet() {
        use crate::protocol::{Writer, network::Phase, packet_ids::play::clientbound as cb};

        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        session
            .environment
            .activate_dimension(
                "minecraft:overworld",
                &json!({"min_y":0,"height":16,"has_skylight":false,"has_ceiling":true,"skybox":"none"}),
                0,
            )
            .unwrap();
        session.phase = "play".into();
        // Drive recorded packets through the normal tick without sending to a server.
        session.replaying = true;
        session.player.pose_known = true;
        session.player.position = [3.5, 5., 4.5];
        with_stage_texture(&mut session, 2);
        let mut progress = Writer::default();
        progress.var(9);
        progress.i64(crate::protocol::pack_pos(position));
        progress.byte(2);
        let time = |session: &mut Session, tick| {
            let mut packet = Writer::default();
            packet.i64(tick);
            packet.var(0);
            session.apply(Phase::Play, cb::SET_TIME, &packet.0).unwrap();
        };
        let freeze = |session: &mut Session, frozen| {
            let mut packet = Writer::default();
            packet.f32(20.);
            packet.byte(u8::from(frozen));
            session
                .apply(Phase::Play, cb::TICKING_STATE, &packet.0)
                .unwrap();
        };
        let renders = |session: &mut Session| {
            session.scene.dynamic = Default::default();
            overlay(session).unwrap();
            !crumbling_vertices(session).is_empty()
        };

        session
            .apply(Phase::Play, cb::BLOCK_DESTRUCTION, &progress.0)
            .unwrap();
        time(&mut session, 399);
        session.tick_after_events(true);
        assert!(
            renders(&mut session),
            "the stock age-400 boundary remains visible"
        );
        session
            .apply(Phase::Play, cb::BLOCK_DESTRUCTION, &progress.0)
            .unwrap();
        time(&mut session, 799);
        session.tick_after_events(true);
        assert!(renders(&mut session), "the same stage refreshes the age");
        time(&mut session, 819);
        freeze(&mut session, true);
        session.tick_after_events(true);
        assert!(
            renders(&mut session),
            "a frozen client game clock does not expire progress"
        );
        freeze(&mut session, false);
        session.tick_after_events(true);
        assert_eq!(session.environment.game_time(), 820);
        assert_eq!(session.world.block(position), Some(1));
        assert!(
            !renders(&mut session),
            "an intact block must not keep a stale crack"
        );
    }

    #[test]
    fn stage_formula_progress_maps_to_crack_stage() {
        // breaking_observation stage formula: (progress * 10) as i32 - 1.
        assert_eq!((0.35f32 * 10.) as i32 - 1, 2);
        assert_eq!((0.05f32 * 10.) as i32 - 1, -1);
    }

    #[test]
    fn server_stage_emits_crumbling_quads() {
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        with_stage_texture(&mut session, 2);
        session.receive_destruction(9, position, 2);
        overlay(&mut session).unwrap();
        let family = crate::api::EntityMaterial::Crumbling as usize;
        // test_cube state 1 bakes 6 face quads.
        assert_eq!(session.scene.dynamic.indices[family].len(), 6 * 6);
        assert_eq!(session.scene.dynamic.vertices.len(), 6 * 4);
        assert!(
            session
                .scene
                .dynamic
                .vertices
                .iter()
                .all(|v| v.texture_layer == 0)
        );
    }

    #[test]
    fn missing_texture_skips_without_error() {
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        session.receive_destruction(9, position, 4);
        overlay(&mut session).unwrap();
        let family = crate::api::EntityMaterial::Crumbling as usize;
        assert!(session.scene.dynamic.indices[family].is_empty());
        assert_eq!(session.events.len(), 1);
    }
    #[test]
    fn air_block_prunes_server_entry() {
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        with_stage_texture(&mut session, 1);
        session.receive_destruction(9, position, 1);
        session
            .world
            .set(position, 0, |state| Ok(state == 0))
            .unwrap();
        overlay(&mut session).unwrap();
        assert!(session.destruction.is_empty());
        let family = crate::api::EntityMaterial::Crumbling as usize;
        assert!(session.scene.dynamic.indices[family].is_empty());
    }

    #[test]
    fn remote_breakers_merge_by_greatest_stage() {
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        for (stage, left) in [(2u8, 0.0f32), (7u8, 0.5f32)] {
            session.content.as_mut().unwrap().insert_test_texture(
                &format!("minecraft:block/destroy_stage_{stage}"),
                TextureRegion {
                    uv: [left, 0., left + 0.5, 1.],
                    layer: 0,
                    width: 16,
                    height: 16,
                },
            );
        }
        session.receive_destruction(9, position, 2);
        session.receive_destruction(11, position, 7);
        overlay(&mut session).unwrap();
        let vertices = crumbling_vertices(&session);
        assert_eq!(vertices.len(), 6 * 4, "one merged overlay: {vertices:?}");
        assert!(
            vertices.iter().all(|v| (0.5..=1.0).contains(&v.uv[0])),
            "greatest stage wins: {vertices:?}"
        );
    }

    #[test]
    fn non_square_quad_corners_reach_distinct_stage_corners() {
        // Narrow-U / tall-V quad: the crossed-axis fold mapped both U and V
        // through one shared span, collapsing opposite corners together.
        let quad = [[0.1, 0.2], [0.1, 0.9], [0.3, 0.9], [0.3, 0.2]];
        let stage = [0., 0., 1., 1.];
        let mapped = crack_quad_uv(&quad, stage);
        assert_eq!(mapped[0], [0., 0.], "lower-left: {mapped:?}");
        assert_eq!(mapped[1], [0., 1.], "upper-left: {mapped:?}");
        assert_eq!(mapped[2], [1., 1.], "upper-right: {mapped:?}");
        assert_eq!(mapped[3], [1., 0.], "lower-right: {mapped:?}");
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, true);
        with_stage_texture(&mut session, 1);
        session.receive_destruction(9, position, 1);
        overlay(&mut session).unwrap();
        let vertices = crumbling_vertices(&session);
        assert_eq!(vertices.len(), 6 * 4);
        assert!(
            vertices.iter().any(|v| v.uv[0] < 0.25) && vertices.iter().any(|v| v.uv[0] > 0.75),
            "U spans the stage region: {vertices:?}"
        );
        assert!(
            vertices.iter().any(|v| v.uv[1] < 0.25) && vertices.iter().any(|v| v.uv[1] > 0.75),
            "V spans the stage region: {vertices:?}"
        );
    }

    #[test]
    fn crack_uses_lit_outside_not_dark_interior() {
        let position = [0, 3, 0];
        let mut session = session_with_cube(position, false);
        with_stage_texture(&mut session, 3);
        session.receive_destruction(9, position, 3);
        // Dark interior cell (sky 0 / block 0) with only the +Y neighbor lit
        // (sky 15 / block 15): top-face cracks render lit, the dark -Y face
        // keeps the interior floor. block_index([0,4,0]) = 1024 -> byte 512.
        let mut sky = BTreeMap::new();
        let mut block = BTreeMap::new();
        let mut both = vec![0u8; 2048];
        both[512] = 0xFF;
        sky.insert(1, Arc::new(both.clone()));
        block.insert(1, Arc::new(both));
        session
            .world
            .insert(
                [position[0].div_euclid(16), position[2].div_euclid(16)],
                crate::protocol::world::Chunk {
                    sections: vec![Arc::new(crate::protocol::world::Section {
                        blocks: crate::protocol::world::Palette {
                            bits: 0,
                            values: vec![0],
                            words: Vec::new(),
                            size: 4096,
                        },
                        biomes: crate::protocol::world::Palette {
                            bits: 0,
                            values: vec![0],
                            words: Vec::new(),
                            size: 64,
                        },
                        non_empty_block_count: 0,
                    })],
                    sky,
                    block,
                    block_entities: crate::protocol::world::empty_block_entities(),
                    surface_heightmap: Arc::new(
                        crate::protocol::world::SurfaceHeightmap::new(16).unwrap(),
                    ),
                    surface_heightmap_received: false,
                },
            )
            .unwrap();
        session
            .world
            .set(position, 1, |state| Ok(state == 0))
            .unwrap();
        overlay(&mut session).unwrap();
        let vertices = crumbling_vertices(&session);
        assert_eq!(vertices.len(), 6 * 4);
        let lit = vertices.iter().filter(|v| v.light == [15., 15.]).count();
        let dark = vertices.iter().filter(|v| v.light == [0., 0.]).count();
        assert_eq!(
            lit, 4,
            "only the +Y face sees the lit neighbor: {vertices:?}"
        );
        assert_eq!(
            dark,
            5 * 4,
            "other faces keep the dark interior floor: {vertices:?}"
        );
    }
}
fn vector([x, y, z]: [f64; 3]) -> Value {
    json!({"x":x,"y":y,"z":z})
}
fn menu_class(kind: MenuKind) -> &'static str {
    match kind {
        MenuKind::Inventory => "net.minecraft.world.inventory.InventoryMenu",
        MenuKind::Chest(_) => "net.minecraft.world.inventory.ChestMenu",
        MenuKind::Dispenser => "net.minecraft.world.inventory.DispenserMenu",
        MenuKind::Crafter => "net.minecraft.world.inventory.CrafterMenu",
        MenuKind::Anvil => "net.minecraft.world.inventory.AnvilMenu",
        MenuKind::Beacon => "net.minecraft.world.inventory.BeaconMenu",
        MenuKind::BlastFurnace => "net.minecraft.world.inventory.BlastFurnaceMenu",
        MenuKind::BrewingStand => "net.minecraft.world.inventory.BrewingStandMenu",
        MenuKind::Crafting => "net.minecraft.world.inventory.CraftingMenu",
        MenuKind::Enchantment => "net.minecraft.world.inventory.EnchantmentMenu",
        MenuKind::Furnace => "net.minecraft.world.inventory.FurnaceMenu",
        MenuKind::Grindstone => "net.minecraft.world.inventory.GrindstoneMenu",
        MenuKind::Hopper => "net.minecraft.world.inventory.HopperMenu",
        MenuKind::Lectern => "net.minecraft.world.inventory.LecternMenu",
        MenuKind::Loom => "net.minecraft.world.inventory.LoomMenu",
        MenuKind::Merchant => "net.minecraft.world.inventory.MerchantMenu",
        MenuKind::ShulkerBox => "net.minecraft.world.inventory.ShulkerBoxMenu",
        MenuKind::Smithing => "net.minecraft.world.inventory.SmithingMenu",
        MenuKind::Smoker => "net.minecraft.world.inventory.SmokerMenu",
        MenuKind::Cartography => "net.minecraft.world.inventory.CartographyTableMenu",
        MenuKind::Stonecutter => "net.minecraft.world.inventory.StonecutterMenu",
        MenuKind::Horse => "net.minecraft.world.inventory.HorseInventoryMenu",
    }
}

/// Caps for one projected line. `recent_chat_components` projects at most 20 lines, so these
/// bound the whole observation at 20 x (512 text chars + 4096 event chars) however large the
/// received components are.
const PROJECTED_TEXT_CHARS: usize = 512;
const PROJECTED_EVENTS: usize = 64;
const PROJECTED_EVENT_CHARS: usize = 256;
const PROJECTED_EVENT_TOTAL_CHARS: usize = 4096;

/// `text` cut at `cap` characters (never inside one), and whether anything was dropped.
fn bounded_chars(text: &str, cap: usize) -> (String, bool) {
    match text.char_indices().nth(cap) {
        Some((end, _)) => (text[..end].to_owned(), true),
        None => (text.to_owned(), false),
    }
}

/// One received chat line's component, projected for automation: the plain text `recent_chat`
/// already flattens, the first explicit colour, and the hover/click events the component
/// carries, so a test can read what a player hovering the line would see or clicking it would
/// run. Pure over the raw [`Value`] the chat packet delivered; no packet or render change.
/// Every cap that bit sets `truncated`, so a reader never mistakes a cut line for a complete one.
fn chat_component_projection(language: &crate::ui::text::Language, component: &Value) -> Value {
    let runs = match language.runs(component) {
        Ok(runs) => runs,
        Err(error) => {
            return json!({"text": {"error": error}, "style": {"color": Value::Null},
                          "events": [], "truncated": false});
        }
    };
    let flat: String = runs.iter().map(|run| run.text.as_str()).collect();
    let (text, text_cut) = bounded_chars(&flat, PROJECTED_TEXT_CHARS);
    let color = runs.iter().find(|run| run.style.color_override).map(|run| {
        let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
        format!(
            "#{:02x}{:02x}{:02x}",
            channel(run.style.color[0]),
            channel(run.style.color[1]),
            channel(run.style.color[2])
        )
    });
    // Component styles inherit, so one hover set on the outer compound repeats on every run.
    // Compare the shared `Arc` before formatting: an inherited event is converted once, and the
    // caps count distinct events only.
    let mut events: Vec<Value> = Vec::new();
    let mut seen: Vec<(&str, Arc<Value>)> = Vec::new();
    let mut event_chars = PROJECTED_EVENT_TOTAL_CHARS;
    let mut truncated = text_cut;
    'events: for run in &runs {
        for (kind, event) in [
            ("hover", run.style.hover.as_ref()),
            ("click", run.style.click.as_ref()),
        ] {
            let Some(event) = event else { continue };
            if seen
                .iter()
                .any(|(seen_kind, seen)| *seen_kind == kind && Arc::ptr_eq(seen, event))
            {
                continue;
            }
            seen.push((kind, event.clone()));
            if events.len() == PROJECTED_EVENTS || event_chars == 0 {
                truncated = true;
                break 'events;
            }
            events.push(chat_event(
                language,
                kind,
                event,
                &mut event_chars,
                &mut truncated,
            ));
        }
    }
    json!({"text": text, "style": {"color": color}, "events": events, "truncated": truncated})
}

/// One hover/click event of a chat component: its action and payload rendered to text. Only the
/// payload shapes the client can name are converted (a `show_text` component through the language
/// table, an item by id/count, an entity by name or type); anything else is `"unreadable": true`
/// with no serialised JSON, so an arbitrary payload is neither rendered into nor able to inflate
/// the observation.
fn chat_event(
    language: &crate::ui::text::Language,
    kind: &str,
    event: &Value,
    chars: &mut usize,
    truncated: &mut bool,
) -> Value {
    let action = event
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let payload = event
        .get("value")
        .or_else(|| event.get("contents"))
        .unwrap_or(event);
    let named = match action {
        "show_text" => language.plain(payload).ok(),
        "show_item" => payload.get("id").and_then(Value::as_str).map(|id| {
            match payload.get("count").and_then(Value::as_i64) {
                Some(count) => format!("{id} x{count}"),
                None => id.to_owned(),
            }
        }),
        "show_entity" => payload
            .get("name")
            .and_then(|name| language.plain(name).ok())
            .or_else(|| {
                payload
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }),
        _ => payload
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                event
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| event.get("url").and_then(Value::as_str).map(str::to_owned)),
    };
    let Some(named) = named else {
        *truncated = true;
        return json!({"kind": kind, "action": action, "value": Value::Null, "unreadable": true});
    };
    let (value, cut) = bounded_chars(&named, PROJECTED_EVENT_CHARS.min(*chars));
    *chars -= value.chars().count();
    *truncated |= cut;
    json!({"kind": kind, "action": action, "value": value})
}

#[cfg(test)]
mod chat_component_tests {
    use super::*;
    use serde_json::json;

    fn language() -> crate::ui::text::Language {
        crate::ui::text::Language {
            entries: std::collections::BTreeMap::from([
                ("chat.square_brackets".to_owned(), "[%s]".to_owned()),
                ("pack.nameAndSource".to_owned(), "%s (%s)".to_owned()),
                ("pack.source.world".to_owned(), "world".to_owned()),
            ]),
        }
    }

    /// `/datapack list` sends one line per group; its entry is a bracketed coloured link whose
    /// hover carries the pack title, a newline and the `pack.mcmeta` description
    /// (`chat_link`), which `recent_chat` alone discards.
    #[test]
    fn chat_components_keep_the_datapack_hover_description() {
        let component = json!({
            "translate": "chat.square_brackets",
            "with": [{
                "translate": "pack.nameAndSource",
                "with": [{"text": "hoverprobe"}, {"translate": "pack.source.world"}],
                "color": "gray"
            }],
            "color": "green",
            "insertion": "hoverprobe",
            "hover_event": {"action": "show_text", "value": {"text": "", "extra": [
                {"text": "hoverprobe"}, {"text": "\n"}, {"text": "HoverProbeDescription"}
            ]}}
        });
        let projected = chat_component_projection(&language(), &component);
        assert_eq!(projected["text"], json!("[hoverprobe (world)]"));
        assert_eq!(projected["style"]["color"], json!("#55ff55"));
        assert_eq!(
            projected["events"],
            json!([{"kind": "hover", "action": "show_text",
                    "value": "hoverprobe\nHoverProbeDescription"}])
        );
    }

    #[test]
    fn chat_components_keep_click_payloads_and_report_unflattenable_lines() {
        let click = chat_component_projection(
            &language(),
            &json!({"text": "run", "click_event": {"action": "run_command", "command": "/datapack list"}}),
        );
        assert_eq!(click["text"], json!("run"));
        assert_eq!(click["style"]["color"], Value::Null);
        assert_eq!(
            click["events"],
            json!([{"kind": "click", "action": "run_command", "value": "/datapack list"}])
        );
        let selector = chat_component_projection(&language(), &json!({"selector": "@s"}));
        assert!(selector["text"]["error"].is_string());
        assert_eq!(selector["events"], json!([]));
        assert_eq!(selector["truncated"], json!(false));
    }

    /// An inherited event is one allocation repeated on every run: it is converted once, and the
    /// inherited runs do not count against the distinct-event cap.
    #[test]
    fn chat_components_convert_an_inherited_event_once() {
        let mut extra: Vec<Value> = (0..50).map(|i| json!({"text": format!("w{i} ")})).collect();
        extra.push(
            json!({"text": "link", "click_event": {"action": "run_command",
                                                          "command": "/run 1"}}),
        );
        let projected = chat_component_projection(
            &language(),
            &json!({"text": "", "hover_event": {"action": "show_text", "value": {"text": "tip"}},
                    "extra": extra}),
        );
        assert_eq!(
            projected["events"],
            json!([
                {"kind": "hover", "action": "show_text", "value": "tip"},
                {"kind": "click", "action": "run_command", "value": "/run 1"},
            ])
        );
        assert_eq!(projected["truncated"], json!(false));
    }

    /// The per-line caps: at most 64 distinct events, at most 4096 event characters, and the
    /// line text at most 512 characters; each cut sets `truncated`.
    #[test]
    fn chat_components_bound_events_text_and_total_volume() {
        let mut extra: Vec<Value> = (0..70)
            .map(|i| json!({"text": format!("l{i} "),
                            "click_event": {"action": "run_command", "command": format!("/cmd {i}")}}))
            .collect();
        let capped =
            chat_component_projection(&language(), &json!({"text": "", "extra": extra.clone()}));
        assert_eq!(capped["events"].as_array().unwrap().len(), PROJECTED_EVENTS);
        assert_eq!(capped["truncated"], json!(true));

        extra = (0..40)
            .map(|i| json!({"text": " ",
                            "hover_event": {"action": "show_text", "value": {"text": "y".repeat(200) + &i.to_string()}}}))
            .collect();
        let budgeted = chat_component_projection(&language(), &json!({"text": "", "extra": extra}));
        let chars: usize = budgeted["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["value"].as_str().unwrap_or_default().chars().count())
            .sum();
        assert_eq!(chars, PROJECTED_EVENT_TOTAL_CHARS);
        assert_eq!(budgeted["truncated"], json!(true));

        let long = chat_component_projection(&language(), &json!({"text": "z".repeat(600)}));
        assert_eq!(
            long["text"].as_str().unwrap().chars().count(),
            PROJECTED_TEXT_CHARS
        );
        assert_eq!(long["truncated"], json!(true));
    }

    /// A payload the client cannot name is marked unreadable instead of serialising arbitrary
    /// JSON into the observation (the old fallback was `Value::to_string`).
    #[test]
    fn chat_components_do_not_serialise_an_unknown_payload() {
        let projected = chat_component_projection(
            &language(),
            &json!({"text": "x", "click_event": {"action": "custom_action",
                                                  "value": {"nested": [1, 2, 3]}}}),
        );
        assert_eq!(
            projected["events"],
            json!([{"kind": "click", "action": "custom_action", "value": Value::Null,
                    "unreadable": true}])
        );
        assert_eq!(projected["truncated"], json!(true));
        assert!(!projected.to_string().contains("nested"));
    }
    /// COMMAND-SELECTOR-PERMISSION-SYNC: the automation surface carries the permission level the
    /// server granted, so `@s` completion can be asserted instead of inferred; `null` before the
    /// permission packet arrives (never a made-up 0, which is "not an operator" and would pass).
    #[test]
    fn observation_carries_the_received_permission_level() {
        let mut session = Session::new_mode("command-permission-test".into(), false);
        assert_eq!(
            session.minecraft_observation()["command"]["permission_level"],
            serde_json::Value::Null
        );
        session.player.permission_level = Some(2);
        assert_eq!(
            session.minecraft_observation()["command"]["permission_level"],
            serde_json::json!(2)
        );
        session.player.permission_level = Some(0);
        assert_eq!(
            session.minecraft_observation()["command"]["permission_level"],
            serde_json::json!(0)
        );
    }
}
