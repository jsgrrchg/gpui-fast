//! Glass (`gpui`'s `fast/glass.rs`): a panel showing, blurred, what is
//! painted beneath it.
//!
//! The frame is drawn up to the panel. The part of it the blur reaches is
//! then copied out and blurred, across and then down, in a texture half as
//! large a side for a wide blur; and the blurred copy is put within the panel
//! before anything else is drawn, with nothing in the depth buffer.
//!
//! In a window of several surfaces (`fast::composition`), what a surface above
//! the base one paints is laid over the base one's frame before it is blurred:
//! a menu over a native view, on a surface of its own, blurs the window beneath
//! it as it would with no native view there. The native view's own pixels are
//! not within reach.
//!
//! A frame without glass is drawn as if this were not here. One with it is
//! always drawn whole and in full: what a later rectangle hides still shows
//! through the glass between them (`fast::occlusion`), and a change reaches
//! the glass around it (`fast::partial`).

use std::slice;

use anyhow::{Context as _, Result};
use gpui::glass::{Glass, GlassBlur, GlassPanel, GlassPass, GlassTextures, GlassUse};
use windows::Win32::{
    Foundation::RECT,
    Graphics::{
        Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
        Direct3D11::{
            D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
            D3D11_BLEND_BLEND_FACTOR, D3D11_BLEND_DESC, D3D11_BLEND_INV_BLEND_FACTOR,
            D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BOX,
            D3D11_BUFFER_DESC, D3D11_CLEAR_DEPTH, D3D11_COLOR_WRITE_ENABLE_ALL,
            D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE,
            D3D11_DEPTH_STENCIL_DESC, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC,
            D3D11_SAMPLER_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, ID3D11BlendState,
            ID3D11Buffer, ID3D11DepthStencilState, ID3D11Device, ID3D11DeviceContext,
            ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
            ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
        },
        Dxgi::Common::DXGI_SAMPLE_DESC,
    },
};
use windows_core::Interface as _;

use crate::directx_renderer::RENDER_TARGET_FORMAT;
use crate::fast::frame::{FrameState, Target};

/// Where the shaders read a [`GlassPass`] and a [`GlassPanel`], after what the
/// frame's other shaders read.
const PASS_SLOT: u32 = 3;
const PANEL_SLOT: u32 = 4;

macro_rules! compiled_shader {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".cso"))
    };
}

/// What drawing glass keeps from one frame to the next.
#[derive(Default)]
pub(crate) struct GlassState {
    pipelines: Option<Pipelines>,
    scratch: Option<Scratch>,
    glass_use: GlassUse,
    /// The base surface's frame, while one above it is drawn.
    pub(crate) beneath: Option<ID3D11Texture2D>,
}

struct Pipelines {
    blur_vertex: ID3D11VertexShader,
    blur_fragment: ID3D11PixelShader,
    panel_vertex: ID3D11VertexShader,
    panel_fragment: ID3D11PixelShader,
    /// Blends by the panel's opacity.
    blend: ID3D11BlendState,
    /// Lays a surface's pixels, premultiplied, over those beneath.
    over: ID3D11BlendState,
    /// No depth test, and nothing written.
    depth: ID3D11DepthStencilState,
    /// The scissor test, for a pass to draw only what the next one samples.
    scissored: ID3D11RasterizerState,
    sampler: Option<ID3D11SamplerState>,
    pass: Option<ID3D11Buffer>,
    panel: Option<ID3D11Buffer>,
}

struct Texture {
    texture: ID3D11Texture2D,
    view: Option<ID3D11ShaderResourceView>,
    target: Option<ID3D11RenderTargetView>,
}

/// The textures a panel is blurred in, which the next one uses again.
struct Scratch {
    sizes: GlassTextures,
    /// The part of the frame, copied.
    copy: Texture,
    /// The part of a surface above the base one, to lay over the base one's
    /// in `copy`.
    above: Option<Texture>,
    /// Blurred across.
    across: Texture,
    /// Blurred across and down.
    blurred: Texture,
}

impl GlassState {
    pub(crate) fn begin_frame(&mut self) {
        if self.glass_use.begin_frame() {
            self.scratch = None;
        }
    }
}

/// Draws `glass` over what the render target bound holds, cut by the rounded
/// clips bound. The depth buffer bound is empty afterwards.
pub(crate) fn draw(target: &Target<'_>, frame: &mut FrameState, glass: &Glass) -> Result<()> {
    let context = target.device_context;
    let mut bound = [None];
    let mut depth = None;
    let mut viewport = [D3D11_VIEWPORT::default()];
    let mut viewports = 1;
    // SAFETY: queries on the device's thread; out-pointers to locals.
    unsafe {
        context.OMGetRenderTargets(Some(&mut bound), Some(&mut depth));
        context.RSGetViewports(&mut viewports, Some(viewport.as_mut_ptr()));
    }
    // SAFETY: as above. Without one bound, Direct3D's own is.
    let rasterizer = unsafe { context.RSGetState() }.ok();
    let [bound] = bound;
    let texture: ID3D11Texture2D = {
        let view = bound.as_ref().context("no render target bound")?;
        // SAFETY: a query on a live view.
        unsafe { view.GetResource() }?.cast()?
    };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a query on a live texture.
    unsafe { texture.GetDesc(&mut desc) };
    let kept = frame.glass.scratch.as_ref().map(|scratch| scratch.sizes);
    let Some(blur) = GlassBlur::new(glass, [desc.Width, desc.Height], kept) else {
        return Ok(());
    };
    frame.glass.glass_use.note();
    // Everything below binds behind the draw state's back, and textures bound
    // to the shaders may be about to be drawn into.
    frame.state.unbind_textures(context);
    frame.state.forget();

    let result = frame.glass.blur(target.device, context, &texture, &blur);
    let whole = D3D11_VIEWPORT {
        MinDepth: 0.,
        MaxDepth: 1.,
        ..viewport[0]
    };
    // SAFETY: Direct3D calls on the device's thread with live objects.
    unsafe {
        context.PSSetShaderResources(0, Some(&[None]));
        context.OMSetRenderTargets(Some(slice::from_ref(&bound)), depth.as_ref());
        if let Some(depth) = &depth {
            context.ClearDepthStencilView(depth, D3D11_CLEAR_DEPTH.0, 0.0, 0);
        }
        context.RSSetState(rasterizer.as_ref());
        context.RSSetViewports(Some(slice::from_ref(&whole)));
    }
    let result = result.and_then(|()| frame.glass.draw_panel(context, &blur.panel));
    // SAFETY: as above.
    unsafe {
        context.PSSetShaderResources(0, Some(&[None]));
        context.RSSetViewports(Some(&viewport));
    }
    result.context("drawing glass")
}

impl GlassState {
    /// Leaves what `texture` holds, over what is `beneath` it, blurred as `blur` says, in the scratch
    /// textures.
    fn blur(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        blur: &GlassBlur,
    ) -> Result<()> {
        let pipelines = match &self.pipelines {
            Some(pipelines) => pipelines,
            None => self.pipelines.insert(Pipelines::new(device)?),
        };
        let scratch = match &mut self.scratch {
            Some(scratch) if scratch.sizes == blur.textures => scratch,
            _ => self.scratch.insert(Scratch::new(device, blur.textures)?),
        };
        let [left, top] = blur.origin;
        let [width, height] = blur.textures.copy;
        // The base surface's frame is as large as the window, as `texture` is.
        let beneath = self.beneath.as_ref();
        if beneath.is_some() && scratch.above.is_none() {
            scratch.above = Some(Texture::new(device, blur.textures.copy, false)?);
        }
        let above = scratch.above.as_ref().filter(|_| beneath.is_some());
        let copies = [
            Some((beneath.unwrap_or(texture), &scratch.copy)),
            above.map(|above| (texture, above)),
        ];
        // SAFETY: Direct3D calls on the device's thread with live objects; the
        // box lies within the frame and fills the copy.
        unsafe {
            context.OMSetRenderTargets(None, None);
            for (from, to) in copies.into_iter().flatten() {
                context.CopySubresourceRegion(
                    &to.texture,
                    0,
                    0,
                    0,
                    0,
                    from,
                    0,
                    Some(&D3D11_BOX {
                        left,
                        top,
                        front: 0,
                        right: left + width,
                        bottom: top + height,
                        back: 1,
                    }),
                );
            }
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.VSSetShader(&pipelines.blur_vertex, None);
            context.PSSetShader(&pipelines.blur_fragment, None);
            context.PSSetSamplers(0, Some(slice::from_ref(&pipelines.sampler)));
            context.OMSetDepthStencilState(&pipelines.depth, 0);
            context.RSSetState(&pipelines.scissored);
        }
        if let Some(above) = above {
            // SAFETY: as above.
            unsafe { context.OMSetBlendState(&pipelines.over, None, u32::MAX) };
            let [width, height] = blur.textures.copy;
            pipelines.pass(
                context,
                &unblurred(),
                above,
                &scratch.copy,
                [width, height],
                [0, 0, width, height],
            )?;
        }
        // SAFETY: as above.
        unsafe { context.OMSetBlendState(None, None, u32::MAX) };
        for (pass, from, to, region) in [
            (
                &blur.across,
                &scratch.copy,
                &scratch.across,
                blur.across_region,
            ),
            (
                &blur.down,
                &scratch.across,
                &scratch.blurred,
                blur.down_region,
            ),
        ] {
            pipelines.pass(context, pass, from, to, blur.textures.blurred, region)?;
        }
        Ok(())
    }

    /// Draws the panel into the render target bound.
    fn draw_panel(&self, context: &ID3D11DeviceContext, panel: &GlassPanel) -> Result<()> {
        let pipelines = self.pipelines.as_ref().context("glass pipelines missing")?;
        let scratch = self.scratch.as_ref().context("glass textures missing")?;
        write(context, &pipelines.panel, panel.as_bytes())?;
        // SAFETY: Direct3D calls on the device's thread with live objects.
        unsafe {
            context.VSSetShader(&pipelines.panel_vertex, None);
            context.PSSetShader(&pipelines.panel_fragment, None);
            context.VSSetConstantBuffers(PANEL_SLOT, Some(slice::from_ref(&pipelines.panel)));
            context.PSSetConstantBuffers(PANEL_SLOT, Some(slice::from_ref(&pipelines.panel)));
            context.PSSetShaderResources(0, Some(slice::from_ref(&scratch.blurred.view)));
            context.OMSetBlendState(&pipelines.blend, Some(&[panel.opacity; 4]), u32::MAX);
            context.Draw(4, 0);
        }
        Ok(())
    }
}

/// A pass that takes each pixel as it is.
fn unblurred() -> GlassPass {
    let mut pass = GlassPass {
        step: [0.; 2],
        radius: 0,
        paired: 0,
        weights: [[0.; 4]; _],
    };
    pass.weights[0][0] = 1.;
    pass
}

impl Pipelines {
    /// Draws `region` of `to`, of `size` pixels, with what `pass` takes from
    /// `from`. The rest of what a pass reads is bound already.
    fn pass(
        &self,
        context: &ID3D11DeviceContext,
        pass: &GlassPass,
        from: &Texture,
        to: &Texture,
        size: [u32; 2],
        region: [u32; 4],
    ) -> Result<()> {
        write(context, &self.pass, pass.as_bytes())?;
        let [left, top, right, bottom] = region.map(|edge| edge as i32);
        // SAFETY: Direct3D calls on the device's thread with live objects.
        unsafe {
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(Some(slice::from_ref(&to.target)), None);
            context.PSSetShaderResources(0, Some(slice::from_ref(&from.view)));
            context.PSSetConstantBuffers(PASS_SLOT, Some(slice::from_ref(&self.pass)));
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.,
                TopLeftY: 0.,
                Width: size[0] as f32,
                Height: size[1] as f32,
                MinDepth: 0.,
                MaxDepth: 1.,
            }]));
            context.RSSetScissorRects(Some(&[RECT {
                left,
                top,
                right,
                bottom,
            }]));
            context.Draw(4, 0);
        }
        Ok(())
    }

    fn new(device: &ID3D11Device) -> Result<Self> {
        let vertex = |bytes: &[u8]| -> Result<ID3D11VertexShader> {
            let mut shader = None;
            // SAFETY: compiled shader bytes; an out-pointer to a local.
            unsafe { device.CreateVertexShader(bytes, None, Some(&mut shader))? };
            shader.context("glass vertex shader")
        };
        let fragment = |bytes: &[u8]| -> Result<ID3D11PixelShader> {
            let mut shader = None;
            // SAFETY: as above.
            unsafe { device.CreatePixelShader(bytes, None, Some(&mut shader))? };
            shader.context("glass pixel shader")
        };
        // The panel's pixels go from what they were to the blurred ones, their
        // alpha too, by the opacity set for it.
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0].BlendEnable = true.into();
        blend.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
        blend.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
        blend.RenderTarget[0].SrcBlend = D3D11_BLEND_BLEND_FACTOR;
        blend.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_BLEND_FACTOR;
        blend.RenderTarget[0].DestBlend = D3D11_BLEND_INV_BLEND_FACTOR;
        blend.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_BLEND_FACTOR;
        blend.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut over = blend;
        over.RenderTarget[0].SrcBlend = D3D11_BLEND_ONE;
        over.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
        over.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
        over.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
        let rasterizer = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ScissorEnable: true.into(),
            ..Default::default()
        };
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            ..Default::default()
        };
        let mut blend_state = None;
        let mut over_state = None;
        let mut depth = None;
        let mut scissored = None;
        let mut sampler = None;
        // SAFETY: descriptions and out-pointers that outlive the calls.
        unsafe {
            device.CreateBlendState(&blend, Some(&mut blend_state))?;
            device.CreateBlendState(&over, Some(&mut over_state))?;
            // The depth and stencil tests are off, and nothing is written.
            let off = D3D11_DEPTH_STENCIL_DESC::default();
            device.CreateDepthStencilState(&off, Some(&mut depth))?;
            device.CreateRasterizerState(&rasterizer, Some(&mut scissored))?;
            device.CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
        }
        Ok(Self {
            blur_vertex: vertex(compiled_shader!("glass_blur_vs"))?,
            blur_fragment: fragment(compiled_shader!("glass_blur_ps"))?,
            panel_vertex: vertex(compiled_shader!("glass_vs"))?,
            panel_fragment: fragment(compiled_shader!("glass_ps"))?,
            blend: blend_state.context("glass blend state")?,
            over: over_state.context("glass blend state")?,
            depth: depth.context("glass depth state")?,
            scissored: scissored.context("glass rasterizer state")?,
            sampler,
            pass: constant_buffer(device, size_of::<GlassPass>())?,
            panel: constant_buffer(device, size_of::<GlassPanel>())?,
        })
    }
}

impl Scratch {
    fn new(device: &ID3D11Device, sizes: GlassTextures) -> Result<Self> {
        Ok(Self {
            sizes,
            copy: Texture::new(device, sizes.copy, true)?,
            above: None,
            across: Texture::new(device, sizes.blurred, true)?,
            blurred: Texture::new(device, sizes.blurred, true)?,
        })
    }
}

impl Texture {
    /// A texture of `size` the shaders read, and draw into if `drawn`.
    fn new(device: &ID3D11Device, size: [u32; 2], drawn: bool) -> Result<Self> {
        let mut bind = D3D11_BIND_SHADER_RESOURCE.0;
        if drawn {
            bind |= D3D11_BIND_RENDER_TARGET.0;
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: RENDER_TARGET_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind as u32,
            ..Default::default()
        };
        let mut texture = None;
        let mut view = None;
        let mut target = None;
        // SAFETY: a description and out-pointers that outlive the calls.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.context("glass texture")?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            if drawn {
                device.CreateRenderTargetView(&texture, None, Some(&mut target))?;
            }
            Ok(Self {
                texture,
                view,
                target,
            })
        }
    }
}

fn constant_buffer(device: &ID3D11Device, size: usize) -> Result<Option<ID3D11Buffer>> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: u32::try_from(size)?,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buffer = None;
    // SAFETY: a description and an out-pointer that outlive the call.
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer))? };
    Ok(buffer)
}

/// Writes `data`, all of what `buffer` holds. The draws already recorded keep
/// what it held.
fn write(context: &ID3D11DeviceContext, buffer: &Option<ID3D11Buffer>, data: &[u8]) -> Result<()> {
    let buffer = buffer.as_ref().context("glass constants missing")?;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: the buffer was made as large as what is written to it.
    unsafe {
        context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), mapped.pData.cast(), data.len());
        context.Unmap(buffer, 0);
    }
    Ok(())
}
