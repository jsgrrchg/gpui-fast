//! Glass (`gpui`'s `fast/glass.rs`): a panel showing, blurred, what is
//! painted beneath it.
//!
//! The frame is drawn up to the panel. The pass ends there; the part of the
//! frame the blur reaches is copied out and blurred, across and then down, in
//! a texture half as large a side for a wide blur; and a new pass goes on
//! from what the frame holds, putting the blurred copy within the panel
//! before anything else.
//!
//! A frame without glass is drawn as if this were not here, in one pass. A
//! window's own texture may not be copied from: a frame with glass is then
//! drawn into one that may, and copied to the window's at the end.

use std::cell::RefCell;

use gpui::glass::{Glass, GlassBlur, GlassPanel, GlassPass, GlassTextures, GlassUse};

use crate::fast::frame::FrameTarget;

/// What drawing glass keeps from one frame to the next.
#[derive(Default)]
pub(crate) struct GlassState(RefCell<State>);

#[derive(Default)]
struct State {
    pipelines: Option<Pipelines>,
    /// The uniforms of the frame's passes, and how many of them it has used:
    /// all are written before any of the passes runs.
    uniforms: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    used: usize,
    scratch: Option<Scratch>,
    copyable: Option<Copyable>,
    glass_use: GlassUse,
}

struct Pipelines {
    format: wgpu::TextureFormat,
    uniform_layout: wgpu::BindGroupLayout,
    blur: wgpu::RenderPipeline,
    panel: wgpu::RenderPipeline,
}

/// The textures a panel is blurred in, which the next one uses again.
#[derive(Clone)]
struct Scratch {
    sizes: GlassTextures,
    /// The part of the frame, copied.
    copy: wgpu::Texture,
    copy_view: wgpu::TextureView,
    /// Blurred across.
    across: wgpu::TextureView,
    /// Blurred across and down.
    blurred: wgpu::TextureView,
}

/// What the frame is drawn into when its own texture cannot be copied from.
struct Copyable {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    blitter: wgpu::util::TextureBlitter,
}

/// A panel's blurred frame, ready to be drawn.
pub(crate) struct Blurred {
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::BindGroup,
    texture: wgpu::BindGroup,
    opacity: f32,
}

impl GlassState {
    pub(crate) fn begin_frame(&mut self) {
        let state = self.0.get_mut();
        state.used = 0;
        if state.glass_use.begin_frame() {
            state.scratch = None;
            state.copyable = None;
        }
    }

    /// The view to draw a frame with glass into in place of `view`, or `None`
    /// if `view`'s texture can be copied from. What is drawn into it is to be
    /// passed on with [`Self::present`].
    pub(crate) fn copyable(
        &self,
        target: &FrameTarget,
        view: &wgpu::TextureView,
    ) -> Option<wgpu::TextureView> {
        let texture = view.texture();
        if texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return None;
        }
        let state = &mut *self.0.borrow_mut();
        let size = [texture.width(), texture.height()];
        let kept = state.copyable.as_ref().is_some_and(|kept| {
            [kept.texture.width(), kept.texture.height()] == size
                && kept.texture.format() == target.format
        });
        if !kept {
            let texture = create_texture(
                target,
                "glass_frame",
                size,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
            state.copyable = Some(Copyable {
                view: texture.create_view(&Default::default()),
                texture,
                blitter: wgpu::util::TextureBlitter::new(target.device, target.format),
            });
        }
        state.copyable.as_ref().map(|kept| kept.view.clone())
    }

    /// Copies what was drawn into [`Self::copyable`]'s view to `view`.
    pub(crate) fn present(
        &self,
        target: &FrameTarget,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
    ) {
        if let Some(copyable) = &self.0.borrow().copyable {
            copyable
                .blitter
                .copy(target.device, encoder, &copyable.view, view);
        }
    }

    /// Blurs what `frame` holds beneath `glass`, between two passes.
    /// `texture_group` gives a texture's bind group.
    pub(crate) fn blur(
        &self,
        target: &FrameTarget,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        glass: &Glass,
        texture_group: &impl Fn(&str, &wgpu::TextureView) -> wgpu::BindGroup,
    ) -> Option<Blurred> {
        let state = &mut *self.0.borrow_mut();
        let frame_size = [frame.width(), frame.height()];
        let kept = state
            .scratch
            .as_ref()
            .filter(|scratch| scratch.copy.format() == target.format)
            .map(|scratch| scratch.sizes);
        let blur = GlassBlur::new(glass, frame_size, kept)?;
        state.glass_use.note();
        if state
            .pipelines
            .as_ref()
            .is_none_or(|pipelines| pipelines.format != target.format)
        {
            state.pipelines = Some(Pipelines::new(target));
        }
        let scratch = match &state.scratch {
            Some(scratch) if kept == Some(blur.textures) => scratch.clone(),
            _ => state
                .scratch
                .insert(Scratch::new(target, blur.textures))
                .clone(),
        };

        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: frame,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: blur.origin[0],
                    y: blur.origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            scratch.copy.as_image_copy(),
            scratch.copy.size(),
        );
        for (label, pass, from, to, region) in [
            (
                "glass_across_pass",
                &blur.across,
                &scratch.copy_view,
                &scratch.across,
                blur.across_region,
            ),
            (
                "glass_down_pass",
                &blur.down,
                &scratch.across,
                &scratch.blurred,
                blur.down_region,
            ),
        ] {
            let uniforms = state.uniforms(target, pass.as_bytes());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: to,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&state.pipelines.as_ref()?.blur);
            pass.set_bind_group(0, &uniforms, &[]);
            pass.set_bind_group(1, &texture_group("glass_bind_group", from), &[]);
            let [left, top, right, bottom] = region;
            pass.set_scissor_rect(left, top, right - left, bottom - top);
            pass.draw(0..4, 0..1);
        }

        Some(Blurred {
            uniforms: state.uniforms(target, blur.panel.as_bytes()),
            texture: texture_group("glass_bind_group", &scratch.blurred),
            pipeline: state.pipelines.as_ref()?.panel.clone(),
            opacity: blur.panel.opacity,
        })
    }
}

impl Blurred {
    /// Draws the panel. The pass's rounded clips are bound already.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let opacity = self.opacity as f64;
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniforms, &[]);
        pass.set_bind_group(1, &self.texture, &[]);
        pass.set_blend_constant(wgpu::Color {
            r: opacity,
            g: opacity,
            b: opacity,
            a: opacity,
        });
        pass.draw(0..4, 0..1);
    }
}

impl State {
    /// A bind group of `data`, a [`GlassPass`] or a [`GlassPanel`], for this frame.
    fn uniforms(&mut self, target: &FrameTarget, data: &[u8]) -> wgpu::BindGroup {
        if self.used == self.uniforms.len() {
            let buffer = target.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("glass_uniforms"),
                size: size_of::<GlassPass>().max(size_of::<GlassPanel>()) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let layout = &self.pipelines.as_ref().expect("made first").uniform_layout;
            let group = target.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("glass_uniforms_bind_group"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            self.uniforms.push((buffer, group));
        }
        let (buffer, group) = &self.uniforms[self.used];
        self.used += 1;
        target.queue.write_buffer(buffer, 0, data);
        group.clone()
    }
}

impl Scratch {
    fn new(target: &FrameTarget, sizes: GlassTextures) -> Self {
        let copy = create_texture(
            target,
            "glass_copy",
            sizes.copy,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let blurred = |label| {
            create_texture(
                target,
                label,
                sizes.blurred,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        };
        Self {
            sizes,
            copy_view: copy.create_view(&Default::default()),
            copy,
            across: blurred("glass_across"),
            blurred: blurred("glass_blurred"),
        }
    }
}

impl Pipelines {
    fn new(target: &FrameTarget) -> Self {
        let device = target.device;
        let layouts = target.bind_group_layouts;
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glass_uniforms_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline = |name: &str,
                        source: String,
                        layouts: &[Option<&wgpu::BindGroupLayout>],
                        blend: Option<wgpu::BlendState>,
                        depth_stencil: Option<wgpu::DepthStencilState>| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(&format!("vs_{name}")),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(&format!("fs_{name}")),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        // The panel's pixels go from what they were to the blurred ones, their
        // alpha too, by the opacity set for it.
        let replace = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        Self {
            format: target.format,
            blur: pipeline(
                "glass_blur",
                include_str!("glass_blur.wgsl").into(),
                &[Some(&uniform_layout), Some(&layouts.texture)],
                None,
                None,
            ),
            panel: pipeline(
                "glass",
                panel_shader(),
                &[
                    Some(&uniform_layout),
                    Some(&layouts.texture),
                    None,
                    Some(&layouts.fast_rounded_clip.layout),
                ],
                Some(wgpu::BlendState {
                    color: replace,
                    alpha: replace,
                }),
                // Nothing painted after the panel is drawn before it.
                Some(wgpu::DepthStencilState {
                    format: crate::wgpu_renderer::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
            ),
            uniform_layout,
        }
    }
}

fn panel_shader() -> String {
    format!(
        "{}{}",
        include_str!("glass.wgsl"),
        crate::fast::rounded_clip::CLIP_WGSL
    )
}

fn create_texture(
    target: &FrameTarget,
    label: &str,
    size: [u32; 2],
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    target.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: target.format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

#[cfg(test)]
mod tests {
    /// Every WebGL driver indexes a vector with a constant.
    #[test]
    fn the_shaders_validate() {
        for source in [
            include_str!("glass_blur.wgsl").to_owned(),
            super::panel_shader(),
        ] {
            let module = naga::front::wgsl::parse_str(&source).expect("parses");
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .expect("validates");
        }
    }
}
