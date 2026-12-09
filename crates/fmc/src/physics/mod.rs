use std::collections::{HashMap, HashSet};

use crate::bevy::math::{DQuat, DVec3};
use serde::{Deserialize, Serialize};

use crate::{
    blocks::{BlockFace, BlockId, BlockPosition, BlockRegistry, BlockRotation, BlockState},
    prelude::*,
    world::{ChangedBlockEvent, WorldMap, chunk::ChunkPosition},
};

pub mod shapes;

use self::shapes::{Aabb, AabbJson};

pub const GRAVITY: DVec3 = DVec3::new(0.0, -32.0, 0.0);

pub struct PhysicsPlugin;
impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Time::<Fixed>::from_seconds(1.0 / 60.0))
            .insert_resource(ObjectMap::default())
            .add_systems(Update, (update_object_map, trigger_update_on_block_change))
            .add_systems(FixedUpdate, simulate_physics.in_set(PhysicsSystems));
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum ColliderJson {
    Single(AabbJson),
    Vec(Vec<AabbJson>),
}

// TODO: Make Aabb available only through this? Either way need to replace all current occurences
#[derive(Component, Debug, Clone, Serialize)]
pub enum Collider {
    Single(Aabb),
    Multi(Vec<Aabb>),
}

impl Default for Collider {
    fn default() -> Self {
        Collider::Single(Aabb::default())
    }
}

impl Collider {
    /// Construct a collider from a set of aabb bounds.
    pub fn from_min_max(min: DVec3, max: DVec3) -> Self {
        Self::Single(Aabb::from_min_max(min, max))
    }

    pub fn as_aabb(&self) -> Aabb {
        match self {
            Self::Single(aabb) => *aabb,
            Self::Multi(aabbs) => {
                let mut min = DVec3::MAX;
                let mut max = DVec3::MIN;
                for aabb in aabbs {
                    min = min.min(aabb.min());
                    max = max.max(aabb.max());
                }

                Aabb::from_min_max(min, max)
            }
        }
    }

    /// Iterator over the block positions inside the collider
    pub(crate) fn iter_block_positions(
        &self,
        transform: &Transform,
    ) -> impl IntoIterator<Item = BlockPosition> {
        let aabb = self.as_aabb().transform(transform);

        let min = BlockPosition::from(aabb.min());
        let max = BlockPosition::from(aabb.max());
        (min.x..=max.x).flat_map(move |x| {
            (min.z..=max.z)
                .flat_map(move |z| (min.y..=max.y).map(move |y| BlockPosition::new(x, y, z)))
        })
    }

    fn iter(&self) -> std::slice::Iter<'_, Aabb> {
        match self {
            Collider::Single(aabb) => std::slice::from_ref(aabb).iter(),
            Collider::Multi(aabbs) => aabbs.iter(),
        }
    }

    /// Intersection test with another collider, returns the overlap if any.
    pub fn intersection(
        &self,
        self_transform: &Transform,
        other_transform: &Transform,
        other: &Collider,
    ) -> Option<DVec3> {
        let mut intersection = DVec3::ZERO;

        for left_aabb in self.iter() {
            let left_aabb = left_aabb.transform(self_transform);
            for right_aabb in other.iter().map(|aabb| aabb.transform(other_transform)) {
                if let Some(new_intersection) = left_aabb.intersection(&right_aabb) {
                    intersection = intersection
                        .abs()
                        .max(new_intersection.abs())
                        .copysign(new_intersection);
                }
            }
        }

        if intersection != DVec3::ZERO {
            return Some(intersection);
        } else {
            return None;
        }
    }

    /// Ray intersection test with the collider.
    pub fn ray_intersection(
        &self,
        self_transform: &Transform,
        ray_transform: &Transform,
        // If true, a ray that starts inside the collider counts as an intersection.
        // If false, only rays entering the collider from the outside count.
        inclusive: bool,
    ) -> Option<(f64, BlockFace)> {
        match self {
            Self::Single(aabb) => aabb
                .transform(self_transform)
                .ray_intersection(ray_transform, inclusive),
            Self::Multi(aabbs) => {
                let mut distance = f64::MAX;
                let mut face = BlockFace::Top;
                for aabb in aabbs {
                    if let Some((new_distance, new_face)) = aabb
                        .transform(self_transform)
                        .ray_intersection(ray_transform, inclusive)
                    {
                        if new_distance < distance {
                            distance = new_distance;
                            face = new_face;
                        }
                    }
                }

                if distance != f64::MAX {
                    return Some((distance, face));
                } else {
                    return None;
                }
            }
        }
    }
}

/// For ordering systems to remove 1-frame lag
#[derive(Debug, Hash, PartialEq, Eq, Clone, SystemSet)]
pub struct PhysicsSystems;

/// Adds physics simulation to an entity, requires a [Collider] to function.
#[derive(Component)]
pub struct Physics {
    pub enabled: bool,
    /// Set this to apply an impulse to the entity. It will reset each tick.
    pub acceleration: DVec3,
    /// The current velocity of the entity.
    pub velocity: DVec3,
    /// Marks which wall faces the entity is up against. -1.0 for negative direction, 0.0 for none,
    /// 1.0 for positive direction.
    pub grounded: DVec3,
    /// Can other objects collide with this object
    pub collidable: bool,
    pub friction: DVec3,
    pub drag: f64,
    pub buoyancy: f64,
    pub density: f64,
    /// The mass of the object, the higher it is, the more velocity it retains
    pub mass: f64,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            enabled: true,
            acceleration: DVec3::default(),
            // Wakes it up so the first tick fills in grounded/friction/drag
            velocity: DVec3::splat(f64::EPSILON),
            grounded: DVec3::default(),
            collidable: true,
            friction: DVec3::ZERO,
            drag: 0.0,
            buoyancy: 0.0,
            density: f64::INFINITY,
            mass: 1.0,
        }
    }
}

impl Physics {
    pub fn is_grounded(&self) -> bool {
        self.grounded.y == -1.0
    }

    pub fn accelerate(&mut self, direction: DVec3, speed: f64) {
        self.acceleration += direction * speed * (self.friction.y + self.drag);
    }

    // TODO: Alternate way to do it so it can use a quadratic equation for drag?
    //
    // Friction and drag both slow the velocity by losing (decay * v) every second, where the
    // decay is a rate per second.
    //
    // Friction: The decay term is e^(-k * dt) where k is the surface friction constant of a block.
    // Drag: Drag is a quadratic decrease defined as c * v^2. We define the decay term as c * |v|
    // so you lose (c * |v|) * v = c * v^2 per second. c is the drag coefficient of a non-solid
    // block.
    //
    // To avoid divergence because of the tick rate, the two decays are added together and
    // applied through one formula.
    // Both are applied as v / (1 + decay * dt), this takes some effort to arrive at.
    // Over one tick the speed shrinks from v to v_new, and we lose decay * (some speed in between) * dt.
    // Using the speed at the end of the tick gives:
    //
    //     v_new = v_old - decay * v_new * dt - the drag decay fits in here
    //     v_new * (1 + decay * dt) = v
    //     v_new = v_old / (1 + decay * dt) - the friction here
    //
    // For friction:
    // e^x = 1 + x + x^2/2 + ... ~= 1 + x, so e^(-k * dt) ~= 1 / (1 + k * dt).
    // For Drag:
    // It's just thed ecay(c * |v|) multiplied by v gives the c * v².
    //
    // If we use the old speed instead (v - decay * v * dt) it takes off too much, and with a high
    // decay it overshoots past zero and reverses the velocity. Using the new speed takes off
    // a little too little, but can never do that. It also makes the speed pushed by
    // Physics::accelerate settle at exactly the speed it asked for.
    //
    // let friction = physics.friction;
    // let decay = DVec3::splat(physics.drag * physics.velocity.length())
    //     + DVec3::new(
    //         friction.y.max(friction.z),
    //         friction.x.max(friction.z),
    //         friction.x.max(friction.y),
    //     );
    // physics.velocity /= 1.0 + decay * time.delta_secs_f64();

    fn apply_friction(&mut self, acceleration: DVec3, delta_time: f64) {
        let friction = self.friction;
        let decay = DVec3::splat(self.drag)
            + DVec3::new(
                friction.y.max(friction.z),
                friction.x.max(friction.z),
                friction.x.max(friction.y),
            );
        let factor = (-decay * delta_time).exp();
        self.velocity = self.velocity * factor
            + DVec3::select(
                decay.cmpeq(DVec3::ZERO),
                acceleration * delta_time,
                acceleration * (1.0 - factor) / decay,
            );

        // Slowing down by a fraction never reaches zero. Once sliding slower than 0.25 m/s,
        // also take off a fixed amount so things actually come to a rest.
        for axis in 0..3 {
            if friction[axis] == 0.0 {
                continue;
            }

            let mut tangent = self.velocity;
            tangent[axis] = 0.0;
            let speed = tangent.length();
            if speed == 0.0 || speed > 0.25 {
                continue;
            }

            let new_speed = (speed - friction[axis] * 0.25 * delta_time).max(0.0);
            self.velocity -= tangent * (1.0 - new_speed / speed);
        }
    }

    pub fn is_against_wall(&self) -> bool {
        self.grounded.x != 0.0 || self.grounded.z != 0.0
    }

    pub fn against_north_south(&self) -> bool {
        self.grounded.z != 0.0
    }

    pub fn against_east_west(&self) -> bool {
        self.grounded.x != 0.0
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(from = "FrictionJson")]
pub enum Friction {
    /// The json config takes a time in seconds. How long it takes something sliding on the face
    /// to lose ~95% of its speed. Surface friction is applied as v - v * e^(-surface * t). Where t is time.
    /// Losing 95% means 5% is left:
    ///
    ///     e^(-surface * t) = 0.05
    ///     surface * t = ln(20) ~= 3
    ///     surface = 3 / t
    Surface {
        front: Option<f64>,
        back: Option<f64>,
        right: Option<f64>,
        left: Option<f64>,
        top: Option<f64>,
        bottom: Option<f64>,
    },
    /// The json config takes a terminal velocity in m/s. At terminal velocity the drag * v
    /// cancels out gravity g, so:
    ///
    ///     drag * v = g
    ///     drag = g / v
    Drag(f64),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FrictionJson {
    Surface {
        front: Option<f64>,
        back: Option<f64>,
        right: Option<f64>,
        left: Option<f64>,
        top: Option<f64>,
        bottom: Option<f64>,
    },
    Drag(f64),
}

impl From<FrictionJson> for Friction {
    fn from(json: FrictionJson) -> Self {
        let rate = |stop_time: Option<f64>| stop_time.map(|stop_time| 3.0 / stop_time);

        match json {
            FrictionJson::Surface {
                front,
                back,
                right,
                left,
                top,
                bottom,
            } => Friction::Surface {
                front: rate(front),
                back: rate(back),
                right: rate(right),
                left: rate(left),
                top: rate(top),
                bottom: rate(bottom),
            },
            FrictionJson::Drag(terminal_velocity) => Friction::Drag(-GRAVITY.y / terminal_velocity),
        }
    }
}

impl Friction {
    pub fn surface(&self, face: BlockFace) -> Option<f64> {
        match &self {
            Friction::Surface {
                front,
                back,
                right,
                left,
                top,
                bottom,
            } => match face {
                BlockFace::Front => *front,
                BlockFace::Back => *back,
                BlockFace::Right => *right,
                BlockFace::Left => *left,
                BlockFace::Top => *top,
                BlockFace::Bottom => *bottom,
            },
            Friction::Drag(_) => None,
        }
    }

    pub fn drag(&self) -> Option<f64> {
        match self {
            Friction::Surface { .. } => None,
            Friction::Drag(drag) => Some(*drag),
        }
    }
}

// Keeps track of which entities are in which chunks. To efficiently trigger physics updates for a
// subset of entities when a chunk's blocks change.
#[derive(Resource, Default)]
pub struct ObjectMap {
    objects: HashMap<ChunkPosition, HashSet<Entity>>,
    reverse: HashMap<Entity, ChunkPosition>,
}

impl ObjectMap {
    pub fn iter_entities(&self, chunk_position: &ChunkPosition) -> impl Iterator<Item = Entity> {
        self.objects
            .get(chunk_position)
            .into_iter()
            .flat_map(|entities| entities.iter().cloned())
    }

    fn insert_or_move(&mut self, chunk_position: ChunkPosition, entity: Entity) {
        if let Some(current_chunk_pos) = self.reverse.get(&entity) {
            // Move model from one chunk to another
            if current_chunk_pos == &chunk_position {
                return;
            } else {
                let past_chunk_pos = self.reverse.remove(&entity).unwrap();

                self.objects
                    .get_mut(&past_chunk_pos)
                    .unwrap()
                    .remove(&entity);

                self.objects
                    .entry(chunk_position)
                    .or_insert(HashSet::new())
                    .insert(entity);

                self.reverse.insert(entity, chunk_position);
            }
        } else {
            // First time seeing model, insert it normally
            self.objects
                .entry(chunk_position)
                .or_insert(HashSet::new())
                .insert(entity);
            self.reverse.insert(entity, chunk_position);
        }
    }
}

// Moves all entities with collider along their velocity vector and resolves any collisions that
// occur with the environment.
fn simulate_physics(
    world_map: Res<WorldMap>,
    time: Res<Time<Fixed>>,
    mut entities: Query<(&mut Transform, &mut Physics, &Collider)>,
) {
    for (mut transform, mut physics, entity_collider) in entities.iter_mut() {
        if !physics.enabled
            || (physics.velocity == DVec3::ZERO && physics.acceleration == DVec3::ZERO)
        {
            // Stationary objects are skipped until some external force is applied to them or a
            // block around them changes. Physics calculations are expensive.
            continue;
        }

        // The velocity is updated before moving so the velocity we move with is the one that has
        // settled. Friction and drag are from the blocks we're standing on and inside of, collected
        // during the previous move.
        let acceleration = physics.acceleration + GRAVITY * (1.0 - physics.buoyancy);
        physics.acceleration = DVec3::ZERO;
        physics.apply_friction(acceleration, time.delta_secs_f64());

        if physics.velocity.x != 0.0 {
            physics.grounded.x = 0.0;
        }
        if physics.velocity.y != 0.0 {
            physics.grounded.y = 0.0;
        }
        if physics.velocity.z != 0.0 {
            physics.grounded.z = 0.0;
        }

        physics.friction = DVec3::ZERO;
        physics.drag = 0.0;
        physics.buoyancy = 0.0;

        let blocks = BlockRegistry::get();

        let delta_time = DVec3::splat(time.delta_secs_f64());
        let mut new_position = transform.translation + physics.velocity * delta_time;
        let mut move_back = DVec3::ZERO;
        let mut force = DVec3::ZERO;
        let mut force_count = 0;

        let half_extents = entity_collider.as_aabb().half_extents;
        let volume = 8.0 * half_extents.element_product();

        for velocity in [
            DVec3::new(0.0, physics.velocity.y, 0.0),
            DVec3::new(physics.velocity.x, 0.0, physics.velocity.z),
        ] {
            let pos_after_move =
                transform.with_translation(transform.translation + velocity * delta_time);
            let mut displaced_mass = 0.0;

            for block_position in entity_collider.iter_block_positions(&pos_after_move) {
                let block_id = match world_map.get_block(block_position) {
                    Some(id) => id,
                    // If entity is player, disconnect? They should always have their
                    // surroundings loaded.
                    None => continue,
                };

                let block_config = blocks.get_config(&block_id);

                let rotation = world_map
                    .get_block_state(block_position)
                    .map(BlockRotation::from)
                    .map(BlockRotation::as_quat)
                    .unwrap_or_default();

                let block_transform = Transform {
                    translation: block_position.as_dvec3() + DVec3::splat(0.5),
                    rotation,
                    ..default()
                };

                let Some(overlap) = entity_collider.intersection(
                    &pos_after_move,
                    &block_transform,
                    &block_config.collider,
                ) else {
                    continue;
                };

                if let Some(drag) = block_config.drag() {
                    physics.drag = physics.drag.max(drag);
                    // `overlap` is how far we'd have to move on each axis to get out of the
                    // block, not how much of the block we're in. If we're thinner than the block
                    // and inside it, getting out takes further than our own width. Capping each
                    // axis by our size and the block's size gives the size of the region we share
                    // with the block.
                    let overlap = overlap
                        .abs()
                        .min(2.0 * half_extents)
                        .min(2.0 * block_config.collider.as_aabb().half_extents);
                    // The shared region is the volume of liquid we're pushing aside. Times the
                    // liquid's density, it's the mass of that liquid.
                    displaced_mass += block_config.density * overlap.element_product();
                    force += rotation * block_config.force;
                    force_count += 1;
                    continue;
                }

                resolve_conflict(
                    &mut physics,
                    &mut move_back,
                    &block_config.friction,
                    &velocity,
                    &overlap,
                    &delta_time,
                );
            }

            // Buoyancy pushes up with the weight of the liquid we push aside. Dividing it by our own
            // mass (density * volume) gives the fraction of gravity it cancels. At 1 we float,
            // which happens once the liquid we push aside weighs as much as we do. Denser
            // objects, or ones only partly under the surface, get less.
            //
            // The two passes check slightly different positions, so we keep the larger.
            physics.buoyancy = physics
                .buoyancy
                .max(displaced_mass / (physics.density * volume));
        }

        new_position += move_back;
        if (new_position - transform.translation)
            .abs()
            .cmpgt(DVec3::splat(0.0001))
            .any()
        {
            transform.translation = new_position;
        }

        if force_count > 0 {
            let acceleration = force / force_count as f64 / physics.mass;
            physics.acceleration += acceleration;
        }
    }
}

fn resolve_conflict(
    physics: &mut Physics,
    move_back: &mut DVec3,
    collider_friction: &Friction,
    velocity: &DVec3,
    overlap: &DVec3,
    delta_time: &DVec3,
) {
    let backwards_time = overlap / -velocity;
    // Small epsilon to delta time because of precision.
    let valid_axes =
        backwards_time.cmplt(delta_time + delta_time / 100.0) & backwards_time.cmpgt(DVec3::ZERO);
    let resolution_axis = DVec3::select(valid_axes, backwards_time, DVec3::MIN).max_element();

    if physics.is_grounded() && overlap.y > 0.0 && overlap.y < 0.51 {
        // This let's the player step up short distances when moving horizontally
        move_back.y = move_back.y.max(0.05_f64.min(overlap.y + overlap.y / 100.0));
        physics.grounded.y = -1.0;
        physics.velocity.y = 0.0;

        if velocity.y.is_sign_positive() {
            physics.friction.y = physics
                .friction
                .y
                .max(collider_friction.surface(BlockFace::Bottom).unwrap_or(0.0));
        } else {
            physics.friction.y = physics
                .friction
                .y
                .max(collider_friction.surface(BlockFace::Top).unwrap_or(0.0));
        }
    } else if resolution_axis == backwards_time.y {
        if physics.velocity.y.is_sign_positive() {
            physics.friction.y = physics
                .friction
                .y
                .max(collider_friction.surface(BlockFace::Bottom).unwrap_or(0.0));
        } else {
            physics.friction.y = physics
                .friction
                .y
                .max(collider_friction.surface(BlockFace::Top).unwrap_or(0.0));
        }

        move_back.y = overlap.y + overlap.y / 100.0;
        physics.grounded.y = physics.velocity.y.signum();
        physics.velocity.y = 0.0;
    } else if resolution_axis == backwards_time.x {
        if physics.velocity.x.is_sign_positive() {
            physics.friction.x = physics
                .friction
                .x
                .max(collider_friction.surface(BlockFace::Left).unwrap_or(0.0));
        } else {
            physics.friction.x = physics
                .friction
                .x
                .max(collider_friction.surface(BlockFace::Right).unwrap_or(0.0));
        }

        move_back.x = overlap.x + overlap.x / 100.0;
        physics.grounded.x = physics.velocity.x.signum();
        physics.velocity.x = 0.0;
    } else if resolution_axis == backwards_time.z {
        if physics.velocity.z.is_sign_positive() {
            physics.friction.z = physics
                .friction
                .z
                .max(collider_friction.surface(BlockFace::Back).unwrap_or(0.0));
        } else {
            physics.friction.z = physics
                .friction
                .z
                .max(collider_friction.surface(BlockFace::Front).unwrap_or(0.0));
        }

        move_back.z = overlap.z + overlap.z / 100.0;
        physics.grounded.z = physics.velocity.z.signum();
        physics.velocity.z = 0.0;
    } else {
        // When physics.velocity is really small there's numerical precision problems. Since a
        // resolution is guaranteed. Move it back by whatever the smallest resolution
        // direction is.
        // let valid_axes = DVec3::select(
        //     backwards_time.cmpgt(DVec3::ZERO) & backwards_time.cmplt(delta_time * 10.0),
        //     backwards_time,
        //     DVec3::NAN,
        // );
        // if valid_axes.x.is_finite() || valid_axes.y.is_finite() || valid_axes.z.is_finite() {
        //     let valid_axes = DVec3::select(
        //         valid_axes.cmpeq(DVec3::splat(valid_axes.min_element())),
        //         valid_axes,
        //         DVec3::ZERO,
        //     );
        //     *move_back += (valid_axes + valid_axes / 100.0) * -velocity;
        // }
    }
}

fn update_object_map(
    mut object_map: ResMut<ObjectMap>,
    object_query: Query<(Entity, &GlobalTransform), (With<Physics>, Changed<GlobalTransform>)>,
) {
    for (entity, transform) in object_query.iter() {
        let chunk_position = ChunkPosition::from(transform.translation());
        object_map.insert_or_move(chunk_position, entity)
    }
}

fn trigger_update_on_block_change(
    object_map: Res<ObjectMap>,
    mut object_query: Query<&mut Physics>,
    mut block_updates: MessageReader<ChangedBlockEvent>,
) {
    for block_update in block_updates.read() {
        let chunk_position = ChunkPosition::from(block_update.position);
        for entity in object_map.iter_entities(&chunk_position) {
            if let Ok(mut physics) = object_query.get_mut(entity) {
                physics.velocity += f64::EPSILON;
            }
        }

        let above_position = block_update.position + IVec3::Y;
        let above_chunk_position = ChunkPosition::from(above_position);
        if above_chunk_position != chunk_position {
            for entity in object_map.iter_entities(&above_chunk_position) {
                if let Ok(mut physics) = object_query.get_mut(entity) {
                    physics.velocity += f64::EPSILON;
                }
            }
        }
    }
}
