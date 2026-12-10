import bevy_pbr::render::{
    mesh_functions,
    view_transformations::position_world_to_clip,
    mesh_view_bindings::{lights, globals, view},
    utils::{
        rand_range_u,
        rand_f,
    },
};

import fmc::rendering::shaders::lighting::get_light;

struct ParticleMaterialUniform {
    base_color: vec4<f32>,
    lifetime: vec2<f32>,
    animation_duration: f32,
    vertical_billboard: u32,
    unlit: u32,
    random_uv: vec2<u32>,
    spawn_time: f32,
    origin: vec3<i32>,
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

struct VertexInput {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normals: vec3<f32>,
    @location(2) uv: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) mesh_tag: u32,
    @location(3) world_position: vec4<f32>,
}


fn billboard(
    world_from_local: mat4x4<f32>,
    vertex_position: vec3<f32>,
    offset: vec3<f32>,
) -> vec4<f32> {
    let pivot = world_from_local[3].xyz;
    let width = length(world_from_local[0].xyz);
    let height = length(world_from_local[1].xyz);

    if material.vertical_billboard == 1u {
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

    let world_from_local = mesh_functions::get_world_from_local(in.instance_index);
    let world_position = billboard(world_from_local, in.position, in.normals);
    out.position = position_world_to_clip(world_position.xyz);
    out.world_position = world_position;

    out.mesh_tag = mesh_functions::get_tag(in.instance_index);

    if material.random_uv.y != 0 {
        var seed = out.mesh_tag;
        let range = material.random_uv.y - material.random_uv.x + 1;
        let pixel_size = material.random_uv.x + rand_range_u(range, &seed);
        let texture_dimensions = textureDimensions(texture);
        let offset = f32(rand_range_u(texture_dimensions.x - pixel_size, &seed)) / f32(texture_dimensions.x);
        out.uv = in.uv * f32(pixel_size) / f32(texture_dimensions.x) + offset;
    } else {
        out.uv = in.uv;
    }


    return out;
}

@fragment
fn fragment(
    in: VertexOutput
) -> @location(0) vec4<f32> {
    var output_color: vec4<f32>;

    let frames = f32(textureNumLayers(texture));
    let elapsed = globals.time - material.spawn_time;
    var frame_index = 0.0;
    if material.animation_duration > 0.0 {
        let frame = floor(elapsed * frames / material.animation_duration);
        frame_index = frame - frames * floor(frame / frames);
    } else if material.lifetime.y > 0.0 {
        var seed = in.mesh_tag;
        let lifetime = material.lifetime.x + (material.lifetime.y - material.lifetime.x) * rand_f(&seed);
        let fps = frames / lifetime;
        frame_index = min(floor(elapsed * fps), frames - 1.0);
    }

    output_color = textureSample(texture, texture_sampler, in.uv, i32(frame_index));
    output_color = output_color * material.base_color;

    if material.unlit == 0u {
        let light = get_light(
            light_texture,
            light_texture_sampler,
            material.origin,
            in.world_position.xyz,
            vec3(0.0),
        );

        // 0.7 to increase contrast
        output_color = vec4(output_color.rgb * light * 0.7, output_color.a);
    }

    if output_color.a < 0.5 {
        discard;
    }

    return output_color;
}
