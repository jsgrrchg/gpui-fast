//! Glass (`gpui`'s `fast/glass.rs`): a panel showing, blurred, what is
//! painted beneath it.
//!
//! The frame is drawn up to the panel. The pass ends there; the part of the
//! frame the blur reaches is shrunk and blurred, across and then down, in two
//! small textures all panels share; and a new pass goes on from what the frame
//! holds, putting the blurred copy within the panel before anything else.
//!
//! A frame without glass is drawn as if this were not here, in one pass.

use std::ptr::NonNull;

use anyhow::{Context as _, Result};
use gpui::{
    Scene,
    glass::{Glass, GlassBlur, GlassUse, is_glass_texture},
};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLDevice, MTLLibrary,
    MTLLoadAction, MTLPixelFormat, MTLPrimitiveType, MTLRenderCommandEncoder,
    MTLRenderPassDescriptor, MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLScissorRect,
    MTLStorageMode, MTLStoreAction, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::CAMetalLayer;

/// The pixel format of the frame and every pipeline's.
const FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm;

/// What drawing glass keeps from one frame to the next.
pub(crate) struct GlassState {
    blur: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    panel: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    scratch: Option<Scratch>,
    glass_use: GlassUse,
}

/// The textures a panel is blurred in, which the next one uses again.
#[derive(Clone)]
struct Scratch {
    size: [u32; 2],
    /// The part of the frame, shrunk, and in the end blurred.
    blurred: Retained<ProtocolObject<dyn MTLTexture>>,
    /// Blurred across.
    across: Retained<ProtocolObject<dyn MTLTexture>>,
}

/// A panel's blurred frame, ready to be drawn.
pub(crate) struct Blurred {
    blur: GlassBlur,
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
}

/// Has the drawables of `layer` be such that a frame with glass can be
/// sampled. They are not at first: Core Animation can then present them with less
/// work.
pub(crate) fn before_drawable(layer: &CAMetalLayer, scene: &Scene) {
    if layer.framebufferOnly() && !gpui::glass::quads_before_glass(scene).is_empty() {
        layer.setFramebufferOnly(false);
    }
}

/// Whether `scene` has glass that is not in a rounded clip.
pub(crate) fn has_glass(scene: &Scene) -> bool {
    let mut sprites = scene.polychrome_sprites.iter();
    sprites.any(|sprite| is_glass_texture(sprite.tile.texture_id))
}

impl GlassState {
    pub(crate) fn new(
        device: &ProtocolObject<dyn MTLDevice>,
        library: &ProtocolObject<dyn MTLLibrary>,
    ) -> Result<Self> {
        Ok(Self {
            blur: pipeline(device, library, "glass_blur", false)?,
            panel: pipeline(device, library, "glass", true)?,
            scratch: None,
            glass_use: GlassUse::default(),
        })
    }

    pub(crate) fn begin_frame(&mut self) {
        if self.glass_use.begin_frame() {
            self.scratch = None;
        }
    }

    /// How to blur what `frame` holds beneath `glass`: `None` if the panel is
    /// off it.
    pub(crate) fn plan(
        &mut self,
        frame: &ProtocolObject<dyn MTLTexture>,
        glass: &Glass,
    ) -> Option<GlassBlur> {
        // A layer gives out drawables it made before it was told of glass.
        if frame.isFramebufferOnly() {
            return None;
        }
        let size = [frame.width() as u32, frame.height() as u32];
        GlassBlur::new(glass, size, &mut self.glass_use)
    }

    /// Blurs what `frame` holds as `blur` says, between two passes.
    pub(crate) fn blur(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        frame: &ProtocolObject<dyn MTLTexture>,
        blur: GlassBlur,
    ) -> Result<Blurred> {
        let scratch = match &self.scratch {
            Some(scratch) if scratch.size == blur.textures => scratch.clone(),
            _ => self
                .scratch
                .insert(Scratch::new(device, blur.textures)?)
                .clone(),
        };

        let (blurred, across) = (&*scratch.blurred, &*scratch.across);
        for ((from, to), (pass, region)) in [(frame, blurred), (blurred, across), (across, blurred)]
            .into_iter()
            .zip(&blur.passes)
        {
            let descriptor = MTLRenderPassDescriptor::new();
            // SAFETY: Index zero is within the render pass's color attachment array.
            let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(to));
            color.setLoadAction(MTLLoadAction::Clear);
            color.setClearColor(MTLClearColor {
                red: 0.,
                green: 0.,
                blue: 0.,
                alpha: 0.,
            });
            color.setStoreAction(MTLStoreAction::Store);
            let encoder = command_buffer
                .renderCommandEncoderWithDescriptor(&descriptor)
                .context("creating glass blur encoder")?;
            encoder.setRenderPipelineState(&self.blur);
            let [left, top, right, bottom] = region.map(|edge| edge as usize);
            encoder.setScissorRect(MTLScissorRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            });
            let uniforms = pass.as_bytes();
            // SAFETY: Metal copies the live bytes, laid out as the shader reads
            // them, retains the texture, and draws four vertices of no buffer.
            unsafe {
                encoder.setFragmentBytes_length_atIndex(
                    NonNull::from(uniforms).cast(),
                    uniforms.len(),
                    0,
                );
                encoder.setFragmentTexture_atIndex(Some(from), 0);
                encoder.drawPrimitives_vertexStart_vertexCount(
                    MTLPrimitiveType::TriangleStrip,
                    0,
                    4,
                );
            }
            encoder.endEncoding();
        }
        Ok(Blurred {
            blur,
            texture: scratch.blurred,
        })
    }

    /// Draws the panel into a new pass, whose rounded clips are bound already.
    /// Without a depth state set, it is drawn over everything.
    pub(crate) fn draw(
        &self,
        blurred: &Blurred,
        encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    ) {
        let opacity = blurred.blur.panel.opacity;
        let uniforms = blurred.blur.panel.as_bytes();
        encoder.setRenderPipelineState(&self.panel);
        encoder.setBlendColorRed_green_blue_alpha(opacity, opacity, opacity, opacity);
        // SAFETY: Metal copies the live bytes, laid out as the shaders read
        // them, retains the texture, and draws four vertices of no buffer.
        unsafe {
            let bytes = NonNull::from(uniforms).cast();
            encoder.setVertexBytes_length_atIndex(bytes, uniforms.len(), 0);
            encoder.setFragmentBytes_length_atIndex(bytes, uniforms.len(), 0);
            encoder.setFragmentTexture_atIndex(Some(&blurred.texture), 0);
            encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::TriangleStrip, 0, 4);
        }
    }
}

impl Scratch {
    fn new(device: &ProtocolObject<dyn MTLDevice>, size: [u32; 2]) -> Result<Self> {
        let texture = || {
            let descriptor = MTLTextureDescriptor::new();
            // SAFETY: The size is not empty, nor larger than a device can make.
            unsafe {
                descriptor.setWidth(size[0] as usize);
                descriptor.setHeight(size[1] as usize);
            }
            descriptor.setPixelFormat(FORMAT);
            descriptor.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
            descriptor.setStorageMode(MTLStorageMode::Private);
            device
                .newTextureWithDescriptor(&descriptor)
                .context("allocating glass texture")
        };
        Ok(Self {
            size,
            blurred: texture()?,
            across: texture()?,
        })
    }
}

/// The pipeline of the shaders of `name` in `glass.metal`: the panel's, drawn
/// in a frame's pass, or a blur's.
fn pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    name: &str,
    panel: bool,
) -> Result<Retained<ProtocolObject<dyn MTLRenderPipelineState>>> {
    let function = |stage: &str| {
        library
            .newFunctionWithName(&NSString::from_str(&format!("{name}_{stage}")))
            .with_context(|| format!("locating the {stage} function of {name}"))
    };
    let descriptor = MTLRenderPipelineDescriptor::new();
    descriptor.setLabel(Some(&NSString::from_str(name)));
    let (vertex, fragment) = (function("vertex")?, function("fragment")?);
    descriptor.setVertexFunction(Some(&vertex));
    descriptor.setFragmentFunction(Some(&fragment));
    // SAFETY: Index zero is within the pipeline's color attachment array.
    let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
    color.setPixelFormat(FORMAT);
    if panel {
        // The panel's pixels go from what they were to the blurred ones, their
        // alpha too, by the opacity set for it.
        color.setBlendingEnabled(true);
        color.setSourceRGBBlendFactor(MTLBlendFactor::BlendColor);
        color.setSourceAlphaBlendFactor(MTLBlendFactor::BlendAlpha);
        color.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusBlendColor);
        color.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusBlendAlpha);
        descriptor.setDepthAttachmentPixelFormat(MTLPixelFormat::Depth32Float);
    }
    device
        .newRenderPipelineStateWithDescriptor_error(&descriptor)
        .with_context(|| format!("creating {name} render pipeline"))
}
