use gpui::{Div, ElementId, FontWeight, Rgba, SharedString, Stateful, div, prelude::*, px, svg};

use crate::theme::Theme;
pub use crate::ui::tooltip::{TOOLTIP_DELAY, TooltipExt, mod_shortcut, shortcut_mod};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    /// Quiet white/bordered paper button (`.tho .nut`).
    Secondary,
    /// Solid `#151515` primary action button (`.nut--den`).
    Ink,
    /// Stamp-red button reserved strictly for destructive actions (`.nut--do`).
    Danger,
    /// Borderless hoverable control.
    Ghost,
    /// Dashed outline button for unfinished/ghost creation (Giấy UI Rule #2).
    Dashed,
}

/// Crisp 16px stroke icon matching Giấy UI's `.hinh`.
pub fn icon(path: &'static str, size: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

/// Dense `28px × 28px` rounded (`7px`) icon button (`.tho .cong-cu`).
pub fn tool_button(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    active: bool,
) -> Stateful<Div> {
    let id = id.into();
    let group_name = SharedString::from(format!("tool-{id:?}"));
    div()
        .id(id)
        .group(group_name.clone())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(Theme::ROW_H))
        .rounded(px(Theme::RADIUS_TOOL))
        .cursor_pointer()
        .bg(if active { Theme::hover() } else { gpui::rgba(0) })
        .text_color(if active { Theme::ink() } else { Theme::ink_muted() })
        .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
        .child(
            svg()
                .path(icon_path)
                .size(px(16.0))
                .flex_shrink_0()
                .text_color(if active { Theme::ink() } else { Theme::ink_muted() })
                .group_hover(group_name, |s| s.text_color(Theme::ink())),
        )
}

/// Clickable rounded action button (`6px` radius, `26px` min-height).
pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_path: Option<&'static str>,
    variant: ButtonVariant,
) -> Stateful<Div> {
    let label = label.into();
    let (bg, hover_bg, fg, border, dashed) = match variant {
        ButtonVariant::Secondary => (
            Theme::paper(),
            Theme::hover(),
            Theme::ink(),
            Theme::hairline(),
            false,
        ),
        ButtonVariant::Ink => (
            Theme::ink(),
            Theme::ink_hover(),
            Theme::paper(),
            gpui::rgba(0),
            false,
        ),
        ButtonVariant::Danger => (
            Theme::stamp_red_bg(),
            Theme::stamp_red(),
            Theme::stamp_red(),
            gpui::rgba(0xb3122a33),
            false,
        ),
        ButtonVariant::Ghost => (
            gpui::rgba(0),
            Theme::hover(),
            Theme::ink_muted(),
            gpui::rgba(0),
            false,
        ),
        ButtonVariant::Dashed => (
            Theme::paper(),
            Theme::stamp_red_bg(),
            Theme::stamp_red(),
            Theme::stamp_red(),
            true,
        ),
    };

    let id = id.into();
    let group_name = SharedString::from(format!("act-{id:?}"));
    let hover_fg = match variant {
        ButtonVariant::Danger => Some(Theme::paper()),
        ButtonVariant::Ghost => Some(Theme::ink()),
        _ => None,
    };

    let mut el = div()
        .id(id)
        .group(group_name.clone())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .flex_shrink_0()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(Theme::RADIUS_SM))
        .bg(bg)
        .text_color(fg)
        .text_size(px(Theme::TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .border_1()
        .border_color(border);

    if dashed {
        el = el.border_dashed();
    }

    el = el.hover(move |s| {
        let s = s.bg(hover_bg);
        match hover_fg {
            Some(c) => s.text_color(c),
            None => s,
        }
    });

    if let Some(path) = icon_path {
        let mut ic = svg()
            .path(path)
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(fg);
        if let Some(c) = hover_fg {
            ic = ic.group_hover(group_name, move |s| s.text_color(c));
        }
        el = el.child(ic);
    }

    el.child(label)
}

/// Subtle keyboard shortcut hint (`coder.css` `.tho kbd`).
pub fn kbd_hint(label: &'static str) -> impl IntoElement {
    div()
        .text_size(px(Theme::TEXT_SM))
        .text_color(Theme::ink_muted())
        .font_family(Theme::font_mono())
        .child(label)
}

/// 7px semantic status dot (`.t-cham` — Ballpoint Blue for active/new, Stamp Red for broken/attention).
pub fn status_dot(color: Rgba) -> impl IntoElement {
    div().size(px(7.)).rounded_full().flex_shrink_0().bg(color)
}

/// Concentric segmented control container (`outer_radius = inner + pad`, matching `segmented.css` & `goods.css`).
pub fn segmented_track() -> Div {
    let pad = 2.0;
    let inner = Theme::RADIUS_SM;
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(pad))
        .rounded(Theme::concentric(inner, pad))
        .bg(Theme::track())
}

/// Individual pill inside [`segmented_track`].
pub fn segmented_item(
    id: impl Into<ElementId>,
    label: &'static str,
    icon_path: Option<&'static str>,
    active: bool,
) -> Stateful<Div> {
    let id = id.into();
    let group_name = SharedString::from(format!("seg-{id:?}"));
    let fg = if active {
        Theme::paper()
    } else {
        Theme::ink_muted()
    };

    let mut el = div()
        .id(id)
        .group(group_name.clone())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(9.))
        .rounded(px(Theme::RADIUS_SM))
        .text_size(px(Theme::TEXT_SM))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .cursor_pointer()
        .bg(if active { Theme::ink() } else { gpui::rgba(0) })
        .text_color(fg);

    if !active {
        el = el.hover(|s| s.text_color(Theme::ink()));
    }

    if let Some(path) = icon_path {
        let mut ic = svg()
            .path(path)
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(fg);
        if !active {
            ic = ic.group_hover(group_name, |s| s.text_color(Theme::ink()));
        }
        el = el.child(ic);
    }

    el.child(label)
}

/// Compact toggle pill (used for graph layer toggles & quick filters).
pub fn filter_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    accent_red: bool,
) -> Stateful<Div> {
    let (bg, fg, border) = if active {
        if accent_red {
            (Theme::stamp_red_bg(), Theme::stamp_red(), Theme::stamp_red())
        } else {
            (Theme::ink(), Theme::paper(), Theme::ink())
        }
    } else {
        (Theme::paper(), Theme::ink_muted(), Theme::hairline())
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(Theme::RADIUS_SM))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(Theme::TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(Theme::hover()).text_color(Theme::ink())
            }
        })
        .child(label.into())
}

/// Quiet `28px` section label (`coder.css` `.t-ds h2`).
pub fn section_heading(title: &'static str, count: Option<usize>) -> impl IntoElement {
    let mut row = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(Theme::ROW_H))
        .px(px(8.))
        .text_size(px(Theme::TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(Theme::ink_muted())
        .child(title);

    if let Some(n) = count {
        row = row.child(
            div()
                .font_family(Theme::font_mono())
                .text_size(px(11.))
                .text_color(Theme::ink_subtle())
                .child(n.to_string()),
        );
    }

    row
}
