use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, SharedString};

/// Crisp monochrome stroke icons matching Giấy UI's iconography:
/// `viewBox="0 0 24 24"`, `stroke="black"`, `stroke-width="1.7"`, round caps & joins.
/// GPUI rasterizes monochrome SVGs as alpha masks tinted via `.text_color(...)`.
pub const ICON_FOLDER: &str = "icons/folder.svg";
pub const ICON_FOLDER_OPEN: &str = "icons/folder-open.svg";
pub const ICON_FILE: &str = "icons/file.svg";
pub const ICON_FILE_TEXT: &str = "icons/file-text.svg";
pub const ICON_GRAPH: &str = "icons/graph.svg";
pub const ICON_TABLE: &str = "icons/table.svg";
pub const ICON_SPLIT: &str = "icons/split.svg";
pub const ICON_SEARCH: &str = "icons/search.svg";
pub const ICON_TAG: &str = "icons/tag.svg";
pub const ICON_LINK: &str = "icons/link.svg";
pub const ICON_BROKEN_LINK: &str = "icons/broken-link.svg";
pub const ICON_PLUS: &str = "icons/plus.svg";
pub const ICON_REFRESH: &str = "icons/refresh.svg";
pub const ICON_SIDEBAR: &str = "icons/sidebar.svg";
pub const ICON_INSPECTOR: &str = "icons/inspector.svg";
pub const ICON_EXTERNAL: &str = "icons/external.svg";
pub const ICON_TRASH: &str = "icons/trash.svg";
pub const ICON_CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
pub const ICON_CHEVRON_DOWN: &str = "icons/chevron-down.svg";
pub const ICON_CLOSE: &str = "icons/close.svg";
pub const ICON_FIT: &str = "icons/fit.svg";
pub const ICON_CHECK: &str = "icons/check.svg";
pub const ICON_ALERT: &str = "icons/alert.svg";
pub const ICON_FOLDER_PLUS: &str = "icons/folder-plus.svg";
pub const ICON_EYE: &str = "icons/eye.svg";
pub const ICON_CLOUD: &str = "icons/cloud.svg";
pub const ICON_USER: &str = "icons/user.svg";

const ICONS: &[(&str, &str)] = &[
    (
        ICON_FOLDER,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.3a1.5 1.5 0 0 1 1.15.54l1.1 1.32a1.5 1.5 0 0 0 1.15.54h7.3A1.5 1.5 0 0 1 21 8.9v8.6a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/></svg>"#,
    ),
    (
        ICON_FOLDER_OPEN,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7a1.5 1.5 0 0 1 1.5-1.5h4a1.5 1.5 0 0 1 1.15.54l1.1 1.32a1.5 1.5 0 0 0 1.15.54h6.1A1.5 1.5 0 0 1 20 9.4V11"/><path d="M3.5 17.5V11h16.1a1 1 0 0 1 .96 1.28l-1.46 5.2A1.5 1.5 0 0 1 17.66 19H5A1.5 1.5 0 0 1 3.5 17.5z"/></svg>"#,
    ),
    (
        ICON_FILE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3.5h7.5L18.5 8.5V20.5H6z"/><path d="M13.5 3.5V8.5H18.5"/></svg>"#,
    ),
    (
        ICON_FILE_TEXT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3.5h7.5L18.5 8.5V20.5H6z"/><path d="M13.5 3.5V8.5H18.5"/><path d="M9 12.5h6"/><path d="M9 16h4.5"/></svg>"#,
    ),
    (
        ICON_GRAPH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6.5" cy="6.5" r="2.5"/><circle cx="17.5" cy="7.5" r="2.5"/><circle cx="12" cy="17.5" r="2.5"/><path d="M8.9 7.2l6.1 0.2"/><path d="M7.8 8.7l3 6.5"/><path d="M16.2 9.7l-3 5.5"/></svg>"#,
    ),
    (
        ICON_TABLE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="15" rx="1"/><path d="M3.5 9.5h17"/><path d="M3.5 14.5h17"/><path d="M9.5 9.5v10"/></svg>"#,
    ),
    (
        ICON_SPLIT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="15" rx="1"/><path d="M12 4.5v15"/></svg>"#,
    ),
    (
        ICON_SEARCH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.2 4.2"/></svg>"#,
    ),
    (
        ICON_TAG,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 4.5L7 19.5"/><path d="M17 4.5L14.5 19.5"/><path d="M4.5 9.5h15"/><path d="M4 14.5h15"/></svg>"#,
    ),
    (
        ICON_LINK,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13.5a4 4 0 0 0 5.66 0l2.83-2.83a4 4 0 1 0-5.66-5.66L11.2 6.6"/><path d="M14 10.5a4 4 0 0 0-5.66 0L5.5 13.33a4 4 0 1 0 5.66 5.66l1.6-1.6"/></svg>"#,
    ),
    (
        ICON_BROKEN_LINK,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M15.5 13.5l2.8-2.8a4 4 0 1 0-5.66-5.66L11.1 6.6"/><path d="M8.5 10.5l-2.8 2.8a4 4 0 1 0 5.66 5.66l1.54-1.54"/><path d="M4.5 4.5l15 15"/></svg>"#,
    ),
    (
        ICON_PLUS,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14"/><path d="M5 12h14"/></svg>"#,
    ),
    (
        ICON_REFRESH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M18 16.5A7.5 7.5 0 1 1 18 7.5"/><path d="M18 4v3.5h-3.5"/></svg>"#,
    ),
    (
        ICON_SIDEBAR,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="15" rx="1.5"/><path d="M9 4.5v15"/></svg>"#,
    ),
    (
        ICON_INSPECTOR,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4.5" width="17" height="15" rx="1.5"/><path d="M15 4.5v15"/></svg>"#,
    ),
    (
        ICON_EXTERNAL,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 4.5h5.5V10"/><path d="M19.5 4.5L11 13"/><path d="M18 14v4.5a1 1 0 0 1-1 1H5.5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1H10"/></svg>"#,
    ),
    (
        ICON_TRASH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 7h15"/><path d="M9.5 7V4.8a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1V7"/><path d="M6.5 7l1 12.2a1.5 1.5 0 0 0 1.5 1.3h6a1.5 1.5 0 0 0 1.5-1.3L17.5 7"/></svg>"#,
    ),
    (
        ICON_CHEVRON_RIGHT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 6l6 6-6 6"/></svg>"#,
    ),
    (
        ICON_CHEVRON_DOWN,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6"/></svg>"#,
    ),
    (
        ICON_CLOSE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12"/><path d="M18 6L6 18"/></svg>"#,
    ),
    (
        ICON_FIT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 9V5.5A1 1 0 0 1 5.5 4.5H9"/><path d="M15 4.5h3.5a1 1 0 0 1 1 1V9"/><path d="M19.5 15v3.5a1 1 0 0 1-1 1H15"/><path d="M9 19.5H5.5a1 1 0 0 1-1-1V15"/><circle cx="12" cy="12" r="2"/></svg>"#,
    ),
    (
        ICON_CHECK,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>"#,
    ),
    (
        ICON_ALERT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><path d="M12 8v4.5"/><path d="M12 16h.01"/></svg>"#,
    ),
    (
        ICON_FOLDER_PLUS,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.3a1.5 1.5 0 0 1 1.15.54l1.1 1.32a1.5 1.5 0 0 0 1.15.54h7.3A1.5 1.5 0 0 1 21 8.9v8.6a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/><path d="M12 10.5v5"/><path d="M9.5 13h5"/></svg>"#,
    ),
    (
        ICON_EYE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 12s3.2-6 8.5-6 8.5 6 8.5 6-3.2 6-8.5 6-8.5-6-8.5-6z"/><circle cx="12" cy="12" r="2.75"/></svg>"#,
    ),
    (
        ICON_CLOUD,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.7 17.5H16.5a3.2 3.2 0 1 0 0-6.4 5 5 0 1 0-9.8 1.4 2.5 2.5 0 0 0 0 5z"/></svg>"#,
    ),
    (
        ICON_USER,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8.5" r="3.5"/><path d="M5 19.5v-1a4.5 4.5 0 0 1 4.5-4.5h5a4.5 4.5 0 0 1 4.5 4.5v1"/></svg>"#,
    ),
];

pub struct RustidianAssets;

impl AssetSource for RustidianAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(key, _)| *key == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(key, _)| key.starts_with(path))
            .map(|(key, _)| SharedString::from(*key))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_icons_load_and_use_standard_24px_viewbox() {
        let assets = RustidianAssets;
        assert!(assets.load(ICON_REFRESH).unwrap().is_some());
        assert!(assets.load(ICON_EYE).unwrap().is_some());
        assert!(assets.load(ICON_CLOUD).unwrap().is_some());
        assert!(assets.load(ICON_USER).unwrap().is_some());

        for (key, svg) in ICONS {
            assert!(svg.starts_with("<svg "), "{key} must start with <svg");
            assert!(
                svg.contains(r#"viewBox="0 0 24 24""#),
                "{key} must use 0 0 24 24 viewBox"
            );
            assert!(svg.ends_with("</svg>"), "{key} must end with </svg>");
            assert!(
                assets.load(key).unwrap().is_some(),
                "{key} must be discoverable via AssetSource::load"
            );
        }
    }
}
