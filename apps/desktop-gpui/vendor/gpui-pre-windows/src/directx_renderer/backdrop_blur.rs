//! Backdrop blurs ([`gpui::BackdropBlur`]) for the DirectX renderer, built like
//! gpui-pre-wgpu's `backdrop_blur.rs`; the passes are in `shaders.hlsl`.
//! Shaders are built on the first frame with a blur; the textures the blurs use
//! are released on the first frame without one. A swap chain's back buffer can
//! always be copied from, so frames with blurs are never drawn offscreen.

use super::{
    RENDER_TARGET_FORMAT, create_blend_state, create_constant_buffer, create_fragment_shader,
    create_opaque_blend_state, create_vertex_shader,
    shader_resources::{RawShaderBytes, ShaderModule, ShaderTarget},
    update_buffer,
};
use anyhow::{Context as _, Result};
use gpui::{BackdropBlur, Bounds, DevicePixels, ScaledPixels, Scene, Size};
use std::slice;
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*};

/// Where the blur shaders read their parameters, texture and sampler.
const PARAMS_SLOT: u32 = 2;
const TEXTURE_SLOT: u32 = 5;
const SAMPLER_SLOT: u32 = 1;

/// Laid out like the `BackdropBlurParams` constant buffer in `shaders.hlsl`.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct BackdropBlurParams {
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
    fullscreen_vertex: ID3D11VertexShader,
    downsample: ID3D11PixelShader,
    blur_horizontal: ID3D11PixelShader,
    blur_vertical: ID3D11PixelShader,
    composite_vertex: ID3D11VertexShader,
    composite: ID3D11PixelShader,
    blend_state: ID3D11BlendState,
    opaque_blend_state: ID3D11BlendState,
    /// The passes neither test nor write depth.
    depth_stencil_state: ID3D11DepthStencilState,
    sampler: Option<ID3D11SamplerState>,
    params: Option<ID3D11Buffer>,
}

struct BlurTexture {
    texture: ID3D11Texture2D,
    view: Option<ID3D11ShaderResourceView>,
    target: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
}

impl BlurTexture {
    fn new(device: &ID3D11Device, size: (u32, u32), render_target: bool) -> Result<Self> {
        let mut bind_flags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        if render_target {
            bind_flags |= D3D11_BIND_RENDER_TARGET.0 as u32;
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: RENDER_TARGET_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind_flags,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        let mut view = None;
        let mut target = None;
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.as_ref().context("creating backdrop blur texture")?;
            device.CreateShaderResourceView(texture, None, Some(&mut view))?;
            if render_target {
                device.CreateRenderTargetView(texture, None, Some(&mut target))?;
            }
        }
        Ok(Self {
            texture: texture.context("creating backdrop blur texture")?,
            view,
            target,
            size,
        })
    }

    fn covers(&self, size: (u32, u32)) -> bool {
        self.size.0 >= size.0 && self.size.1 >= size.1
    }
}

/// Where a blur reads the target, and what it blurs that to.
struct PreparedBlur {
    capture_origin: (u32, u32),
    capture_size: (u32, u32),
    /// The downsampled backdrop's size, or `None` when there is nothing to blur.
    blurred_size: Option<(u32, u32)>,
    params: BackdropBlurParams,
}

#[derive(Default)]
enum PipelineState {
    #[default]
    Unbuilt,
    Built(Pipelines),
    /// The shaders failed to build, so blurs are left out of frames.
    Failed,
}

#[derive(Default)]
pub(super) struct BackdropBlurRenderer {
    pipelines: PipelineState,
    capture: Option<BlurTexture>,
    /// The downsampled backdrop, then the horizontal pass's output.
    blurred: Option<[BlurTexture; 2]>,
    prepared: Vec<Option<PreparedBlur>>,
}

/// Grows texture sizes in steps, so a blur that grows a little each frame
/// doesn't reallocate each frame.
fn texture_size(size: (u32, u32)) -> (u32, u32) {
    (size.0.next_multiple_of(128), size.1.next_multiple_of(128))
}

impl BackdropBlurRenderer {
    /// Releases what the blurs use between frames, keeping only the shaders.
    pub(super) fn release(&mut self) {
        self.capture = None;
        self.blurred = None;
        self.prepared.clear();
    }

    fn pipelines(&self) -> Option<&Pipelines> {
        match &self.pipelines {
            PipelineState::Built(pipelines) => Some(pipelines),
            PipelineState::Unbuilt | PipelineState::Failed => None,
        }
    }

    /// Works out the parameters of the scene's blurs and makes sure their
    /// textures exist. Returns whether the scene has any blur to draw.
    pub(super) fn prepare(
        &mut self,
        device: &ID3D11Device,
        scene: &Scene,
        viewport: Size<DevicePixels>,
    ) -> Result<bool> {
        if let PipelineState::Unbuilt = self.pipelines
            && !scene.backdrop_blurs.is_empty()
        {
            self.pipelines = match Pipelines::new(device) {
                Ok(pipelines) => PipelineState::Built(pipelines),
                Err(error) => {
                    log::error!("backdrop blurs are disabled: {error:#}");
                    PipelineState::Failed
                }
            };
        }
        if scene.backdrop_blurs.is_empty() || self.pipelines().is_none() {
            self.release();
            return Ok(false);
        }

        let mut capture_extent = (0, 0);
        let mut blurred_extent = (0, 0);
        self.prepared.clear();
        for blur in &scene.backdrop_blurs {
            let Some(capture) = blur.capture_bounds(viewport) else {
                self.prepared.push(None);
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
                params: blur_params(blur, capture_origin, capture_size, blurred_size, viewport),
            }));
        }

        if capture_extent.0 > 0
            && self
                .capture
                .as_ref()
                .is_none_or(|texture| !texture.covers(capture_extent))
        {
            self.capture = Some(BlurTexture::new(
                device,
                texture_size(capture_extent),
                false,
            )?);
        }
        if blurred_extent.0 > 0
            && self
                .blurred
                .as_ref()
                .is_none_or(|[texture, _]| !texture.covers(blurred_extent))
        {
            let size = texture_size(blurred_extent);
            self.blurred = Some([
                BlurTexture::new(device, size, true)?,
                BlurTexture::new(device, size, true)?,
            ]);
        }

        let as_floats = |texture: Option<&BlurTexture>| {
            texture.map_or([0.; 2], |texture| {
                [texture.size.0 as f32, texture.size.1 as f32]
            })
        };
        let capture_texture_size = as_floats(self.capture.as_ref());
        let blurred_texture_size = as_floats(self.blurred.as_ref().map(|[texture, _]| texture));
        for prepared in self.prepared.iter_mut().flatten() {
            prepared.params.capture_texture_size = capture_texture_size;
            prepared.params.blurred_texture_size = if prepared.blurred_size.is_some() {
                blurred_texture_size
            } else {
                capture_texture_size
            };
        }
        Ok(true)
    }

    /// Copies the backdrop of the scene's blur at `index` out of `target`,
    /// blurs it, and draws it back through `target_view` over `viewport`.
    /// Leaves `target_view` bound without a depth buffer, and the blur's
    /// pipeline state set.
    pub(super) fn apply(
        &self,
        device_context: &ID3D11DeviceContext,
        index: usize,
        target: &ID3D11Texture2D,
        target_view: &Option<ID3D11RenderTargetView>,
        viewport: &D3D11_VIEWPORT,
    ) -> Result<()> {
        let (Some(pipelines), Some(capture), Some(Some(prepared))) =
            (self.pipelines(), &self.capture, self.prepared.get(index))
        else {
            return Ok(());
        };
        let params = pipelines
            .params
            .as_ref()
            .context("backdrop blur params missing")?;
        let unbind_texture = [None];
        unsafe {
            device_context.OMSetRenderTargets(None, None);
            let source_box = D3D11_BOX {
                left: prepared.capture_origin.0,
                top: prepared.capture_origin.1,
                front: 0,
                right: prepared.capture_origin.0 + prepared.capture_size.0,
                bottom: prepared.capture_origin.1 + prepared.capture_size.1,
                back: 1,
            };
            device_context.CopySubresourceRegion(
                &capture.texture,
                0,
                0,
                0,
                0,
                target,
                0,
                Some(&source_box),
            );
        }
        update_buffer(device_context, params, slice::from_ref(&prepared.params))?;
        unsafe {
            device_context
                .VSSetConstantBuffers(PARAMS_SLOT, Some(slice::from_ref(&pipelines.params)));
            device_context
                .PSSetConstantBuffers(PARAMS_SLOT, Some(slice::from_ref(&pipelines.params)));
            device_context.PSSetSamplers(SAMPLER_SLOT, Some(slice::from_ref(&pipelines.sampler)));
            device_context.OMSetDepthStencilState(&pipelines.depth_stencil_state, 0);
        }

        let mut composite_source = capture;
        if let (Some(size), Some([first, second])) = (prepared.blurred_size, &self.blurred) {
            let blurred_viewport = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size.0 as f32,
                Height: size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let passes = [
                (&pipelines.downsample, capture, first),
                (&pipelines.blur_horizontal, first, second),
                (&pipelines.blur_vertical, second, first),
            ];
            unsafe {
                device_context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                device_context.VSSetShader(&pipelines.fullscreen_vertex, None);
                device_context.OMSetBlendState(&pipelines.opaque_blend_state, None, 0xFFFFFFFF);
                device_context.RSSetViewports(Some(slice::from_ref(&blurred_viewport)));
                for (shader, source, output) in passes {
                    // A texture can't be read while it is the render target, so
                    // the previous pass's input is unbound first.
                    device_context.PSSetShaderResources(TEXTURE_SLOT, Some(&unbind_texture));
                    device_context.OMSetRenderTargets(Some(slice::from_ref(&output.target)), None);
                    device_context
                        .PSSetShaderResources(TEXTURE_SLOT, Some(slice::from_ref(&source.view)));
                    device_context.PSSetShader(shader, None);
                    device_context.Draw(3, 0);
                }
                device_context.PSSetShaderResources(TEXTURE_SLOT, Some(&unbind_texture));
            }
            composite_source = first;
        }

        unsafe {
            device_context.OMSetRenderTargets(Some(slice::from_ref(target_view)), None);
            device_context.RSSetViewports(Some(slice::from_ref(viewport)));
            device_context
                .PSSetShaderResources(TEXTURE_SLOT, Some(slice::from_ref(&composite_source.view)));
            device_context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            device_context.VSSetShader(&pipelines.composite_vertex, None);
            device_context.PSSetShader(&pipelines.composite, None);
            device_context.OMSetBlendState(&pipelines.blend_state, None, 0xFFFFFFFF);
            device_context.Draw(4, 0);
            device_context.PSSetShaderResources(TEXTURE_SLOT, Some(&unbind_texture));
        }
        Ok(())
    }
}

fn blur_params(
    blur: &BackdropBlur,
    capture_origin: (u32, u32),
    capture_size: (u32, u32),
    blurred_size: Option<(u32, u32)>,
    viewport: Size<DevicePixels>,
) -> BackdropBlurParams {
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
    BackdropBlurParams {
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
        // The DirectX renderer blends every primitive with straight alpha.
        premultiplied_alpha: 0,
        pad: [0; 3],
    }
}

impl Pipelines {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let vertex = |module| -> Result<ID3D11VertexShader> {
            let raw_shader = RawShaderBytes::new(module, ShaderTarget::Vertex)?;
            create_vertex_shader(device, raw_shader.as_bytes())
        };
        let fragment = |module| -> Result<ID3D11PixelShader> {
            let raw_shader = RawShaderBytes::new(module, ShaderTarget::Fragment)?;
            create_fragment_shader(device, raw_shader.as_bytes())
        };
        let depth_stencil_state = unsafe {
            let desc = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: false.into(),
                DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO,
                DepthFunc: D3D11_COMPARISON_ALWAYS,
                ..Default::default()
            };
            let mut state = None;
            device.CreateDepthStencilState(&desc, Some(&mut state))?;
            state.context("creating backdrop blur depth stencil state")?
        };
        let sampler = unsafe {
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_ALWAYS,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: D3D11_FLOAT32_MAX,
            };
            let mut sampler = None;
            device.CreateSamplerState(&desc, Some(&mut sampler))?;
            sampler
        };
        Ok(Self {
            // Every fullscreen pass shares the downsample module's vertex shader.
            fullscreen_vertex: vertex(ShaderModule::BackdropDownsample)?,
            downsample: fragment(ShaderModule::BackdropDownsample)?,
            blur_horizontal: fragment(ShaderModule::BackdropBlurHorizontal)?,
            blur_vertical: fragment(ShaderModule::BackdropBlurVertical)?,
            composite_vertex: vertex(ShaderModule::BackdropComposite)?,
            composite: fragment(ShaderModule::BackdropComposite)?,
            blend_state: create_blend_state(device)?,
            opaque_blend_state: create_opaque_blend_state(device)?,
            depth_stencil_state,
            sampler,
            params: create_constant_buffer::<BackdropBlurParams>(device)?,
        })
    }
}
