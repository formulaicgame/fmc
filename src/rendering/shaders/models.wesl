import bevy_pbr::render::{
    mesh_functions,
    pbr_functions,
    pbr_bindings,
    pbr_types,
    view_transformations,
    skinning,
    mesh_view_bindings::{
        view,
        lights,
    },
};

@if(DISTANCE_FOG)
import bevy_pbr::render::mesh_view_bindings::fog;

import bevy_render::maths::powsafe;

import fmc::rendering::shaders::lighting::get_light;
import bevy_core_pipeline::tonemapping::{
    screen_space_dither,
    tone_mapping,
};

@if(MATERIAL_OIT_ENABLED)
import bevy_core_pipeline::oit::draw::oit_draw;

@group(constants::MATERIAL_BIND_GROUP) @binding(31)
var block_textures: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(32)
var block_textures_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(33)
var light_texture: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(34)
var light_texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(35)
var<uniform> origin: vec3<i32>;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @if(VERTEX_POSITIONS)
    @location(0) position: vec3<f32>,
    @if(VERTEX_NORMALS)
    @location(1) normal: vec3<f32>,
    @if(VERTEX_UVS_A)
    @location(2) uv: vec2<f32>,
    @if(VERTEX_UVS_B)
    @location(3) uv_b: vec2<f32>,
    @if(VERTEX_TANGENTS)
    @location(4) tangent: vec4<f32>,
    @if(VERTEX_COLORS)
    @location(5) color: vec4<f32>,
    @if(SKINNED)
    @location(6) joint_indices: vec4<u32>,
    @if(SKINNED)
    @location(7) joint_weights: vec4<f32>,
    @if(BLOCK_TEXTURE)
    @location(8) block_texture_index: u32,
    @if(MORPH_TARGETS)
    @builtin(vertex_index) index: u32,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @if(VERTEX_UVS_A)
    @location(2) uv: vec2<f32>,
    @if(VERTEX_TANGENTS)
    @location(3) world_tangent: vec4<f32>,
    @if(VERTEX_COLORS)
    @location(4) color: vec4<f32>,
    @if(BLOCK_TEXTURE)
    @location(5) @interpolate(flat) block_texture_index: i32,
};

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out: VertexOutput;

@if(SKINNED)
    var world_from_local = skinning::skin_model(
        vertex.joint_indices,
        vertex.joint_weights,
        vertex.instance_index
    );
@else
    // Use vertex_no_morph.instance_index instead of vertex.instance_index to work around a wgpu dx12 bug.
    // See https://github.com/gfx-rs/naga/issues/2416 .
    var world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);

@if(VERTEX_NORMALS && SKINNED)
    out.world_normal = skinning::skin_normals(world_from_local, vertex.normal);
@if(VERTEX_NORMALS && !SKINNED)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);

@if(VERTEX_POSITIONS) {
    out.world_position = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0)
    );
    out.position = view_transformations::position_world_to_clip(out.world_position.xyz);
}

@if(VERTEX_UVS)
    out.uv = vertex.uv;

@if(VERTEX_TANGENTS)
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world_from_local, vertex.tangent, vertex.instance_index);

@if(VERTEX_COLORS)
    out.color = vertex.color;

@if(BLOCK_TEXTURE)
    out.block_texture_index = i32(vertex.block_texture_index);

    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    var output_color: vec4<f32> = pbr_bindings::material.base_color;

@if(VERTEX_UVS && BLOCK_TEXTURE)
    output_color = output_color * textureSample(block_textures, block_textures_sampler, in.uv, in.block_texture_index);

@if(VERTEX_UVS) {
    // TODO: Since this blends with the color below it the perspective is ruined at an angle. Hard to explain
    //       in words, but can be seen easily. Some squares appear larger than expected when indented.
    //       If the texture of the block it is applied to is passed together with the depth map we could offset
    //       the uv position of the color texture to get the accurate color I think.
    //       It's also needed when overlayed on transparent(masked) textures
    if ((pbr_bindings::material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_DEPTH_MAP_BIT) != 0u) {
        let color = textureSampleBias(pbr_bindings::depth_map_texture, pbr_bindings::depth_map_sampler, in.uv, view.mip_bias);

        // Only opaque parts of the texture are used to create the illusion.
        if color.a < 0.1 {
            discard;
        }

        // Idea taken from https://github.com/DartCat25/resourcepacks/tree/main/3d-breaking
        //
        // It uses the view direction(camera -> position) to decide what the offset should be.
        // The view direction must be expressed in the texture's frame: x along the texture's u
        // axis, y -> v axis, z along the surface normal. The original shader hardcodes
        // these axes per face. Instead we measure how position and uv each change across the
        // surface and solve for the world direction in which u and v increases.
        let dp_dx = dpdx(in.world_position.xyz);
        let dp_dy = dpdy(in.world_position.xyz);
        let duv_dx = dpdx(in.uv);
        let duv_dy = dpdy(in.uv);

        // Equations:
        //   dp_dx == u_direction * duv_dx.x + v_direction * duv_dx.y
        //   dp_dy == u_direction * duv_dy.x + v_direction * duv_dy.y
        let det = duv_dx.x * duv_dy.y - duv_dy.x * duv_dx.y;
        let u_direction = (dp_dx * duv_dy.y - dp_dy * duv_dx.y) / det;
        let v_direction = (dp_dy * duv_dx.x - dp_dx * duv_dy.x) / det;

        // Dividing by the squared length instead of normalizing preserves how much the texture
        // is stretched over the surface. The offset then comes out in uv units of equal world
        // length on both axes, so the shadows keep their proportions when the texture is
        // stretched over something bigger than a block, e.g. a door.
        let normal = normalize(in.world_normal);
        let coordinate_transform = mat3x3(
            u_direction / dot(u_direction, u_direction),
            v_direction / dot(v_direction, v_direction),
            normal,
        );
        let view_direction = (in.world_position.xyz - view.world_position.xyz) * coordinate_transform;

        let texture_size = textureDimensions(pbr_bindings::depth_map_texture);
        let offset: vec2<f32> = view_direction.xy / -view_direction.z / f32(texture_size.x) * 0.5;

        // TODO: Whenever the offset pushes it off the edge of the texture it doesn't register as alpha == 0 
        //       This causes edges to not be painted correctly.
        //       Maybe this is wanted behaviour though? Just make the texture line up at the edges and it will
        //       kinda look like a little chunk of the block has been removed somewhat?
        //
        // Increment offset until we hit a transparent part of the texture.
        // Color it very dark to create the illusion of being an edge
        for (var i = 1; i <= 16; i++) {
            let uv = in.uv + offset / 16.0 * f32(i);
            let sample = textureSampleBias(pbr_bindings::depth_map_texture, pbr_bindings::depth_map_sampler, uv, view.mip_bias);
            if sample.a < 0.1 {
                let color = vec4(0.0, 0.0, 0.0, 0.85);
                @if(MATERIAL_OIT_ENABLED) {
                    oit_draw(in.position, color);
                    discard;
                } @else {
                    output_color = color;
                    return output_color;
                }
            }
        }

        @if(MATERIAL_OIT_ENABLED) {
            oit_draw(in.position, vec4(0.0, 0.0, 0.0, 0.45));
            if true {
                discard;
            }
        }
        return vec4(0.0, 0.0, 0.0, 0.45);
        //if i > 16 {
        //    let sample = textureSampleBias(pbr_bindings::depth_map_texture, pbr_bindings::depth_map_sampler, uv + offset, view.mip_bias);

        //}
    }
}

@if(VERTEX_COLORS)
    output_color = output_color * in.color;

    // TODO: The 1.2 is a scaling factor to make it look bright enough, idk if it's the models
    // themselves or something else in the shader that makes them darker than they should be.
    let light = get_light(
        light_texture,
        light_texture_sampler,
        origin,
        in.world_position.xyz,
        normalize(in.world_normal),
    ) * 1.2;

    output_color = vec4(output_color.rgb * light, output_color.a);
    
    // TODO: The bottom is just given a somewhat dark color, but should be significantly darker than the sides.
    //
    // If the face is angled down/up it is given a lighting penalty between -0.2 and 0.2
    // if the face is angled right/left it is given no lighting penalty, but if front/back it is given a penalty of 0.3
    let top_deflection = dot(in.world_normal, vec3(0.0, 1.0, 0.0)) * 0.2;
    // Notice how it inverts the absolute of the dot product. This is so that vertices pointing up and down will
    // result in 1.0 and not 0.0 as their vec2 dot product will always yield zero when x and z = 0.
    let deflection: f32 = 0.5 + (1.0 - abs(dot(vec2(1.0, 0.0), in.world_normal.xz))) * (0.3 + top_deflection);
    output_color = vec4(output_color.rgb * deflection, output_color.a);

@if(VERTEX_UVS)
    if ((pbr_bindings::material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u) {
        output_color = output_color * textureSampleBias(pbr_bindings::base_color_texture, pbr_bindings::base_color_sampler, in.uv, view.mip_bias);
    }

    output_color = pbr_functions::alpha_discard(
        pbr_bindings::material.flags,
        pbr_bindings::material.alpha_cutoff,
        output_color,
    );

// TODO: Wrong, see block shader for how it should be applied
@if(DISTANCE_FOG)
    // fog
    if ((pbr_bindings::material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT) != 0u) {
        output_color = pbr_functions::apply_fog(fog, output_color, in.world_position.xyz, view.world_position.xyz, in.position.xy);
    }

@if(TONEMAP_IN_SHADER) {
    // TODO: This makes the colors so bland...
    //output_color = tone_mapping(output_color, view.color_grading);
    @if(DEBAND_DITHER) {
        var output_rgb = output_color.rgb;
        output_rgb = powsafe(output_rgb, 1.0 / 2.2);
        output_rgb = output_rgb + screen_space_dither(in.position.xy);
        // This conversion back to linear space is required because our output texture format is
        // SRGB; the GPU will assume our output is linear and will apply an SRGB conversion.
        output_rgb = powsafe(output_rgb, 2.2);
        output_color = vec4(output_rgb, output_color.a);
    }
}
@if(PREMULTIPLY_ALPHA)
    output_color = pbr_functions::premultiply_alpha(pbr_bindings::material.flags, output_color);
    return output_color;
}
