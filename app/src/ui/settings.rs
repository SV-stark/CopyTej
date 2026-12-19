use super::{CopyTejApp, ThemePreference};
use crate::commands;
use bytesize::ByteSize;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Selectable};
use gpui_kit::*;

impl CopyTejApp {
    pub(super) fn render_settings_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        let theme_btn = |id: &'static str, pref: ThemePreference, label: &'static str| {
            Button::new(id)
                .outline()
                .selected(self.theme_preference == pref)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_theme_preference(pref, window, cx);
                }))
        };

        div()
            .flex()
            .flex_col()
            .gap_6()
            .p_6()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .child("Settings"),
            )
            // Appearance / Theme Switcher
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("Appearance"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Choose a color theme or follow the Windows system setting."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme_btn("theme-system", ThemePreference::System, "System"))
                            .child(theme_btn("theme-light", ThemePreference::Light, "Light"))
                            .child(theme_btn("theme-dark", ThemePreference::Dark, "Dark")),
                    ),
            )
            // Windows Explorer Interceptor Card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.foreground)
                                    .child("Windows Explorer interceptor (Ctrl+Shift+V)"),
                            )
                            .child({
                                #[cfg(windows)]
                                let active = crate::interceptor::is_interceptor_running();
                                #[cfg(not(windows))]
                                let active = false;
                                Badge::new()
                                    .color(if active {
                                        theme.success
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(if active { "Active" } else { "Inactive" })
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Copy files with Ctrl+C in Explorer or Desktop, then press Ctrl+Shift+V. CopyTej resolves the active Explorer tab and starts transferring immediately."),
                    )
                    .child(
                        Switch::new("toggle-ctrl-v")
                            .checked(self.intercept_ctrl_v)
                            .label("Intercept Ctrl+V in Explorer (experimental, opt-in)")
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.intercept_ctrl_v = *checked;
                                let val = if *checked { "true" } else { "false" };
                                let _ = commands::set_setting(
                                    &this.engine,
                                    &this.db,
                                    "intercept_ctrl_v",
                                    val,
                                );
                                #[cfg(windows)]
                                crate::interceptor::set_ctrl_v_intercept_enabled(*checked);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .pt_2()
                            .child(
                                Button::new("reg-ctx-menu")
                                    .outline()
                                    .label("Register context menu")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        match commands::register_explorer_context_menu() {
                                            Ok(_) => {
                                                this.status_banner = Some((
                                                    "Explorer context menu registered.".to_string(),
                                                    false,
                                                ))
                                            }
                                            Err(e) => this.status_banner = Some((e, true)),
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("unreg-ctx-menu")
                                    .outline()
                                    .label("Unregister context menu")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        match commands::unregister_explorer_context_menu() {
                                            Ok(_) => {
                                                this.status_banner = Some((
                                                    "Explorer context menu unregistered."
                                                        .to_string(),
                                                    false,
                                                ))
                                            }
                                            Err(e) => this.status_banner = Some((e, true)),
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Speed Limit Card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child(format!(
                                "Speed limit: {}",
                                if self.speed_limit_kbps == 0 {
                                    "Unlimited".to_string()
                                } else {
                                    format!("{}/s", ByteSize(self.speed_limit_kbps * 1024))
                                }
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("speed-unlimited")
                                    .outline()
                                    .selected(self.speed_limit_kbps == 0)
                                    .label("Unlimited")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 0;
                                        let _ = commands::set_setting(
                                            &this.engine,
                                            &this.db,
                                            "speed_limit_kbps",
                                            "0",
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-10m")
                                    .outline()
                                    .selected(self.speed_limit_kbps == 10_240)
                                    .label("10 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 10_240;
                                        let _ = commands::set_setting(
                                            &this.engine,
                                            &this.db,
                                            "speed_limit_kbps",
                                            "10240",
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-50m")
                                    .outline()
                                    .selected(self.speed_limit_kbps == 51_200)
                                    .label("50 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 51_200;
                                        let _ = commands::set_setting(
                                            &this.engine,
                                            &this.db,
                                            "speed_limit_kbps",
                                            "51200",
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-100m")
                                    .outline()
                                    .selected(self.speed_limit_kbps == 102_400)
                                    .label("100 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 102_400;
                                        let _ = commands::set_setting(
                                            &this.engine,
                                            &this.db,
                                            "speed_limit_kbps",
                                            "102400",
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Keyboard Shortcuts Card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("Keyboard shortcuts"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Ctrl+1..4: switch tabs   • Ctrl+N: new transfer"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Up / Down / Home / End: move selection"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Space: pause or resume selected job   • Delete: cancel or delete selected item   • Esc: dismiss banner"),
                    ),
            )
            // Engine Architecture Details
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("Engine specifications"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• UI: GPUI Kit 1.0.0 with DirectX 12 hardware acceleration (gpui-fast 0.1.23)"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• I/O: Async double-buffered chunked pipeline with adaptive 64KB–4MB buffer pooling"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Verification: Streaming xxHash3, BLAKE3, CRC32, MD5, and SHA-256"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Reliability: Atomic staging (.copytej.part) + MoveFileExW flush"),
                    ),
            )
    }
}
