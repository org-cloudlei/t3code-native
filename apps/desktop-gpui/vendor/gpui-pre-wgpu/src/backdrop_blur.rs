//! Backdrop blurs ([`gpui::BackdropBlur`]): the passes are described in
//! `backdrop_blur.wgsl`. Pipelines are built on the first frame with a blur;
//! the textures the blurs use are released on the first frame without one.

use bytemuck::{Pod, Zeroable};
use gpui::{BackdropBlur, Bounds, DevicePixels, ScaledPixels, Scene, Size};
use std::num::NonZeroU64;

const SHADER: &str = include_str!("backdrop_blur.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurParams {
    bounds: [f32; 4],
    corner_radii: [f32; 4],
    content_mask: [f32; 4],
    capture_origin: [f32; 2],
    capture_size: [f32; 2],
    capture_texture_size: [f32; 2],
    blurred_size: [f32; 2],
    blurred_texture_size: [f32; 2],
    viewport_size: [f32; 2],
    downsample: f32,
    sigma: f32,
    saturation: f32,
    opacity: f32,
    premultiplied_alpha: u32,
    pad: [u32; 3],
}

struct Pipelines {
    format: wgpu::TextureFormat,
    premultiplied_alpha: bool,
    params_layout: wgpu::BindGroupLayout,
    downsample: wgpu::RenderPipeline,
    blur_horizontal: wgpu::RenderPipeline,
    blur_vertical: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
}

struct BlurTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl BlurTexture {
    fn new(
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Self {
            texture,
            view,
            bind_group,
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }

    fn covers(&self, size: (u32, u32)) -> bool {
        let own = self.size();
        own.0 >= size.0 && own.1 >= size.1
    }
}

/// Where a blur reads the target, and what it blurs that to.
struct PreparedBlur {
    capture_origin: (u32, u32),
    capture_size: (u32, u32),
    /// The downsampled backdrop's size, or `None` when there is nothing to blur.
    blurred_size: Option<(u32, u32)>,
}

struct FrameResources {
    capture: Option<BlurTexture>,
    /// The downsampled backdrop, then the horizontal pass's output.
    blurred: Option<[BlurTexture; 2]>,
    /// The frame, for targets that can't be copied from.
    offscreen: Option<BlurTexture>,
    params: wgpu::Buffer,
    /// Rebuilt with the buffer; also `None` while the pipelines it is laid out
    /// for were rebuilt.
    params_bind_group: Option<wgpu::BindGroup>,
}

/// What the blurs create their resources with.
pub(crate) struct BlurDevice<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub texture_layout: &'a wgpu::BindGroupLayout,
    pub sampler: &'a wgpu::Sampler,
    pub format: wgpu::TextureFormat,
}

#[derive(Default)]
pub(crate) struct BackdropBlurRenderer {
    pipelines: Option<Pipelines>,
    resources: Option<FrameResources>,
    prepared: Vec<Option<PreparedBlur>>,
}

/// Grows texture sizes in steps, so a blur that grows a little each frame
/// doesn't reallocate each frame.
fn texture_size(size: (u32, u32)) -> (u32, u32) {
    (size.0.next_multiple_of(128), size.1.next_multiple_of(128))
}

fn params_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("backdrop_blur_params"),
        size: size.next_power_of_two().max(1024),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn params_stride(device: &wgpu::Device) -> u64 {
    (std::mem::size_of::<BlurParams>() as u64)
        .next_multiple_of(device.limits().min_uniform_buffer_offset_alignment as u64)
}

impl BackdropBlurRenderer {
    /// Releases what the blurs use between frames, keeping only the pipelines.
    pub(crate) fn release(&mut self) {
        self.resources = None;
        self.prepared.clear();
    }

    /// Writes the parameters of the scene's blurs and makes sure their textures
    /// exist. Returns whether the scene has any blur.
    pub(crate) fn prepare(
        &mut self,
        gpu: &BlurDevice,
        scene: &Scene,
        viewport: Size<DevicePixels>,
        premultiplied_alpha: bool,
    ) -> bool {
        let BlurDevice {
            device,
            queue,
            texture_layout,
            sampler,
            format,
        } = *gpu;
        if scene.backdrop_blurs.is_empty() {
            self.release();
            return false;
        }
        if self.pipelines.as_ref().is_none_or(|pipelines| {
            pipelines.format != format || pipelines.premultiplied_alpha != premultiplied_alpha
        }) {
            self.pipelines = Some(Pipelines::new(
                device,
                texture_layout,
                format,
                premultiplied_alpha,
            ));
            if let Some(resources) = &mut self.resources {
                resources.params_bind_group = None;
            }
        }
        let pipelines = self.pipelines.as_ref().expect("pipelines were just built");

        let mut capture_extent = (0, 0);
        let mut blurred_extent = (0, 0);
        let mut params = Vec::with_capacity(scene.backdrop_blurs.len());
        self.prepared.clear();
        for blur in &scene.backdrop_blurs {
            let Some(capture) = blur.capture_bounds(viewport) else {
                self.prepared.push(None);
                params.push(BlurParams::zeroed());
                continue;
            };
            let capture_origin = (capture.origin.x.0 as u32, capture.origin.y.0 as u32);
            let capture_size = (capture.size.width.0 as u32, capture.size.height.0 as u32);
            capture_extent.0 = capture_extent.0.max(capture_size.0);
            capture_extent.1 = capture_extent.1.max(capture_size.1);
            let factor = blur.downsample_factor();
            let blurred_size = blur.blurs().then(|| {
                (
                    capture_size.0.div_ceil(factor),
                    capture_size.1.div_ceil(factor),
                )
            });
            if let Some(size) = blurred_size {
                blurred_extent.0 = blurred_extent.0.max(size.0);
                blurred_extent.1 = blurred_extent.1.max(size.1);
            }
            self.prepared.push(Some(PreparedBlur {
                capture_origin,
                capture_size,
                blurred_size,
            }));
            params.push(blur_params(
                blur,
                capture_origin,
                capture_size,
                blurred_size,
                viewport,
                premultiplied_alpha,
            ));
        }

        let stride = params_stride(device);
        let params_size = stride * params.len() as u64;
        let mut resources = self.resources.take().unwrap_or_else(|| FrameResources {
            capture: None,
            blurred: None,
            offscreen: None,
            params: params_buffer(device, params_size),
            params_bind_group: None,
        });
        if resources.params.size() < params_size || resources.params_bind_group.is_none() {
            if resources.params.size() < params_size {
                resources.params = params_buffer(device, params_size);
            }
            resources.params_bind_group =
                Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("backdrop_blur_params"),
                    layout: &pipelines.params_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &resources.params,
                            offset: 0,
                            size: NonZeroU64::new(std::mem::size_of::<BlurParams>() as u64),
                        }),
                    }],
                }));
        }
        if capture_extent.0 > 0
            && resources
                .capture
                .as_ref()
                .is_none_or(|texture| !texture.covers(capture_extent))
        {
            resources.capture = Some(BlurTexture::new(
                device,
                texture_layout,
                sampler,
                "backdrop_blur_capture",
                format,
                texture_size(capture_extent),
                wgpu::TextureUsages::COPY_DST,
            ));
        }
        if blurred_extent.0 > 0
            && resources
                .blurred
                .as_ref()
                .is_none_or(|[texture, _]| !texture.covers(blurred_extent))
        {
            let size = texture_size(blurred_extent);
            let new = |label| {
                BlurTexture::new(
                    device,
                    texture_layout,
                    sampler,
                    label,
                    format,
                    size,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                )
            };
            resources.blurred = Some([new("backdrop_blur_a"), new("backdrop_blur_b")]);
        }

        let capture_texture_size = resources.capture.as_ref().map(BlurTexture::size);
        let blurred_texture_size = resources
            .blurred
            .as_ref()
            .map(|[texture, _]| texture.size());
        let mut bytes = vec![0u8; params_size as usize];
        let as_floats = |size: Option<(u32, u32)>| {
            size.map_or([0.; 2], |(width, height)| [width as f32, height as f32])
        };
        for (index, (mut params, prepared)) in params.into_iter().zip(&self.prepared).enumerate() {
            if let Some(prepared) = prepared {
                params.capture_texture_size = as_floats(capture_texture_size);
                params.blurred_texture_size = if prepared.blurred_size.is_some() {
                    as_floats(blurred_texture_size)
                } else {
                    params.capture_texture_size
                };
            }
            let offset = index * stride as usize;
            bytes[offset..offset + std::mem::size_of::<BlurParams>()]
                .copy_from_slice(bytemuck::bytes_of(&params));
        }
        queue.write_buffer(&resources.params, 0, &bytes);
        self.resources = Some(resources);
        true
    }

    /// A texture to draw the frame into when the target can't be copied from.
    /// [`Self::present`] copies it to the target afterwards.
    pub(crate) fn offscreen_target(
        &mut self,
        gpu: &BlurDevice,
        size: Size<DevicePixels>,
    ) -> Option<(&wgpu::Texture, &wgpu::TextureView)> {
        let resources = self.resources.as_mut()?;
        let size = (size.width.0 as u32, size.height.0 as u32);
        if resources
            .offscreen
            .as_ref()
            .is_none_or(|texture| texture.size() != size)
        {
            resources.offscreen = Some(BlurTexture::new(
                gpu.device,
                gpu.texture_layout,
                gpu.sampler,
                "backdrop_blur_offscreen_frame",
                gpu.format,
                size,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            ));
        }
        let offscreen = resources.offscreen.as_ref()?;
        Some((&offscreen.texture, &offscreen.view))
    }

    /// Copies the frame drawn into [`Self::offscreen_target`] to `target`.
    pub(crate) fn present(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let (Some(pipelines), Some(resources)) = (&self.pipelines, &self.resources) else {
            return;
        };
        let Some(offscreen) = &resources.offscreen else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("backdrop_blur_present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipelines.present);
        pass.set_bind_group(0, resources.params_bind_group.as_ref(), &[0]);
        pass.set_bind_group(1, &offscreen.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Copies the backdrop of the scene's blur at `index` out of `target` and
    /// blurs it. Returns whether [`Self::draw_composite`] has anything to draw.
    pub(crate) fn encode_blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        index: usize,
        target: &wgpu::Texture,
    ) -> bool {
        let (Some(pipelines), Some(resources), Some(Some(prepared))) =
            (&self.pipelines, &self.resources, self.prepared.get(index))
        else {
            return false;
        };
        let Some(capture) = &resources.capture else {
            return false;
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: prepared.capture_origin.0,
                    y: prepared.capture_origin.1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &capture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: prepared.capture_size.0,
                height: prepared.capture_size.1,
                depth_or_array_layers: 1,
            },
        );
        let (Some(size), Some([first, second])) = (prepared.blurred_size, &resources.blurred)
        else {
            return true;
        };
        let offset = (index as u64 * params_stride(device)) as u32;
        let passes = [
            (&pipelines.downsample, capture, first),
            (&pipelines.blur_horizontal, first, second),
            (&pipelines.blur_vertical, second, first),
        ];
        for (pipeline, source, output) in passes {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("backdrop_blur"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_viewport(0.0, 0.0, size.0 as f32, size.1 as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, size.0, size.1);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, resources.params_bind_group.as_ref(), &[offset]);
            pass.set_bind_group(1, &source.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }

    /// Draws the blurred backdrop of the scene's blur at `index` into `pass`,
    /// which draws to the target the backdrop was copied from. Binds group 0,
    /// which the caller has to bind again.
    pub(crate) fn draw_composite(
        &self,
        device: &wgpu::Device,
        index: usize,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let (Some(pipelines), Some(resources), Some(Some(prepared))) =
            (&self.pipelines, &self.resources, self.prepared.get(index))
        else {
            return;
        };
        let source = if prepared.blurred_size.is_some() {
            resources.blurred.as_ref().map(|[first, _]| first)
        } else {
            resources.capture.as_ref()
        };
        let Some(source) = source else {
            return;
        };
        let offset = (index as u64 * params_stride(device)) as u32;
        pass.set_pipeline(&pipelines.composite);
        pass.set_bind_group(0, resources.params_bind_group.as_ref(), &[offset]);
        pass.set_bind_group(1, &source.bind_group, &[]);
        pass.draw(0..4, 0..1);
    }
}

fn blur_params(
    blur: &BackdropBlur,
    capture_origin: (u32, u32),
    capture_size: (u32, u32),
    blurred_size: Option<(u32, u32)>,
    viewport: Size<DevicePixels>,
    premultiplied_alpha: bool,
) -> BlurParams {
    let bounds = |bounds: Bounds<ScaledPixels>| {
        [
            bounds.origin.x.0,
            bounds.origin.y.0,
            bounds.size.width.0,
            bounds.size.height.0,
        ]
    };
    let (downsample, sigma, blurred_size) = match blurred_size {
        Some(size) => (
            blur.downsample_factor() as f32,
            blur.downsampled_sigma(),
            size,
        ),
        None => (1.0, 0.0, capture_size),
    };
    BlurParams {
        bounds: bounds(blur.bounds),
        corner_radii: [
            blur.corner_radii.top_left.0,
            blur.corner_radii.top_right.0,
            blur.corner_radii.bottom_right.0,
            blur.corner_radii.bottom_left.0,
        ],
        content_mask: bounds(blur.content_mask.bounds),
        capture_origin: [capture_origin.0 as f32, capture_origin.1 as f32],
        capture_size: [capture_size.0 as f32, capture_size.1 as f32],
        // The texture sizes are filled in once the textures exist.
        capture_texture_size: [0.0; 2],
        blurred_size: [blurred_size.0 as f32, blurred_size.1 as f32],
        blurred_texture_size: [0.0; 2],
        viewport_size: [viewport.width.0 as f32, viewport.height.0 as f32],
        downsample,
        sigma,
        saturation: blur.saturation,
        opacity: blur.opacity,
        premultiplied_alpha: premultiplied_alpha as u32,
        pad: [0; 3],
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        premultiplied_alpha: bool,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop_blur_shaders"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop_blur_params_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(std::mem::size_of::<BlurParams>() as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop_blur_layout"),
            bind_group_layouts: &[Some(&params_layout), Some(texture_layout)],
            immediate_size: 0,
        });
        let pipeline = |label: &str,
                        vertex: &str,
                        fragment: &str,
                        topology: wgpu::PrimitiveTopology,
                        blend: Option<wgpu::BlendState>,
                        depth_stencil: Option<wgpu::DepthStencilState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let fullscreen = |label, fragment| {
            pipeline(
                label,
                "vs_backdrop_fullscreen",
                fragment,
                wgpu::PrimitiveTopology::TriangleList,
                None,
                None,
            )
        };
        let composite = pipeline(
            "backdrop_blur_composite",
            "vs_backdrop_composite",
            "fs_backdrop_composite",
            wgpu::PrimitiveTopology::TriangleStrip,
            Some(if premultiplied_alpha {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            } else {
                wgpu::BlendState::ALPHA_BLENDING
            }),
            // Drawn first in a pass of the main frame, which has a depth attachment.
            Some(wgpu::DepthStencilState {
                format: crate::wgpu_renderer::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
        );
        Self {
            format,
            premultiplied_alpha,
            downsample: fullscreen("backdrop_blur_downsample", "fs_backdrop_downsample"),
            blur_horizontal: fullscreen("backdrop_blur_horizontal", "fs_backdrop_blur_horizontal"),
            blur_vertical: fullscreen("backdrop_blur_vertical", "fs_backdrop_blur_vertical"),
            present: fullscreen("backdrop_blur_present", "fs_backdrop_present"),
            composite,
            params_layout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_params_match_the_shader_layout() {
        assert_eq!(std::mem::size_of::<BlurParams>(), 128);
    }

    #[test]
    fn blur_shader_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(SHADER).expect("parse backdrop blur shader");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("validate backdrop blur shader");
    }
}
