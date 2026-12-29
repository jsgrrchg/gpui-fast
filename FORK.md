# About this fork

This is [longbridge/gpui-fast](https://github.com/longbridge/gpui-fast) with
what [gpui-terminal](https://github.com/jsgrrchg/gpui-terminal) needs from it
and gpui-fast does not offer. It is not published to crates.io: the app depends
on it by `rev`.

The branch `blocks` holds, besides, what [Blocks](https://github.com/jsgrrchg/Blocks)
needs. Both are to become one once both apps draw with this fork.

## Branches and tags

- `main` is an exact copy of gpui-fast's `main`. Nothing is committed to it.
- `gpui-terminal` holds our commits, on top of one of gpui-fast's. It started
  at `79323c8`. It may be rebased.
- Every commit the app has pointed at has a tag, `gt-1`, `gt-2` and so on, so
  it stays reachable after a rebase. A tag never moves.
- `blocks` started at `gt-5`, and its commits are tagged `bk-1`, `bk-2` and so
  on, by the same rules.

## What it adds

These are public functions gpui-fast's own rules leave out, so they are not
offered to it. They keep the names they have in
[Zui](https://github.com/zeronsh/zui), where they come from. Everything else is
gpui-fast's API, listed in [`docs/upstream-sync.md`](docs/upstream-sync.md).

| What | Where | Why |
|---|---|---|
| `gpui_tokio` | `crates/gpui_tokio` | Runs Tokio futures as GPUI tasks. A crate of Zed's that neither GPUI's repository nor gpui-fast has; copied from Zui |
| `ImageSource::evict` | `gpui`: `fast/image_evict.rs` | Lets go of an image's sprite atlas tiles with its asset. After `ImageSource::remove_asset` a window keeps them until it next draws, and an application cannot reach the decoded image to call `App::drop_image` with it |
| `Window::paint_glyph_transformed` | `gpui`: `fast/glyph_transform.rs` | Paints one glyph turned or scaled. gpui-fast's `ShapedLine::paint_transformed` turns a whole line. Zui's takes a blur too; here that is `paint_glyph_blurred` |
| `Window::paint_glyph_blurred` | `gpui`: `fast/glyph_blur.rs` | Paints one glyph turned and blurred. The blur is worked out on the CPU, into a tile of its own in the atlas, which no application can put there |
| `Window::with_edge_fade` and `EdgeFade` | `gpui`: `fast/edge_fade.rs`, and `fast/rounded_clip.rs` or its shader in each renderer | What is painted fades out at the edges of a region, over any background. A gradient over it needs one that is opaque and known |
| `ListState::set_tail_reservation` and `offset_for_item` | `gpui`: `fast/list_tail.rs` | Room at a list's end, so that a chat's last message rests at the top while its answer is short; and where an item is in the list's content. Neither can be worked out outside the list's layout without a frame's delay |
| `Window::paint_backdrop_blur` and `gpui::glass` | `gpui`: `fast/glass.rs` and `fast/glass_blur.rs`, and `fast/glass.rs` of each renderer | Paints glass: a panel that shows, blurred, what is beneath it. `gpui::glass` is for the renderers. Over a native surface it blurs what is beneath it too: a web view's pixels through Core Animation on macOS (`gpui_platform_macos`: `fast/backdrop.rs`), the window's own on Windows |
| `Window::paint_saturated_backdrop_blur` | `gpui`: `fast/glass.rs`, and the glass shader of each renderer | The same glass, its colors more vivid: a blur mixes them into duller ones, and a translucent fill over it dulls them more. Only what draws the blur can do it |
| `Window::paint_outer_shadows` | `gpui`: `fast/outer_shadow.rs`, and `fast/rounded_clip.rs` or its shader in each renderer | Paints the shadows of an element around it, and nothing beneath it. A panel of glass shows its own shadow through it otherwise, and is darker for it |
| `PlatformSurfaceAttachment::set_input_passthrough`, `set_content_origin` and `commit` | `gpui`: `fast/composition.rs`, and `fast/composition.rs` of `gpui_platform_macos` and `gpui_renderer_d3d11` | A native surface goes on showing while something is dragged over it, and what is behind takes the drop; and a surface that shows a part of its content, on Windows, says which; and what is put in a surface's visual later on, as WebView2 is, shows without waiting for the surface to move. None can be done outside: the surface decides who the pointer goes to, and owns its visual's offset, its clip and the device to commit |
| `TimedTransformation::once` | `gpui` in `fast/svg_motion.rs` | Plays a finite SVG pose curve at presentation time. Each instance keeps its own start across redraws without invalidating its view. |

## Playing an SVG once

In Blocks, keep the original `at` from `Calls::hop` when a row is rebuilt or
scrolls back into view. With the existing `height`, `HOP` and `FPS` in
`sidebar/hop.rs`, the animated branch of `hopping` becomes

```rust
icon.with_timed_transformation(
    gpui::TimedTransformation::once(at, HOP, |t| {
        Transformation::translate(point(px(0.), px(-height(t))))
    })
    .with_max_fps(FPS),
)
.into_any_element()
```

The function takes normalized progress and returns the whole pose. It cannot
capture state. The scene presents the last pose at or after the deadline and
stops requesting frames for that instance. Reduced motion uses the starting
pose. Neither layout nor hit testing moves.

## Rules

gpui-fast's rules apply ([`docs/upstream-sync.md`](docs/upstream-sync.md)):
our code goes in `crates/<crate>/src/fast/`, one file per topic, and the
original files only get hooks. `script/check-upstream` checks it, and an
exception is justified in `script/upstream-allowlist`. New public API gets a
row in the table above.

The release workflows (`publish.yml` and `release.yml`) belong to gpui-fast.
Here nothing starts them, and their jobs are skipped outside its repository.

## Updating

Update when there is a reason to, not on every release, and in a change of its
own:

1. `git fetch upstream`, then fast-forward `main` to `upstream/main`.
2. `git rebase --onto <new base> <old base> gpui-terminal`, where the base is
   the commit of gpui-fast under ours.
3. Run `script/check-upstream`, and the tests and clippy that
   `.github/workflows/ci.yml` runs.
4. Push with `--force-with-lease`, tag the commit with the next `gt-N`, and
   push the tag.
5. In gpui-terminal, point `gpui`, `gpui_platform` and `gpui_tokio` at the new
   `rev`, and copy any change to `[patch.crates-io]` in this workspace's
   `Cargo.toml`: Cargo does not inherit patches.
