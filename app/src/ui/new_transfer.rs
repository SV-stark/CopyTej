use super::CopyTejApp;
use crate::commands;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable};
use gpui_kit::*;

impl CopyTejApp {
    pub(super) fn render_new_transfer_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .gap_5()
            .p_6()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .child("New transfer"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(format!("Source items ({})", self.new_src_paths.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("add-files-btn")
                                            .outline()
                                            .label("Add files…")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let files = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            commands::select_files()
                                                        })
                                                        .await;
                                                    if let Some(files) = files
                                                        && let Some(this) = this.upgrade()
                                                    {
                                                        this.update(cx, |this, cx| {
                                                            this.new_src_paths.extend(files);
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("add-folder-btn")
                                            .outline()
                                            .label("Add folder…")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let dir = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            commands::select_directory()
                                                        })
                                                        .await;
                                                    if let Some(dir) = dir
                                                        && let Some(this) = this.upgrade()
                                                    {
                                                        this.update(cx, |this, cx| {
                                                            this.new_src_paths.push(dir);
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("clear-src-btn")
                                            .outline()
                                            .disabled(self.new_src_paths.is_empty())
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.new_src_paths.clear();
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .h(px(144.0))
                            .overflow_y_scrollbar()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .children(if self.new_src_paths.is_empty() {
                                vec![
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("No sources selected. Use the buttons above to add files or folders.")
                                        .into_any_element(),
                                ]
                            } else {
                                self.new_src_paths
                                    .iter()
                                    .map(|p| {
                                        div()
                                            .text_xs()
                                            .font_family("Consolas, monospace")
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(p.clone())
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child("Destination directory"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.secondary)
                                    .text_xs()
                                    .font_family("Consolas, monospace")
                                    .truncate()
                                    .child(if self.new_dest_dir.is_empty() {
                                        "(Choose a destination folder)".to_string()
                                    } else {
                                        self.new_dest_dir.clone()
                                    }),
                            )
                            .child(
                                Button::new("browse-dest-btn")
                                    .outline()
                                    .label("Browse…")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.spawn(async move |this, cx| {
                                            let dir = cx
                                                .background_executor()
                                                .spawn(async move { commands::select_directory() })
                                                .await;
                                            if let Some(dir) = dir
                                                && let Some(this) = this.upgrade()
                                            {
                                                this.update(cx, |this, cx| {
                                                    this.new_dest_dir = dir;
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("mode-copy")
                                    .outline()
                                    .selected(!self.new_is_move)
                                    .label("Copy")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_is_move = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mode-move")
                                    .outline()
                                    .selected(self.new_is_move)
                                    .label("Move")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_is_move = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Switch::new("toggle-atomic")
                            .checked(self.enable_atomic)
                            .label("Atomic staging (.copytej.part)")
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.enable_atomic = *checked;
                                let val = if *checked { "true" } else { "false" };
                                let _ = commands::set_setting(
                                    &this.engine,
                                    &this.db,
                                    "enable_atomic",
                                    val,
                                );
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .pt_2()
                    .child(
                        Button::new("start-transfer-btn")
                            .primary()
                            .label("Start transfer")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_new_transfer(cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}
