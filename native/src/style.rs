//! The Tauri app's theme (`src/styles.css`), so both look the same.

use nsh_core::prelude::*;

pub const TWITCH: u32 = 0x91_46_ff;
pub const TWITCH_DARK: u32 = 0x77_2c_e8;
pub const BASE: u32 = 0x0f_0f_14;
pub const SURFACE: u32 = 0x16_16_1e;
pub const SURFACE_ALT: u32 = 0x1c_1c_27;
pub const ELEVATED: u32 = 0x23_23_2f;
pub const HOVER: u32 = 0x2a_2a_38;
pub const BORDER: u32 = 0x2a_2a_38;
pub const MUTED: u32 = 0x8b_8b_9e;
pub const FG: u32 = 0xe8_e8_ee;
pub const WHITE: u32 = 0xff_ff_ff;
/// Tailwind's red-600: the live dot.
pub const LIVE: u32 = 0xdc_26_26;

pub fn c(hex: u32) -> AdaptiveColor {
    rgb(hex).into()
}

/// `hex` at `alpha` (0 to 1).
pub fn ca(hex: u32, alpha: f32) -> AdaptiveColor {
    rgb(hex).opacity(alpha).into()
}

pub fn label(s: impl Into<SharedString>, size: f32, color: u32) -> Text {
    text(s.into()).text_size(px(size)).text_color(c(color))
}


/// A label in the UI language that follows a change of language.
pub fn tl(key: &'static str, size: f32, color: u32) -> Text {
    text(move || crate::i18n::t(key)).text_size(px(size)).text_color(c(color))
}
