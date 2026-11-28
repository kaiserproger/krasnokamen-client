//! Bounded entity tools use received identity/state and the ordinary player action path.
use super::{Outcome, lifecycle};
use crate::{
    api::InputIntent,
    entities::{Entity, Handle, Metadata},
    player::{Bounds, InteractionIntent},
    protocol::{Result, content::Content},
    session::{EntityInteraction, Session},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) const SUPPORTED_TOOLS: &[&str] = &[
    "minecraft_list_entities",
    "minecraft_wait_for_visible_entity",
    "minecraft_wait_for_entity_motion",
    "minecraft_wait_for_entity_removed",
    "minecraft_wait_for_health_below",
    "minecraft_approach_entity",
    "minecraft_interact_entity",
    "minecraft_attack_entity_once",
    "minecraft_attack_entity_until_drop_collected",
];

#[derive(Clone)]
struct Identity {
    id: i32,
    uuid: String,
    kind: String,
    handle: Option<Handle>,
}
impl Identity {
    fn capture(entity: &Entity) -> Self {
        Self {
            id: entity.handle.network_id,
            uuid: entity.uuid.clone(),
            kind: entity.type_name.clone(),
            handle: Some(entity.handle),
        }
    }
    fn lookup<'a>(&self, session: &'a Session) -> Option<&'a Entity> {
        session.entities.get(self.id).filter(|entity| {
            entity.uuid == self.uuid
                && entity.type_name == self.kind
                && self.handle.is_none_or(|handle| entity.handle == handle)
        })
    }
    fn value(&self) -> Value {
        json!({"entity_id":self.id,"entity_uuid":self.uuid,"entity_type":self.kind})
    }
}
struct Motion {
    origin: [f64; 3],
    lowest_y: f64,
    horizontal: f64,
    rise: f64,
    speed: f64,
    yaw_delta: f64,
    minimum_distance: f64,
    minimum_rise: f64,
    revision: u64,
}
struct Movement {
    last_tick: Option<u64>,
    detour: i32,
    preferred: i32,
    colliders: Vec<Bounds>,
}
impl Default for Movement {
    fn default() -> Self {
        Self {
            last_tick: None,
            detour: 0,
            preferred: 1,
            colliders: Vec::new(),
        }
    }
}
impl Movement {
    fn step(&mut self, session: &mut Session, point: [f64; 3]) -> Result<()> {
        if self.last_tick == Some(session.client_tick) {
            return Ok(());
        }
        self.last_tick = Some(session.client_tick);
        let next = lifecycle::pickup_step(
            session,
            point,
            self.detour,
            self.preferred,
            &mut self.colliders,
        )?;
        if self.detour == 0 && next != 0 {
            self.preferred = -next
        }
        self.detour = next;
        Ok(())
    }
}
enum Wait {
    Visible {
        kind: String,
        radius: f64,
        version: Option<(u64, u64)>,
    },
    Motion {
        identity: Identity,
        motion: Motion,
    },
    Removed(Identity),
    Health(f64),
    Approach {
        identity: Identity,
        movement: Movement,
    },
    Attack {
        identity: Identity,
        health: Option<f32>,
        strength: f32,
    },
    Collect {
        identity: Identity,
        item: String,
        count: i64,
        before: i64,
        started: bool,
        removed: bool,
        saw_drop: bool,
        last_position: [f64; 3],
        last_attack: Option<u64>,
        movement: Movement,
    },
}
pub(super) struct Task {
    deadline: Instant,
    epochs: (u64, u64),
    wait: Wait,
}
fn content(session: &Session) -> Result<&Content> {
    if session.phase != "play" || !session.player.pose_known {
        return Err("client is not in play".into());
    }
    session
        .content
        .as_ref()
        .ok_or_else(|| "client content not configured".into())
}
fn number(args: &Value, key: &str, default: Option<f64>, min: f64, max: f64) -> Result<f64> {
    let value = args
        .get(key)
        .map(Value::as_f64)
        .unwrap_or(default)
        .filter(|value| value.is_finite() && (min..=max).contains(value));
    value.ok_or_else(|| format!("{key} must be a number between {min} and {max}"))
}
fn integer(args: &Value, key: &str, default: Option<i64>, min: i64, max: i64) -> Result<i64> {
    args.get(key)
        .map(Value::as_i64)
        .unwrap_or(default)
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| format!("{key} must be an integer between {min} and {max}"))
}
fn text<'a>(args: &'a Value, key: &str, max: usize) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= max)
        .ok_or_else(|| format!("{key} must be a nonempty string of at most {max} bytes"))
}
fn identity(
    session: &Session,
    args: &Value,
    fenced: bool,
    require_present: bool,
) -> Result<Identity> {
    let id = integer(args, "entity_id", None, 0, i32::MAX as i64)? as i32;
    let observed = session.entities.get(id);
    let result = if fenced {
        let uuid = uuid::Uuid::parse_str(text(args, "entity_uuid", 36)?)
            .map_err(|_| "invalid entity UUID")?
            .to_string();
        let kind = text(args, "entity_type", 128)?.to_owned();
        Identity {
            id,
            uuid,
            kind,
            handle: observed.map(|entity| entity.handle),
        }
    } else {
        Identity::capture(observed.ok_or("entity is not client-visible")?)
    };
    if require_present && result.lookup(session).is_none() {
        return Err("entity identity changed or is not client-visible".into());
    }
    Ok(result)
}
fn health(session: &Session, handle: Handle) -> Result<Option<f32>> {
    Ok(
        match session
            .entities
            .received_metadata(handle, "DATA_HEALTH_ID")?
        {
            Some(Metadata::Float(value)) => Some(*value),
            None => None,
            _ => return Err("received entity health serializer mismatch".into()),
        },
    )
}

fn received_baby(
    supported: Option<bool>,
    metadata: Option<&Metadata>,
) -> Result<(&'static str, Option<bool>)> {
    match (supported, metadata) {
        (None, _) => Ok(("unknown_schema", None)),
        (Some(false), _) => Ok(("unsupported", None)),
        (Some(true), None) => Ok(("missing", None)),
        (Some(true), Some(Metadata::Bool(value))) => Ok(("received", Some(*value))),
        (Some(true), Some(_)) => Err("received entity baby serializer mismatch".into()),
    }
}

// The binding is a cached presentation decision, not evidence of a rendered frame.
fn list_entity_value(session: &Session, entity: &Entity) -> Result<Value> {
    let models = session
        .entities
        .models_ref()
        .ok_or("entity models not activated")?;
    let supported = models
        .schemas
        .get(&entity.type_name)
        .map(|schema| schema.accessors.contains_key("DATA_BABY_ID"));
    let metadata = session
        .entities
        .received_metadata(entity.handle, "DATA_BABY_ID")?;
    let (baby_status, baby) = received_baby(supported, metadata)?;
    let (rig_status, rig, rig_error) = match entity.binding.as_ref() {
        None => ("pending", None, None),
        Some(Ok(binding)) => ("resolved", Some(binding.rig.as_str()), None),
        Some(Err(error)) => ("error", None, Some(error.as_str())),
    };
    let mut value = entity_value(session, entity)?;
    let walk = entity
        .source
        .as_ref()
        .and_then(|source| source.living.as_ref());
    extend(
        value.as_object_mut().unwrap(),
        json!({
            "received_metadata": entity.metadata,
            "passenger_ids": entity.passenger_ids,
            "received_baby": baby,
            "received_baby_status": baby_status,
            "cached_rig": rig,
            "cached_rig_status": rig_status,
            "walk_position": walk.map(|living| living.walk.position(1.)),
            "walk_speed": walk.map(|living| living.walk.speed(1.)),
            "cached_rig_error": rig_error
        }),
    );
    // The falling-block automation contract (restored from 13f1f28b, which the stage0 merge-drift
    // repair 54b79f73 dropped): the sand gate reads both poses and the presentation tick to prove
    // that a frozen block is drawn at its previous predicted pose while the client steps ticks.
    if entity.type_name == "minecraft:falling_block" {
        value["predicted_position"] = json!(entity.transform.position);
        value["presented_position"] = json!(
            entity
                .presented_transform(session.entities.frame_tick, session.entities.frame_partial)
                .position
        );
        value["predicted_velocity"] =
            json!(entity.physical.falling_velocity.unwrap_or(entity.velocity));
        value["presentation_tick"] = json!(session.world_tick);
    }
    Ok(value)
}
fn extend(object: &mut serde_json::Map<String, Value>, value: Value) {
    if let Value::Object(fields) = value {
        object.extend(fields);
    }
}
fn yaw_delta(entity: &Entity) -> f64 {
    if entity.velocity[0].hypot(entity.velocity[2]) > 0.01 {
        let movement_yaw = (-entity.velocity[0]).atan2(entity.velocity[2]).to_degrees();
        ((f64::from(entity.transform.yaw) - movement_yaw + 180.).rem_euclid(360.) - 180.).abs()
    } else {
        180.
    }
}
fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum()
}
fn entity_value(session: &Session, entity: &Entity) -> Result<Value> {
    let flags = session
        .entities
        .received_metadata(entity.handle, "DATA_SHARED_FLAGS_ID")?
        .and_then(Metadata::int);
    let bounds = session
        .entities
        .entity_bounds(entity.handle, session.world_tick)?;
    let mut value = Identity::capture(entity).value();
    let object = value.as_object_mut().unwrap();
    extend(
        object,
        json!({"x":entity.position[0],"y":entity.position[1],"z":entity.position[2],
        "yaw":entity.transform.yaw,"pitch":entity.transform.pitch,
        "distance":distance_squared(entity.position, session.player.position).sqrt(),
        "local_player":entity.handle.network_id == session.player.entity_id,
        "on_ground":entity.on_ground,"crouching":flags.map(|flags| flags & 2 != 0),
        "sprinting":flags.map(|flags| flags & 8 != 0),"swimming":flags.map(|flags| flags & 16 != 0),
        "bounding_box":{"min_x":bounds.min[0],"min_y":bounds.min[1],"min_z":bounds.min[2],
            "max_x":bounds.max[0],"max_y":bounds.max[1],"max_z":bounds.max[2]},
        "velocity":{"x":entity.velocity[0],"y":entity.velocity[1],"z":entity.velocity[2]},
        "generation":entity.handle.generation,"state_origin":"received"}),
    );
    if let Some(value) = health(session, entity.handle)? {
        object.insert("health".into(), json!(value));
    }
    if entity.type_name == "minecraft:item"
        && let Some(Metadata::Item(stack)) = session
            .entities
            .received_metadata(entity.handle, "DATA_ITEM")?
    {
        let item = if stack.empty() {
            "minecraft:air"
        } else {
            content(session)?
                .item_names
                .get(&stack.id)
                .ok_or("unknown received entity item")?
        };
        object.insert("item".into(), json!({"item_id":item,"count":stack.count}));
    }
    Ok(value)
}
/// Aims at any part of the target's box whose ordinary raycast resolves to it.
/// `Some(reason)` is a typed refusal (out of reach / occluded), never a stale identity.
fn aim_entity(session: &mut Session, handle: Handle) -> Result<Option<String>> {
    session.aim_at_entity(handle, true)
}
/// Eye-to-box distance is the vanilla entity-interaction metric, not feet-to-feet.
fn in_reach(session: &Session, handle: Handle) -> Result<bool> {
    let bounds = session.entities.entity_bounds(handle, session.world_tick)?;
    let eye = session.player.eye_position();
    let nearest: [f64; 3] =
        std::array::from_fn(|axis| eye[axis].clamp(bounds.min[axis], bounds.max[axis]));
    let reach = session
        .player
        .attribute("minecraft:entity_interaction_range");
    Ok(distance_squared(nearest, eye) <= reach * reach)
}
fn attack(session: &mut Session, handle: Handle) -> Result<bool> {
    if aim_entity(session, handle)?.is_some() {
        return Ok(false);
    }
    Ok(dispatch_attack(session, handle)?.is_ok())
}
/// `Err(reason)` is the precise, non-dispatch cause; both causes keep the
/// `ordinary entity attack was not dispatched` prefix that log greps match.
fn dispatch_attack(
    session: &mut Session,
    handle: Handle,
) -> Result<std::result::Result<(), String>> {
    const PREFIX: &str = "ordinary entity attack was not dispatched";
    let result = match session.interact_entity(handle, InteractionIntent::Attack)? {
        EntityInteraction::Dispatched(result) => result,
        EntityInteraction::CrosshairMismatch(under) => {
            let requested = session.entities.resolve(handle)?;
            return Ok(Err(format!(
                "{PREFIX}: crosshair target at the swing is not the requested entity {} ({}); under crosshair: {under}",
                handle.network_id, requested.type_name
            )));
        }
    };
    if result["started"]
        .as_bool()
        .ok_or("ordinary entity attack omitted started fact")?
    {
        return Ok(Ok(()));
    }
    let refusal = result["refusal"]
        .as_str()
        .ok_or("ordinary entity attack not started without a refusal reason")?;
    Ok(Err(format!("{PREFIX}: {refusal}")))
}
fn inventory_count(session: &Session, item: &str) -> Result<i64> {
    let content = content(session)?;
    let mut count = 0;
    for slot in 5..46 {
        let stack = session
            .inventory
            .received_player_slot(slot)?
            .ok_or("player inventory slot not received")?;
        if !stack.empty()
            && content
                .item_names
                .get(&stack.id)
                .is_some_and(|name| name == item)
        {
            count += i64::from(stack.count);
        }
    }
    Ok(count)
}
fn collection_value(
    session: &Session,
    identity: &Identity,
    item: &str,
    count: i64,
    started: bool,
    removed: bool,
    saw_drop: bool,
    collected: bool,
) -> Result<Value> {
    let mut result = identity.value();
    let selected = session
        .inventory
        .received_player_slot(36 + u16::from(session.inventory.selected_slot))?
        .ok_or("selected player inventory slot not received")?;
    let name = if selected.empty() {
        "minecraft:air"
    } else {
        content(session)?
            .item_names
            .get(&selected.id)
            .ok_or("unknown selected item")?
    };
    extend(
        result.as_object_mut().unwrap(),
        json!({"expected_drop_item_id":item,"expected_drop_count":count,
        "attack_started":started,"entity_removed":removed,"saw_drop":saw_drop,"pickup_restored":collected,
        "selected_item_id":name,"selected_item_count":selected.count}),
    );
    Ok(result)
}

pub(super) fn visible_item(session: &Session, item: &str, origin: [i32; 3]) -> Result<bool> {
    Ok(session
        .entities
        .nearest_visible_item(item, origin, content(session)?, session.world_tick)?
        .is_some())
}
/// A cursor opts into network-id order; ordinary calls retain nearest-first order.
fn entity_page<'a>(
    entities: impl Iterator<Item = (f64, i32, &'a str)>,
    radius: f64,
    limit: usize,
    kind: Option<&str>,
    paged: bool,
    after: Option<i32>,
) -> (Vec<(f64, i32)>, usize, usize) {
    let mut page = Vec::with_capacity(limit + 1);
    let mut total = 0;
    let mut remaining = 0;
    for (distance, id, entity_kind) in entities {
        if distance > radius * radius || kind.is_some_and(|kind| kind != entity_kind) {
            continue;
        }
        total += 1;
        if after.is_some_and(|after| id <= after) {
            continue;
        }
        remaining += 1;
        let key = if paged { f64::from(id) } else { distance };
        let index = page.partition_point(|other: &(f64, i32)| *other < (key, id));
        if index < limit {
            page.insert(index, (key, id));
            if page.len() > limit {
                page.pop();
            }
        }
    }
    (page, total, remaining)
}

pub(super) fn start(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Result<Option<Outcome<Task>>> {
    if !SUPPORTED_TOOLS.contains(&name) {
        return Ok(None);
    }
    content(session)?;
    let default = if matches!(
        name,
        "minecraft_approach_entity" | "minecraft_attack_entity_until_drop_collected"
    ) {
        30.
    } else {
        8.
    };
    // A writer action that must outlive the lease idle TTL (120 s) needs a bound above it; the
    // catalogue declares the same range for this one tool. Every other action stays at 120 s.
    let maximum = if name == "minecraft_approach_entity" {
        300.
    } else {
        120.
    };
    let seconds = number(args, "timeout_seconds", Some(default), 0.1, maximum)?;
    let wait = match name {
        "minecraft_list_entities" => {
            let radius = number(args, "radius", Some(32.), 0., 128.)?;
            let limit = integer(args, "limit", Some(128), 1, 512)? as usize;
            let kind = args
                .get("entity_type")
                .map(|_| text(args, "entity_type", 128))
                .transpose()?;
            let cursor = args
                .get("cursor")
                .map(|value| value.as_str().ok_or("invalid_cursor"))
                .transpose()?;
            let after = cursor
                .filter(|value| !value.is_empty())
                .map(str::parse::<i32>)
                .transpose()
                .map_err(|_| "invalid_cursor")?;
            let (page, total, remaining) = entity_page(
                session.entities.received_entities().map(|entity| {
                    (
                        distance_squared(entity.position, session.player.position),
                        entity.handle.network_id,
                        entity.type_name.as_str(),
                    )
                }),
                radius,
                limit,
                kind,
                cursor.is_some(),
                after,
            );
            let next_cursor = (cursor.is_some() && remaining > page.len())
                .then(|| page.last().unwrap().1.to_string());
            let entities = page
                .iter()
                .map(|(_, id)| list_entity_value(session, session.entities.get(*id).unwrap()))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Some(Outcome::Complete(
                json!({"in_play":true,"radius":radius,"visible_count":total,
                "game_time":session.game_time(),"entities":entities,
                "truncated":remaining > limit,"next_cursor":next_cursor}),
            )));
        }
        "minecraft_wait_for_visible_entity" => Wait::Visible {
            kind: text(args, "entity_type", 128)?.into(),
            radius: number(args, "radius", Some(32.), 0., 128.)?,
            version: None,
        },
        "minecraft_wait_for_entity_removed" => Wait::Removed(identity(session, args, true, false)?),
        "minecraft_wait_for_entity_motion" => {
            let identity = identity(session, args, true, true)?;
            let entity = identity.lookup(session).unwrap();
            Wait::Motion {
                identity: identity.clone(),
                motion: Motion {
                    origin: entity.position,
                    lowest_y: entity.position[1],
                    horizontal: 0.,
                    rise: 0.,
                    speed: entity.velocity[0].hypot(entity.velocity[2]),
                    yaw_delta: yaw_delta(entity),
                    minimum_distance: number(
                        args,
                        "minimum_horizontal_distance",
                        Some(0.01),
                        0.001,
                        128.,
                    )?,
                    minimum_rise: number(args, "minimum_vertical_rise", Some(0.), 0., 128.)?,
                    revision: entity.revision,
                },
            }
        }
        "minecraft_wait_for_health_below" => {
            Wait::Health(number(args, "health", None, 0.001, 2048.)?)
        }
        "minecraft_approach_entity" => Wait::Approach {
            identity: identity(session, args, false, true)?,
            movement: Movement::default(),
        },
        "minecraft_interact_entity" => {
            let identity = identity(session, args, true, true)?;
            let hand_name = args
                .get("hand")
                .and_then(Value::as_str)
                .unwrap_or("main_hand");
            let hand = match hand_name {
                "main_hand" => 0,
                "off_hand" => 1,
                _ => return Err("invalid entity interaction hand".into()),
            };
            let handle = identity.handle.unwrap();
            if let Some(reason) = aim_entity(session, handle)? {
                return Err(reason);
            }
            let observed = match session.interact_entity(handle, InteractionIntent::Use { hand })? {
                EntityInteraction::Dispatched(observed) => observed,
                EntityInteraction::CrosshairMismatch(_) => {
                    return Err("ordinary raycast does not target requested entity".into());
                }
            };
            // The executor owns the local interaction result. Dispatch is not server success.
            let mut result = identity.value();
            let object = result.as_object_mut().unwrap();
            object.insert("hand".into(), json!(hand_name));
            object.insert("dispatched".into(), json!(true));
            for key in ["result", "consumes_action", "hit_x", "hit_y", "hit_z"] {
                object.insert(
                    key.into(),
                    observed
                        .get(key)
                        .ok_or_else(|| format!("ordinary entity interaction omitted {key}"))?
                        .clone(),
                );
            }
            return Ok(Some(Outcome::Complete(result)));
        }
        "minecraft_attack_entity_once" => {
            let identity = identity(session, args, true, true)?;
            let handle = identity.handle.unwrap();
            let health = health(session, handle)?;
            let strength = session.player.attack_strength(0.);
            if let Some(reason) = aim_entity(session, handle)? {
                return Err(reason);
            }
            dispatch_attack(session, handle)??;
            Wait::Attack {
                identity,
                health,
                strength,
            }
        }
        "minecraft_attack_entity_until_drop_collected" => {
            let identity = identity(session, args, false, true)?;
            let last_position = identity.lookup(session).unwrap().position;
            let item = text(args, "expected_drop_item_id", 128)?.to_owned();
            let before = inventory_count(session, &item)?;
            Wait::Collect {
                identity,
                item,
                count: integer(args, "expected_drop_count", None, 1, 64)?,
                before,
                started: false,
                removed: false,
                saw_drop: false,
                last_position,
                last_attack: None,
                movement: Movement::default(),
            }
        }
        _ => unreachable!(),
    };
    let mut task = Task {
        deadline: Instant::now() + Duration::from_secs_f64(seconds),
        epochs: session.context_epochs(),
        wait,
    };
    match task.on_event(session) {
        Ok(Some(value)) => Ok(Some(Outcome::Complete(value))),
        Ok(None) => Ok(Some(Outcome::Pending(task))),
        Err(error) => {
            let _ = task.cancel(session);
            Err(error)
        }
    }
}
impl Task {
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }
    pub(super) fn cancel(&mut self, session: &mut Session) -> Result<()> {
        if matches!(self.wait, Wait::Approach { .. } | Wait::Collect { .. }) {
            lifecycle::clear_pickup(session)?;
        }
        Ok(())
    }
    pub(super) fn on_event(&mut self, session: &mut Session) -> Result<Option<Value>> {
        match self.evaluate(session) {
            Ok(value) => Ok(value),
            Err(error) => {
                let _ = self.cancel(session);
                Err(error)
            }
        }
    }
    fn evaluate(&mut self, session: &mut Session) -> Result<Option<Value>> {
        if session.context_epochs() != self.epochs {
            self.cancel(session)?;
            return Err("entity action context changed".into());
        }
        content(session)?;
        let expired = Instant::now() >= self.deadline;
        let result = match &mut self.wait {
            Wait::Visible {
                kind,
                radius,
                version,
            } => {
                let current = (session.entities.revision, session.player.pose_revision);
                if *version == Some(current) && !expired {
                    return Ok(None);
                }
                *version = Some(current);
                let nearest = session
                    .entities
                    .received_entities()
                    .filter(|entity| {
                        entity.type_name == *kind
                            && entity.handle.network_id != session.player.entity_id
                    })
                    .filter_map(|entity| {
                        let distance = distance_squared(entity.position, session.player.position);
                        (distance <= *radius * *radius).then_some((entity, distance))
                    })
                    .min_by(|a, b| {
                        a.1.total_cmp(&b.1)
                            .then(a.0.handle.network_id.cmp(&b.0.handle.network_id))
                    });
                if let Some((entity, _)) = nearest {
                    let mut result = entity_value(session, entity)?;
                    result["matched"] = json!(true);
                    Some(result)
                } else {
                    None
                }
            }
            Wait::Motion { identity, motion } => {
                let entity = identity
                    .lookup(session)
                    .ok_or("entity identity left client-visible state before motion matched")?;
                if entity.revision == motion.revision && !expired {
                    return Ok(None);
                }
                motion.revision = entity.revision;
                motion.horizontal = motion.horizontal.max(
                    (entity.position[0] - motion.origin[0])
                        .hypot(entity.position[2] - motion.origin[2]),
                );
                motion.lowest_y = motion.lowest_y.min(entity.position[1]);
                motion.rise = motion.rise.max(entity.position[1] - motion.lowest_y);
                motion.speed = motion
                    .speed
                    .max(entity.velocity[0].hypot(entity.velocity[2]));
                motion.yaw_delta = motion.yaw_delta.min(yaw_delta(entity));
                if motion.horizontal >= motion.minimum_distance
                    && motion.rise >= motion.minimum_rise
                {
                    let mut result = identity.value();
                    extend(
                        result.as_object_mut().unwrap(),
                        json!({"matched":true,"end_x":entity.position[0],"end_y":entity.position[1],"end_z":entity.position[2],
                        "horizontal_distance":motion.horizontal,"vertical_rise":motion.rise,"max_horizontal_speed":motion.speed,
                        "minimum_yaw_delta":motion.yaw_delta}),
                    );
                    Some(result)
                } else {
                    None
                }
            }
            Wait::Removed(identity) => {
                if identity.lookup(session).is_none() {
                    let mut result = identity.value();
                    result["removed"] = json!(true);
                    Some(result)
                } else {
                    None
                }
            }
            Wait::Health(threshold) => session
                .player
                .health
                .filter(|health| f64::from(*health) < *threshold)
                .map(|health| json!({"matched":true,"health":health,"threshold":threshold})),
            Wait::Approach { identity, movement } => {
                if let Some(entity) = identity.lookup(session) {
                    let point = entity.position;
                    let handle = entity.handle;
                    let reached = in_reach(session, handle)?;
                    if reached || expired {
                        let mut result = identity.value();
                        result["in_reach"] = json!(reached);
                        // `in_reach` is distance only; occlusion is reported separately so a
                        // caller never has to discover a blocked line by failing an interaction.
                        match session.aim_at_entity(handle, false)? {
                            None => result["targetable"] = json!(true),
                            Some(reason) => {
                                result["targetable"] = json!(false);
                                result["blocked_reason"] = json!(reason);
                            }
                        }
                        Some(result)
                    } else {
                        movement.step(session, point)?;
                        None
                    }
                } else {
                    return Err(
                        "entity identity left client-visible state while approaching".into(),
                    );
                }
            }
            Wait::Attack {
                identity,
                health: before,
                strength,
            } => {
                let entity = identity.lookup(session);
                let after = entity
                    .map(|entity| health(session, entity.handle))
                    .transpose()?
                    .flatten();
                let removed = entity.is_none();
                if removed
                    || before
                        .zip(after)
                        .is_some_and(|(before, after)| after < before)
                {
                    let mut result = identity.value();
                    let object = result.as_object_mut().unwrap();
                    extend(
                        object,
                        json!({"dispatched":true,"confirmed":true,"removed":removed,"attack_strength_before":strength}),
                    );
                    if let Some(before) = before {
                        object.insert("health_before".into(), json!(before));
                    }
                    if let Some(after) = after {
                        object.insert("health_after".into(), json!(after));
                    }
                    Some(result)
                } else {
                    None
                }
            }
            Wait::Collect {
                identity,
                item,
                count,
                before,
                started,
                removed,
                saw_drop,
                last_position,
                last_attack,
                movement,
            } => {
                if let Some(entity) = identity.lookup(session) {
                    *last_position = entity.position;
                } else {
                    *removed = true
                }
                let near = last_position.map(|value| value.floor() as i32);
                let drop = session.entities.nearest_visible_item(
                    item,
                    near,
                    content(session)?,
                    session.world_tick,
                )?;
                *saw_drop |= drop.is_some();
                let collected = inventory_count(session, item)? >= *before + *count;
                if (*removed && collected) || expired {
                    Some(collection_value(
                        session, identity, item, *count, *started, *removed, *saw_drop, collected,
                    )?)
                } else if !*removed {
                    if session.player.health.is_some_and(|health| health <= 0.) {
                        return Err("entity attack interrupted because the player died".into());
                    }
                    movement.step(session, *last_position)?;
                    if session.player.attack_strength(0.) >= 0.9
                        && *last_attack != Some(session.client_tick)
                        && distance_squared(*last_position, session.player.position) <= 9.
                        && attack(session, identity.handle.unwrap())?
                    {
                        *started = true;
                        *last_attack = Some(session.client_tick);
                    }
                    None
                } else {
                    if let Some(point) = drop {
                        movement.step(session, point)?;
                        // Pickups require entering the drop, not stopping two blocks away.
                        session.input(InputIntent::Key {
                            key: "forward".into(),
                            pressed: true,
                        })?;
                    } else {
                        lifecycle::clear_pickup(session)?;
                    }
                    None
                }
            }
        };
        if result.is_some() {
            self.cancel(session)?;
        }
        if result.is_none() && expired {
            self.cancel(session)?;
            return Err("entity wait timed out without its received-state predicate".into());
        }
        Ok(result)
    }
}

#[cfg(test)]
mod observation_tests {
    use super::*;

    #[test]
    fn entity_census_filters_before_paging_and_preserves_distant_residents() {
        let entities = [
            (1., 1, "minecraft:item"),
            (100., 9, "minecraft:villager"),
            (4., 3, "minecraft:sheep"),
            (9., 7, "minecraft:villager"),
            (16000., 5, "minecraft:villager"),
            (17000., 11, "minecraft:villager"),
        ];
        let (first, total, remaining) = entity_page(
            entities.into_iter(),
            128.,
            2,
            Some("minecraft:villager"),
            true,
            None,
        );
        assert_eq!(first.iter().map(|row| row.1).collect::<Vec<_>>(), [5, 7]);
        assert_eq!((total, remaining), (3, 3));
        let (last, total, remaining) = entity_page(
            entities.into_iter(),
            128.,
            2,
            Some("minecraft:villager"),
            true,
            Some(7),
        );
        assert_eq!(last.iter().map(|row| row.1).collect::<Vec<_>>(), [9]);
        assert_eq!((total, remaining), (3, 1));
    }

    #[test]
    fn entity_census_cursor_order_survives_motion_and_packet_order() {
        let entities = [
            (1., 9, "minecraft:villager"),
            (100., 5, "minecraft:villager"),
            (81., 7, "minecraft:villager"),
        ];
        let (page, _, _) = entity_page(entities.into_iter(), 128., 2, None, true, Some(5));
        assert_eq!(page.iter().map(|row| row.1).collect::<Vec<_>>(), [7, 9]);
        let (nearest, _, _) = entity_page(entities.into_iter(), 128., 2, None, false, None);
        assert_eq!(nearest.iter().map(|row| row.1).collect::<Vec<_>>(), [9, 7]);
    }

    #[test]
    fn received_baby_distinguishes_absent_and_false() {
        assert_eq!(received_baby(None, None).unwrap(), ("unknown_schema", None));
        assert_eq!(
            received_baby(Some(false), None).unwrap(),
            ("unsupported", None)
        );
        assert_eq!(received_baby(Some(true), None).unwrap(), ("missing", None));
        assert_eq!(
            received_baby(Some(true), Some(&Metadata::Bool(false))).unwrap(),
            ("received", Some(false))
        );
        assert_eq!(
            received_baby(Some(true), Some(&Metadata::Bool(true))).unwrap(),
            ("received", Some(true))
        );
        assert!(received_baby(Some(true), Some(&Metadata::Float(1.0))).is_err());
    }
}

#[cfg(test)]
mod attack_diag_tests {
    use super::*;
    use crate::{
        player::Hit,
        protocol::{Reader, Writer},
        session::{
            entity_aim_tests::{VILLAGER, session},
            mining_start_tests::connect,
        },
    };
    use std::{collections::BTreeMap, sync::Arc};

    const PREFIX: &str = "ordinary entity attack was not dispatched";

    fn refusal(session: &mut Session, handle: Handle) -> String {
        dispatch_attack(session, handle).unwrap().unwrap_err()
    }

    fn spawn(session: &mut Session, id: i32, at: [f64; 3]) {
        let mut packet = Writer::default();
        packet.var(id);
        packet.0.extend([0u8; 16]);
        packet.var(VILLAGER as i32);
        for coordinate in at {
            packet.f64(coordinate);
        }
        packet.0.extend([0u8; 5]);
        // Spawning needs the motion table that the fixture activates only after its own spawn.
        let models = session.entities.models.take();
        let content = session.content.as_ref().unwrap();
        session
            .entities
            .apply(1, &mut Reader::new(&packet.0), content, 1)
            .unwrap();
        session.entities.models = models;
    }

    #[test]
    fn entity_listing_reports_received_passenger_ids_without_local_entity() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let mut packet = Writer::default();
        packet.var(handle.network_id);
        packet.var(1);
        packet.var(81);
        session
            .entities
            .apply(
                crate::protocol::packet_ids::play::clientbound::SET_PASSENGERS,
                &mut Reader::new(&packet.0),
                session.content.as_ref().unwrap(),
                1,
            )
            .unwrap();
        let entity = session.entities.get(handle.network_id).unwrap();
        assert_eq!(
            list_entity_value(&session, entity).unwrap()["passenger_ids"],
            json!([81])
        );
    }

    #[test]
    fn attack_dispatches_when_aimed_and_free() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        assert_eq!(aim_entity(&mut session, handle).unwrap(), None);
        assert!(dispatch_attack(&mut session, handle).unwrap().is_ok());
    }

    #[test]
    fn wrong_target_reports_nothing_under_crosshair() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        session.player.look(0., -90.).unwrap();
        let message = refusal(&mut session, handle);
        assert!(message.starts_with(PREFIX), "{message}");
        assert!(
            message.contains(
                "crosshair target at the swing is not the requested entity 42 (test:villager)"
            ),
            "{message}"
        );
        assert!(message.contains("under crosshair: none"), "{message}");
        assert!(!message.contains("attack not started"), "{message}");
    }

    #[test]
    fn wrong_target_reports_block_under_crosshair() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        session
            .world
            .set([4, 5, 3], 1, |state| Ok(state == 0))
            .unwrap();
        session.player.look(180., 0.).unwrap();
        let message = refusal(&mut session, handle);
        assert!(message.starts_with(PREFIX), "{message}");
        assert!(message.contains("under crosshair: block "), "{message}");
        assert!(message.contains(" at 4,5,3 face "), "{message}");
    }

    #[test]
    fn wrong_target_reports_other_entity_under_crosshair() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        spawn(&mut session, 43, [4.5, 4., 6.]);
        session.player.look(0., 0.).unwrap();
        let target = session
            .player
            .raycast(
                &session.world,
                session.content.as_ref().unwrap(),
                &session.entities,
                session.client_tick,
            )
            .unwrap();
        assert!(matches!(target, Some(Hit::Entity { handle, .. }) if handle.network_id == 43));
        let message = refusal(&mut session, handle);
        assert!(
            message.contains("under crosshair: entity 43 (test:villager)"),
            "{message}"
        );
    }

    #[test]
    fn spectator_mode_reports_the_early_exit_and_player_state() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        assert_eq!(aim_entity(&mut session, handle).unwrap(), None);
        session.player.game_mode = 3;
        session
            .input(InputIntent::Key {
                key: "forward".into(),
                pressed: true,
            })
            .unwrap();
        let message = refusal(&mut session, handle);
        assert!(message.starts_with(PREFIX), "{message}");
        assert!(message.contains("attack not started"), "{message}");
        assert!(message.contains("early_exit=spectator_mode"), "{message}");
        assert!(message.contains("using=none"), "{message}");
        assert!(message.contains("held_keys=[forward]"), "{message}");
        assert!(
            message.contains("main_hand=empty (piercing_weapon=false)"),
            "{message}"
        );
        assert!(
            message.contains("queued_commands=[spectator_action#"),
            "{message}"
        );
        assert!(message.contains("game_mode=3 (spectator)"), "{message}");
        assert!(!message.contains("crosshair target"), "{message}");
    }

    #[test]
    fn piercing_weapon_stab_counts_as_started() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        assert_eq!(aim_entity(&mut session, handle).unwrap(), None);
        let mut spear = crate::inventory::Stack::default();
        spear.id = 1;
        spear.count = 1;
        spear.components = Arc::new(BTreeMap::from([(
            "minecraft:piercing_weapon".into(),
            json!({}),
        )]));
        let slot = 36 + session.inventory.selected_slot as usize;
        session.inventory.player.slots[slot] = Some(spear);
        // Internal stab action 7 goes out as wire ordinal 8 (STAB); `started` counts it,
        // so the once-tool reports the swing as dispatched (AttackDispatchCheck fix).
        assert!(dispatch_attack(&mut session, handle).unwrap().is_ok());
    }

    #[test]
    fn using_item_reports_the_early_exit_item_and_hand() {
        let (mut session, handle) = session([4.5, 4., 7.5]);
        let _peer = connect(&mut session);
        assert_eq!(aim_entity(&mut session, handle).unwrap(), None);
        session.player.set_using_for_test(1, 7);
        session
            .input(InputIntent::Key {
                key: "use".into(),
                pressed: true,
            })
            .unwrap();
        let message = refusal(&mut session, handle);
        assert!(message.starts_with(PREFIX), "{message}");
        assert!(message.contains("attack not started"), "{message}");
        assert!(message.contains("early_exit=using_item"), "{message}");
        assert!(
            message.contains("using=item_id 7 hand=off_hand remaining_ticks=4"),
            "{message}"
        );
        assert!(message.contains("held_keys=[use]"), "{message}");
        assert!(message.contains("queued_commands=[]"), "{message}");
        assert!(message.contains("game_mode=0 (survival)"), "{message}");
        assert!(!message.contains("crosshair target"), "{message}");
    }
}
