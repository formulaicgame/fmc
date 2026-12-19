import bevy_pbr::render::mesh_view_bindings::{
    view,
    globals,
    fog,
};

import bevy_core_pipeline::tonemapping::screen_space_dither;

import bevy_pbr::render::forward_io::VertexOutput;

import bevy_pbr::render::utils::{dir_to_cube_uv, sample_cube_dir, rand_f, rand_vec2f};

import bevy_render::maths::{PI, powsafe};

import fmc::rendering::shaders::lighting::{sun_angle, sun_height, brightness, overcast, fog_color, VOID_COLOR, OVERCAST_COLOR};

const HORIZON = -0.05;
const DAY_COLOR: vec3<f32> = vec3<f32>(0.1, 0.4, 1.0);
const STAR_CELLS: f32 = 24.0;

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var sky_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1)
var texture_sampler: sampler;

@fragment
fn fragment(
    in: VertexOutput
) -> @location(0) vec4<f32> {
    // Move fragment position to be relative to the origin. All calculations are
    // done assuming a unit circle.
    let position = normalize(in.world_position.xyz - view.world_position.xyz);

    var color = background(DAY_COLOR, position);
    color = paint(color, twilight(position));

    if position.y > HORIZON {
        let sky_direction = rotate_z(position, -sun_angle());
        color = paint(color, stars(sky_direction));
        color = paint(color, sun(sky_direction));
        color = paint(color, moon(sky_direction));
    }

    color = mix(color, background(OVERCAST_COLOR, position), overcast());

    @if(TONEMAP_IN_SHADER && DEBAND_DITHER) {
        color = powsafe(color, 1.0 / 2.2);
        color += screen_space_dither(in.position.xy);
        // This conversion back to linear space is required because our output texture format is
        // SRGB; the GPU will assume our output is linear and will apply an SRGB conversion.
        color = powsafe(color, 2.2);
    }

    return vec4(color, 1.0);
}

fn paint(background: vec3<f32>, foreground: vec4<f32>) -> vec3<f32> {
    return mix(background, foreground.rgb, foreground.a);
}

fn background(day_color: vec3<f32>, position: vec3<f32>) -> vec3<f32> {
    let color = mix(VOID_COLOR, day_color, brightness());
    return mix(fog_color(fog).rgb, color, smoothstep(0.01, 0.50, position.y));
}

fn stars(sky_direction: vec3<f32>) -> vec4<f32> {
    let visibility = 1.0 - smoothstep(-0.5, -0.1, sun_height());
    if visibility <= 0.0 {
        // Nothing to draw during the day
        return vec4(0.0);
    }

    let side = dir_to_cube_uv(sky_direction);

    // Section the face into a grid where each cell holds <= 1 star.
    // Lets us only check for the star of the cell we are looking at.
    let cell = min(floor(side.uv * STAR_CELLS), vec2(STAR_CELLS - 1.0));
    var seed = u32((f32(side.face) * STAR_CELLS + cell.y) * STAR_CELLS + cell.x);
    let chance = rand_f(&seed);
    let placement = rand_vec2f(&seed);

    // The direction of the star, offset by 20% from any cell edge so it doesn't get cut off
    let star = sample_cube_dir((cell + 0.2 + 0.6 * placement) / STAR_CELLS, side.face);

    // Cells at the corners cluster, so fewer of them get a star.
    // The stars around the moon are removed so they don't show through its glow.
    let axes = abs(star);
    let cell_size = pow(max(axes.x, max(axes.y, axes.z)), 3.0);
    let is_empty = chance > 0.4 * cell_size;
    let is_behind_moon = star.x < -0.95;
    if is_empty || is_behind_moon {
        return vec4(0.0);
    }

    // The star is a cube with a random size and rotation. The size is relative to its distance, and
    // since trace_cube measures in cube widths, a smaller star is the same as one further away.
    let star_size = mix(0.002, 0.006, rand_f(&seed));
    let rotation = 2.0 * PI * rand_vec2f(&seed);
    let hit = trace_cube(sky_direction, star / star_size, rotation);
    return vec4(vec3(1.0), select(0.0, visibility, hit.is_hit));
}

fn sun(sky_direction: vec3<f32>) -> vec4<f32> {
    let center = vec3(8.0, 0.0, 0.0);
    let glow_color = vec3(1.0, 0.8, 0.26) * sun_color().rgb;

    // TODO: This needs some tuning
    let rim_strength = 0.7;
    let rim_length = 0.05;
    let halo_strength = 0.7;
    let halo_length = 0.2;

    var color = vec4(0.0);
    let visibility = smoothstep(HORIZON, 0.2, sun_height());
    if visibility > 0.0 {
        let from_cube = distance_to_cube(sky_direction, center, spin()) / length(center);
        let rim = rim_strength * exp(-from_cube / rim_length);

        let radius = 0.5 / length(center);
        let from_circle = max(distance(sky_direction, normalize(center)) - radius, 0.0);
        let halo = halo_strength * exp(-from_circle / halo_length);

        let glow = 1.0 - (1.0 - rim) * (1.0 - halo);
        color = vec4(glow_color, glow * visibility);
    }

    let hit = trace_cube(sky_direction, center, spin());
    if hit.is_hit {
        let uv = cube_uv(hit.point) * vec2(1.0, 0.5);
        let texel = textureSampleLevel(sky_texture, texture_sampler, uv, 0.0).rgb;
        color = vec4(texel * sun_color().rgb, 1.0);
    }

    return color;
}

fn moon(sky_direction: vec3<f32>) -> vec4<f32> {
    var color = vec4(0.4, 0.4, 0.7, 0.04) * smoothstep(0.96, 1.0, -sky_direction.x);

    let hit = trace_cube(sky_direction, vec3(-8.0, 0.0, 0.0), spin());
    if hit.is_hit {
        let uv = cube_uv(hit.point) * vec2(1.0, 0.5) + vec2(0.0, 0.5);
        let texel = textureSampleLevel(sky_texture, texture_sampler, uv, 0.0).rgb;
        // Tints the moon slightly blue
        let emission = vec3(1.0, 1.0, 1.8);
        color = vec4(texel * emission, 1.0);
    }

    // The sky lit up by the sun drowns out the fainter light of the moon
    color.a *= 1.0 - smoothstep(-0.5, -0.05, sun_height());
    return color;
}

fn spin() -> vec2<f32> {
    return vec2(PI / 6.0 + 2.0 * PI * globals.time / 3600.0);
}

struct CubeHit {
    is_hit: bool,
    point: vec3<f32>,
}

fn trace_cube(view_direction: vec3<f32>, center: vec3<f32>, rotation: vec2<f32>) -> CubeHit {
    var hit: CubeHit;

    // Early return for when we're looking away from the cube. The offset is how
    // far from its center we are looking in cube widths. The corners are the
    // furthest out at sqrt(0.75).
    let offset = cross(center, view_direction);
    if dot(offset, offset) > 0.75 {
        return hit;
    }

    let direction = rotate_z(rotate_y(view_direction, -rotation.x), -rotation.y);
    let origin = rotate_z(rotate_y(-center, -rotation.x), -rotation.y);

    let near = (-sign(direction) * 0.5 - origin) / direction;
    let far = (sign(direction) * 0.5 - origin) / direction;
    let enter = max(near.x, max(near.y, near.z));
    let leave = min(far.x, min(far.y, far.z));

    hit.is_hit = enter > 0.0 && enter < leave;
    hit.point = origin + direction * enter;

    return hit;
}

// Computing the actual distance to the cube would take iteration I think so we
// do this inaccurate measurement instead. Also makes for a nice effect where
// streaks come out from the corners of the sun.
fn distance_to_cube(view_direction: vec3<f32>, center: vec3<f32>, rotation: vec2<f32>) -> f32 {
    if dot(view_direction, center) < 0.0 {
        return length(center);
    }

    let direction = rotate_z(rotate_y(view_direction, -rotation.x), -rotation.y);
    let origin = rotate_z(rotate_y(-center, -rotation.x), -rotation.y);

    let size = abs(direction);
    let offset = abs(cross(origin, direction));
    let extent = 0.5 * (size.yzx + size.zxy);
    let gap = (offset - extent) / sqrt(max(1.0 - size * size, vec3(0.000001)));
    return max(0.0, max(gap.x, max(gap.y, gap.z)));
}

// Map the uv of the face onto our sky texture
fn cube_uv(point: vec3<f32>) -> vec2<f32> {
    let side = dir_to_cube_uv(point);

    // Coordinates on the classic unwrapped cube. i.e 4 wide 3 tall
    // right, left, top, bottom, front, back
    var squares = array<vec2<f32>, 6>(
        vec2(3.0, 1.0),
        vec2(1.0, 1.0),
        vec2(2.0, 0.0),
        vec2(2.0, 2.0),
        vec2(2.0, 1.0),
        vec2(0.0, 1.0),
    );
    let uv = squares[side.face] + clamp(side.uv, vec2(0.001), vec2(0.999));
    return uv / vec2(4.0, 3.0);
}

fn rotate_y(vector: vec3<f32>, angle: f32) -> vec3<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec3(c * vector.x + s * vector.z, vector.y, c * vector.z - s * vector.x);
}

fn rotate_z(vector: vec3<f32>, angle: f32) -> vec3<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec3(c * vector.x - s * vector.y, s * vector.x + c * vector.y, vector.z);
}

fn twilight(position: vec3<f32>) -> vec4<f32> {
    let color = vec3(0.95, 0.25, 0.08);
    // The sun heights where the color starts to show, is strongest, and is gone
    let lowest_sun = -0.2;
    let strongest_sun = 0.0;
    let highest_sun = 0.15;
    // How far above the horizon the color reaches
    let max_height = 0.35;
    // How much of the color the fake surface below the horizon reflects
    let reflectivity = 0.6;

    let rising = linearstep(lowest_sun, strongest_sun, sun_height());
    let fading = 1.0 - smoothstep(strongest_sun, highest_sun, sun_height());
    let strength = min(rising, fading);

    // Fades with the distance from the horizon, and away from the side the sun is on
    let height = abs(position.y - HORIZON) / max_height;
    let sun_side = normalize(position.xz).x * sign(cos(sun_angle()));
    let alpha = saturate(strength - height - (1.0 - sun_side));

    let reflection = select(reflectivity, 1.0, position.y >= HORIZON);
    return vec4(color, alpha) * reflection;
}

fn sun_color() -> vec4<f32> {
    let warm = vec4(1.0, 0.51, 0.21, 1.0);
    return mix(warm, vec4(1.0), smoothstep(0.0, 0.20, sun_height()));
}

fn linearstep(low: f32, high: f32, x: f32) -> f32 {
    return saturate((x - low) / (high - low));
}

