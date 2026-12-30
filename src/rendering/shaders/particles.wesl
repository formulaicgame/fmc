import bevy_pbr::render::{
    mesh_functions,
    view_transformations::position_world_to_clip,
    mesh_view_bindings::{lights, view},
};

@if(PREPASS_PIPELINE)
import bevy_render::globals::Globals;
@else
import bevy_pbr::render::mesh_view_bindings::globals;

import bevy_pbr::render::utils::rand_f;
import bevy_render::maths::PI;
import fmc::rendering::shaders::lighting::get_light;

@if(OIT_ENABLED)
import bevy_core_pipeline::oit::draw::oit_draw;

const BILLBOARD_VERTICAL: u32 = 1u;
const BILLBOARD_VELOCITY: u32 = 2u;
const BILLBOARD_HORIZONTAL: u32 = 3u;

struct ParticleMaterialUniform {
    texture_count: u32,
    random_uv: vec2<u32>,
    billboard: u32,
    unlit: u32,
    spin: f32,
    animation_duration: f32,
    fade_distance: vec2<f32>,
}

struct ParticleInstance {
    color: vec4<f32>,
    overlay_color: vec4<f32>,
    velocity: vec3<f32>,
    spawn_time: f32,
    offset: vec3<f32>,
    lifetime: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0)
var<uniform> material: ParticleMaterialUniform;
@group(constants::MATERIAL_BIND_GROUP) @binding(1)
var texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2)
var texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(3)
var light_texture: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4)
var light_texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(5)
var<storage, read> instances: array<ParticleInstance>;
@group(constants::MATERIAL_BIND_GROUP) @binding(6)
var<storage, read> light_origin: vec3<i32>;

struct VertexInput {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world_position: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) overlay_color: vec4<f32>,
    @location(5) @interpolate(flat) frame_index: i32,
}


fn billboard(
    world_from_local: mat4x4<f32>,
    vertex_position: vec3<f32>,
    offset: vec3<f32>,
    velocity: vec3<f32>,
    billboard_mode: u32,
) -> vec4<f32> {
    let pivot = world_from_local[3].xyz;
    let width = length(world_from_local[0].xyz);
    let height = length(world_from_local[1].xyz);

    if billboard_mode == BILLBOARD_VERTICAL {
        let to_camera = view.world_position - pivot;
        let toward = normalize(vec3<f32>(to_camera.x, 0.0, to_camera.z));
        let right = vec3<f32>(toward.z, 0.0, -toward.x);
        let up = vec3<f32>(0.0, 1.0, 0.0);
        return vec4<f32>(
            pivot
                + right * (vertex_position.x * width + offset.x)
                + up * (vertex_position.y * height + offset.y)
                + toward * offset.z,
            1.0,
        );
    } else if billboard_mode == BILLBOARD_VELOCITY {
        var up = vec3<f32>(0.0, 1.0, 0.0);
        if dot(velocity, velocity) > 0.0001 {
            up = -normalize(velocity);
        }
        let right = normalize(cross(up, view.world_position - pivot));
        let toward = cross(right, up);
        return vec4<f32>(
            pivot
                + right * (vertex_position.x * width + offset.x)
                // XXX: Little hack with moving it up 0.5 to avoid having to do
                // aabb collision test for the whole particle. You really don't
                // want particles with this billboarding type to phase through
                // what they collide with.
                + up * ((vertex_position.y + 0.5) * height + offset.y)
                + toward * offset.z,
            1.0,
        );
    } else if billboard_mode == BILLBOARD_HORIZONTAL {
        let right = vec3<f32>(1.0, 0.0, 0.0);
        let up = vec3<f32>(0.0, 0.0, -1.0);
        let toward = vec3<f32>(0.0, 1.0, 0.0);
        return vec4<f32>(
            pivot
                + right * (vertex_position.x * width + offset.x)
                + up * (vertex_position.y * height + offset.y)
                + toward * offset.z,
            1.0,
        );
    } else {
        let right = view.world_from_view[0].xyz;
        let up = view.world_from_view[1].xyz;
        let toward = view.world_from_view[2].xyz;
        return vec4<f32>(
            pivot
                + right * (vertex_position.x * width + offset.x)
                + up * (vertex_position.y * height + offset.y)
                + toward * offset.z,
            1.0,
        );
    }
}

@vertex
fn vertex(
    in: VertexInput
) -> VertexOutput {
    var out: VertexOutput;

    let tag = mesh_functions::get_tag(in.instance_index);
    let instance = instances[tag];
    let elapsed = globals.time - instance.spawn_time;

    var seed = tag ^ bitcast<u32>(instance.spawn_time);

    var vertex_position = in.position;
    if material.spin != 0.0 {
        let start_angle = 2.0 * PI * rand_f(&seed);
        let spin = material.spin * (2.0 * rand_f(&seed) - 1.0);
        let angle = start_angle + spin * elapsed;
        vertex_position = vec3<f32>(
            cos(angle) * in.position.x - sin(angle) * in.position.y,
            sin(angle) * in.position.x + cos(angle) * in.position.y,
            in.position.z,
        );
    }

    let world_from_local = mesh_functions::get_world_from_local(in.instance_index);
    let world_position = billboard(
        world_from_local,
        vertex_position,
        instance.offset,
        instance.velocity,
        material.billboard,
    );
    out.position = position_world_to_clip(world_position.xyz);
    out.world_position = world_position;

    out.uv = in.uv;
    if material.random_uv.y != 0u {
        let texture_width = f32(textureDimensions(texture).x);
        let min_size = f32(material.random_uv.x);
        let max_size = max(f32(material.random_uv.y), min_size);
        let size = min(min_size + floor(rand_f(&seed) * (max_size - min_size + 1.0)), max_size);
        let max_offset = max(texture_width - size, 0.0);
        let offset = floor(vec2(rand_f(&seed), rand_f(&seed)) * max_offset);
        out.uv = (in.uv * size + offset) / texture_width;
    }

    let texture_index = min(
        u32(rand_f(&seed) * f32(material.texture_count)),
        material.texture_count - 1u,
    );
    let frames = f32(textureNumLayers(texture) / material.texture_count);
    var frame_index = 0.0;
    if material.animation_duration > 0.0 {
        let frame = floor(elapsed * frames / material.animation_duration);
        frame_index = frame - frames * floor(frame / frames);
    } else if instance.lifetime > 0.0 {
        let fps = frames / instance.lifetime;
        frame_index = min(floor(elapsed * fps), frames - 1.0);
    }

    out.frame_index = i32(f32(texture_index) * frames + frame_index);
    out.color = instance.color;
    out.overlay_color = instance.overlay_color;
    if material.fade_distance.y != 0.0 {
        let camera_distance = distance(view.world_position, world_from_local[3].xyz);
        let fade_length = max(material.fade_distance.y - material.fade_distance.x, 0.001);
        out.color.a *= saturate((material.fade_distance.y - camera_distance) / fade_length);
    }

    return out;
}

@if(PREPASS_PIPELINE) {
@group(0) @binding(1) var<uniform> globals: Globals;

@fragment
fn fragment(in: VertexOutput) {
    let alpha = textureSample(texture, texture_sampler, in.uv, in.frame_index).a * in.color.a;
    if alpha < 1.0 {
        discard;
    }
}
}
@else
@fragment
fn fragment(
    in: VertexOutput
) -> @location(0) vec4<f32> {
    var output_color: vec4<f32>;

    output_color = textureSample(texture, texture_sampler, in.uv, in.frame_index);
    output_color = apply_colors(output_color, in.color, in.overlay_color);

    if material.unlit == 0u {
        let light = get_light(
            light_texture,
            light_texture_sampler,
            light_origin,
            in.world_position.xyz,
            vec3(0.0),
        );

        // 0.7 to increase contrast
        output_color = vec4(output_color.rgb * light * 0.7, output_color.a);
    }

    if output_color.a < 1.0 {
        let distance = length(view.world_position - in.world_position.xyz);
        output_color.a *= exp(-distance * 0.02);
    }

    if output_color.a <= 0.0 {
        discard;
    }

    @if(OIT_ENABLED) {
        if output_color.a < 1.0 {
            oit_draw(in.position, vec4(output_color.rgb * output_color.a, output_color.a));
            discard;
        }
    }

    return output_color;
}

fn apply_colors(texel: vec4<f32>, base_color: vec4<f32>, overlay_color: vec4<f32>) -> vec4<f32> {
    let color = texel * base_color;
    if texel.r != texel.g || texel.g != texel.b {
        return color;
    }
    let k = max(overlay_color.a - 1.0, 0.01);
    let detail = (1.0 - exp(-k * texel.rgb)) / (1.0 - exp(-k));
    return vec4(detail * base_color.rgb * overlay_color.rgb, color.a);
}
