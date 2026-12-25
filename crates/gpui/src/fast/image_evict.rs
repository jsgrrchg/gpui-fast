//! Letting go of an image whole: out of the asset cache, and out of the sprite
//! atlas of every window.
//!
//! [`ImageSource::remove_asset`] only does the first. The decoded
//! [`RenderImage`] of an [`Image`](crate::Image) or a resource lives in the
//! asset cache, out of an application's reach, so it cannot hand it to
//! [`App::drop_image`]: a window frees the tiles when it next draws a frame and
//! finds the image gone, and one that draws nothing keeps them.
//! [`ImageSource::evict`] does both at once.

use std::{any::TypeId, sync::Arc};

use crate::{
    App, Asset, AssetLogger, ImageSource, ImgResourceLoader, RenderImage, Window,
    asset_cache::{CachedLoad, hash},
    elements::ImageDecoder,
};

impl ImageSource {
    /// Remove this image source from the asset system, as
    /// [`Self::remove_asset`] does, and free the decoded image's tiles in the
    /// sprite atlas of every window.
    ///
    /// Pass the window being updated, if any. A window still showing the image
    /// frees its tiles once it stops, so views drawn again from the last frame
    /// keep showing it. An image shown after this is decoded again.
    ///
    /// This does nothing more than [`Self::remove_asset`] for an image that is
    /// still loading, and nothing for an [`ImageSource::Custom`].
    pub fn evict(&self, window: Option<&mut Window>, cx: &mut App) {
        let image = match self {
            ImageSource::Resource(resource) => loaded::<ImgResourceLoader>(resource, cx),
            ImageSource::Image(image) => loaded::<AssetLogger<ImageDecoder>>(image, cx),
            ImageSource::Render(image) => Some(image.clone()),
            ImageSource::Custom(_) => None,
        };
        self.remove_asset(cx);
        if let Some(image) = image {
            cx.drop_image(image, window);
        }
    }
}

/// The image `source` was decoded into, if it is loaded, without loading it.
fn loaded<A>(source: &A::Source, cx: &App) -> Option<Arc<RenderImage>>
where
    A: Asset<Output = Result<Arc<RenderImage>, crate::ImageCacheError>>,
{
    cx.loading_assets
        .get(&(TypeId::of::<A>(), hash(source)))?
        .downcast_ref::<CachedLoad<A::Output>>()?
        .get()?
        .ok()
}
