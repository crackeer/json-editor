mod app;
mod json_ops;

use gpui_kit::prelude::*;
use gpui_kit::*;

use app::JsonEditorApp;

// 快捷键修饰键：macOS 用 cmd，Windows / Linux 用 ctrl。
#[cfg(target_os = "macos")]
macro_rules! shortcut {
    ($keys:literal) => {
        concat!("cmd", $keys)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! shortcut {
    ($keys:literal) => {
        concat!("ctrl", $keys)
    };
}

gpui_kit::actions!(
    json_editor,
    [
        NewTab,
        OpenFile,
        SaveFile,
        SaveFileAs,
        CloseTab,
        FormatJson,
        CompressJson,
        ToggleCompare,
        OpenHttp,
        QuitApp
    ]
);

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            // 编辑器默认的当前行背景几乎与底色一致，这里换成更明显的强调色。
            {
                use gpui_kit::component::{ActiveTheme as _, Theme};
                let active_line = cx.theme().accent.opacity(0.25);
                let mut highlight_theme = (*Theme::global(cx).highlight_theme).clone();
                highlight_theme.style.editor_active_line = Some(active_line);
                Theme::global_mut(cx).highlight_theme = std::sync::Arc::new(highlight_theme);
            }

            cx.bind_keys([
                KeyBinding::new(shortcut!("-n"), NewTab, None),
                KeyBinding::new(shortcut!("-o"), OpenFile, None),
                KeyBinding::new(shortcut!("-s"), SaveFile, None),
                KeyBinding::new(shortcut!("-shift-s"), SaveFileAs, None),
                KeyBinding::new(shortcut!("-w"), CloseTab, None),
                KeyBinding::new(shortcut!("-shift-f"), FormatJson, None),
                KeyBinding::new(shortcut!("-shift-m"), CompressJson, None),
                KeyBinding::new(shortcut!("-shift-d"), ToggleCompare, None),
                KeyBinding::new(shortcut!("-shift-h"), OpenHttp, None),
                KeyBinding::new(shortcut!("-q"), QuitApp, None),
            ]);

            cx.on_action(|_: &QuitApp, cx: &mut App| cx.quit());

            let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("JSON 编辑器".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| JsonEditorApp::new(window, cx))
            })
            .detach_and_log_err(cx);

            cx.activate(true);
        });
}