//! Glyphs painted blurred, as a letter that comes in or goes out of focus
//! while it moves.
//!
//! The blur is worked out once on the CPU, into a tile of its own in the
//! atlas, and the sprite that draws it is as any other: the renderers know
//! nothing of it. How much a glyph blurs is told in steps of [`STEP`], too
//! fine to be seen apart, so a glyph whose blur changes every frame leaves at
//! most as many tiles as there are steps up to it, and finds them there the
//! next time.
//!
//! It is this fork's (see `FORK.md`). Zui blurs a glyph as it draws it, in a
//! shader; what is seen is the same Gaussian.

use std::borrow::Cow;

use crate::{
    Bounds, DevicePixels, FontId, GlyphId, Hsla, IsZero, MonochromeSprite, Pixels, Point,
    RenderGlyphParams, RenderSvgParams, Result, SharedString, Size, TransformationMatrix, Window,
    fast::glyphs::quantize_origin, point, size,
};

/// The steps a blur is told in, in device pixels of its standard deviation.
const STEP: f32 = 0.25;

/// How far a blur reaches, in standard deviations: past it nothing is left of
/// a coverage of 255.
const REACH: f32 = 3.;

impl Window {
    /// Paints a glyph as [`Window::paint_glyph_transformed`] does, blurred by
    /// a Gaussian of `blur` of standard deviation before it is transformed.
    ///
    /// Each amount of blur is rasterized once, as a glyph is, and amounts a
    /// quarter of a device pixel apart are the same, so animating it adds only a
    /// few tiles to the atlas.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_glyph_blurred(
        &mut self,
        origin: Point<Pixels>,
        font_id: FontId,
        glyph_id: GlyphId,
        font_size: Pixels,
        color: Hsla,
        transformation: TransformationMatrix,
        blur: Pixels,
    ) -> Result<()> {
        self.invalidator.debug_assert_paint();
        let scale_factor = self.scale_factor();
        let steps = (f32::from(blur) * scale_factor / STEP).round();
        if steps.is_nan() || steps < 1. {
            return self.paint_glyph_transformed(
                origin,
                font_id,
                glyph_id,
                font_size,
                color,
                transformation,
            );
        }

        let (integer_origin, subpixel_variant) = quantize_origin(origin.scale(scale_factor));
        let params = RenderGlyphParams {
            font_id,
            glyph_id,
            font_size,
            subpixel_variant,
            scale_factor,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: self.text_system().glyph_dilation_for_color(color),
        };
        let raster_bounds = self.text_system().raster_bounds(&params)?;
        if raster_bounds.is_zero() {
            return Ok(());
        }
        let deviation = steps * STEP;
        let margin = (deviation * REACH).ceil() as i32;
        let tile = self
            .sprite_atlas
            .get_or_insert_with(key(&params, steps).into(), &mut || {
                let (size, coverage) = self
                    .text_system()
                    .rasterize_glyph_with_bounds(&params, raster_bounds)?;
                let (size, blurred) = blurred(size, &coverage, deviation, margin as usize);
                Ok(Some((size, Cow::Owned(blurred))))
            })?
            .expect("Callback above only errors or returns Some");
        let margin = point(DevicePixels(margin), DevicePixels(margin));
        let content_mask = self.snapped_content_mask();
        let color = color.opacity(self.element_opacity());
        self.with_glyph_transformation(transformation, |window| {
            let transformation = crate::fast::glyph_transform::current(window);
            window.next_frame.scene.insert_primitive(MonochromeSprite {
                order: 0,
                animation: Default::default(),
                bounds: Bounds {
                    origin: integer_origin + (raster_bounds.origin - margin).map(Into::into),
                    size: tile.bounds.size.map(Into::into),
                },
                content_mask,
                color,
                tile,
                transformation,
            });
        });
        Ok(())
    }
}

/// Where the atlas keeps `params` blurred by `steps`. The atlas has no key for
/// a coverage mask that is neither a glyph nor an SVG: this is an SVG's, by a
/// path no asset has.
fn key(params: &RenderGlyphParams, steps: f32) -> RenderSvgParams {
    let RenderGlyphParams {
        font_id,
        glyph_id,
        font_size,
        subpixel_variant,
        scale_factor,
        dilation,
        ..
    } = params;
    RenderSvgParams {
        path: SharedString::from(format!(
            "\0blurred-glyph/{}/{}/{:x}/{}/{}/{:x}/{dilation}/{steps}",
            font_id.0,
            glyph_id.0,
            f32::from(*font_size).to_bits(),
            subpixel_variant.x,
            subpixel_variant.y,
            scale_factor.to_bits(),
        )),
        size: Size::default(),
    }
}

/// `coverage`, of `extent`, blurred by a Gaussian of `deviation` pixels, with
/// `margin` pixels more on every side for it to spread over.
fn blurred(
    extent: Size<DevicePixels>,
    coverage: &[u8],
    deviation: f32,
    margin: usize,
) -> (Size<DevicePixels>, Vec<u8>) {
    let (width, height) = (extent.width.0 as usize, extent.height.0 as usize);
    let (wide, tall) = (width + 2 * margin, height + 2 * margin);
    let mut kernel: Vec<f32> = (0..=2 * margin)
        .map(|i| (-0.5 * ((i as f32 - margin as f32) / deviation).powi(2)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|weight| *weight /= total);

    // One axis, then the other: each pixel spreads its coverage over the kernel.
    let mut across = vec![0f32; wide * height];
    for (from, to) in coverage
        .chunks_exact(width)
        .zip(across.chunks_exact_mut(wide))
    {
        for (x, &covered) in from.iter().enumerate().filter(|(_, covered)| **covered > 0) {
            for (to, weight) in to[x..].iter_mut().zip(&kernel) {
                *to += f32::from(covered) * weight;
            }
        }
    }
    let mut down = vec![0f32; wide * tall];
    for (y, from) in across.chunks_exact(wide).enumerate() {
        for (row, weight) in kernel.iter().enumerate() {
            let to = &mut down[(y + row) * wide..][..wide];
            for (to, covered) in to.iter_mut().zip(from) {
                *to += covered * weight;
            }
        }
    }
    let blurred = down.into_iter().map(|covered| covered.round() as u8);
    (
        size(DevicePixels(wide as i32), DevicePixels(tall as i32)),
        blurred.collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::{REACH, blurred};
    use crate::{DevicePixels, size};

    #[test]
    fn a_blur_spreads_the_coverage_evenly_and_keeps_all_of_it() {
        let mut coverage = vec![0; 5 * 3];
        coverage[5 + 2] = 255;
        let (extent, blurred) = blurred(
            size(DevicePixels(5), DevicePixels(3)),
            &coverage,
            1.,
            REACH as usize,
        );
        assert_eq!(extent, size(DevicePixels(11), DevicePixels(9)));
        let at = |x: usize, y: usize| blurred[y * 11 + x];
        // A Gaussian of deviation 1 is 1/2π at its center.
        assert_eq!(at(5, 4), 41);
        for (x, y) in [(4, 4), (6, 4), (5, 3), (5, 5)] {
            assert_eq!(at(x, y), 25, "({x}, {y})");
        }
        assert_eq!((at(0, 4), at(10, 4), at(5, 0), at(5, 8)), (0, 0, 0, 0));
        let sum: u32 = blurred.iter().map(|covered| u32::from(*covered)).sum();
        assert!(sum.abs_diff(255) < 12, "{sum}");
    }

    #[test]
    fn what_covers_all_stays_whole_away_from_its_edges() {
        let side = 21;
        let (extent, blurred) = blurred(
            size(DevicePixels(side), DevicePixels(side)),
            &vec![255; (side * side) as usize],
            2.5,
            8,
        );
        let wide = extent.width.0 as usize;
        assert_eq!(blurred[wide * (wide / 2) + wide / 2], 255);
        // Half of it is left at its edge.
        let edge = blurred[wide * (wide / 2) + 8];
        assert!((128..150).contains(&edge), "{edge}");
    }
}
