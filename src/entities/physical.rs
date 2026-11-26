//! Version-pinned entity shape and query rules. Predicates follow declaring Java owners,
//! not an approximate species list; server tags remain authoritative.
use super::{Entity, Handle, Metadata, Models, Store, resources::Shape};
use crate::{
    player::{Bounds, collision, math},
    protocol::{Result, content::Content, world::World},
};

/// Where `Store::candidate_slots` found a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// A body in this spatial cell.
    Bucket([i32; 2]),
    /// A mounted body: its root vehicle's cell (`None`: a link of its chain is not received,
    /// so every query considers it).
    Seat(Option<[i32; 2]>),
}

/// The cells a candidate query visits (`Store::query_cells`): x and z within `low..=high`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cells {
    pub bucket: [[i32; 2]; 2],
    pub seat: [[i32; 2]; 2],
}

impl Place {
    /// Whether a query visiting `cells` yields an entity found here.
    pub(crate) fn within(self, cells: &Cells) -> bool {
        let inside = |cell: [i32; 2], [low, high]: [[i32; 2]; 2]| {
            (low[0]..=high[0]).contains(&cell[0]) && (low[1]..=high[1]).contains(&cell[1])
        };
        match self {
            Self::Bucket(cell) => inside(cell, cells.bucket),
            Self::Seat(Some(cell)) => inside(cell, cells.seat),
            Self::Seat(None) => true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EntityHit {
    pub handle: Handle,
    pub point: [f64; 3],
    pub distance: f64,
}
#[derive(Debug)]
pub(crate) struct AnimationState {
    pub lerp_progress: u8,
    pub lerp_duration: u8,
    pub lerp_span: i64,
    pub frozen: bool,
    /// Local falling-block motion, separate from the last received velocity.
    pub falling_velocity: Option<[f64; 3]>,
    pub peek: f32,
    pub peek_old: f32,
    pub bear_stand: f32,
    pub bear_stand_old: f32,
    pub dragon: Option<Box<super::dragon::Flight>>,
    pub display: Option<Box<super::display::State>>,
    /// Partial tick at which the current interpolation began, so a packet that
    /// lands mid-tick continues from the pose already on screen.
    pub lerp_phase: f32,
    pub motion: crate::motion::EntityMotion,
    pub seat_motion: Option<crate::player::vehicle::SeatMotion>,
    pub seat_game_time: i64,
    /// Combat clip selection (swing counter, armed flag, vanilla swing duration).
    pub combat: super::animation::Selection,
    /// Frame tick at which the entity was last inside the camera's presentation box.
    pub shown_tick: u64,
    /// Ticks this mob waited undrawn since its last tick or absorb (`tick_presentation`,
    /// `Store::absorb_wait`).
    pub waited: u32,
    /// `waited` when the current interpolation began (`Entity::move_to`): the received body
    /// interpolates through the ticks waited since then only.
    pub lerp_start_waited: u32,
}
impl AnimationState {
    /// Ticks the current interpolation advanced while this mob waited.
    pub(crate) fn lerp_waited(&self) -> u32 {
        self.waited.saturating_sub(self.lerp_start_waited)
    }
}
impl Default for AnimationState {
    fn default() -> Self {
        Self {
            lerp_progress: 3,
            lerp_duration: 3,
            lerp_span: 0,
            frozen: false,
            falling_velocity: None,
            peek: 0.,
            peek_old: 0.,
            bear_stand: 0.,
            bear_stand_old: 0.,
            dragon: None,
            display: None,
            lerp_phase: 0.,
            motion: crate::motion::EntityMotion::default(),
            seat_motion: Some(crate::player::vehicle::SeatMotion::default()),
            seat_game_time: 0,
            combat: super::animation::Selection::default(),
            shown_tick: 0,
            waited: 0,
            lerp_start_waited: 0,
        }
    }
}
pub(crate) fn value<'a>(models: &Models, e: &'a Entity, name: &str) -> Option<&'a Metadata> {
    models
        .entity_accessor(e, name)
        .and_then(|id| e.metadata_value(id))
}
pub(crate) fn number(models: &Models, e: &Entity, name: &str, default: i32) -> i32 {
    value(models, e, name)
        .and_then(Metadata::int)
        .unwrap_or(default)
}
/// Whether the client's idle head glance at the local player may drive this
/// entity. Vanilla clients never turn a NoAI mob's head (Mob flags bit 0): its
/// look comes only from received rotation.
pub(crate) fn may_glance(models: &Models, e: &Entity) -> bool {
    let ids = models.ids(e);
    models.motion.get(&e.type_name).is_some_and(|f| f.is_mob)
        && e.source
            .as_ref()
            .is_some_and(|source| source.living.is_some())
        && e.vehicle.is_none()
        && e.death_tick.is_none()
        && super::presentation::int_at(e, ids.pose).unwrap_or(0) == 0
        && super::presentation::int_at(e, ids.mob_flags).unwrap_or(0) & 1 == 0
        && e.type_name != "minecraft:armor_stand"
}
/// Mobs this close to the local body (`Store::set_look_target`) never wait, whatever the camera
/// draws: the local player can reach, push or collide with them (vanilla entity reach is at most
/// 6 blocks), and their tick state feeds that collision, hit and interaction prediction.
const BODY_TICK_RADIUS: f64 = 16.;
/// Whether `e`'s presentation still advances on its own after this tick.
fn stays_active(e: &Entity) -> bool {
    e.physical.lerp_progress < e.physical.lerp_duration
        || e.source.is_some()
        || super::display::is_display(e)
        || matches!(
            e.type_name.as_str(),
            "minecraft:shulker"
                | "minecraft:polar_bear"
                | "minecraft:ender_dragon"
                | "minecraft:falling_block"
        )
}
pub(crate) fn boolean(models: &Models, e: &Entity, name: &str, default: bool) -> bool {
    value(models, e, name)
        .and_then(Metadata::boolean)
        .unwrap_or(default)
}
fn float(models: &Models, e: &Entity, name: &str, default: f32) -> f32 {
    match value(models, e, name) {
        Some(Metadata::Float(v)) => *v,
        _ => default,
    }
}
fn hierarchy(models: &Models, e: &Entity, class: &str) -> bool {
    models
        .schema_of(e)
        .expect("entity schema of a known kind")
        .hierarchy
        .iter()
        .any(|v| v == class)
}
fn owner<'a>(models: &'a Models, e: &Entity, method: &str) -> &'a str {
    models
        .schema_of(e)
        .expect("entity schema of a known kind")
        .method_owners
        .get(method)
        .map(String::as_str)
        .unwrap_or("")
}
fn alive(models: &Models, e: &Entity) -> bool {
    e.death_tick.is_none() && float(models, e, "DATA_HEALTH_ID", 1.) > 0.
}
fn spectator(store: &Store, e: &Entity) -> bool {
    store
        .profiles
        .get(&e.uuid)
        .is_some_and(|p| p.game_mode == 3)
}
pub(crate) fn approach(current: f32, target: f32, step: f32) -> f32 {
    if current > target {
        (current - step).clamp(target, 1.)
    } else {
        (current + step).clamp(0., target)
    }
}
pub(crate) fn direction(id: i32) -> Result<[f64; 3]> {
    Ok(match id {
        0 => [0., -1., 0.],
        1 => [0., 1., 0.],
        2 => [0., 0., -1.],
        3 => [0., 0., 1.],
        4 => [-1., 0., 0.],
        5 => [1., 0., 0.],
        _ => return Err("invalid source direction".into()),
    })
}
pub(crate) fn physical_peek(amount: f32) -> f32 {
    0.5 - math::sin(f64::from((0.5 + amount) * std::f32::consts::PI)) * 0.5
}
pub(crate) fn bounds(models: &Models, e: &Entity, tick: u64, partial: f32) -> Result<Bounds> {
    bounds_at(models, e, e.presented_transform(tick, partial).position)
}
pub(crate) fn bounds_at(models: &Models, e: &Entity, position: [f64; 3]) -> Result<Bounds> {
    let (dimensions, scale, shape) = models.sized(e)?;
    if shape == Shape::ItemFrame {
        let face = number(models, e, "DATA_DIRECTION", e.spawn_data);
        let center = super::render_special::item_frame::center(position, face)?;
        let normal = direction(face)?;
        let half = normal.map(|axis| if axis == 0. { 0.375 } else { 0.03125 });
        return Ok(Bounds {
            min: std::array::from_fn(|i| center[i] - half[i]),
            max: std::array::from_fn(|i| center[i] + half[i]),
        });
    }
    let mut width = dimensions.width * scale;
    let mut height = dimensions.height * scale;
    match shape {
        Shape::Interaction => {
            width = float(models, e, "DATA_WIDTH_ID", 1.);
            height = float(models, e, "DATA_HEIGHT_ID", 1.);
        }
        // refreshDimensions precedes this tick's stand update in the source.
        Shape::PolarBear => height *= 1. + e.physical.bear_stand_old / 6.,
        Shape::Warden if matches!(number(models, e, "DATA_POSE", 0), 13 | 14) => {
            width = dimensions.width;
            height = 1.;
        }
        _ => {}
    }
    if width < 0. || height < 0. || !width.is_finite() || !height.is_finite() {
        return Err("invalid entity physical dimensions".into());
    }
    let half = f64::from(width / 2.);
    let mut b = Bounds {
        min: [position[0] - half, position[1], position[2] - half],
        max: [
            position[0] + half,
            position[1] + f64::from(height),
            position[2] + half,
        ],
    };
    if shape == Shape::Shulker {
        let face = direction(number(models, e, "DATA_ATTACH_FACE_ID", 0))?;
        b = b.expanded(
            face.map(|v| -v * f64::from(physical_peek(e.physical.peek)) * f64::from(scale)),
        );
    }
    if shape == Shape::WindCharge {
        b = b.moved([0., -f64::from(0.15f32), 0.]);
    }
    Ok(b)
}
impl Store {
    pub(crate) fn query_padding(&self) -> f64 {
        self.spatial_padding
            + self
                .motion_spans
                .last_key_value()
                .map_or(0., |(distance, _)| *distance as f64)
    }
    pub(crate) fn remove_motion_span(&mut self, span: i64) {
        if span == 0 {
            return;
        }
        if let Some(count) = self.motion_spans.get_mut(&span) {
            *count -= 1;
            if *count == 0 {
                self.motion_spans.remove(&span);
            }
        }
    }
    pub fn configure_interaction_tags(&mut self, content: &Content) -> Result<()> {
        self.redirectable_projectiles.clear();
        for id in
            content.registry_tag("minecraft:entity_type", "minecraft:redirectable_projectile")?
        {
            let id = u32::try_from(*id).map_err(|_| "negative entity interaction tag id")?;
            if !content.entity_names.contains_key(&id) {
                return Err("unknown entity interaction tag id".into());
            }
            self.redirectable_projectiles.insert(id);
        }
        Ok(())
    }
    pub(crate) fn candidates(&self, area: Bounds) -> impl Iterator<Item = &Entity> {
        self.candidate_slots(area)
            .map(|(_, slot)| &self.slots[slot])
    }
    /// `candidates` as slots, each with where it was found.
    pub(crate) fn candidate_slots(&self, area: Bounds) -> impl Iterator<Item = (Place, usize)> {
        let cells = self.query_cells(area);
        let [low, high] = cells.bucket;
        self.spatial
            .range([low[0], i32::MIN]..=[high[0], i32::MAX])
            .filter(move |(cell, _)| cell[1] >= low[1] && cell[1] <= high[1])
            .flat_map(|(cell, ids)| ids.iter().map(move |id| (*cell, *id)))
            .filter_map(|(cell, id)| Some((Place::Bucket(cell), *self.ids.get(&id)?)))
            .filter(|(_, slot)| self.slots[*slot].vehicle.is_none())
            // Mounted bodies may be received far from their seat: their raw body bucket
            // cannot decide whether the presentation exists, their root vehicle's does.
            .chain(
                self.passenger_vehicles
                    .iter()
                    .filter_map(move |(id, vehicle)| {
                        let place = Place::Seat(self.root_cell(*vehicle));
                        if !place.within(&cells) {
                            return None;
                        }
                        Some((place, *self.ids.get(id)?))
                    }),
            )
            .filter(|(_, slot)| {
                !self.slots[*slot]
                    .source
                    .as_ref()
                    .is_some_and(|s| s.discarded || s.special.discarded)
            })
    }
    /// The spatial cells `candidates(area)` visits for bucketed entities, and for the root
    /// vehicles of mounted bodies: twice the padding, since a seat lies within its vehicle's
    /// box and the rider's box reaches past it (both within one padding).
    pub(crate) fn query_cells(&self, area: Bounds) -> Cells {
        let padding = self.query_padding();
        let range = |padding: f64| {
            [
                super::cell([area.min[0] - padding, 0., area.min[2] - padding]),
                super::cell([area.max[0] + padding, 0., area.max[2] + padding]),
            ]
        };
        Cells {
            bucket: range(padding),
            seat: range(2. * padding),
        }
    }
    /// Spatial cell of the root of `vehicle`'s chain (its raw received position, as bucketed);
    /// `None` when a link is not received.
    fn root_cell(&self, mut vehicle: Handle) -> Option<[i32; 2]> {
        for _ in 0..self.ids.len().min(1024) + 1 {
            let entity = self
                .get(vehicle.network_id)
                .filter(|entity| entity.handle == vehicle)?;
            match entity.vehicle {
                Some(next) => vehicle = next,
                None => return Some(super::cell(entity.position)),
            }
        }
        None
    }
    fn root_vehicle(&self, mut id: i32) -> Result<i32> {
        for _ in 0..self.ids.len().min(1024) + 1 {
            let Some(parent) = self.vehicle_of(id) else {
                return Ok(id);
            };
            id = parent.network_id;
        }
        Err("entity passenger cycle".into())
    }
    /// Whether the latest frame drew a body of the chain from `id` up. `mark_shown` marks a
    /// drawn chain whole; this also covers one formed after that frame (a mount).
    fn chain_shown(&self, id: i32, depth: usize) -> bool {
        self.get(id).is_some_and(|e| {
            e.physical.shown_tick == self.frame_tick
                || (depth < 1024
                    && e.passenger_ids
                        .iter()
                        .any(|&p| self.chain_shown(p, depth + 1)))
        })
    }
    fn pickable(&self, models: &Models, e: &Entity) -> Result<bool> {
        Ok(match owner(models, e, "isPickable") {
            "net.minecraft.world.entity.Entity"
            | "net.minecraft.world.entity.boss.enderdragon.EnderDragon" => false,
            "net.minecraft.world.entity.decoration.ArmorStand" => {
                number(models, e, "DATA_CLIENT_FLAGS", 0) & 16 == 0
            }
            "net.minecraft.world.entity.player.Player" => !spectator(self, e),
            "net.minecraft.world.entity.projectile.Projectile" => {
                self.redirectable_projectiles.contains(&e.kind)
            }
            "net.minecraft.world.entity.projectile.arrow.AbstractArrow" => {
                self.redirectable_projectiles.contains(&e.kind)
                    && !boolean(models, e, "IN_GROUND", false)
            }
            "net.minecraft.world.entity.LivingEntity"
            | "net.minecraft.world.entity.Interaction"
            | "net.minecraft.world.entity.boss.enderdragon.EndCrystal"
            | "net.minecraft.world.entity.decoration.BlockAttachedEntity"
            | "net.minecraft.world.entity.item.FallingBlockEntity"
            | "net.minecraft.world.entity.item.PrimedTnt"
            | "net.minecraft.world.entity.projectile.ShulkerBullet"
            | "net.minecraft.world.entity.vehicle.boat.AbstractBoat"
            | "net.minecraft.world.entity.vehicle.minecart.AbstractMinecart" => true,
            name => return Err(format!("unmapped source pickability owner {name}")),
        })
    }
    pub fn raycast_excluding(
        &self,
        origin: [f64; 3],
        direction: [f64; 3],
        limit: f64,
        exclude_id: i32,
        vehicle: Option<Handle>,
        tick: u64,
        partial: f32,
    ) -> Result<Option<EntityHit>> {
        if !limit.is_finite()
            || limit < 0.
            || origin
                .iter()
                .chain(direction.iter())
                .any(|v| !v.is_finite())
        {
            return Err("invalid entity ray".into());
        }
        let models = self.models_ref().ok_or("entity models not activated")?;
        if let Some(vehicle) = vehicle {
            self.resolve(vehicle)?;
        }
        let end: [f64; 3] = std::array::from_fn(|i| origin[i] + direction[i] * limit);
        let area = Bounds {
            min: std::array::from_fn(|i| origin[i].min(end[i])),
            max: std::array::from_fn(|i| origin[i].max(end[i])),
        };
        let mut hit: Option<EntityHit> = None;
        for e in self.candidates(area) {
            if e.type_name == "minecraft:ender_dragon" {
                if let Some(flight) = &e.physical.dragon {
                    for index in 0..8 {
                        if let Some(distance) =
                            clip(flight.bounds(index)?, origin, direction, limit)
                            && hit.is_none_or(|old| distance < old.distance)
                        {
                            hit = Some(EntityHit {
                                handle: Handle {
                                    network_id: e
                                        .handle
                                        .network_id
                                        .checked_add(index as i32 + 1)
                                        .ok_or("dragon part id overflow")?,
                                    generation: e.handle.generation,
                                },
                                point: std::array::from_fn(|i| origin[i] + direction[i] * distance),
                                distance,
                            });
                        }
                    }
                }
                continue;
            }
            if e.handle.network_id == exclude_id
                || spectator(self, e)
                || !self.pickable(models, e)?
            {
                continue;
            }
            let mut bounds = self.bounds(e.handle, tick, partial)?;
            if owner(models, e, "getPickRadius")
                == "net.minecraft.world.entity.projectile.Projectile"
            {
                bounds = bounds.deflated(-1.);
            }
            let Some(distance) = clip(bounds, origin, direction, limit) else {
                continue;
            };
            // ProjectileUtil allows targets sharing the rider's root only when the eye is inside.
            if distance != 0.
                && self.root_vehicle(e.handle.network_id)? == self.root_vehicle(exclude_id)?
            {
                continue;
            }
            if hit.is_none_or(|old| distance < old.distance) {
                hit = Some(EntityHit {
                    handle: e.handle,
                    point: std::array::from_fn(|i| origin[i] + direction[i] * distance),
                    distance,
                });
            }
        }
        Ok(hit)
    }
    fn hard_collision(
        &self,
        models: &Models,
        e: &Entity,
        mover: Option<&Entity>,
        mover_position: [f64; 3],
        tick: u64,
    ) -> Result<bool> {
        Ok(match owner(models, e, "canBeCollidedWith") {
            "net.minecraft.world.entity.Entity" => false,
            "net.minecraft.world.entity.vehicle.boat.AbstractBoat" => true,
            "net.minecraft.world.entity.monster.Shulker" => alive(models, e),
            "net.minecraft.world.entity.animal.happyghast.HappyGhast" => {
                !boolean(models, e, "DATA_BABY_ID", false)
                    && alive(models, e)
                    && ((mover.is_none_or(|m| {
                        hierarchy(models, m, "net.minecraft.world.entity.player.Player")
                    }) && mover_position[1] >= self.bounds(e.handle, tick, 0.)?.max[1])
                        || (!e.passenger_ids.is_empty()
                            && mover.is_some_and(|m| {
                                hierarchy(
                                    models,
                                    m,
                                    "net.minecraft.world.entity.animal.happyghast.HappyGhast",
                                )
                            }))
                        || boolean(models, e, "STAYS_STILL", false))
            }
            name => return Err(format!("unmapped source hard-collision owner {name}")),
        })
    }
    fn pushable(
        &self,
        models: &Models,
        e: &Entity,
        world: &World,
        content: &Content,
    ) -> Result<bool> {
        let living = || -> Result<bool> {
            Ok(alive(models, e)
                && !spectator(self, e)
                && !collision::climbable(world, content, e.position)?)
        };
        Ok(match owner(models, e, "isPushable") {
            "net.minecraft.world.entity.Entity"
            | "net.minecraft.world.entity.ambient.Bat"
            | "net.minecraft.world.entity.decoration.ArmorStand" => false,
            "net.minecraft.world.entity.animal.parrot.Parrot"
            | "net.minecraft.world.entity.vehicle.boat.AbstractBoat"
            | "net.minecraft.world.entity.vehicle.minecart.AbstractMinecart" => true,
            "net.minecraft.world.entity.animal.equine.AbstractHorse" => e.passenger_ids.is_empty(),
            "net.minecraft.world.entity.LivingEntity" => living()?,
            "net.minecraft.world.entity.monster.creaking.Creaking" => {
                living()? && boolean(models, e, "CAN_MOVE", true)
            }
            "net.minecraft.world.entity.monster.warden.Warden" => {
                !matches!(number(models, e, "DATA_POSE", 0), 13 | 14) && living()?
            }
            name => return Err(format!("unmapped source pushability owner {name}")),
        })
    }
    pub fn collision_bounds(
        &self,
        area: Bounds,
        exclude_id: i32,
        mover: Option<Handle>,
        tick: u64,
        mover_position: [f64; 3],
        world: &World,
        content: &Content,
        out: &mut Vec<Bounds>,
    ) -> Result<()> {
        let models = self.models_ref().ok_or("entity models not activated")?;
        let moving = mover.map(|handle| self.resolve(handle)).transpose()?;
        let root = self.root_vehicle(mover.map_or(exclude_id, |h| h.network_id))?;
        let vehicle = moving.is_some_and(|e| {
            matches!(
                owner(models, e, "canCollideWith"),
                "net.minecraft.world.entity.vehicle.boat.AbstractBoat"
                    | "net.minecraft.world.entity.vehicle.minecart.AbstractMinecart"
            )
        });
        for e in self.candidates(area) {
            if e.handle.network_id == exclude_id
                || Some(e.handle) == mover
                || spectator(self, e)
                || self.root_vehicle(e.handle.network_id)? == root
            {
                continue;
            }
            if moving.is_some_and(|m|hierarchy(models,m,"net.minecraft.world.entity.projectile.hurtingprojectile.windcharge.AbstractWindCharge") && hierarchy(models,e,"net.minecraft.world.entity.projectile.hurtingprojectile.windcharge.AbstractWindCharge")) {continue;}
            if !self.hard_collision(models, e, moving, mover_position, tick)?
                && !(vehicle && self.pushable(models, e, world, content)?)
            {
                continue;
            }
            let b = self.bounds(e.handle, tick, 0.)?;
            if b.intersects(area) {
                out.push(b);
            }
        }
        Ok(())
    }
    /// Horizontal velocity the local player receives this tick from overlapping living
    /// entities. Vanilla: every living entity's client `aiStep` runs
    /// `LivingEntity.pushEntities`, whose client branch collects only the local player
    /// (`EntitySelector.pushableBy`) among boxes intersecting its own, and `doPush` calls
    /// `player.push(entity)` (`Entity.push(Entity)`), which moves the player away from it.
    /// The caller applies it only while the player itself is pushable.
    pub(crate) fn local_player_push(
        &self,
        player: Bounds,
        player_id: i32,
        tick: u64,
    ) -> Result<[f64; 2]> {
        let models = self.models_ref().ok_or("entity models not activated")?;
        let root = self.root_vehicle(player_id)?;
        let x = (player.min[0] + player.max[0]) / 2.;
        let z = (player.min[2] + player.max[2]) / 2.;
        let mut push = [0.; 2];
        for e in self.candidates(player) {
            if e.handle.network_id == player_id
                || !hierarchy(models, e, "net.minecraft.world.entity.LivingEntity")
                // No push on a player: ArmorStand.pushEntities pushes minecarts only, Bat's
                // is empty, Parrot.doPush skips players, and EnderDragon.aiStep never
                // reaches LivingEntity.aiStep. A spectator has noPhysics.
                || [
                    "net.minecraft.world.entity.decoration.ArmorStand",
                    "net.minecraft.world.entity.ambient.Bat",
                    "net.minecraft.world.entity.animal.parrot.Parrot",
                    "net.minecraft.world.entity.boss.enderdragon.EnderDragon",
                ]
                .iter()
                .any(|class| hierarchy(models, e, class))
                || spectator(self, e)
                || self.root_vehicle(e.handle.network_id)? == root
            {
                continue;
            }
            let b = self.bounds(e.handle, tick, 0.)?;
            if !b.intersects(player) {
                continue;
            }
            let mut dx = (b.min[0] + b.max[0]) / 2. - x;
            let mut dz = (b.min[2] + b.max[2]) / 2. - z;
            let mut distance = dx.abs().max(dz.abs());
            if distance >= f64::from(0.01f32) {
                distance = distance.sqrt();
                dx /= distance;
                dz /= distance;
                let scale = (1. / distance).min(1.);
                push[0] -= dx * scale * f64::from(0.05f32);
                push[1] -= dz * scale * f64::from(0.05f32);
            }
        }
        Ok(push)
    }
    pub(crate) fn placement_unobstructed(
        &self,
        area: Bounds,
        exclude_id: i32,
        tick: u64,
    ) -> Result<bool> {
        let models = self.models_ref().ok_or("entity models not activated")?;
        for entity in self.candidates(area) {
            if entity.handle.network_id == exclude_id || !alive(models, entity) {
                continue;
            }
            let blocks_building =
                hierarchy(models, entity, "net.minecraft.world.entity.LivingEntity")
                    || hierarchy(
                        models,
                        entity,
                        "net.minecraft.world.entity.vehicle.boat.AbstractBoat",
                    )
                    || hierarchy(
                        models,
                        entity,
                        "net.minecraft.world.entity.vehicle.minecart.AbstractMinecart",
                    )
                    || matches!(
                        entity.type_name.as_str(),
                        "minecraft:falling_block" | "minecraft:tnt"
                    );
            let marker = entity.type_name == "minecraft:armor_stand"
                && number(models, entity, "DATA_CLIENT_FLAGS", 0) & 16 != 0;
            if blocks_building && !marker && self.bounds(entity.handle, tick, 0.)?.intersects(area)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn has_living_contact(&self, area: Bounds, exclude_id: i32, tick: u64) -> Result<bool> {
        let models = self.models_ref().ok_or("entity models not activated")?;
        for e in self.candidates(area) {
            if e.handle.network_id != exclude_id
                && hierarchy(models, e, "net.minecraft.world.entity.LivingEntity")
                && self.bounds(e.handle, tick, 0.)?.intersects(area)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn armor_stand_item_blocked(
        &self,
        area: Bounds,
        local_bounds: Bounds,
        local_id: i32,
        local_spectator: bool,
        tick: u64,
    ) -> Result<bool> {
        // EntityGetter.getEntities(null, area) uses NO_SPECTATORS, not blocksBuilding.
        if !local_spectator && local_bounds.intersects(area) {
            return Ok(true);
        }
        let expanded = area.deflated(-1e-7);
        let models = self.models_ref().ok_or("entity models not activated")?;
        for entity in self.candidates(expanded) {
            if entity.handle.network_id == local_id || spectator(self, entity) {
                continue;
            }
            let bounds = self.bounds(entity.handle, tick, 0.)?;
            if bounds.intersects(area) {
                return Ok(true);
            }
            if !bounds.intersects(expanded) {
                continue;
            }
            // noCollision(null, area) additionally checks CAN_BE_COLLIDED_WITH in
            // area.inflate(1e-7). Null has no player/vehicle collision privileges.
            let hard = if owner(models, entity, "canBeCollidedWith")
                == "net.minecraft.world.entity.animal.happyghast.HappyGhast"
            {
                !boolean(models, entity, "DATA_BABY_ID", false)
                    && alive(models, entity)
                    && boolean(models, entity, "STAYS_STILL", false)
            } else {
                self.hard_collision(models, entity, None, area.min, tick)?
            };
            if hard {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn boat_item_blocked(
        &self,
        area: Bounds,
        local_bounds: Bounds,
        local_id: i32,
        local_spectator: bool,
        tick: u64,
        world: &World,
        content: &Content,
    ) -> Result<bool> {
        if !local_spectator && local_bounds.intersects(area) {
            return Ok(true);
        }
        let models = self.models_ref().ok_or("entity models not activated")?;
        for entity in self.candidates(area) {
            if entity.handle.network_id == local_id || spectator(self, entity) {
                continue;
            }
            if !self.bounds(entity.handle, tick, 0.)?.intersects(area) {
                continue;
            }
            // The hypothetical mover is a boat, not the ordinary local-player query.
            let hard = if owner(models, entity, "canBeCollidedWith")
                == "net.minecraft.world.entity.animal.happyghast.HappyGhast"
            {
                !boolean(models, entity, "DATA_BABY_ID", false)
                    && alive(models, entity)
                    && boolean(models, entity, "STAYS_STILL", false)
            } else {
                self.hard_collision(models, entity, None, area.min, tick)?
            };
            if hard || self.pushable(models, entity, world, content)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn boat_item_eye_obstructed(
        &self,
        player_bounds: Bounds,
        look: [f64; 3],
        eye: [f64; 3],
        local_id: i32,
        tick: u64,
    ) -> Result<bool> {
        let area = Bounds {
            min: std::array::from_fn(|i| player_bounds.min[i] + (look[i] * 5.).min(0.) - 1.),
            max: std::array::from_fn(|i| player_bounds.max[i] + (look[i] * 5.).max(0.) + 1.),
        };
        let models = self.models_ref().ok_or("entity models not activated")?;
        for entity in self.candidates(area) {
            if entity.handle.network_id == local_id
                || spectator(self, entity)
                || !self.pickable(models, entity)?
            {
                continue;
            }
            let bounds = self.bounds(entity.handle, tick, 0.)?;
            if !bounds.intersects(area) {
                continue;
            }
            let radius = match owner(models, entity, "getPickRadius") {
                "net.minecraft.world.entity.Entity" => 0.,
                "net.minecraft.world.entity.projectile.Projectile" => 1.,
                name => return Err(format!("unmapped Source pick-radius owner {name}")),
            };
            let bounds = bounds.deflated(-radius);
            if (0..3).all(|i| eye[i] >= bounds.min[i] && eye[i] < bounds.max[i]) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Evidence only: how many entities are currently glancing at the player or
    /// squashing after a landing, and the strongest glance.
    pub fn motion_observation(&self) -> serde_json::Value {
        let (tick, partial) = (self.frame_tick, self.frame_partial);
        let (mut glancing, mut squashing, mut waiting) = (0u32, 0u32, 0u32);
        let mut best: Option<(f32, &Entity, f32)> = None;
        for e in &self.slots {
            // A waiting mob's motion holds where it stopped (`tick_presentation`).
            waiting += u32::from(e.physical.waited > 0);
            let (yaw, _, weight) = e.physical.motion.look(partial);
            if weight > 0.05 {
                glancing += 1;
                if best.is_none_or(|(w, _, _)| weight > w) {
                    best = Some((weight, e, yaw));
                }
            }
            if e.physical.motion.squash(tick, partial).abs() > 0.01 {
                squashing += 1;
            }
        }
        serde_json::json!({
            "glancing": glancing, "squashing": squashing, "waiting": waiting,
            "strongest_glance": best.map(|(weight, e, yaw)| serde_json::json!({
                "entity_id": e.handle.network_id, "entity_type": e.type_name,
                "weight": weight, "look_yaw": yaw,
            })),
        })
    }
    /// Local player eye for idle head look-at (`None` disables it).
    pub fn set_look_target(&mut self, eye: Option<[f64; 3]>) {
        self.look_target = eye.map(|p| p.map(|v| v as f32));
    }
    pub fn tick_presentation(
        &mut self,
        tick: u64,
        frozen: bool,
        world: &World,
        content: &Content,
        game_time: i64,
    ) -> Result<()> {
        if tick <= self.presentation_tick {
            return Ok(());
        }
        self.presentation_tick = tick;
        let Some(models) = self.models.clone() else {
            return Ok(());
        };
        // No metadata or attribute that sizes an entity changes while entities tick:
        // `Models::sized` memoizes.
        let _sized = super::resources::SizedScope::enter();
        let mut active = std::mem::take(&mut self.physical_active);
        let look_target = self.look_target;
        // While frames draw entities, a mob the latest frame did not draw (outside the camera's
        // presentation box, or inside it past its vanilla draw distance; never by frustum or
        // occlusion) waits, unless it is near the local body (`BODY_TICK_RADIUS`): its received
        // body still interpolates (`Entity::presented_transform` counts waited ticks), and it
        // absorbs the wait when it is next drawn or ticks (`Store::absorb_wait`;
        // docs/ENTITY_PRESENTATION.md). Frames count as drawing up to `MAX_TICKS_WITHOUT_FRAME`
        // ticks after the latest one, so the rule holds at any frame rate the owner draws; past
        // that (headless, after a seek: `frame_tick` 0, a stalled frame owner) every entity ticks.
        let presenting = !frozen
            && self.frame_tick != 0
            && tick.saturating_sub(self.frame_tick) <= super::MAX_TICKS_WITHOUT_FRAME;
        // A passenger chain waits or ticks as one: it ticks when the latest frame drew any of its
        // bodies (`chain_shown`); the local player's never waits.
        let local_root = self
            .local_entity_id
            .and_then(|id| self.root_vehicle(id).ok());
        // Entities whose presentation stops moving leave `physical_active` after the loop.
        let mut idle = Vec::new();
        for id in &active {
            // Slots do not move during the tick: resolve each entity's once.
            let Some(&slot) = self.ids.get(id) else {
                idle.push(*id);
                continue;
            };
            let e = &self.slots[slot];
            if presenting
                && e.physical.shown_tick != self.frame_tick
                && self.local_entity_id != Some(*id)
                && e.source
                    .as_ref()
                    .is_some_and(|source| source.living.is_some())
                && e.physical.dragon.is_none()
                && look_target.is_none_or(|eye| {
                    e.position
                        .iter()
                        .zip(eye)
                        .map(|(p, q)| (p - f64::from(q)).powi(2))
                        .sum::<f64>()
                        > BODY_TICK_RADIUS * BODY_TICK_RADIUS
                })
                && ((e.passenger_ids.is_empty() && e.vehicle.is_none())
                    || self
                        .root_vehicle(*id)
                        .is_ok_and(|root| local_root != Some(root) && !self.chain_shown(root, 0)))
            {
                let e = &mut self.slots[slot];
                e.physical.waited = e.physical.waited.saturating_add(1);
                // Its interpolation ended: release its motion span now, as a tick would, so it
                // does not widen every spatial query while it waits.
                let span = if u64::from(e.physical.lerp_progress)
                    + u64::from(e.physical.lerp_waited())
                    >= u64::from(e.physical.lerp_duration)
                {
                    std::mem::take(&mut e.physical.lerp_span)
                } else {
                    0
                };
                self.remove_motion_span(span);
                self.waiting_ticks += 1;
                continue;
            }
            let paused = frozen
                && !hierarchy(&models, e, "net.minecraft.world.entity.player.Player")
                && !self.root_has_player(self.root_vehicle(*id)?, &models, 0)?;
            let ids = models.ids(e);
            let peek = super::presentation::int_at(e, ids.peek).unwrap_or(0) as f32 * 0.01;
            let standing = super::presentation::flag_at(e, ids.standing);
            // Only a boat reads its bounds from before the tick (`source_state::tick`).
            let boat_bounds = if ids.boat {
                Some(self.bounds(e.handle, tick, 0.)?)
            } else {
                None
            };
            let seat_moves = ids.seat.moves();
            let first = e.passenger_ids.first().and_then(|id| self.get(*id));
            let first_passenger_is_mob = first.is_some_and(|p| models.motion[&p.type_name].is_mob);
            let controlling_passenger = e.passenger_ids.first().is_some_and(|passenger| {
                self.local_entity_id == Some(*passenger)
                    || first.is_some_and(|p| {
                        hierarchy(&models, p, "net.minecraft.world.entity.player.Player")
                    })
            });
            let e = &mut self.slots[slot];
            e.physical.frozen = paused;
            if paused {
                if !stays_active(e) {
                    idle.push(*id);
                }
                continue;
            }
            self.absorb_wait(slot, &models, content)?;
            self.ticked_ticks += 1;
            let e = &mut self.slots[slot];
            e.physical.lerp_progress = e
                .physical
                .lerp_progress
                .saturating_add(1)
                .min(e.physical.lerp_duration.saturating_add(1));
            e.physical.seat_game_time = game_time;
            if seat_moves {
                let position = e.presented_transform(tick, 0.).position;
                let standing = super::presentation::int_at(e, ids.id_flags).unwrap_or(0) & 32 != 0;
                crate::player::vehicle::SeatMotion::advance(
                    &mut e.physical.seat_motion,
                    e.handle,
                    position,
                    tick,
                    e.vehicle.is_some() || e.death_tick.is_some(),
                    standing,
                );
            }
            e.physical.peek_old = e.physical.peek;
            e.physical.peek = approach(e.physical.peek, peek, 0.05);
            e.physical.bear_stand_old = e.physical.bear_stand;
            e.physical.bear_stand =
                (e.physical.bear_stand + if standing { 1. } else { -1. }).clamp(0., 6.);
            if e.type_name == "minecraft:ender_dragon" {
                super::dragon::update(&models, e, tick);
            }
            if super::display::is_display(e) {
                super::display::tick(&models, e);
            }
            let effects = super::source_state::tick(
                e,
                &models,
                world,
                content,
                game_time,
                tick,
                first_passenger_is_mob,
                controlling_passenger,
                boat_bounds,
            )?;
            let (walk_speed, body_yaw) = e
                .source
                .as_ref()
                .and_then(|source| source.living.as_ref())
                .map_or((0., e.transform.yaw), |living| {
                    (living.walk.speed(1.), living.body(1.))
                });
            let can_look = may_glance(&models, e);
            let at = self.presented_transform(&self.slots[slot], tick, 0.)?;
            let e = &mut self.slots[slot];
            e.physical.motion.tick(&crate::motion::EntityTick {
                tick,
                on_ground: e.on_ground,
                y: at.position[1] as f32,
                walk_speed,
                body_yaw,
                position: at.position.map(|v| v as f32),
                can_look,
                target: look_target,
            });
            let span = if e.physical.lerp_progress >= e.physical.lerp_duration {
                std::mem::take(&mut e.physical.lerp_span)
            } else {
                0
            };
            let falling = e.type_name == "minecraft:falling_block";
            self.remove_motion_span(span);
            if falling {
                let mut colliders = std::mem::take(&mut self.falling_colliders);
                let result =
                    self.tick_falling_block(*id, &models, world, content, tick, &mut colliders);
                self.falling_colliders = colliders;
                result?;
            }
            if effects.sky_flash || effects.lightning_sound_pitches.is_some() {
                self.event(serde_json::json!({
                    "type": "source_lightning", "entity": id,
                    "sky_flash": effects.sky_flash, "sound_pitches": effects.lightning_sound_pitches,
                    "origin": "source_client_tick",
                }));
            }
            if !stays_active(&self.slots[slot]) {
                idle.push(*id);
            }
        }
        for id in idle {
            active.remove(&id);
        }
        self.physical_active = active;
        self.tick_blocks(frozen)?;
        Ok(())
    }
    /// Vanilla 26.3 FallingBlockEntity ticks gravity, collision and air drag on
    /// the client between the server's position updates.
    fn tick_falling_block(
        &mut self,
        id: i32,
        models: &Models,
        world: &World,
        content: &Content,
        tick: u64,
        colliders: &mut Vec<Bounds>,
    ) -> Result<()> {
        let Some(entity) = self.get(id) else {
            return Ok(());
        };
        // Vanilla FallingBlockEntity and mc-core `falling.rs`: a no-gravity block skips the 0.04
        // gravity term but its motion is still scaled by 0.98 air drag every tick, so the
        // integrator runs for both and no separate no-gravity velocity source exists.
        let mut velocity = entity.physical.falling_velocity.unwrap_or(entity.velocity);
        if !boolean(models, entity, "DATA_NO_GRAVITY", false) {
            velocity[1] -= 0.04;
        }
        let position = entity.transform.position;
        let body = Bounds {
            min: [position[0] - 0.49, position[1], position[2] - 0.49],
            max: [position[0] + 0.49, position[1] + 0.98, position[2] + 0.49],
        };
        let swept = Bounds {
            min: std::array::from_fn(|i| body.min[i] + velocity[i].min(0.)),
            max: std::array::from_fn(|i| body.max[i] + velocity[i].max(0.)),
        };
        // The unheld cells in the swept box are solid cubes, exactly as the server treats them,
        // so a falling block rests on them instead of waiting for the chunk.
        collision::gather(world, content, self, tick, swept, colliders)?;
        let moved = collision::collide(body, colliders, velocity);
        // The predicted fall is this entity's motion span, exactly as a packet move's
        // interpolation is (`Store::move_entity`): a horizontally travelling block widens every
        // spatial query by its step. The span written last is released before the new one, as
        // `move_entity` does: a horizontal packet move before the first tick is still registered.
        let (stale, span) = {
            let entity = self.get_mut(id).unwrap();
            entity.previous = entity.transform;
            for i in 0..3 {
                entity.transform.position[i] += moved[i];
                if moved[i] != velocity[i] {
                    velocity[i] = 0.;
                }
            }
            entity.physical.falling_velocity = Some(velocity.map(|v| v * f64::from(0.98f32)));
            entity.physical.lerp_progress = 0;
            entity.physical.lerp_duration = 1;
            entity.physical.lerp_phase = 0.;
            let stale = std::mem::take(&mut entity.physical.lerp_span);
            entity.physical.lerp_span = (entity.previous.position[0]
                - entity.transform.position[0])
                .abs()
                .max((entity.previous.position[2] - entity.transform.position[2]).abs())
                .ceil() as i64;
            (stale, entity.physical.lerp_span)
        };
        self.remove_motion_span(stale);
        if span != 0 {
            *self.motion_spans.entry(span).or_default() += 1;
        }
        Ok(())
    }
    /// Marks the body in `slot` drawn by the frame at `tick`, with every body of its passenger
    /// chain: a rider is drawn where its vehicle's interpolation puts it, so a chain ticks or
    /// waits as one (`tick_presentation`). A body that waited absorbs the wait before it is
    /// drawn (`absorb_wait`).
    pub(crate) fn mark_shown(
        &mut self,
        slot: usize,
        tick: u64,
        models: &Models,
        content: &Content,
    ) -> Result<()> {
        let entity = &self.slots[slot];
        let own = entity.handle.network_id;
        if entity.vehicle.is_none() && entity.passenger_ids.is_empty() {
            self.slots[slot].physical.shown_tick = tick;
            return self.absorb_wait(slot, models, content);
        }
        let root = self.root_vehicle(own).unwrap_or(own);
        // This frame already drew the chain through another of its bodies: it is marked whole.
        if entity.physical.shown_tick == tick
            && self
                .get(root)
                .is_some_and(|e| e.physical.shown_tick == tick)
        {
            return Ok(());
        }
        self.slots[slot].physical.shown_tick = tick;
        self.absorb_wait(slot, models, content)?;
        let mut pending = vec![root];
        for _ in 0..self.ids.len().min(1024) + 1 {
            let Some(id) = pending.pop() else { break };
            let Some(&slot) = self.ids.get(&id) else {
                continue;
            };
            self.slots[slot].physical.shown_tick = tick;
            self.absorb_wait(slot, models, content)?;
            pending.extend_from_slice(&self.slots[slot].passenger_ids);
        }
        Ok(())
    }
    /// The absorb-wait contract (docs/ENTITY_PRESENTATION.md): the ticks the mob in `slot`
    /// waited (`tick_presentation`) count as elapsed, applied in one step when it is next drawn
    /// or ticks, whichever comes first. Closed-form in elapsed ticks: received-body
    /// interpolation, the peek and stand steps toward the current targets (they converge
    /// within 20 and 6 steps), and the Source age, item use and countdowns
    /// (`source_state::absorb_wait`). Walk, body and head smoothing, wings, seat motion and
    /// `EntityMotion` are not: they resume where they stopped and converge over the ticks
    /// that follow.
    fn absorb_wait(&mut self, slot: usize, models: &Models, content: &Content) -> Result<()> {
        let e = &mut self.slots[slot];
        if e.physical.waited == 0 {
            return Ok(());
        }
        let lerp_waited = e.physical.lerp_waited();
        let waited = std::mem::take(&mut e.physical.waited);
        e.physical.lerp_start_waited = 0;
        e.physical.lerp_progress = e
            .physical
            .lerp_progress
            .saturating_add(u8::try_from(lerp_waited).unwrap_or(u8::MAX))
            .min(e.physical.lerp_duration.saturating_add(1));
        let ids = models.ids(e);
        let peek = super::presentation::int_at(e, ids.peek).unwrap_or(0) as f32 * 0.01;
        let standing = super::presentation::flag_at(e, ids.standing);
        for _ in 0..waited.min(20) {
            e.physical.peek = approach(e.physical.peek, peek, 0.05);
        }
        let steps = waited.min(6) as f32;
        e.physical.bear_stand =
            (e.physical.bear_stand + if standing { steps } else { -steps }).clamp(0., 6.);
        e.physical.peek_old = e.physical.peek;
        e.physical.bear_stand_old = e.physical.bear_stand;
        super::source_state::absorb_wait(e, models, content, waited)
    }
    fn root_has_player(&self, id: i32, models: &Models, depth: usize) -> Result<bool> {
        if depth > 1024 {
            return Err("entity passenger cycle".into());
        }
        let Some(e) = self.get(id) else {
            return Ok(self.local_entity_id == Some(id));
        };
        if hierarchy(models, e, "net.minecraft.world.entity.player.Player") {
            return Ok(true);
        }
        for child in &e.passenger_ids {
            if self.root_has_player(*child, models, depth + 1)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
fn clip(b: Bounds, origin: [f64; 3], direction: [f64; 3], limit: f64) -> Option<f64> {
    let mut enter: f64 = 0.;
    let mut exit = limit;
    for i in 0..3 {
        if direction[i].abs() < 1e-12 {
            if origin[i] < b.min[i] || origin[i] > b.max[i] {
                return None;
            }
        } else {
            let a = (b.min[i] - origin[i]) / direction[i];
            let z = (b.max[i] - origin[i]) / direction[i];
            enter = enter.max(a.min(z));
            exit = exit.min(a.max(z));
            if enter > exit {
                return None;
            }
        }
    }
    (exit >= 0. && enter <= limit).then_some(enter)
}
