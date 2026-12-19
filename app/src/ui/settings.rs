use super::{CopyTejApp, ThemePreference};
use crate::commands;
use bytesize::ByteSize;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const GITHUB_REPO_URL: &str = "https://github.com/SV-stark/CopyTej";

impl CopyTejApp {
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_checking || self.update_downloading {
            return;
        }
        self.update_checking = true;
        self.update_status = "Checking GitHub Releases…".to_string();
        self.available_update = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let source = velopack::sources::GithubSource::new(GITHUB_REPO_URL, None, false);
                    let manager = velopack::UpdateManager::new(source, None, None)
                        .map_err(|e| e.to_string())?;
                    manager.check_for_updates().map_err(|e| e.to_string())
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| {
                    this.update_checking = false;
                    match result {
                        Ok(velopack::UpdateCheck::UpdateAvailable(info)) => {
                            let ver = info.TargetFullRelease.Version.clone();
                            this.update_status = format!("Update available: v{}", ver);
                            this.available_update = Some(*info);
                        }
                        Ok(velopack::UpdateCheck::NoUpdateAvailable) => {
                            this.update_status =
                                format!("Up to date (v{}).", env!("CARGO_PKG_VERSION"));
                        }
                        Ok(_) => {
                            this.update_status =
                                format!("Up to date (v{}).", env!("CARGO_PKG_VERSION"));
                        }
                        Err(err) => {
                            tracing::debug!("Velopack update check unavailable: {}", err);
                            this.update_status =
                                "Auto-update is available in Velopack Setup builds.".to_string();
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn download_and_apply_update(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.available_update.clone() else {
            return;
        };
        if self.update_downloading {
            return;
        }
        self.update_downloading = true;
        self.update_status = format!("Downloading v{}…", info.TargetFullRelease.Version);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let source = velopack::sources::GithubSource::new(GITHUB_REPO_URL, None, false);
                    let manager = velopack::UpdateManager::new(source, None, None)
                        .map_err(|e| e.to_string())?;
                    manager
                        .download_updates(&info, None)
                        .map_err(|e| e.to_string())?;
                    manager
                        .apply_updates_and_restart(&info)
                        .map_err(|e| e.to_string())
                })
                .await;

            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| {
                    this.update_downloading = false;
                    if let Err(err) = result {
                        this.update_status = format!("Update failed: {}", err);
                        this.status_banner = Some((format!("Update failed: {}", err), true));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn render_settings_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        let theme_btn = |pref: ThemePreference| {
            let mut btn = Button::new(pref.id())
                .outline()
                .selected(self.theme_preference == pref)
                .label(pref.label())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_theme_preference(pref, window, cx);
                }));
            if let Some(swatch) = pref.swatch_color() {
                btn = btn.child(div().size_2p5().rounded_full().bg(swatch));
            }
            btn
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
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .children(ThemePreference::ALL.iter().copied().map(theme_btn)),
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
                                this.save_setting_bg("intercept_ctrl_v", val, cx);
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
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.spawn(async move |this, cx| {
                                            let res = cx
                                                .background_executor()
                                                .spawn(async move {
                                                    commands::register_explorer_context_menu()
                                                })
                                                .await;
                                            if let Some(this) = this.upgrade() {
                                                this.update(cx, |this, cx| {
                                                    match res {
                                                        Ok(_) => {
                                                            this.status_banner = Some((
                                                                "Explorer context menu registered."
                                                                    .to_string(),
                                                                false,
                                                            ))
                                                        }
                                                        Err(e) => {
                                                            this.status_banner = Some((e, true))
                                                        }
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                    })),
                            )
                            .child(
                                Button::new("unreg-ctx-menu")
                                    .outline()
                                    .label("Unregister context menu")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.spawn(async move |this, cx| {
                                            let res = cx
                                                .background_executor()
                                                .spawn(async move {
                                                    commands::unregister_explorer_context_menu()
                                                })
                                                .await;
                                            if let Some(this) = this.upgrade() {
                                                this.update(cx, |this, cx| {
                                                    match res {
                                                        Ok(_) => {
                                                            this.status_banner = Some((
                                                                "Explorer context menu unregistered."
                                                                    .to_string(),
                                                                false,
                                                            ))
                                                        }
                                                        Err(e) => {
                                                            this.status_banner = Some((e, true))
                                                        }
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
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
                                        this.save_setting_bg("speed_limit_kbps", "0", cx);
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
                                        this.save_setting_bg("speed_limit_kbps", "10240", cx);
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
                                        this.save_setting_bg("speed_limit_kbps", "51200", cx);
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
                                        this.save_setting_bg("speed_limit_kbps", "102400", cx);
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
            // Updates Card (Velopack)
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
                            .child("Updates"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.update_status.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("check-updates-btn")
                                    .outline()
                                    .disabled(self.update_checking || self.update_downloading)
                                    .label(if self.update_checking {
                                        "Checking…"
                                    } else {
                                        "Check for updates"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.check_for_updates(cx);
                                    })),
                            )
                            .when(self.available_update.is_some(), |this| {
                                this.child(
                                    Button::new("apply-update-btn")
                                        .primary()
                                        .disabled(self.update_downloading)
                                        .label(if self.update_downloading {
                                            "Downloading…"
                                        } else {
                                            "Download & restart"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.download_and_apply_update(cx);
                                        })),
                                )
                            }),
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
