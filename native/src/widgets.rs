//! Small pieces the views share: icons, avatars, the live dot, tooltips.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

use crate::style::{BORDER, ELEVATED, FG, LIVE, c, label};

pub fn icon(src: impl IntoReactive<ImageSrc>, size: f32, color: AdaptiveColor) -> Svg {
    svg(src).size(px(size)).text_color(color)
}

pub fn lucide(i: nsh_icon::Icon, size: f32, color: u32) -> Svg {
    icon(i, size, c(color))
}

/// A round profile picture, grey until it loads.
pub fn avatar(url: impl Into<String>, size: f32) -> View {
    let url: String = url.into();
    let v = view().size(px(size)).flex_none().rounded(px(size / 2.0)).overflow_hidden().bg(c(ELEVATED));
    if url.is_empty() { v } else { v.child(image(url).size(px(size))) }
}

pub fn live_dot(size: f32) -> View {
    view().size(px(size)).flex_none().rounded(px(size / 2.0)).bg(c(LIVE))
}

/// A hint shown while the pointer rests on an element.
pub fn tip(s: impl Into<SharedString>) -> AnyElement {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(c(BORDER))
        .bg(c(ELEVATED))
        .child(label(s, 12.0, FG))
        .into_element()
}

/// The app's logo. The SVG's "S" is a text element, which the SVG renderer
/// draws without a font, so this is the PNG.
pub fn app_icon(size: f32) -> nsh_core::element::Image {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let url = URL.get_or_init(|| {
        use base64::Engine as _;
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(include_bytes!("../assets/logo.png")))
    });
    image(url.clone()).size(px(size))
}
