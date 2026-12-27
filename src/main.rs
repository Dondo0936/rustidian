#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

use rustidian::assets::RustidianAssets;
use rustidian::ui::app::{RustidianApp, register_app_keybindings};
use rustidian::ui::input::register_input_keybindings;
use rustidian::vault::default_vault_path;

fn main() {
    let initial_vault = default_vault_path();

    application()
        .with_assets(RustidianAssets)
        .run(move |cx: &mut App| {
            register_input_keybindings(cx);
            register_app_keybindings(cx);

            let bounds = Bounds::centered(None, size(px(1320.0), px(840.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Rustidian".into()),
                    ..Default::default()
                }),
                focus: true,
                ..Default::default()
            };

            let vault_path = initial_vault.clone();
            cx.open_window(options, move |window, cx| {
                cx.new(|cx| RustidianApp::new(vault_path, window, cx))
            })
            .detach_and_log_err(cx);

            cx.on_window_closed(|cx, _| {
                cx.quit();
            })
            .detach();

            cx.activate(true);
        });
}
