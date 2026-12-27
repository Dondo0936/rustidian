use std::time::Duration;

use gpui::{
    AnyView, App, Context, FontWeight, Render, SharedString, Window, div, prelude::*, px, rgb,
    rgba,
};

use crate::theme::Theme;

/// Exact hover dwell delay before UI tooltips appear (1.5 seconds).
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(1500);

/// Platform-aware primary modifier glyph (`⌘` on macOS, `Ctrl+` elsewhere).
pub const fn shortcut_mod() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "⌘"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Ctrl+"
    }
}

/// Format a platform-aware shortcut label (e.g. `mod_shortcut("K")` → `"⌘K"` / `"Ctrl+K"`).
pub fn mod_shortcut(key: &str) -> SharedString {
    SharedString::from(format!("{}{key}", shortcut_mod()))
}

/// Floating Giấy UI dark-ink tooltip pill (`.ten`):
/// `#151515` ink background, `#ffffff` label text, optional `#b9bdc3` mono shortcut badge,
/// `7px` corner radius (`Theme::RADIUS_TOOL`), and `--noi` overlay elevation shadow.
pub struct PaperTooltip {
    text: SharedString,
    shortcut: Option<SharedString>,
}

impl PaperTooltip {
    pub fn new(text: impl Into<SharedString>, shortcut: Option<SharedString>) -> Self {
        Self {
            text: text.into(),
            shortcut,
        }
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    pub fn shortcut(&self) -> Option<&SharedString> {
        self.shortcut.as_ref()
    }
}

impl Render for PaperTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut pill = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .max_w(px(260.))
            .px(px(9.))
            .py(px(5.))
            .rounded(px(Theme::RADIUS_TOOL))
            .bg(Theme::ink())
            .border_1()
            .border_color(rgba(0xffffff1a))
            .shadow(Theme::overlay_shadow())
            .font_family(Theme::font_ui())
            .text_size(px(Theme::TEXT_SM))
            .line_height(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(Theme::paper())
            .child(div().min_w_0().child(self.text.clone()));

        if let Some(kbd) = &self.shortcut {
            pill = pill.child(
                div()
                    .flex_shrink_0()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(rgba(0xffffff18))
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(rgb(0xb9bdc3))
                    .child(kbd.clone()),
            );
        }

        // Transparent cursor-clearance wrapper so the OS pointer never covers the pill,
        // while keeping right/bottom margin snug for clean GPUI window-edge flipping.
        div()
            .pl(px(10.))
            .pt(px(16.))
            .pr(px(6.))
            .pb(px(6.))
            .child(pill)
    }
}

/// Construct an [`AnyView`] rendering a Giấy UI tooltip pill for GPUI's `.tooltip(...)`.
pub fn build_tooltip(
    text: impl Into<SharedString>,
    shortcut: Option<SharedString>,
    cx: &mut App,
) -> AnyView {
    let text = text.into();
    cx.new(move |_| PaperTooltip::new(text.clone(), shortcut.clone()))
        .into()
}

/// Ergonomic extension trait attaching 1.5-second delayed Giấy UI tooltips to any
/// stateful GPUI element (`Stateful<Div>`, `tool_button`, `action_button`, `filter_pill`,
/// `segmented_item`, tags, swatches, headers, badges, etc.).
///
/// Backed by GPUI 0.3's native `.tooltip_show_delay(TOOLTIP_DELAY)` + `.tooltip(...)`, which:
/// - Waits exactly 1.5 seconds of stationary hover before rendering
/// - Cancels immediately on mouse leave, scroll, click, or keyboard input
/// - Renders above all panes/overlays and automatically flips away from window edges
pub trait TooltipExt: StatefulInteractiveElement + Sized {
    /// Attach a 1.5-second hover-dwell tooltip with descriptive text.
    fn paper_tooltip(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip_show_delay(TOOLTIP_DELAY)
            .tooltip(move |_window, cx| build_tooltip(text.clone(), None, cx))
    }

    /// Attach a 1.5-second hover-dwell tooltip with descriptive text and a mono keyboard shortcut.
    fn paper_tooltip_with_shortcut(
        self,
        text: impl Into<SharedString>,
        shortcut: impl Into<SharedString>,
    ) -> Self {
        let text = text.into();
        let shortcut = shortcut.into();
        self.tooltip_show_delay(TOOLTIP_DELAY).tooltip(move |_window, cx| {
            build_tooltip(text.clone(), Some(shortcut.clone()), cx)
        })
    }
}

impl<E: StatefulInteractiveElement> TooltipExt for E {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_delay_is_exactly_1500ms() {
        assert_eq!(TOOLTIP_DELAY, Duration::from_millis(1500));
    }

    #[test]
    fn paper_tooltip_stores_label_and_optional_shortcut() {
        let plain = PaperTooltip::new("Toggle folders", None);
        assert_eq!(plain.text().as_ref(), "Toggle folders");
        assert!(plain.shortcut().is_none());

        let with_kbd = PaperTooltip::new("Open Command Palette", Some(mod_shortcut("K")));
        assert_eq!(with_kbd.text().as_ref(), "Open Command Palette");
        assert!(with_kbd.shortcut().is_some());
        #[cfg(target_os = "macos")]
        assert_eq!(with_kbd.shortcut().unwrap().as_ref(), "⌘K");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(with_kbd.shortcut().unwrap().as_ref(), "Ctrl+K");
    }
}
