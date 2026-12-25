//! `fast/image_evict.rs`: an evicted image leaves the asset cache at once and
//! every window's sprite atlas as soon as the window no longer shows it, also
//! when what shows it is drawn from last frame.

use std::{cell::Cell, io::Cursor, rc::Rc, sync::Arc};

use crate::{
    AppContext as _, Context, Entity, Image, ImageFormat, ImageId, ImageSource, IntoElement,
    ParentElement as _, Render, Styled as _, TestAppContext, Window, WindowHandle, div, img, px,
};

struct Picture {
    image: Option<Arc<Image>>,
    renders: Rc<Cell<usize>>,
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div()
            .size(px(20.))
            .children(self.image.clone().map(|image| img(image).size(px(20.))))
    }
}

struct Root {
    picture: Entity<Picture>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.picture.clone())
    }
}

fn png() -> Arc<Image> {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

/// A window showing `image`, drawn, with the image's id in the atlas and the
/// count of its view's renders.
fn open(
    image: &Arc<Image>,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, ImageId, Rc<Cell<usize>>) {
    let renders = Rc::new(Cell::new(0));
    let window = cx.add_window({
        let (image, renders) = (Some(image.clone()), renders.clone());
        move |_, cx| Root {
            picture: cx.new(|_| Picture { image, renders }),
        }
    });
    draw(window, cx);
    cx.run_until_parked();
    draw(window, cx);
    let id = cx
        .update_window(window.into(), |_, window, cx| {
            image.clone().get_render_image(window, cx).unwrap().id
        })
        .unwrap();
    assert!(in_atlas(window, id, cx));
    (window, id, renders)
}

fn draw(window: WindowHandle<Root>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

fn hide(window: WindowHandle<Root>, cx: &mut TestAppContext) {
    window
        .update(cx, |root, _, cx| {
            root.picture.update(cx, |picture, cx| {
                picture.image = None;
                cx.notify();
            })
        })
        .unwrap();
    draw(window, cx);
}

fn in_atlas(window: WindowHandle<Root>, id: ImageId, cx: &mut TestAppContext) -> bool {
    cx.update_window(window.into(), |_, window, _| {
        window.has_image_frame_atlas_entry(id, 0)
    })
    .unwrap()
}

fn sprites(window: WindowHandle<Root>, cx: &mut TestAppContext) -> usize {
    cx.update_window(window.into(), |_, window, _| {
        window.rendered_frame.scene.polychrome_sprites.len()
    })
    .unwrap()
}

#[crate::test]
fn an_evicted_image_leaves_the_cache_and_every_atlas(cx: &mut TestAppContext) {
    let image = png();
    let source = ImageSource::Image(image.clone());
    let (first, id, _) = open(&image, cx);
    let (second, same, _) = open(&image, cx);
    assert_eq!(id, same, "decoded once");

    hide(first, cx);
    hide(second, cx);
    assert!(in_atlas(first, id, cx) && in_atlas(second, id, cx));

    // From inside a window's update, which `App::windows` does not hold then.
    cx.update_window(first.into(), |_, window, cx| {
        source.evict(Some(window), cx);
        assert!(!window.has_image_frame_atlas_entry(id, 0));
    })
    .unwrap();
    assert!(!cx.update(|cx| source.is_asset_cached(cx)));
    assert!(!in_atlas(second, id, cx));
}

#[crate::test]
fn a_view_drawn_from_last_frame_keeps_an_evicted_image_until_it_hides_it(cx: &mut TestAppContext) {
    let image = png();
    let source = ImageSource::Image(image.clone());
    let (window, id, renders) = open(&image, cx);
    let before = renders.get();

    cx.update(|cx| source.evict(None, cx));
    assert!(!cx.update(|cx| source.is_asset_cached(cx)));
    window.update(cx, |_, _, cx| cx.notify()).unwrap();
    draw(window, cx);
    assert_eq!(renders.get(), before, "the view was drawn from last frame");
    assert_eq!(sprites(window, cx), 1);
    assert!(in_atlas(window, id, cx), "its tile is still painted");

    hide(window, cx);
    assert_eq!(sprites(window, cx), 0);
    assert!(!in_atlas(window, id, cx));
}

#[crate::test]
fn evicting_an_image_still_loading_cancels_it(cx: &mut TestAppContext) {
    let image = png();
    let source = ImageSource::Image(image.clone());
    let window = cx.add_window(|_, cx| Root {
        picture: cx.new(|_| Picture {
            image: None,
            renders: Rc::default(),
        }),
    });
    cx.update_window(window.into(), |_, window, cx| {
        assert!(image.clone().get_render_image(window, cx).is_none());
        source.evict(Some(window), cx);
        assert!(!source.is_asset_cached(cx));
    })
    .unwrap();
}
