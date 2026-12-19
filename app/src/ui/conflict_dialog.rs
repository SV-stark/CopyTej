use super::CopyTejApp;
use crate::engine::conflict::{ConflictInfo, ConflictResolution};
use bytesize::ByteSize;
use chrono::{DateTime, Local};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme, WindowExt};
use gpui_kit::*;
use std::cmp::Ordering;

fn format_modified(secs: u64) -> String {
    DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".to_string())
}

fn comparison_badges(
    this_size: u64,
    other_size: u64,
    this_mod: u64,
    other_mod: u64,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let mut badges = Vec::new();

    let (size_label, size_color) = match this_size.cmp(&other_size) {
        Ordering::Greater => ("Larger", theme.primary),
        Ordering::Less => ("Smaller", theme.muted_foreground),
        Ordering::Equal => ("Same size", theme.muted_foreground),
    };
    badges.push(
        Badge::new()
            .color(size_color)
            .child(size_label)
            .into_any_element(),
    );

    let (time_label, time_color) = match this_mod.cmp(&other_mod) {
        Ordering::Greater => ("Newer", theme.success),
        Ordering::Less => ("Older", theme.warning),
        Ordering::Equal => ("Same date", theme.muted_foreground),
    };
    badges.push(
        Badge::new()
            .color(time_color)
            .child(time_label)
            .into_any_element(),
    );

    badges
}

fn render_side_card(
    heading: &'static str,
    size: u64,
    other_size: u64,
    modified: u64,
    other_modified: u64,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let badges = comparison_badges(size, other_size, modified, other_modified, cx);

    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(heading),
                )
                .child(div().flex().items_center().gap_1().children(badges)),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.foreground)
                .child(ByteSize(size).to_string()),
        )
        .child(
            div()
                .text_xs()
                .font_family("Consolas, monospace")
                .text_color(theme.muted_foreground)
                .child(format_modified(modified)),
        )
}

impl CopyTejApp {
    /// Inline reminder banner shown in Active transfers if the modal conflict dialog was dismissed.
    pub(super) fn render_conflict_banner(
        &self,
        conflict: &ConflictInfo,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning)
            .bg(theme.secondary)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child("File conflict waiting for a decision"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family("Consolas, monospace")
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(conflict.file_path.clone()),
                    ),
            )
            .child(
                Button::new("reopen-conflict-btn")
                    .primary()
                    .label("Resolve…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_conflict_dialog(window, cx);
                    })),
            )
    }

    pub(super) fn open_conflict_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflict) = self.active_conflict.clone() else {
            return;
        };
        if self.conflict_dialog_open {
            return;
        }
        self.conflict_dialog_open = true;
        self.conflict_dialog_pending = false;

        let app_weak = cx.entity().downgrade();

        let dialog_id = window.open_dialog(cx, move |dialog: Dialog, _window, cx| {
            let theme = cx.theme();
            let resolve = |res: ConflictResolution| {
                let app_weak = app_weak.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(app) = app_weak.upgrade() {
                        app.update(cx, |this, cx| {
                            this.conflict_dialog_open = false;
                            this.resolve_active_conflict(res);
                            cx.notify();
                        });
                    }
                    window.close_dialog(cx);
                }
            };

            let app_on_close = app_weak.clone();

            dialog
                .title("File conflict")
                .width(px(620.0))
                .on_close(move |_, _, cx| {
                    if let Some(app) = app_on_close.upgrade() {
                        app.update(cx, |this, cx| {
                            this.conflict_dialog_open = false;
                            cx.notify();
                        });
                    }
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .font_family("Consolas, monospace")
                                .text_color(theme.foreground)
                                .p_2()
                                .rounded_md()
                                .bg(theme.background)
                                .border_1()
                                .border_color(theme.border)
                                .child(conflict.file_path.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(render_side_card(
                                    "Source",
                                    conflict.src_size,
                                    conflict.dest_size,
                                    conflict.src_modified,
                                    conflict.dest_modified,
                                    cx,
                                ))
                                .child(render_side_card(
                                    "Destination",
                                    conflict.dest_size,
                                    conflict.src_size,
                                    conflict.dest_modified,
                                    conflict.src_modified,
                                    cx,
                                )),
                        ),
                )
                .footer(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("res-overwrite")
                                .primary()
                                .label("Overwrite")
                                .on_click(resolve(ConflictResolution::Overwrite)),
                        )
                        .child(
                            Button::new("res-overwrite-older")
                                .outline()
                                .label("Overwrite older")
                                .on_click(resolve(ConflictResolution::OverwriteOlder)),
                        )
                        .child(
                            Button::new("res-skip-same")
                                .outline()
                                .label("Skip same")
                                .on_click(resolve(ConflictResolution::SkipSameSizeDate)),
                        )
                        .child(
                            Button::new("res-skip")
                                .outline()
                                .label("Skip")
                                .on_click(resolve(ConflictResolution::Skip)),
                        )
                        .child(
                            Button::new("res-rename")
                                .outline()
                                .label("Auto rename")
                                .on_click(resolve(ConflictResolution::Rename)),
                        )
                        .child(
                            Button::new("res-overwrite-all")
                                .outline()
                                .label("Overwrite all")
                                .on_click(resolve(ConflictResolution::OverwriteAll)),
                        )
                        .child(
                            Button::new("res-skip-all")
                                .outline()
                                .label("Skip all")
                                .on_click(resolve(ConflictResolution::SkipAll)),
                        ),
                )
        });

        let _ = dialog_id;
    }
}
