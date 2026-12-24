use core_proto::config::APP_VERSION;
use eframe::egui::{self, RichText};

use crate::ui::UiState;
use crate::ui::theme::{ACCENT_CYAN, STATUS_ERR, STATUS_OK, STATUS_WARN, TEXT_MUTED, card_frame};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let startup_enabled = state.status.diagnostics.startup_enabled;
    let desktop_shortcut_exists = state.status.diagnostics.desktop_shortcut_exists;

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("权限与 ETW 蓝牙后台任务配置 (UAC 按需提权)").size(15.5).strong());
        ui.label(
            RichText::new(
                "主托盘程序 dangbei-suite.exe 始终以普通用户权限 (asInvoker) 运行；仅注册 SYSTEM 计划任务或修改 HKLM BthPort 注册表时触发一次 UAC 授权。",
            )
            .color(TEXT_MUTED)
            .small(),
        );
        ui.separator();

        ui.horizontal_wrapped(|ui| {
            if ui.add(crate::ui::theme::primary_button("安装并启动 ETW 任务（含开启完整日志）")).clicked() {
                state.send_setup_action("register_etw_task");
            }
            if ui.button("仅开启 EtwLogSensitiveData=1").clicked() {
                state.send_setup_action("enable_etw");
            }
            if ui.button("关闭 EtwLogSensitiveData").clicked() {
                state.send_setup_action("disable_etw");
            }
            if ui.button("卸载 ETW 计划任务").clicked() {
                state.send_setup_action("unregister_etw_task");
            }
        });

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if startup_enabled {
                if ui.button("取消开机自启").clicked() {
                    state.send_setup_action("disable_startup");
                }
            } else if ui.button("开启开机自启（托盘最小化）").clicked() {
                state.send_setup_action("enable_startup");
            }

            if ui.button("创建桌面快捷方式").clicked() {
                state.send_setup_action("create_shortcut");
            }

            if desktop_shortcut_exists {
                ui.colored_label(STATUS_OK, "✓ 桌面快捷方式已存在");
            }
        });

        if !state.setup_msg.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(&state.setup_msg).color(ACCENT_CYAN));
        }
    });

    ui.add_space(8.0);

    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("GitHub Release 在线更新 (零 API 限流)").size(15.5).strong());
        ui.separator();

        ui.horizontal(|ui| {
            ui.label(format!("当前版本: v{APP_VERSION}"));
            ui.label("仓库:");
            ui.add(
                egui::TextEdit::singleline(&mut state.config.updater.github_repo)
                    .desired_width(240.0),
            );
            if ui.button("保存仓库").clicked() {
                let repo = state.config.updater.github_repo.clone();
                state.send_config_patch(serde_json::json!({
                    "updater": { "github_repo": repo }
                }));
            }
            if ui.button("检查更新").clicked() {
                state.send_check_updates();
            }
        });

        if let Some(upd) = state.update_result.clone() {
            ui.add_space(6.0);
            if upd.has_update {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        STATUS_WARN,
                        format!(
                            "发现新版本 v{}（当前 v{}）",
                            upd.latest_version, upd.current_version
                        ),
                    );
                    if ui.button("⬇ 下载并安装更新").clicked() {
                        state.send_apply_update(upd.download_url.clone());
                    }
                });
                ui.label(RichText::new(&upd.download_url).color(TEXT_MUTED).small());
            } else {
                ui.colored_label(
                    STATUS_OK,
                    format!("✓ 已是最新版本 v{}", upd.latest_version),
                );
            }
        }

        if !state.update_msg.is_empty() {
            let col = if state.update_msg.contains("失败") || state.update_msg.contains("错误") {
                STATUS_ERR
            } else {
                ACCENT_CYAN
            };
            ui.colored_label(col, &state.update_msg);
        }
    });

    ui.add_space(8.0);

    crate::ui::theme::m3_filled_card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("低内存双进程隔离架构").size(15.5).strong());
        ui.label(
            RichText::new(
                "• dangbei-etw.exe (SYSTEM): 仅监听蓝牙 ETW 并通过 SDDL 限制的命名管道转发数据包\n\
                 • dangbei-suite.exe (普通用户): 托盘常驻、解码推流、热键/按键映射、原生 DXGI/GDI 截图贴图\n\
                 • --ui (按需进程): 本设置面板关闭即退出，100% 释放 eframe/GPU/字体内存\n\
                 • --ocr-worker (按需进程): 仅在启用 PP-OCRv4 时拉起，闲置超时后自动退出释放 onnxruntime 内存",
            )
            .color(TEXT_MUTED)
            .small(),
        );
    });
}
