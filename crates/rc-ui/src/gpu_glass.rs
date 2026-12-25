use bytemuck::{Pod, Zeroable};
use eframe::egui_wgpu::{self, wgpu};
use parking_lot::Mutex;
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GlassUniforms {
    pub resolution: [f32; 2],
    pub time: f32,
    pub blur_strength: f32,
    pub accent_primary: [f32; 4],
    pub accent_secondary: [f32; 4],
    pub bg_tint: [f32; 4],
    pub frost_grain: f32,
    pub glow_intensity: f32,
    pub bass_energy: f32,
    pub has_texture: f32,
}

pub struct PendingBackdropUpload {
    pub id_tag: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// GPU-ресурсы нашего кастомного WGSL-пайплайна матового стекла на DirectX 12 / 11.
pub struct GlassGpuResources {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    backdrop_tex: wgpu::Texture,
    backdrop_size: (u32, u32),
    bind_group: wgpu::BindGroup,
    current_tex_tag: u64,
    pending_upload: Arc<Mutex<Option<PendingBackdropUpload>>>,
}

impl GlassGpuResources {
    pub fn register(
        render_state: &egui_wgpu::RenderState,
        pending_upload: Arc<Mutex<Option<PendingBackdropUpload>>>,
    ) {
        let device = &render_state.device;
        let queue = &render_state.queue;
        let target_format = render_state.target_format;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rc_glass_blur_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/glass_blur.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rc_glass_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rc_glass_pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rc_glass_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rc_glass_uniforms"),
            size: std::mem::size_of::<GlassUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rc_glass_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let fallback_pixels = [[18u8, 22, 34, 255]; 4].concat();
        let (backdrop_tex, fallback_view) =
            create_rgba_texture(device, queue, 2, 2, &fallback_pixels);
        let bind_group = create_glass_bind_group(
            device,
            &bind_group_layout,
            &uniform_buf,
            &fallback_view,
            &sampler,
        );

        render_state
            .renderer
            .write()
            .callback_resources
            .insert(Self {
                pipeline,
                bind_group_layout,
                uniform_buf,
                sampler,
                backdrop_tex,
                backdrop_size: (2, 2),
                bind_group,
                current_tex_tag: 0,
                pending_upload,
            });
    }
}

fn write_rgba_texture(
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * width.max(1)),
            rows_per_image: Some(height.max(1)),
        },
        size,
    );
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rc_glass_backdrop_tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write_rgba_texture(queue, &tex, width, height, rgba);
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_glass_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buf: &wgpu::Buffer,
    tex_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rc_glass_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(tex_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

pub struct GlassBackdropCallback {
    pub uniforms: GlassUniforms,
}

impl egui_wgpu::CallbackTrait for GlassBackdropCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(res) = resources.get_mut::<GlassGpuResources>() else {
            return Vec::new();
        };

        let maybe_upload = res.pending_upload.lock().take();
        if let Some(up) = maybe_upload
            && up.id_tag != res.current_tex_tag
            && up.rgba.len() == (up.width * up.height * 4) as usize
        {
            if res.backdrop_size == (up.width, up.height) {
                write_rgba_texture(queue, &res.backdrop_tex, up.width, up.height, &up.rgba);
            } else {
                let (tex, view) =
                    create_rgba_texture(device, queue, up.width, up.height, &up.rgba);
                res.bind_group = create_glass_bind_group(
                    device,
                    &res.bind_group_layout,
                    &res.uniform_buf,
                    &view,
                    &res.sampler,
                );
                res.backdrop_tex = tex;
                res.backdrop_size = (up.width, up.height);
            }
            res.current_tex_tag = up.id_tag;
        }

        let mut u = self.uniforms;
        if res.current_tex_tag != 0 {
            u.has_texture = 1.0;
        }
        queue.write_buffer(&res.uniform_buf, 0, bytemuck::bytes_of(&u));
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(res) = resources.get::<GlassGpuResources>() else {
            return;
        };
        render_pass.set_pipeline(&res.pipeline);
        render_pass.set_bind_group(0, &res.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}
