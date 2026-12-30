import bevy_pbr::render::{
    mesh_view_bindings::lights,
    mesh_view_types::Fog,
};

const VOID_COLOR: vec3<f32> = vec3<f32>(0.0003, 0.0005, 0.0012);
const OVERCAST_COLOR: vec3<f32> = vec3<f32>(0.45, 0.47, 0.5);
const ATMOSPHERIC_FOG_END: f32 = 128.0;

// The light level at a block position.
fn get_light(
    light_texture: texture_3d<f32>,
    _light_texture_sampler: sampler,
    light_origin: vec3<i32>,
    world_position: vec3<f32>,
    normal: vec3<f32>,
) -> f32 {
    let cell = light_cell(light_origin, world_position + normal * 0.01);
    return light_level_to_brightness(load_light(light_texture, cell).xy);
}

fn light_level_to_brightness(light_level: vec2<f32>) -> f32 {
    const DECAY: f32 = 0.7;
    let sun = pow(DECAY, 15.0 - light_level.x) * brightness();
    let artificial = pow(DECAY, 15.0 - light_level.y);
    return max(artificial, sun);
}

struct Light {
    brightness: f32,
    ambient_occlusion: f32,
};

// Blends the light of the 3x3 blocks in front of the face and applies ao.
fn get_smooth_light(
    light_texture: texture_3d<f32>,
    light_texture_sampler: sampler,
    light_origin: vec3<i32>,
    world_position: vec3<f32>,
    world_normal: vec3<f32>,
) -> Light {
    let is_axis_aligned = max(max(abs(world_normal.x), abs(world_normal.y)), abs(world_normal.z)) >= 0.99;
    if !is_axis_aligned {
        return Light(get_light(light_texture, light_texture_sampler, light_origin, world_position, world_normal), 1.0);
    }

    let normal = round(world_normal);
    let axis = abs(normal);

    // Nudged off the surface, into the block that lights it
    let position = world_position + normal * 0.01;
    let cell = light_cell(light_origin, position);
    let in_block = fract(position);

    // The two directions along the face
    let u_axis = axis.yzx;
    let v_axis = axis.zxy;
    let u = dot(in_block, u_axis);
    let v = dot(in_block, v_axis);
    let du = vec3<i32>(u_axis);
    let dv = vec3<i32>(v_axis);

    let center = load_light(light_texture, cell);
    let left = load_light(light_texture, cell - du);
    let right = load_light(light_texture, cell + du);
    let down = load_light(light_texture, cell - dv);
    let up = load_light(light_texture, cell + dv);
    let left_down = load_light(light_texture, cell - du - dv);
    let right_down = load_light(light_texture, cell + du - dv);
    let left_up = load_light(light_texture, cell - du + dv);
    let right_up = load_light(light_texture, cell + du + dv);

    let light = mix(
        mix(corner_light(center, left, down, left_down), corner_light(center, right, down, right_down), u),
        mix(corner_light(center, left, up, left_up), corner_light(center, right, up, right_up), u),
        v,
    );

    const OCCLUSION_FALLOFF: f32 = 1.2;
    const OCCLUSION_STRENGTH: f32 = 0.5;
    let occlusion = saturate(1.0 - light.z / 3.0);
    let ambient_occlusion = pow(1.0 - OCCLUSION_STRENGTH * pow(occlusion, OCCLUSION_FALLOFF), 2.2);
    return Light(light_level_to_brightness(light.xy), ambient_occlusion);
}

// Average of the lit blocks touching a corner, z is how many of the 3 neighbours are lit.
// The diagonal is ignored if both sides are dark so light doesn't leak through corners.
fn corner_light(center: vec3<f32>, side1: vec3<f32>, side2: vec3<f32>, diagonal: vec3<f32>) -> vec3<f32> {
    let sum = center + side1 + side2 + diagonal * max(side1.z, side2.z);
    return vec3<f32>(sum.xy / max(sum.z, 1.0), max(sum.z - 1.0, 0.0));
}

//fn sunlight() -> f32 {
//    // Clamps the time of day to -0.3..0.2 and maps it to 0..1. 
//    // The range is chosen so that the light will linger until the sun's halo is
//    // gone but reach full brightness quickly at sunrise.
//    let dawn_progress = saturate((sun_height() + 0.3) / 0.5);
//    // Exponential so it drops quickly at sunset to warn the player that night
//    // is coming. The floor keeps sunlit areas a bit brighter at night.
//    return max(pow(dawn_progress, 4.0), 0.05);
//}

fn fog_color(fog: Fog) -> vec4<f32> {
    let fog_end = fog.be.y;
    // TODO: This is just a heuristic. Maybe pass "atmospheric" in the
    // block's fog and smuggle that into the fog struct somewhere.
    let is_atmospheric = step(ATMOSPHERIC_FOG_END, fog_end);
    let day_color = mix(fog.base_color.rgb, OVERCAST_COLOR, overcast() * is_atmospheric);
    return vec4(mix(VOID_COLOR, day_color, brightness()), fog.base_color.a);
}

fn brightness() -> f32 {
    return smoothstep(-0.15, 0.50, sun_height()) * lights.ambient_color.b;
}

fn overcast() -> f32 {
    return 1.0 - pow(saturate(1.0 - lights.ambient_color.g), 2.2);
}

fn sun_height() -> f32 {
    return sin(sun_angle());
}

fn sun_angle() -> f32 {
    return lights.ambient_color.r;
}

// Where the light of the block at the position is stored. Can be outside the
// light texture, it will be corrected.
fn light_cell(light_origin: vec3<i32>, position: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(floor(position)) + light_origin;
}

// x: sunlight, y: artificial light, z: 1 if there is any light(solid blocks don't have any)
fn load_light(light_texture: texture_3d<f32>, cell: vec3<i32>) -> vec3<f32> {
    let texture_size = vec3<i32>(textureDimensions(light_texture));
    var texel_position = cell;
    texel_position = select(texel_position, texel_position - texture_size, cell >= texture_size);
    texel_position = select(texel_position, texel_position + texture_size, cell < vec3<i32>(0));
    let texel = textureLoad(light_texture, texel_position, 0);
    let light = u32(round(texel.r * 255.0));
    return vec3<f32>(f32(light >> 4u), f32(light & 15u), f32(light != 0u));
}
