use bevy::{
    asset::{RenderAssetUsages, UntypedAssetId, load_internal_asset, uuid_handle},
    camera::{MainPassResolutionOverride, Viewport},
    core_pipeline::{
        Core3d, FullscreenShader,
        core_3d::{CORE_3D_DEPTH_FORMAT, main_opaque_pass_3d, main_transparent_pass_3d},
        oit::{
            OitBuffers, OrderIndependentTransparencySettings,
            resolve::{OitResolvePipelineId, node::oit_resolve},
        },
    },
    ecs::system::{SystemParamItem, lifetimeless::SRes},
    mesh::MeshVertexBufferLayoutRef,
    pbr::{
        DrawMesh, FogMeta, GpuFog, GpuLights, LightMeta, MeshInputUniform, MeshPipeline,
        MeshPipelineKey, MeshPipelineSystems, MeshPipelineViewLayoutKey, MeshUniform,
        RenderMeshInstances, SetMeshBindGroup, SetMeshViewBindGroup, SetMeshViewEmptyBindGroup,
        ViewFogUniformOffset, ViewKeyCache, ViewLightsUniformOffset,
    },
    platform::collections::HashSet,
    prelude::*,
    render::{
        Extract, Render, RenderApp, RenderDebugFlags, RenderStartup, RenderSystems,
        batching::{
            GetBatchData, GetFullBatchData,
            gpu_preprocessing::{
                GpuPreprocessingMode, GpuPreprocessingSupport, IndirectParametersMetadata,
                UntypedPhaseIndirectParametersBuffers,
            },
        },
        camera::{DirtySpecializations, ExtractedCamera, PendingQueues},
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        mesh::{
            RenderMesh,
            allocator::{MeshAllocator, MeshSlabs},
        },
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, BinnedPhaseItem, BinnedRenderPhasePlugin, BinnedRenderPhaseType,
            CachedRenderPipelinePhaseItem, DrawFunctionId, DrawFunctions, PhaseItem,
            PhaseItemBatchSetKey, PhaseItemExtraIndex, SetItemPipeline, ViewBinnedRenderPhases,
        },
        render_resource::*,
        renderer::{RenderContext, RenderDevice, ViewQuery},
        sync_world::{MainEntity, MainEntityHashSet},
        texture::{CachedTexture, TextureCache},
        view::{
            ExtractedView, NoIndirectDrawing, RenderVisibleEntities, RetainedViewEntity,
            ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms,
        },
    },
};
use nonmax::NonMaxU32;
use std::{f32::consts::TAU, ops::Range};

use crate::{
    assets::AssetState,
    game_state::GameState,
    player::camera::MainCamera,
    world::{Chunk, Origin},
};

pub const CLOUD_PREPASS_SHADER: Handle<Shader> =
    uuid_handle!("a206b28c-44ed-49eb-bddd-4ce631db920f");
pub const CLOUD_SHADER: Handle<Shader> = uuid_handle!("fb9a8e52-d5a6-458a-9c10-62e78154d5c3");

pub struct CloudPlugin;
impl Plugin for CloudPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((PostProcessPlugin, CloudPhasePlugin))
            .add_systems(OnEnter(AssetState::Loading), setup)
            .add_systems(OnEnter(GameState::Launcher), cleanup)
            .add_systems(Update, move_clouds.run_if(in_state(GameState::Playing)));
    }
}

#[derive(Component, Default)]
struct Clouds {
    origin_shift: IVec3,
}

impl Clouds {
    fn hash(values: &[i32]) -> f32 {
        let mut hash: u32 = 11;
        for value in values {
            hash = hash.wrapping_add(*value as u32);
            hash = hash.wrapping_add(hash << 10);
            hash ^= hash >> 6;
        }
        hash = hash.wrapping_add(hash << 3);
        hash ^= hash >> 11;
        hash = hash.wrapping_add(hash << 15);

        // Only want 23 bits of the result for the mantissa, rest is discarded and replaced
        // with exponent of 127 so the result is in range 1..2 then -1 to move the range down
        // to 0..1
        return f32::from_bits((hash >> 9) | (127 << 23)) - 1.0;
    }

    fn simplex(position: Vec2) -> f32 {
        const SKEW: f32 = 0.36602540;
        const UNSKEW: f32 = 0.21132487;

        let cell = (position + SKEW * position.element_sum()).floor();
        let from_cell = position - cell + UNSKEW * cell.element_sum();
        let middle = if from_cell.x > from_cell.y {
            Vec2::X
        } else {
            Vec2::Y
        };

        let mut sum = 0.0;
        for corner in [Vec2::ZERO, middle, Vec2::ONE] {
            let offset = from_cell - corner + UNSKEW * corner.element_sum();
            let lattice = (cell + corner).as_ivec2();
            let gradient = Vec2::from_angle(TAU * Self::hash(&[lattice.x, lattice.y]));
            let falloff = (0.5 - offset.length_squared()).max(0.0);
            sum += falloff.powi(4) * gradient.dot(offset);
        }

        return 99.2 * sum;
    }

    fn noise(position: Vec2) -> f32 {
        return (4.0 * Self::simplex(position * 0.05)
            + 2.0 * Self::simplex(position * 0.1 + 31.7)
            + Self::simplex(position * 0.2 + 74.3))
            / 7.0;
    }

    fn generate(distance: f32, origin: IVec3) -> Vec<Transform> {
        // Spacing is in block units
        let spacing: i32 = 10;
        // Make it repeat every 1 million blocks to avoid precision issues.
        let origin_x = origin.x % 1000000;
        let origin_z = origin.z % 1000000;
        let offset_x = origin_x % spacing;
        let offset_z = origin_z % spacing;
        let grid_x = origin_x / spacing;
        let grid_z = origin_z / spacing;

        let cells = (distance as i32 / spacing) as usize;

        // TODO: Simplex is just inlined for now because fmc_noise needs rust nightly.
        //       Doesn't work well with the long compile times and the github caches.
        // let noise = fmc_noise::Noise::simplex(0.05, 0).fbm(3, 0.5, 2.0);
        // let (samples, _, _) = noise.generate_2d(grid_x as f32, grid_z as f32, cells, cells);

        let mut clouds = Vec::with_capacity(cells * cells);
        for x in 0..cells {
            for z in 0..cells {
                let cell = IVec2::new(grid_x + x as i32, grid_z + z as i32);

                // Uniformly remove ~50% of the clouds
                let sparsity = 0.8;
                if Self::hash(&[cell.x, cell.y]) <= sparsity {
                    continue;
                }

                let noise = Self::noise(cell.as_vec2());
                if noise < 0.0 {
                    continue;
                }

                let mut x_position =
                    (-distance / 2.0) + x as f32 * spacing as f32 - offset_x as f32;
                let mut z_position =
                    (-distance / 2.0) + z as f32 * spacing as f32 - offset_z as f32;
                let y_position = 60.0 + 32.0 * noise - origin.y as f32;

                // Offset for variety
                let seed = noise.to_bits() as u64;
                let mut rng = crate::utils::Rng::new(seed);

                x_position += (rng.next_f32() - 0.5) * 2.0;
                z_position += (rng.next_f32() - 0.5) * 2.0;

                let width = 2.5 + 3.5 * rng.next_f32();
                let scale = Vec3::new(width, 1.0, width);

                clouds.push(
                    Transform::from_xyz(x_position, y_position, z_position).with_scale(scale),
                );
            }
        }

        return clouds;
    }
}

fn setup(mut commands: Commands) {
    commands.spawn((
        Clouds::default(),
        Transform::default(),
        Visibility::default(),
    ));
}

fn cleanup(mut commands: Commands, cloud_query: Query<Entity, With<Clouds>>) {
    if let Ok(entity) = cloud_query.single() {
        commands.entity(entity).despawn();
    }
}

fn move_clouds(
    mut commands: Commands,
    origin: Res<Origin>,
    time: Res<Time>,
    mut clouds: Query<(Entity, &mut Transform, &mut Clouds)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let (entity, mut transform, mut clouds) = clouds.single_mut().unwrap();
    transform.translation.z += time.delta_secs() * 1.5;
    let origin_shift = transform.translation.as_ivec3() / IVec3::splat(Chunk::SIZE as i32);
    if origin_shift != IVec3::ZERO || origin.is_changed() {
        clouds.origin_shift += origin_shift * Chunk::SIZE as i32;
        transform.translation %= Vec3::splat(Chunk::SIZE as f32);

        let mut ecs = commands.entity(entity);
        ecs.despawn_related::<Children>();

        let mut mesh = Cuboid::new(5.0, 5.0, 5.0).mesh().build();
        mesh.asset_usage = RenderAssetUsages::RENDER_WORLD;
        let mesh_handle = Mesh3d(meshes.add(mesh));

        ecs.with_children(|parent| {
            for transform in Clouds::generate(32.0 * 16.0, origin.as_ivec3() - clouds.origin_shift)
            {
                parent.spawn((
                    mesh_handle.clone(),
                    transform,
                    Cloud,
                    crate::world::MovesWithOrigin,
                ));
            }
        });
    }
}

#[derive(Component, ExtractComponent, Clone, Copy, Default)]
#[extract_app(RenderApp)]
struct Cloud;

pub struct CloudPhasePlugin;
impl Plugin for CloudPhasePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractComponentPlugin::<Cloud>::default(),
            BinnedRenderPhasePlugin::<Cloud3d, MeshPipeline>::new(RenderDebugFlags::default()),
        ));
        // We need to get the render app from the main app
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<SpecializedMeshPipelines<CloudPipeline>>()
            .init_resource::<DrawFunctions<Cloud3d>>()
            .add_render_command::<Cloud3d, DrawCloud3d>()
            .init_resource::<ViewBinnedRenderPhases<Cloud3d>>()
            .init_resource::<PendingCloudQueues>()
            .add_systems(
                RenderStartup,
                init_cloud_pipeline.after(MeshPipelineSystems),
            )
            .add_systems(ExtractSchedule, extract_camera_phases)
            .add_systems(
                Render,
                (
                    prepare_cloud_texture.in_set(RenderSystems::PrepareResources),
                    queue_custom_meshes.in_set(RenderSystems::QueueMeshes),
                ),
            );

        render_app.add_systems(
            Core3d,
            cloud_render_pass
                .after(main_opaque_pass_3d)
                .before(post_process_pass),
        );

        load_internal_asset!(
            app,
            CLOUD_PREPASS_SHADER,
            "shaders/clouds_prepass.wesl",
            Shader::from_wesl
        );

        load_internal_asset!(app, CLOUD_SHADER, "shaders/clouds.wesl", Shader::from_wesl);
    }
}

#[derive(Resource)]
struct CloudPipeline {
    mesh_pipeline: MeshPipeline,
}

fn init_cloud_pipeline(mut commands: Commands, mesh_pipeline: Res<MeshPipeline>) {
    commands.insert_resource(CloudPipeline {
        mesh_pipeline: mesh_pipeline.clone(),
    });
}

// For more information on how SpecializedMeshPipeline work, please look at the
// specialized_mesh_pipeline example
impl SpecializedMeshPipeline for CloudPipeline {
    type Key = MeshPipelineKey;

    fn specialize(
        &self,
        key: Self::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
        // We will only use the position of the mesh in our shader so we only need to specify that
        let mut vertex_attributes = Vec::new();
        if layout.0.contains(Mesh::ATTRIBUTE_POSITION) {
            // Make sure this matches the shader location
            vertex_attributes.push(Mesh::ATTRIBUTE_POSITION.at_shader_location(0));
        }
        // This will automatically generate the correct `VertexBufferLayout` based on the vertex attributes
        let vertex_buffer_layout = layout.0.get_layout(&vertex_attributes)?;

        let view_layout = self
            .mesh_pipeline
            .get_view_layout(MeshPipelineViewLayoutKey::from(key));

        Ok(RenderPipelineDescriptor {
            label: Some("Cloud Mesh Pipeline".into()),
            // We want to reuse the data from bevy so we use the same bind groups as the default
            // mesh pipeline
            layout: vec![
                // Bind group 0 is the view uniform
                view_layout.main_layout.clone(),
                view_layout.empty_layout.clone(),
                // Bind group 1 is the mesh uniform
                self.mesh_pipeline.mesh_layouts.model_only.clone(),
            ],
            vertex: VertexState {
                shader: CLOUD_PREPASS_SHADER.clone(),
                shader_defs: vec![],
                entry_point: Some("vertex".into()),
                buffers: vec![vertex_buffer_layout],
                ..default()
            },
            fragment: Some(FragmentState {
                shader: CLOUD_PREPASS_SHADER.clone(),
                shader_defs: vec![],
                entry_point: Some("fragment".into()),
                targets: vec![
                    // Clouds coverage
                    Some(ColorTargetState {
                        format: TextureFormat::R32Float,
                        blend: Some(BlendState {
                            color: BlendComponent {
                                src_factor: BlendFactor::One,
                                dst_factor: BlendFactor::One,
                                // Adds up the alpha of each cloud layer
                                operation: BlendOperation::Add,
                            },
                            alpha: BlendComponent::REPLACE,
                        }),
                        write_mask: ColorWrites::ALL,
                    }),
                    // Cloud depth
                    Some(ColorTargetState {
                        format: TextureFormat::R32Float,
                        blend: Some(BlendState {
                            color: BlendComponent {
                                src_factor: BlendFactor::One,
                                dst_factor: BlendFactor::One,
                                operation: BlendOperation::Max,
                            },
                            alpha: BlendComponent::REPLACE,
                        }),
                        write_mask: ColorWrites::ALL,
                    }),
                ],
                ..default()
            }),
            primitive: PrimitiveState {
                topology: key.primitive_topology(),
                front_face: FrontFace::Ccw,
                cull_mode: Some(Face::Back),
                polygon_mode: PolygonMode::Fill,
                ..default()
            },
            depth_stencil: Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::Greater),
                stencil: StencilState::default(),
                bias: DepthBiasState::default(),
            }),
            // It's generally recommended to specialize your pipeline for MSAA,
            // but it's not always possible
            multisample: MultisampleState::default(),
            ..default()
        })
    }
}

// We will reuse render commands already defined by bevy to draw a 3d mesh
type DrawCloud3d = (
    SetItemPipeline,
    // This will set the view bindings in group 0
    SetMeshViewBindGroup<0>,
    // This will set an empty bind group in group 1
    SetMeshViewEmptyBindGroup<1>,
    // This will set the mesh bindings in group 1
    SetMeshBindGroup<2>,
    // This will draw the mesh
    DrawMesh,
);

struct Cloud3d {
    /// Determines which objects can be placed into a *batch set*.
    ///
    /// Objects in a single batch set can potentially be multi-drawn together,
    /// if it's enabled and the current platform supports it.
    pub batch_set_key: Cloud3dBatchSetKey,
    /// An entity from which data will be fetched, including the mesh if
    /// applicable.
    pub representative_entity: (Entity, MainEntity),
    /// The ranges of instances.
    pub batch_range: Range<u32>,
    /// An extra index, which is either a dynamic offset or an index in the
    /// indirect parameters list.
    pub extra_index: PhaseItemExtraIndex,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cloud3dBatchSetKey {
    /// The identifier of the render pipeline.
    pub pipeline: CachedRenderPipelineId,

    /// The function used to draw.
    pub draw_function: DrawFunctionId,

    /// The IDs of the slabs of GPU memory in the mesh allocator that contain
    /// the mesh data.
    pub slabs: MeshSlabs,
}

impl PhaseItemBatchSetKey for Cloud3dBatchSetKey {
    fn indexed(&self) -> bool {
        self.slabs.index_slab_id.is_some()
    }
}

/// Data that must be identical in order to *batch* phase items together.
///
/// Note that a *batch set* (if multi-draw is in use) contains multiple batches.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cloud3dBinKey {
    /// The asset that this phase item is associated with.
    ///
    /// Normally, this is the ID of the mesh, but for non-mesh items it might be
    /// the ID of another type of asset.
    pub asset_id: UntypedAssetId,
}

impl PhaseItem for Cloud3d {
    #[inline]
    fn entity(&self) -> Entity {
        self.representative_entity.0
    }

    #[inline]
    fn main_entity(&self) -> MainEntity {
        self.representative_entity.1
    }

    #[inline]
    fn draw_function(&self) -> DrawFunctionId {
        self.batch_set_key.draw_function
    }

    #[inline]
    fn batch_range(&self) -> &Range<u32> {
        &self.batch_range
    }

    #[inline]
    fn batch_range_mut(&mut self) -> &mut Range<u32> {
        &mut self.batch_range
    }

    fn extra_index(&self) -> PhaseItemExtraIndex {
        self.extra_index.clone()
    }

    fn batch_range_and_extra_index_mut(&mut self) -> (&mut Range<u32>, &mut PhaseItemExtraIndex) {
        (&mut self.batch_range, &mut self.extra_index)
    }
}

impl BinnedPhaseItem for Cloud3d {
    type BatchSetKey = Cloud3dBatchSetKey;
    type BinKey = Cloud3dBinKey;

    #[inline]
    fn new(
        batch_set_key: Self::BatchSetKey,
        _bin_key: Self::BinKey,
        representative_entity: (Entity, MainEntity),
        batch_range: Range<u32>,
        extra_index: PhaseItemExtraIndex,
    ) -> Self {
        Cloud3d {
            batch_set_key,
            representative_entity,
            batch_range,
            extra_index,
        }
    }
}

impl CachedRenderPipelinePhaseItem for Cloud3d {
    #[inline]
    fn cached_pipeline(&self) -> CachedRenderPipelineId {
        self.batch_set_key.pipeline
    }
}

impl GetBatchData for CloudPipeline {
    type Param = (
        SRes<RenderMeshInstances>,
        SRes<RenderAssets<RenderMesh>>,
        SRes<MeshAllocator>,
    );
    type BatchSetCompareData = MeshSlabs;
    type BatchCompareData = AssetId<Mesh>;

    type BufferData = MeshUniform;

    fn get_batch_data(
        (mesh_instances, _render_assets, mesh_allocator): &SystemParamItem<Self::Param>,
        (_entity, main_entity): (Entity, MainEntity),
    ) -> Option<(
        Self::BufferData,
        Option<(Self::BatchSetCompareData, Self::BatchCompareData)>,
    )> {
        let RenderMeshInstances::CpuBuilding(ref mesh_instances) = **mesh_instances else {
            error!(
                "`get_batch_data` should never be called in GPU mesh uniform \
                building mode"
            );
            return None;
        };
        let mesh_instance = mesh_instances.get(&main_entity)?;
        let mesh_asset_id = mesh_instance.mesh_asset_id();
        let first_vertex_index = match mesh_allocator.mesh_vertex_slice(&mesh_asset_id) {
            Some(mesh_vertex_slice) => mesh_vertex_slice.range.start,
            None => 0,
        };
        let mesh_slabs = mesh_allocator.mesh_slabs(&mesh_asset_id)?;
        let metadata_index = mesh_allocator
            .mesh_metadata_slice(&mesh_asset_id)
            .map(|mesh_metadata_slice| mesh_metadata_slice.range.start);

        Some((
            MeshUniform::new(
                &mesh_instance.transforms,
                first_vertex_index,
                mesh_instance.material_bindings_index().slot,
                None,
                None,
                None,
                None,
                metadata_index,
            ),
            mesh_instance
                .should_batch()
                .then_some((mesh_slabs, mesh_asset_id)),
        ))
    }
}

impl GetFullBatchData for CloudPipeline {
    type BufferInputData = MeshInputUniform;

    fn get_index_and_compare_data(
        (mesh_instances, _, mesh_allocator): &SystemParamItem<Self::Param>,
        main_entity: MainEntity,
    ) -> Option<(
        NonMaxU32,
        Option<(Self::BatchSetCompareData, Self::BatchCompareData)>,
    )> {
        // This should only be called during GPU building.
        let RenderMeshInstances::GpuBuilding(ref mesh_instances) = **mesh_instances else {
            error!(
                "`get_index_and_compare_data` should never be called in CPU mesh uniform building \
                mode"
            );
            return None;
        };
        let mesh_instance = mesh_instances.get(&main_entity)?;
        let mesh_asset_id = mesh_instance.mesh_asset_id();
        let mesh_slabs = mesh_allocator.mesh_slabs(&mesh_asset_id)?;
        Some((
            NonMaxU32::new(mesh_instance.gpu_specific.current_uniform_index())?,
            mesh_instance
                .should_batch()
                .then_some((mesh_slabs, mesh_asset_id)),
        ))
    }

    fn get_binned_batch_data(
        (mesh_instances, _render_assets, mesh_allocator): &SystemParamItem<Self::Param>,
        main_entity: MainEntity,
    ) -> Option<Self::BufferData> {
        let RenderMeshInstances::CpuBuilding(ref mesh_instances) = **mesh_instances else {
            error!(
                "`get_binned_batch_data` should never be called in GPU mesh uniform building mode"
            );
            return None;
        };
        let mesh_instance = mesh_instances.get(&main_entity)?;
        let mesh_asset_id = mesh_instance.mesh_asset_id();
        let first_vertex_index = match mesh_allocator.mesh_vertex_slice(&mesh_asset_id) {
            Some(mesh_vertex_slice) => mesh_vertex_slice.range.start,
            None => 0,
        };
        let metadata_index = mesh_allocator
            .mesh_metadata_slice(&mesh_asset_id)
            .map(|mesh_metadata_slice| mesh_metadata_slice.range.start);

        Some(MeshUniform::new(
            &mesh_instance.transforms,
            first_vertex_index,
            mesh_instance.material_bindings_index().slot,
            None,
            None,
            None,
            None,
            metadata_index,
        ))
    }

    fn write_batch_indirect_parameters_metadata(
        indexed: bool,
        base_output_index: u32,
        batch_set_index: Option<NonMaxU32>,
        indirect_parameters_buffers: &mut UntypedPhaseIndirectParametersBuffers,
        indirect_parameters_offset: u32,
    ) {
        // Note that `IndirectParameters` covers both of these structures, even
        // though they actually have distinct layouts. See the comment above that
        // type for more information.
        let indirect_parameters = IndirectParametersMetadata {
            base_output_index,
            batch_set_index: match batch_set_index {
                None => !0,
                Some(batch_set_index) => u32::from(batch_set_index),
            },
            ..default()
        };

        if indexed {
            indirect_parameters_buffers
                .indexed
                .set(indirect_parameters_offset, indirect_parameters);
        } else {
            indirect_parameters_buffers
                .non_indexed
                .set(indirect_parameters_offset, indirect_parameters);
        }
    }

    fn get_binned_index(
        (mesh_instances, _, _): &SystemParamItem<Self::Param>,
        main_entity: MainEntity,
    ) -> Option<NonMaxU32> {
        // This should only be called during GPU building.
        let RenderMeshInstances::GpuBuilding(ref mesh_instances) = **mesh_instances else {
            error!(
                "`get_binned_index` should never be called in CPU mesh uniform \
                building mode"
            );
            return None;
        };

        mesh_instances
            .get(&main_entity)
            .and_then(|entity| NonMaxU32::new(entity.gpu_specific.current_uniform_index()))
    }
}

// When defining a phase, we need to extract it from the main world and add it to a resource
// that will be used by the render world. We need to give that resource all views that will use
// that phase
fn extract_camera_phases(
    mut cloud_phases: ResMut<ViewBinnedRenderPhases<Cloud3d>>,
    cameras: Extract<Query<(Entity, &Camera, Has<NoIndirectDrawing>), With<Camera3d>>>,
    mut live_entities: Local<HashSet<RetainedViewEntity>>,
    gpu_preprocessing_support: Res<GpuPreprocessingSupport>,
) {
    live_entities.clear();
    for (main_entity, camera, no_indirect_drawing) in &cameras {
        if !camera.is_active {
            continue;
        }

        let gpu_preprocessing_mode = gpu_preprocessing_support.min(if !no_indirect_drawing {
            GpuPreprocessingMode::Culling
        } else {
            GpuPreprocessingMode::PreprocessingOnly
        });

        // This is the main camera, so we use the first subview index (0)
        let retained_view_entity = RetainedViewEntity::new(main_entity.into(), None, 0);

        cloud_phases.prepare_for_new_frame(retained_view_entity, gpu_preprocessing_mode);

        live_entities.insert(retained_view_entity);
    }

    // Clear out all dead views.
    cloud_phases.retain(|camera_entity, _| live_entities.contains(camera_entity));
}

#[derive(Default, Deref, DerefMut, Resource)]
struct PendingCloudQueues(PendingQueues);

// This is a very important step when writing a custom phase.
//
// This system determines which meshes will be added to the phase.
fn queue_custom_meshes(
    custom_draw_functions: Res<DrawFunctions<Cloud3d>>,
    mut pipelines: ResMut<SpecializedMeshPipelines<CloudPipeline>>,
    pipeline_cache: Res<PipelineCache>,
    custom_draw_pipeline: Res<CloudPipeline>,
    render_meshes: Res<RenderAssets<RenderMesh>>,
    render_mesh_instances: Res<RenderMeshInstances>,
    mesh_allocator: Res<MeshAllocator>,
    gpu_preprocessing_support: Res<GpuPreprocessingSupport>,
    view_key_cache: Res<ViewKeyCache>,
    dirty_specializations: Res<DirtySpecializations>,
    mut pending_cloud_queues: ResMut<PendingCloudQueues>,
    mut custom_render_phases: ResMut<ViewBinnedRenderPhases<Cloud3d>>,
    mut views: Query<(&ExtractedView, &RenderVisibleEntities)>,
    has_marker: Query<(), With<Cloud>>,
    mut mesh_instances_queued_this_iteration_scratch_space: Local<MainEntityHashSet>,
) {
    for (view, visible_entities) in &mut views {
        let Some(custom_phase) = custom_render_phases.get_mut(&view.retained_view_entity) else {
            continue;
        };
        let draw_function = custom_draw_functions.read().id::<DrawCloud3d>();

        let Some(&view_key) = view_key_cache.get(&view.retained_view_entity) else {
            continue;
        };

        let Some(visible_mesh_entities) = visible_entities.get::<Mesh3d>() else {
            continue;
        };

        let view_pending_queues =
            pending_cloud_queues.prepare_for_new_frame(view.retained_view_entity);

        for &main_entity in
            dirty_specializations.iter_to_dequeue(view.retained_view_entity, visible_mesh_entities)
        {
            custom_phase.remove(main_entity);
        }

        for (render_entity, visible_entity) in dirty_specializations.iter_to_queue(
            view.retained_view_entity,
            visible_mesh_entities,
            &view_pending_queues.prev_frame,
            &mut mesh_instances_queued_this_iteration_scratch_space,
        ) {
            // We only want meshes with the marker component to be queued to our phase.
            if has_marker.get(*render_entity).is_err() {
                continue;
            }
            let Some(mesh_instance) = render_mesh_instances.render_mesh_queue_data(*visible_entity)
            else {
                view_pending_queues
                    .current_frame
                    .insert((*render_entity, *visible_entity));
                continue;
            };
            let Some(mesh) = render_meshes.get(mesh_instance.mesh_asset_id()) else {
                view_pending_queues
                    .current_frame
                    .insert((*render_entity, *visible_entity));
                continue;
            };

            // Specialize the key for the current mesh entity
            // For this example we only specialize based on the mesh topology
            // but you could have more complex keys and that's where you'd need to create those keys
            let mut mesh_key = view_key;
            mesh_key |= MeshPipelineKey::from_primitive_topology_and_strip_index(
                mesh.primitive_topology(),
                None,
            );

            let pipeline_id = pipelines.specialize(
                &pipeline_cache,
                &custom_draw_pipeline,
                mesh_key,
                &mesh.layout,
            );
            let pipeline_id = match pipeline_id {
                Ok(id) => id,
                Err(err) => {
                    error!("{}", err);
                    continue;
                }
            };
            let Some(slabs) = mesh_allocator.mesh_slabs(&mesh_instance.mesh_asset_id()) else {
                view_pending_queues
                    .current_frame
                    .insert((*render_entity, *visible_entity));
                continue;
            };

            let batch_set_key = Cloud3dBatchSetKey {
                pipeline: pipeline_id,
                draw_function,
                slabs,
            };
            let bin_key = Cloud3dBinKey {
                asset_id: mesh_instance.mesh_asset_id().into(),
            };

            custom_phase.add(
                batch_set_key,
                bin_key,
                (*render_entity, *visible_entity),
                mesh_instance.current_uniform_index,
                BinnedRenderPhaseType::mesh(
                    mesh_instance.should_batch(),
                    &gpu_preprocessing_support,
                ),
            );
        }
    }
}

fn cloud_render_pass(
    world: &World,
    view: ViewQuery<(
        &MainCamera,
        &ExtractedCamera,
        &ExtractedView,
        &ViewDepthStencilTexture,
        &CloudTextures,
        Option<&MainPassResolutionOverride>,
    )>,
    cloud_phases: Res<ViewBinnedRenderPhases<Cloud3d>>,
    mut ctx: RenderContext,
) {
    let view_entity = view.entity();
    let (_main_camera, camera, extracted_view, depth_texture, cloud_textures, resolution_override) =
        view.into_inner();

    let Some(cloud_phase) = cloud_phases.get(&extracted_view.retained_view_entity) else {
        return;
    };

    let mut render_pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("cloud prepass"),
        color_attachments: &[
            Some(RenderPassColorAttachment {
                view: &cloud_textures.coverage.default_view,
                resolve_target: None,
                depth_slice: None,
                ops: Operations::default(),
            }),
            Some(RenderPassColorAttachment {
                view: &cloud_textures.depth.default_view,
                resolve_target: None,
                depth_slice: None,
                ops: Operations::default(),
            }),
        ],
        depth_stencil_attachment: Some(depth_texture.get_attachment(StoreOp::Store)),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    if let Some(viewport) =
        Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution_override)
    {
        render_pass.set_camera_viewport(&viewport);
    }

    if let Err(err) = cloud_phase.render(&mut render_pass, world, view_entity) {
        error!("Error encountered while rendering the stencil phase {err:?}");
    }
}

struct PostProcessPlugin;
impl Plugin for PostProcessPlugin {
    fn build(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app.add_systems(
            Core3d,
            post_process_pass
                .after(main_transparent_pass_3d)
                .before(oit_resolve),
        );
    }

    fn finish(&self, app: &mut App) {
        // We need to get the render app from the main app
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };

        render_app
            // Initialize the pipeline
            .init_resource::<PostProcessPipeline>();
    }
}

fn post_process_pass(
    view: ViewQuery<(
        &MainCamera,
        &ViewTarget,
        &CloudTextures,
        &ViewUniformOffset,
        &ViewLightsUniformOffset,
        &ViewFogUniformOffset,
        Option<&OitResolvePipelineId>,
    )>,
    oit_buffers: Res<OitBuffers>,
    view_uniforms: Res<ViewUniforms>,
    light_meta: Res<LightMeta>,
    fog_meta: Res<FogMeta>,
    pipeline_cache: Res<PipelineCache>,
    post_process_pipeline: Res<PostProcessPipeline>,
    mut ctx: RenderContext,
) {
    let Some(pipeline) = pipeline_cache.get_render_pipeline(post_process_pipeline.pipeline_id)
    else {
        return;
    };
    let (
        _main_camera,
        view_target,
        cloud_textures,
        view_uniform_offset,
        view_lights_uniform_offset,
        view_fog_uniform_offset,
        oit_resolve_pipeline_id,
    ) = view.into_inner();

    let Some(oit_resolve_pipeline_id) = oit_resolve_pipeline_id else {
        return;
    };

    if pipeline_cache
        .get_render_pipeline(oit_resolve_pipeline_id.0)
        .is_none()
    {
        return;
    }

    let (
        Some(oit_settings),
        Some(oit_nodes_capacity),
        Some(oit_nodes),
        Some(oit_heads),
        Some(oit_atomic_counter),
    ) = (
        oit_buffers.settings.binding(),
        oit_buffers.nodes_capacity.binding(),
        oit_buffers.nodes.binding(),
        oit_buffers.heads.binding(),
        oit_buffers.atomic_counter.binding(),
    )
    else {
        return;
    };

    let post_process = view_target.post_process_write();

    // The bind_group gets created each frame.
    //
    // Normally, you would create a bind_group in the Queue set,
    // but this doesn't work with the post_process_write().
    // The reason it doesn't work is because each post_process_write will alternate the source/destination.
    // The only way to have the correct source/destination for the bind_group
    // is to make sure you get it during the node execution.
    let bind_group = ctx.render_device().create_bind_group(
        "post_process_bind_group",
        &pipeline_cache.get_bind_group_layout(&post_process_pipeline.layout),
        // It's important for this to match the BindGroupLayout defined in the PostProcessPipeline
        &BindGroupEntries::sequential((
            view_uniforms.uniforms.binding().unwrap().clone(),
            light_meta.view_gpu_lights.binding().unwrap().clone(),
            fog_meta.gpu_fogs.binding().unwrap().clone(),
            &cloud_textures.coverage.default_view,
            &cloud_textures.depth.default_view,
            post_process.source,
            &post_process_pipeline.sampler,
            oit_settings,
            oit_nodes_capacity,
            oit_nodes,
            oit_heads,
            oit_atomic_counter,
        )),
    );

    let mut render_pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("post_process_pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: post_process.destination,
            resolve_target: None,
            depth_slice: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    render_pass.set_render_pipeline(pipeline);
    render_pass.set_bind_group(
        0,
        &bind_group,
        &[
            view_uniform_offset.offset,
            view_lights_uniform_offset.offset,
            view_fog_uniform_offset.offset,
        ],
    );
    render_pass.draw(0..3, 0..1);
}

#[derive(Resource)]
struct PostProcessPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    pipeline_id: CachedRenderPipelineId,
}

impl FromWorld for PostProcessPipeline {
    fn from_world(world: &mut World) -> Self {
        let fullscreen_shader = FullscreenShader::from_world(world);
        let render_device = world.resource::<RenderDevice>();

        let layout = BindGroupLayoutDescriptor::new(
            // let layout = render_device.create_bind_group_layout(
            "post_process_bind_group_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    binding_types::uniform_buffer::<ViewUniform>(true),
                    binding_types::uniform_buffer::<GpuLights>(true),
                    binding_types::uniform_buffer::<GpuFog>(true),
                    // Cloud texture
                    binding_types::texture_2d(TextureSampleType::Float { filterable: true }),
                    // Cloud depth texture
                    binding_types::texture_2d(TextureSampleType::Float { filterable: true }),
                    // Screen texture
                    binding_types::texture_2d(TextureSampleType::Float { filterable: true }),
                    // Screen texture sampler
                    binding_types::sampler(SamplerBindingType::Filtering),
                    // OIT settings
                    binding_types::uniform_buffer::<OrderIndependentTransparencySettings>(false),
                    // OIT nodes capacity
                    binding_types::uniform_buffer::<u32>(false),
                    // OIT nodes
                    binding_types::storage_buffer_sized(false, None),
                    // OIT heads
                    binding_types::storage_buffer_sized(false, None),
                    // OIT atomic counter
                    binding_types::storage_buffer_sized(false, None),
                ),
            ),
        );

        let sampler = render_device.create_sampler(&SamplerDescriptor::default());

        let pipeline_id =
            world
                .resource_mut::<PipelineCache>()
                .queue_render_pipeline(RenderPipelineDescriptor {
                    label: Some("post_process_pipeline".into()),
                    layout: vec![layout.clone()],
                    vertex: fullscreen_shader.to_vertex_state(),
                    fragment: Some(FragmentState {
                        shader: CLOUD_SHADER.clone(),
                        shader_defs: vec!["OIT_ENABLED".into()],
                        entry_point: Some("fragment".into()),
                        targets: vec![Some(ColorTargetState {
                            format: TextureFormat::Rgba8UnormSrgb,
                            blend: None,
                            write_mask: ColorWrites::ALL,
                        })],
                        ..default()
                    }),
                    primitive: PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: MultisampleState::default(),
                    ..default()
                });

        Self {
            layout,
            sampler,
            pipeline_id,
        }
    }
}

#[derive(Component)]
struct CloudTextures {
    coverage: CachedTexture,
    depth: CachedTexture,
}

fn prepare_cloud_texture(
    mut commands: Commands,
    mut texture_cache: ResMut<TextureCache>,
    render_device: Res<RenderDevice>,
    views: Query<(Entity, &ExtractedCamera), With<MainCamera>>,
) {
    for (entity, camera) in &views {
        let Some(physical_target_size) = camera.physical_target_size else {
            continue;
        };

        let coverage = TextureDescriptor {
            label: Some("cloud coverage"),
            size: Extent3d {
                depth_or_array_layers: 1,
                width: physical_target_size.x,
                height: physical_target_size.y,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };

        let depth = TextureDescriptor {
            label: Some("cloud depth"),
            size: Extent3d {
                depth_or_array_layers: 1,
                width: physical_target_size.x,
                height: physical_target_size.y,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        };

        let textures = CloudTextures {
            coverage: texture_cache.get(&render_device, coverage),
            depth: texture_cache.get(&render_device, depth),
        };

        commands.entity(entity).insert(textures);
    }
}
