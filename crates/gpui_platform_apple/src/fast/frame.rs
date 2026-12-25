//! Metal frame encoding for retained tiles, nested rounded clips and glass.
use super::{
    CFRetained, CVMetalTexture, DevicePixels, GlobalInputIndex, InstanceBinding, InstanceBindings,
    InstanceBufferWriter, MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLLoadAction, MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLStoreAction, MTLTexture, MTLViewport, MetalRenderer, PaintedPath, PrimitiveBatch,
    ProtocolObject, QuadInputIndex, Range, Result, Retained, Scene, Size, mem,
    new_command_encoder_for_texture, ptr, quad_depth, quad_depth_scale,
};
use crate::fast::rounded_clip::Clip;
use anyhow::Context as _;
use gpui::glass::Glass;

/// The render pass a scene is drawn in. Glass ends it, and starts another that
/// goes on from what it drew.
pub(crate) struct Pass<'a> {
    /// `None` once ended.
    encoder: Option<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>>,
    command_buffer: &'a ProtocolObject<dyn MTLCommandBuffer>,
    texture: &'a ProtocolObject<dyn MTLTexture>,
    depth_texture: Retained<ProtocolObject<dyn MTLTexture>>,
    viewport_size: Size<DevicePixels>,
    /// The quads of the scene, not of the rounded clips in it.
    quads: &'a InstanceBinding,
    quad_count: u32,
    /// The quads up to each panel of glass still to draw, and after the last
    /// one: the opaque ones among them are drawn before the rest. The last
    /// ones first.
    opaque: Vec<Range<u32>>,
}

impl Pass<'_> {
    /// The encoder, until [`MetalRenderer::draw_glass`].
    pub(crate) fn encoder(&self) -> Result<Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>> {
        self.encoder.clone().context("the render pass has ended")
    }

    fn end(&mut self) {
        if let Some(encoder) = self.encoder.take() {
            encoder.endEncoding();
        }
    }

    /// Goes on from what the frame holds, with nothing in the depth buffer.
    fn resume(&mut self) -> Result<()> {
        let descriptor = MTLRenderPassDescriptor::new();
        // SAFETY: Index zero is within the render pass's color attachment array.
        let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(self.texture));
        color.setLoadAction(MTLLoadAction::Load);
        color.setStoreAction(MTLStoreAction::Store);
        let depth = descriptor.depthAttachment();
        depth.setTexture(Some(&self.depth_texture));
        depth.setLoadAction(MTLLoadAction::Clear);
        depth.setClearDepth(0.0);
        depth.setStoreAction(MTLStoreAction::DontCare);
        let encoder = self
            .command_buffer
            .renderCommandEncoderWithDescriptor(&descriptor)
            .context("creating render command encoder")?;
        crate::fast::rounded_clip::default_mask(&encoder);
        self.encoder = Some(encoder);
        Ok(())
    }
}

/// Sets the size every vertex shader maps to, and the depth it gives a quad.
fn set_globals(
    encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    viewport_size: Size<DevicePixels>,
    depth_scale: f32,
) {
    // SAFETY: Metal copies both values, which match every vertex shader's
    // `GlobalInputIndex_ViewportSize` and `GlobalInputIndex_DepthScale` arguments.
    unsafe {
        encoder.setVertexBytes_length_atIndex(
            ptr::NonNull::from(&viewport_size).cast(),
            mem::size_of_val(&viewport_size),
            GlobalInputIndex::ViewportSize as usize,
        );
        encoder.setVertexBytes_length_atIndex(
            ptr::NonNull::from(&depth_scale).cast(),
            mem::size_of_val(&depth_scale),
            GlobalInputIndex::DepthScale as usize,
        );
    }
}

fn set_viewport(
    encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    size: Size<DevicePixels>,
    (znear, zfar): (f64, f64),
) {
    encoder.setViewport(MTLViewport {
        originX: 0.0,
        originY: 0.0,
        width: i32::from(size.width) as f64,
        height: i32::from(size.height) as f64,
        znear,
        zfar,
    });
}

impl MetalRenderer {
    pub(super) fn fast_frame(
        &mut self,
        scene: &Scene,
        instance_bindings: &InstanceBindings,
        writer: &mut InstanceBufferWriter,
        texture: &ProtocolObject<dyn MTLTexture>,
        viewport_size: Size<DevicePixels>,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<Retained<ProtocolObject<dyn MTLCommandBuffer>>> {
        self.fast_glass.begin_frame();
        if scene.layers.frames.is_empty() && !crate::fast::glass::has_glass(scene) {
            return self.draw_primitives_to_texture(
                scene,
                instance_bindings,
                texture,
                viewport_size,
                surface_textures,
            );
        }
        let command_queue = self.command_queue.clone();
        let command_buffer = command_queue
            .commandBuffer()
            .context("creating command buffer")?;
        let alpha = if self.opaque { 1. } else { 0. };
        crate::fast::dynamic_textures::encode_uploads(&command_buffer);
        self.encode_fast_scene(
            scene,
            instance_bindings,
            writer,
            texture,
            viewport_size,
            &command_buffer,
            MTLClearColor {
                red: 0.,
                green: 0.,
                blue: 0.,
                alpha,
            },
            surface_textures,
        )?;
        Ok(command_buffer)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_fast_scene(
        &mut self,
        scene: &Scene,
        instance_bindings: &InstanceBindings,
        writer: &mut InstanceBufferWriter,
        texture: &ProtocolObject<dyn MTLTexture>,
        viewport_size: Size<DevicePixels>,
        command_buffer: &ProtocolObject<dyn MTLCommandBuffer>,
        clear: MTLClearColor,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
    ) -> Result<()> {
        let depth_texture = self.depth_texture_matching(texture)?;
        let encoder = new_command_encoder_for_texture(
            command_buffer,
            texture,
            &depth_texture,
            viewport_size,
            clear,
        )?;
        crate::fast::rounded_clip::default_mask(&encoder);
        let quad_count = scene.quads.len() as u32;
        let mut opaque = Vec::new();
        let mut start = 0;
        for stop in gpui::glass::quads_before_glass(scene) {
            opaque.push(start..stop);
            start = stop;
        }
        opaque.push(start..quad_count);
        opaque.reverse();
        let mut pass = Pass {
            encoder: Some(encoder),
            command_buffer,
            texture,
            depth_texture,
            viewport_size,
            quads: &instance_bindings.quads,
            quad_count,
            opaque,
        };
        let result = self.draw_opaque_rectangles(&mut pass).and_then(|()| {
            self.encode_fast_batches(
                scene,
                instance_bindings,
                writer,
                &mut pass,
                &mut Vec::new(),
                surface_textures,
                None,
            )
        });
        pass.end();
        result
    }

    /// Draws the scene's opaque rectangles up to the next panel of glass, as
    /// `draw_opaque_quads` draws a whole scene's.
    fn draw_opaque_rectangles(&self, pass: &mut Pass) -> Result<()> {
        let Some(quads) = pass.opaque.pop().filter(|quads| !quads.is_empty()) else {
            return Ok(());
        };
        let encoder = pass.encoder()?;
        let depth_scale = quad_depth_scale(pass.quad_count as usize);
        set_globals(&encoder, pass.viewport_size, depth_scale);
        set_viewport(&encoder, pass.viewport_size, (0.0, 1.0));
        encoder.setRenderPipelineState(&self.opaque_quads_pipeline_state);
        encoder.setDepthStencilState(Some(&self.depth_write_state));
        // SAFETY: The scene's quads and the copied count match the shader layouts and slots, and
        // the shader draws the last instance first: these instances are `quads`.
        // Metal retains the buffer, and writer.finish publishes its writes.
        unsafe {
            encoder.setVertexBuffer_offset_atIndex(
                Some(&pass.quads.buffer),
                pass.quads.offset,
                QuadInputIndex::Quads as usize,
            );
            encoder.setVertexBytes_length_atIndex(
                ptr::NonNull::from(&pass.quad_count).cast(),
                mem::size_of_val(&pass.quad_count),
                QuadInputIndex::QuadCount as usize,
            );
            encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                MTLPrimitiveType::TriangleStrip,
                0,
                4,
                quads.len(),
                (pass.quad_count - quads.end) as usize,
            );
        }
        Ok(())
    }

    /// Draws a panel of glass over what the frame holds, and the opaque
    /// rectangles up to the next one. The encoder is another afterwards, with
    /// `clips` bound and nothing else set.
    fn draw_glass(&mut self, pass: &mut Pass, glass: &Glass, clips: &[Clip]) -> Result<()> {
        if let Some(blur) = self.fast_glass.plan(pass.texture, glass) {
            pass.end();
            let device = self.device.clone();
            let blurred = self
                .fast_glass
                .blur(&device, pass.command_buffer, pass.texture, blur)?;
            pass.resume()?;
            let encoder = pass.encoder()?;
            crate::fast::rounded_clip::bind(&encoder, clips, &device)?;
            self.fast_glass.draw(&blurred, &encoder);
        }
        self.draw_opaque_rectangles(pass)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_fast_batches(
        &mut self,
        scene: &Scene,
        instance_bindings: &InstanceBindings,
        writer: &mut InstanceBufferWriter,
        pass: &mut Pass,
        clips: &mut Vec<Clip>,
        surface_textures: &mut Vec<CFRetained<CVMetalTexture>>,
        parent_depth: Option<f64>,
    ) -> Result<()> {
        self.fast_layers.note_composited(scene);
        let depth_scale = if parent_depth.is_some() {
            0.
        } else {
            quad_depth_scale(scene.quads.len())
        };
        let viewport_size = pass.viewport_size;
        let mut command_encoder = pass.encoder()?;
        set_globals(&command_encoder, viewport_size, depth_scale);
        command_encoder.setDepthStencilState(Some(&self.depth_test_state));

        let mut quad_cursor: u32 = 0;
        let mut path_tile_cursor = 0;
        for batch in scene.batches() {
            // Quad shaders assign each quad its own depth.
            // In every other batch type, the depth is fixed to the position of the quad cursor.
            let (znear, zfar) = if let Some(depth) = parent_depth {
                (depth, depth)
            } else if matches!(&batch, PrimitiveBatch::Quads(_)) {
                (0.0, 1.0)
            } else {
                let depth = quad_depth(quad_cursor, depth_scale) as f64;
                (depth, depth)
            };
            set_viewport(&command_encoder, viewport_size, (znear, zfar));

            match batch {
                PrimitiveBatch::Shadows(range) => {
                    self.draw_shadows(range, instance_bindings, &command_encoder)
                }
                PrimitiveBatch::Quads(range) => {
                    quad_cursor += range.len() as u32;
                    self.draw_quads(range, instance_bindings, &command_encoder)
                }
                PrimitiveBatch::Paths(range) => {
                    let tiles_start = path_tile_cursor;
                    path_tile_cursor += scene.paths[range]
                        .iter()
                        .map(PaintedPath::tile_count)
                        .sum::<usize>();
                    self.draw_path_tiles(
                        tiles_start..path_tile_cursor,
                        instance_bindings,
                        &command_encoder,
                    )
                }
                PrimitiveBatch::Underlines(range) => {
                    self.draw_underlines(range, instance_bindings, &command_encoder)
                }
                PrimitiveBatch::MonochromeSprites { texture_id, range } => self
                    .draw_monochrome_sprites(
                        texture_id,
                        range,
                        instance_bindings,
                        &command_encoder,
                    ),
                PrimitiveBatch::PolychromeSprites { texture_id, range }
                    if gpui::glass::is_glass_texture(texture_id) =>
                {
                    for sprite in &scene.polychrome_sprites[range] {
                        if let Some(glass) = Glass::of(sprite) {
                            self.draw_glass(pass, &glass, clips)?;
                        }
                    }
                    command_encoder = pass.encoder()?;
                    set_globals(&command_encoder, viewport_size, depth_scale);
                    command_encoder.setDepthStencilState(Some(&self.depth_test_state));
                }
                PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                    if crate::fast::rounded_clip::draw_group(
                        self,
                        scene,
                        texture_id,
                        range.clone(),
                        writer,
                        pass,
                        clips,
                        surface_textures,
                        znear,
                    )? {
                        // The nested scene used its own depth constants and tile runs, and
                        // glass in it another encoder.
                        command_encoder = pass.encoder()?;
                        set_globals(&command_encoder, viewport_size, depth_scale);
                        command_encoder.setDepthStencilState(Some(&self.depth_test_state));
                        self.fast_layers.note_composited(scene);
                    } else {
                        self.draw_polychrome_sprites(
                            texture_id,
                            range,
                            instance_bindings,
                            &command_encoder,
                        );
                    }
                }
                PrimitiveBatch::Surfaces(range) => {
                    self.draw_surfaces(
                        &scene.surfaces[range.clone()],
                        range.start,
                        instance_bindings,
                        &command_encoder,
                        surface_textures,
                    )?;
                }
                PrimitiveBatch::NativeViews(range) => {
                    self.draw_native_views(range, instance_bindings, &command_encoder)
                }
                PrimitiveBatch::SubpixelSprites { .. } => unreachable!(),
            }
        }

        Ok(())
    }
}
