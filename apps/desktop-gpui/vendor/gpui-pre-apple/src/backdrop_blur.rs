//! Backdrop blurs ([`gpui::BackdropBlur`]) for the Metal renderer, built like
//! gpui-pre-wgpu's `backdrop_blur.rs`; the passes are in `backdrop_blur.metal`.
//! Pipelines are built on the first frame with a blur; the textures the blurs
//! use are released on the first frame without one.

use anyhow::{Context as _, Result};
use gpui::{BackdropBlur, Bounds, DevicePixels, ScaledPixels, Scene, Size};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLBlendOperation, MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandEncoder,
    MTLCompareFunction, MTLCompileOptions, MTLDepthStencilDescriptor, MTLDepthStencilState,
    MTLDevice, MTLLibrary, MTLLoadAction, MTLOrigin, MTLPixelFormat, MTLPrimitiveType,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLSize, MTLStorageMode, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage, MTLViewport,
};
use std::{mem, ptr::NonNull};

const SHADERS: &str = include_str!("backdrop_blur.metal");

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;
type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;

/// The argument table slots of the blur shaders, which `backdrop_blur.metal`
/// defines too.
enum BackdropBlurInputIndex {
    Source = 0,
    Params = 2,
}

/// Laid out like `BackdropBlurParams` in `backdrop_blur.metal`.
#[repr(C)]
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
    downsample: Pipeline,
    blur_horizontal: Pipeline,
    blur_vertical: Pipeline,
    composite: Pipeline,
    present: Pipeline,
    /// The composite is drawn in a pass of the main frame, which has a depth
    /// attachment it must neither test against nor write.
    composite_depth: Retained<ProtocolObject<dyn MTLDepthStencilState>>,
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
pub(crate) struct BackdropBlurRenderer {
    pipelines: PipelineState,
    capture: Option<Texture>,
    /// The downsampled backdrop, then the horizontal pass's output.
    blurred: Option<[Texture; 2]>,
    /// The frame, for targets that can't be copied from.
    offscreen: Option<Texture>,
    prepared: Vec<Option<PreparedBlur>>,
}

/// Grows texture sizes in steps, so a blur that grows a little each frame
/// doesn't reallocate each frame.
fn texture_size(size: (u32, u32)) -> (u32, u32) {
    (size.0.next_multiple_of(128), size.1.next_multiple_of(128))
}

fn texture_dimensions(texture: &ProtocolObject<dyn MTLTexture>) -> (u32, u32) {
    (texture.width() as u32, texture.height() as u32)
}

fn covers(texture: &ProtocolObject<dyn MTLTexture>, size: (u32, u32)) -> bool {
    let own = texture_dimensions(texture);
    own.0 >= size.0 && own.1 >= size.1
}

fn new_texture(
    device: &ProtocolObject<dyn MTLDevice>,
    size: (u32, u32),
    usage: MTLTextureUsage,
) -> Result<Texture> {
    let descriptor = MTLTextureDescriptor::new();
    // SAFETY: Blur textures are at most the size of a render target the device supports.
    unsafe {
        descriptor.setWidth(size.0 as usize);
        descriptor.setHeight(size.1 as usize);
    }
    descriptor.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    descriptor.setUsage(usage | MTLTextureUsage::ShaderRead);
    descriptor.setStorageMode(MTLStorageMode::Private);
    device
        .newTextureWithDescriptor(&descriptor)
        .context("allocating backdrop blur texture")
}

impl BackdropBlurRenderer {
    /// Releases what the blurs use between frames, keeping only the pipelines.
    pub(crate) fn release(&mut self) {
        self.capture = None;
        self.blurred = None;
        self.offscreen = None;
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
    pub(crate) fn prepare(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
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
                .is_none_or(|texture| !covers(texture, capture_extent))
        {
            self.capture = Some(new_texture(
                device,
                texture_size(capture_extent),
                MTLTextureUsage::empty(),
            )?);
        }
        if blurred_extent.0 > 0
            && self
                .blurred
                .as_ref()
                .is_none_or(|[texture, _]| !covers(texture, blurred_extent))
        {
            let size = texture_size(blurred_extent);
            self.blurred = Some([
                new_texture(device, size, MTLTextureUsage::RenderTarget)?,
                new_texture(device, size, MTLTextureUsage::RenderTarget)?,
            ]);
        }

        let as_floats = |texture: Option<&Texture>| {
            texture.map_or([0.; 2], |texture| {
                let (width, height) = texture_dimensions(texture);
                [width as f32, height as f32]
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

    /// A texture to draw the frame into when the target can't be copied from.
    /// [`Self::present`] copies it to the target afterwards.
    pub(crate) fn offscreen_target(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        size: Size<DevicePixels>,
    ) -> Result<Texture> {
        let size = (size.width.0 as u32, size.height.0 as u32);
        if self
            .offscreen
            .as_ref()
            .is_none_or(|texture| texture_dimensions(texture) != size)
        {
            self.offscreen = Some(new_texture(device, size, MTLTextureUsage::RenderTarget)?);
        }
        self.offscreen
            .clone()
            .context("backdrop blur offscreen target missing")
    }

    /// Copies the frame drawn into [`Self::offscreen_target`] to `target`.
    pub(crate) fn present(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Result<()> {
        let (Some(pipelines), Some(offscreen)) = (self.pipelines(), &self.offscreen) else {
            return Ok(());
        };
        let encoder = begin_pass(command_buffer, target, texture_dimensions(target))?;
        encoder.setRenderPipelineState(&pipelines.present);
        // SAFETY: The texture slot matches `backdrop_present_fragment`, and Metal retains the texture.
        unsafe {
            encoder.setFragmentTexture_atIndex(
                Some(offscreen),
                BackdropBlurInputIndex::Source as usize,
            );
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
        }
        encoder.endEncoding();
        Ok(())
    }

    /// Copies the backdrop of the scene's blur at `index` out of `target` and
    /// blurs it. Returns whether [`Self::draw_composite`] has anything to draw.
    pub(crate) fn encode_blur(
        &self,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        index: usize,
        target: &ProtocolObject<dyn MTLTexture>,
    ) -> Result<bool> {
        let (Some(pipelines), Some(capture), Some(Some(prepared))) =
            (self.pipelines(), &self.capture, self.prepared.get(index))
        else {
            return Ok(false);
        };
        let blit = command_buffer
            .blitCommandEncoder()
            .context("creating backdrop blur blit encoder")?;
        // SAFETY: The copied region lies within the target, the capture texture
        // covers it, and both have the same pixel format.
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                target,
                0,
                0,
                MTLOrigin {
                    x: prepared.capture_origin.0 as usize,
                    y: prepared.capture_origin.1 as usize,
                    z: 0,
                },
                MTLSize {
                    width: prepared.capture_size.0 as usize,
                    height: prepared.capture_size.1 as usize,
                    depth: 1,
                },
                capture,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
            );
        }
        blit.endEncoding();
        let (Some(size), Some([first, second])) = (prepared.blurred_size, &self.blurred) else {
            return Ok(true);
        };
        let passes = [
            (&pipelines.downsample, capture, first),
            (&pipelines.blur_horizontal, first, second),
            (&pipelines.blur_vertical, second, first),
        ];
        for (pipeline, source, output) in passes {
            let encoder = begin_pass(command_buffer, output, size)?;
            encoder.setRenderPipelineState(pipeline);
            // SAFETY: The parameters and texture match the blur fragment shaders'
            // slots; Metal copies the parameters and retains the texture.
            unsafe {
                encoder.setFragmentBytes_length_atIndex(
                    NonNull::from(&prepared.params).cast(),
                    mem::size_of::<BackdropBlurParams>(),
                    BackdropBlurInputIndex::Params as usize,
                );
                encoder.setFragmentTexture_atIndex(
                    Some(source),
                    BackdropBlurInputIndex::Source as usize,
                );
                encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
            encoder.endEncoding();
        }
        Ok(true)
    }

    /// Draws the blurred backdrop of the scene's blur at `index` with
    /// `encoder`, which draws to the target the backdrop was copied from.
    /// Leaves the composite's depth stencil state set.
    pub(crate) fn draw_composite(
        &self,
        index: usize,
        encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        let (Some(pipelines), Some(Some(prepared))) = (self.pipelines(), self.prepared.get(index))
        else {
            return;
        };
        let source = if prepared.blurred_size.is_some() {
            self.blurred.as_ref().map(|[first, _]| first)
        } else {
            self.capture.as_ref()
        };
        let Some(source) = source else {
            return;
        };
        encoder.setRenderPipelineState(&pipelines.composite);
        encoder.setDepthStencilState(Some(&pipelines.composite_depth));
        // SAFETY: The parameters and texture match the composite shaders' slots;
        // Metal copies the parameters and retains the texture.
        unsafe {
            let params = NonNull::from(&prepared.params).cast();
            let length = mem::size_of::<BackdropBlurParams>();
            let slot = BackdropBlurInputIndex::Params as usize;
            encoder.setVertexBytes_length_atIndex(params, length, slot);
            encoder.setFragmentBytes_length_atIndex(params, length, slot);
            encoder
                .setFragmentTexture_atIndex(Some(source), BackdropBlurInputIndex::Source as usize);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::TriangleStrip, 0, 4);
        }
    }
}

/// Starts a pass over the top-left `size` of `output`, which it overwrites.
fn begin_pass(
    command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    output: &ProtocolObject<dyn MTLTexture>,
    size: (u32, u32),
) -> Result<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>> {
    let descriptor = MTLRenderPassDescriptor::new();
    // SAFETY: Index zero is within the render pass's color attachment array.
    let color_attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    color_attachment.setTexture(Some(output));
    color_attachment.setLoadAction(MTLLoadAction::DontCare);
    color_attachment.setStoreAction(MTLStoreAction::Store);
    let encoder = command_buffer
        .renderCommandEncoderWithDescriptor(&descriptor)
        .context("creating backdrop blur render encoder")?;
    encoder.setViewport(MTLViewport {
        originX: 0.0,
        originY: 0.0,
        width: size.0 as f64,
        height: size.1 as f64,
        znear: 0.0,
        zfar: 1.0,
    });
    Ok(encoder)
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
        // Metal blends every primitive with straight alpha.
        premultiplied_alpha: 0,
        pad: [0; 3],
    }
}

impl Pipelines {
    fn new(device: &ProtocolObject<dyn MTLDevice>) -> Result<Self> {
        let library = device
            .newLibraryWithSource_options_error(
                &NSString::from_str(SHADERS),
                Some(&MTLCompileOptions::new()),
            )
            .context("building the backdrop blur Metal library")?;
        let library = &*library;
        let fullscreen = |label, fragment| {
            build_pipeline(
                device,
                library,
                label,
                "backdrop_fullscreen_vertex",
                fragment,
                false,
                false,
            )
        };
        let descriptor = MTLDepthStencilDescriptor::new();
        descriptor.setDepthCompareFunction(MTLCompareFunction::Always);
        descriptor.setDepthWriteEnabled(false);
        Ok(Self {
            downsample: fullscreen("backdrop_blur_downsample", "backdrop_downsample_fragment")?,
            blur_horizontal: fullscreen(
                "backdrop_blur_horizontal",
                "backdrop_blur_horizontal_fragment",
            )?,
            blur_vertical: fullscreen("backdrop_blur_vertical", "backdrop_blur_vertical_fragment")?,
            present: fullscreen("backdrop_blur_present", "backdrop_present_fragment")?,
            composite: build_pipeline(
                device,
                library,
                "backdrop_blur_composite",
                "backdrop_composite_vertex",
                "backdrop_composite_fragment",
                true,
                true,
            )?,
            composite_depth: device
                .newDepthStencilStateWithDescriptor(&descriptor)
                .context("creating backdrop blur depth stencil state")?,
        })
    }
}

/// Builds a blur pipeline into BGRA8 targets. `blending` blends like the
/// renderer's other pipelines; `depth` is for a pass with the frame's depth
/// attachment.
fn build_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    label: &str,
    vertex_fn_name: &str,
    fragment_fn_name: &str,
    blending: bool,
    depth: bool,
) -> Result<Pipeline> {
    let vertex_fn = library
        .newFunctionWithName(&NSString::from_str(vertex_fn_name))
        .with_context(|| format!("locating vertex function {vertex_fn_name}"))?;
    let fragment_fn = library
        .newFunctionWithName(&NSString::from_str(fragment_fn_name))
        .with_context(|| format!("locating fragment function {fragment_fn_name}"))?;

    let descriptor = MTLRenderPipelineDescriptor::new();
    descriptor.setLabel(Some(&NSString::from_str(label)));
    descriptor.setVertexFunction(Some(vertex_fn.as_ref()));
    descriptor.setFragmentFunction(Some(fragment_fn.as_ref()));
    // SAFETY: Index zero is within the pipeline's color attachment array.
    let color_attachment = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    color_attachment.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    color_attachment.setBlendingEnabled(blending);
    color_attachment.setRgbBlendOperation(MTLBlendOperation::Add);
    color_attachment.setAlphaBlendOperation(MTLBlendOperation::Add);
    color_attachment.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
    color_attachment.setSourceAlphaBlendFactor(MTLBlendFactor::One);
    color_attachment.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    color_attachment.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    if depth {
        descriptor.setDepthAttachmentPixelFormat(MTLPixelFormat::Depth32Float);
    }
    device
        .newRenderPipelineStateWithDescriptor_error(&descriptor)
        .with_context(|| format!("creating {label} render pipeline"))
}
