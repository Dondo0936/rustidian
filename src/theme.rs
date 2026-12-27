use gpui::{BoxShadow, Hsla, Pixels, Rgba, hsla, px, rgb, rgba};

/// Strict Giấy UI token table (`base.css`, `agent.css`, `coder.css`, `goods.css`).
///
/// Three non-negotiable visual rules:
/// 1. Paper has square corners (`0px`); only clickable controls are rounded (with concentric math).
/// 2. Dashed strokes mark unfinished / unresolved / pending states; solid strokes mark settled items.
/// 3. Color appears ONLY when it carries semantic meaning.
pub struct Theme;

impl Theme {
    // ── Paper & Surface Neutrals ──────────────────────────────────────────────
    /// `--nen` / `--giay`: pure white paper sheet background.
    pub const PAPER: u32 = 0xffffff;
    /// `--nen-phu`: quiet secondary surface (sidebar rail, sticky headers, code blocks).
    pub const SURFACE: u32 = 0xf7f8f9;
    /// `--ranh`: track behind segmented controls and subtle chips.
    pub const TRACK: u32 = 0xf0f1f3;
    /// `--re`: hover fill for rows, tool buttons, and secondary buttons.
    pub const HOVER: u32 = 0xeceef0;
    /// Active row highlight in sidebar and dense tables.
    pub const SELECTED: u32 = 0xe4e6e9;

    // ── Ink Typography & Borders ─────────────────────────────────────────────
    /// `--muc`: primary ink.
    pub const INK: u32 = 0x151515;
    /// `--muc-nhat`: secondary ink (7:1 contrast on `#ffffff`).
    pub const INK_MUTED: u32 = 0x53575d;
    /// Subtle ink for line numbers and placeholders.
    pub const INK_SUBTLE: u32 = 0x6c7178;
    /// `--vach`: dashed borders, input resting borders, resting graph edges.
    pub const RULE: u32 = 0xc9cdd3;
    /// Dark button hover (`#333`).
    pub const INK_HOVER: u32 = 0x333333;

    // ── Semantic Colors (ONLY when meaningful) ───────────────────────────────
    /// `--do`: stamp red — ONLY for broken/unresolved links, errors, destructive actions.
    pub const STAMP_RED: u32 = 0xb3122a;
    pub const STAMP_RED_HOVER: u32 = 0x930d21;
    pub const STAMP_RED_BG: u32 = 0xfcebed;

    /// `--bi`: ballpoint blue — ONLY for active focus, highlighted links, newly created marks.
    pub const BALLPOINT_BLUE: u32 = 0x2438c4;
    pub const BALLPOINT_BLUE_BG: u32 = 0xedf0fc;

    /// `--them`: green — ONLY for additions / materialized files.
    pub const ADDED_GREEN: u32 = 0x17723a;
    pub const ADDED_GREEN_BG: u32 = 0xe8f6ec;

    // ── Density & Geometry (from `coder.css` + `goods.css`) ──────────────────
    pub const ROW_H: f32 = 28.0;
    pub const HEADER_H: f32 = 44.0;
    pub const SUBHEADER_H: f32 = 36.0;
    pub const SIDEBAR_DEFAULT_W: f32 = 256.0;
    pub const INSPECTOR_DEFAULT_W: f32 = 340.0;

    pub const TEXT_SM: f32 = 12.0;
    pub const TEXT_UI: f32 = 13.0;
    pub const TEXT_BODY: f32 = 14.0;

    // ── Concentric Radii (clickable controls ONLY; paper stays 0px!) ─────────
    pub const RADIUS_PAPER: f32 = 0.0;
    pub const RADIUS_SM: f32 = 6.0;
    pub const RADIUS_TOOL: f32 = 7.0;
    pub const RADIUS_CONTROL: f32 = 8.0;
    pub const RADIUS_MENU: f32 = 10.0;
    pub const RADIUS_DIALOG: f32 = 12.0;

    // ── Color Helpers ────────────────────────────────────────────────────────
    pub fn paper() -> Rgba {
        rgb(Self::PAPER)
    }

    pub fn surface() -> Rgba {
        rgb(Self::SURFACE)
    }

    pub fn track() -> Rgba {
        rgb(Self::TRACK)
    }

    pub fn hover() -> Rgba {
        rgb(Self::HOVER)
    }

    pub fn selected() -> Rgba {
        rgb(Self::SELECTED)
    }

    pub fn ink() -> Rgba {
        rgb(Self::INK)
    }

    pub fn ink_hover() -> Rgba {
        rgb(Self::INK_HOVER)
    }

    pub fn ink_muted() -> Rgba {
        rgb(Self::INK_MUTED)
    }

    pub fn ink_subtle() -> Rgba {
        rgb(Self::INK_SUBTLE)
    }

    /// `--ke`: `rgb(0 0 0 / 0.1)` crisp 1px divider.
    pub fn hairline() -> Rgba {
        rgba(0x0000001a)
    }

    /// Stronger focus border (`#82878e` from `coder.css` `.t-soan__o:focus-within`).
    pub fn border_focus() -> Rgba {
        rgb(0x82878e)
    }

    pub fn rule() -> Rgba {
        rgb(Self::RULE)
    }

    pub fn stamp_red() -> Rgba {
        rgb(Self::STAMP_RED)
    }

    pub fn stamp_red_hover() -> Rgba {
        rgb(Self::STAMP_RED_HOVER)
    }

    pub fn stamp_red_bg() -> Rgba {
        rgb(Self::STAMP_RED_BG)
    }

    pub fn ballpoint_blue() -> Rgba {
        rgb(Self::BALLPOINT_BLUE)
    }

    pub fn ballpoint_blue_bg() -> Rgba {
        rgb(Self::BALLPOINT_BLUE_BG)
    }

    pub fn added_green() -> Rgba {
        rgb(Self::ADDED_GREEN)
    }

    pub fn added_green_bg() -> Rgba {
        rgb(Self::ADDED_GREEN_BG)
    }

    pub fn scrim() -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.16)
    }

    // ── Typography Helpers ───────────────────────────────────────────────────
    pub fn font_ui() -> &'static str {
        #[cfg(target_os = "macos")]
        {
            ".AppleSystemUIFont"
        }
        #[cfg(target_os = "windows")]
        {
            "Segoe UI"
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            "sans-serif"
        }
    }

    pub fn font_mono() -> &'static str {
        #[cfg(target_os = "macos")]
        {
            "Menlo"
        }
        #[cfg(target_os = "windows")]
        {
            "Consolas"
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            "monospace"
        }
    }

    // ── Elevation Shadows ────────────────────────────────────────────────────
    /// `--bong`: subtle paper drop shadow for floating cards on white desk.
    pub fn paper_shadow() -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.), px(0.5), hsla(0.0, 0.0, 0.0, 0.18)).blur_radius(px(1.5)),
            BoxShadow::new(px(0.), px(3.0), hsla(0.0, 0.0, 0.0, 0.10)).blur_radius(px(6.0)),
        ]
    }

    /// `--noi`: crisp elevation for command palette, popovers, and ink toasts.
    pub fn overlay_shadow() -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.), px(0.), hsla(0.0, 0.0, 0.0, 0.08)).spread_radius(px(1.0)),
            BoxShadow::new(px(0.), px(12.0), hsla(0.0, 0.0, 0.0, 0.14)).blur_radius(px(32.0)),
        ]
    }

    /// Concentric outer radius helper (`outer = inner + padding`).
    pub fn concentric(inner: f32, padding: f32) -> Pixels {
        px(inner + padding)
    }
}
