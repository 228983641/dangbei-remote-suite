use core_proto::config::APP_VERSION;
use eframe::egui::{self, RichText};

use crate::ui::UiState;
use crate::ui::theme::{
    ACCENT_CYAN, BG_ELEVATED, M3_ON_SURFACE, SECTION_GAP, STATUS_ERR, STATUS_ERR_BG, STATUS_OK,
    STATUS_OK_BG, STATUS_WARN, STATUS_WARN_BG, TEXT_MUTED, alert_banner, card_frame,
    danger_soft_button, m3_filled_card, outlined_button, page_header_banner, pill_badge,
    primary_button, tonal_button,
};

pub fn show(ui: &mut egui::Ui, state: &mut UiState) {
    let startup_enabled = state.status.diagnostics.startup_enabled;
    let desktop_shortcut_exists = state.status.diagnostics.desktop_shortcut_exists;
    let etw_ok = state.status.diagnostics.etw_helper_installed
        && state.status.diagnostics.etw_full_enabled;

    // 1. Unified M3 Page Header Banner
    let mut check_upd = false;
    page_header_banner(
        ui,
        "系统配置与更新",
        "管理 SYSTEM 级蓝牙 ETW 后台任务、开机自启与 GitHub Release 在线升级。",
        Some((
            if etw_ok { "ETW 就绪" } else { "待配置" },
            if etw_ok { STATUS_OK } else { STATUS_WARN },
            if etw_ok { STATUS_OK_BG } else { STATUS_WARN_BG },
        )),
        |ui| {
            if ui.add(primary_button("检查更新")).clicked() {
                check_upd = true;
            }
        },
    );
    if check_upd {
        state.send_check_updates();
    }

    ui.add_space(SECTION_GAP);

    // 2. Permissions & ETW Setup Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("权限与 ETW 蓝牙后台任务")
                    .size(15.5)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            pill_badge(ui, "UAC 按需提权", TEXT_MUTED, BG_ELEVATED);
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "主托盘程序 dangbei-suite.exe 始终以普通用户权限 (asInvoker) 运行；仅注册 SYSTEM 计划任务或修改 HKLM BthPort 注册表时触发一次 UAC 授权。",
            )
            .color(TEXT_MUTED)
            .size(12.2),
        );
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if ui
                .add(primary_button("安装并启动 ETW 任务（含开启完整日志）"))
                .clicked()
            {
                state.send_setup_action("register_etw_task");
            }
            if ui.add(tonal_button("开启 EtwLogSensitiveData=1")).clicked() {
                state.send_setup_action("enable_etw");
            }
            if ui.add(outlined_button("关闭 EtwLogSensitiveData")).clicked() {
                state.send_setup_action("disable_etw");
            }
            if ui.add(danger_soft_button("卸载 ETW 任务")).clicked() {
                state.send_setup_action("unregister_etw_task");
            }
        });

        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if startup_enabled {
                if ui.add(outlined_button("取消开机自启")).clicked() {
                    state.send_setup_action("disable_startup");
                }
                pill_badge(ui, "已开启开机自启", STATUS_OK, STATUS_OK_BG);
            } else if ui
                .add(tonal_button("开启开机自启（托盘最小化）"))
                .clicked()
            {
                state.send_setup_action("enable_startup");
            }

            if ui.add(outlined_button("创建桌面快捷方式")).clicked() {
                state.send_setup_action("create_shortcut");
            }

            if desktop_shortcut_exists {
                pill_badge(ui, "✓ 桌面快捷方式已存在", STATUS_OK, STATUS_OK_BG);
            }
        });

        if !state.setup_msg.is_empty() {
            ui.add_space(8.0);
            let is_err = state.setup_msg.contains("失败") || state.setup_msg.contains("错误");
            if is_err {
                alert_banner(ui, true, &state.setup_msg);
            } else {
                pill_badge(ui, &state.setup_msg, ACCENT_CYAN, BG_ELEVATED);
            }
        }
    });

    ui.add_space(SECTION_GAP);

    // 3. GitHub Release Updater Card
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("GitHub Release 在线更新")
                    .size(15.5)
                    .strong()
                    .color(M3_ON_SURFACE),
            );
            pill_badge(ui, &format!("当前 v{APP_VERSION}"), TEXT_MUTED, BG_ELEVATED);
            pill_badge(ui, "零 API 限流", STATUS_OK, STATUS_OK_BG);
        });
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("仓库地址：").size(12.8).color(TEXT_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut state.config.updater.github_repo)
                    .desired_width(260.0),
            );
            if ui.add(outlined_button("保存仓库")).clicked() {
                let repo = state.config.updater.github_repo.clone();
                state.send_config_patch(serde_json::json!({
                    "updater": { "github_repo": repo }
                }));
            }
        });

        if let Some(upd) = state.update_result.clone() {
            ui.add_space(10.0);
            if upd.has_update {
                ui.horizontal_wrapped(|ui| {
                    pill_badge(
                        ui,
                        &format!(
                            "发现新版本 v{}（当前 v{}）",
                            upd.latest_version, upd.current_version
                        ),
                        STATUS_WARN,
                        STATUS_WARN_BG,
                    );
                    if ui.add(primary_button("下载并安装更新")).clicked() {
                        state.send_apply_update(upd.download_url.clone());
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(&upd.download_url).color(TEXT_MUTED).size(11.5));
            } else {
                pill_badge(
                    ui,
                    &format!("✓ 已是最新版本 v{}", upd.latest_version),
                    STATUS_OK,
                    STATUS_OK_BG,
                );
            }
        }

        if !state.update_msg.is_empty() {
            ui.add_space(8.0);
            let is_err =
                state.update_msg.contains("失败") || state.update_msg.contains("错误");
            if is_err {
                pill_badge(ui, &state.update_msg, STATUS_ERR, STATUS_ERR_BG);
            } else {
                pill_badge(ui, &state.update_msg, ACCENT_CYAN, BG_ELEVATED);
            }
        }
    });

    ui.add_space(SECTION_GAP);

    // 4. Architecture Overview Card
    m3_filled_card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("低内存双进程隔离架构")
                .size(15.0)
                .strong()
                .color(M3_ON_SURFACE),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "• dangbei-etw.exe (SYSTEM)：仅监听蓝牙 ETW 并通过 SDDL 限制的命名管道转发数据包\n\
                 • dangbei-suite.exe (普通用户)：托盘常驻、解码推流、热键 / 按键映射、原生 DXGI / GDI 截图贴图\n\
                 • --ui (按需进程)：设置面板关闭即退出，100% 释放 eframe / GPU / 字体内存\n\
                 • --ocr-worker (按需进程)：仅在启用 PP-OCRv4 时拉起，闲置超时后自动退出释放 onnxruntime 内存",
            )
            .color(TEXT_MUTED)
            .size(12.2),
        );
    });
}
