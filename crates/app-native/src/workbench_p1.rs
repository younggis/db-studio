//! Phase 1 Native Rust UI helpers (A1 Command Palette, A2 Workspace Recovery, A3 Task Center, A4 High-Freq Actions)

use eframe::egui;
use storage_core::workbench::{
    rank_commands, BackgroundTaskRecord, CommandDescriptor, TaskStatus,
};

#[derive(Default)]
pub struct NativeCommandPaletteState {
    pub open: bool,
    pub just_opened: bool,
    pub query: String,
    pub selected_idx: usize,
    pub mru: Vec<String>,
}

impl NativeCommandPaletteState {
    pub fn record_use(&mut self, id: &str) {
        self.mru.retain(|x| x != id);
        self.mru.insert(0, id.to_string());
        self.mru.truncate(50);
    }

    /// Renders the Command Palette modal and returns the triggered command ID if any.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        commands: &[CommandDescriptor],
    ) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut triggered = None;
        let mut close_now = false;

        egui::Window::new("全局命令面板 (Ctrl+K)")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 64.0))
            .fixed_size(egui::vec2(560.0, 380.0))
            .show(ctx, |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("输入命令、表名或拼音首字母（如 ljbf / gis / cx）…")
                        .desired_width(f32::INFINITY),
                );
                if resp.changed() {
                    self.selected_idx = 0;
                }
                if self.just_opened {
                    resp.request_focus();
                    self.just_opened = false;
                }

                let ranked = rank_commands(commands, &self.query, &self.mru);

                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close_now = true;
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) && !ranked.is_empty() {
                    self.selected_idx = (self.selected_idx + 1) % ranked.len();
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) && !ranked.is_empty() {
                    self.selected_idx = (self.selected_idx + ranked.len() - 1) % ranked.len();
                } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if let Some(item) = ranked.get(self.selected_idx) {
                        if item.command.disabled_reason.is_none() {
                            triggered = Some(item.command.id.clone());
                            close_now = true;
                        }
                    }
                }

                ui.separator();
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    if ranked.is_empty() {
                        ui.weak("未匹配到命令");
                    }
                    for (idx, item) in ranked.iter().take(40).enumerate() {
                        let is_selected = idx == self.selected_idx;
                        let mut label = item.command.title.clone();
                        if let Some(reason) = &item.command.disabled_reason {
                            label.push_str(&format!("  [不可用: {reason}]"));
                        }
                        if ui.selectable_label(is_selected, label).clicked() {
                            if item.command.disabled_reason.is_none() {
                                triggered = Some(item.command.id.clone());
                                close_now = true;
                            }
                        }
                    }
                });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.weak("↑↓ 选择 · Enter 执行 · Esc 关闭 · Ctrl+P 保留给对象搜索");
                });
            });

        if close_now {
            self.open = false;
        }
        if let Some(ref id) = triggered {
            self.record_use(id);
        }
        triggered
    }
}

#[derive(Default)]
pub struct NativeTaskCenterState {
    pub open: bool,
    pub tasks: Vec<BackgroundTaskRecord>,
    pub selected_task_id: Option<String>,
}

impl NativeTaskCenterState {
    pub fn running_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Running | TaskStatus::Queued))
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| matches!(t.status, TaskStatus::Failed | TaskStatus::Interrupted))
            .count()
    }

    /// Renders the Task Center window and returns an optional task ID requested to cancel.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut cancel_req = None;
        let mut open_flag = self.open;
        egui::Window::new("统一后台任务中心")
            .open(&mut open_flag)
            .default_size(egui::vec2(600.0, 400.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("运行中: {}", self.running_count()));
                    ui.label(format!("异常/中断: {}", self.failed_count()));
                    if ui.button("清理已结束").clicked() {
                        self.tasks.retain(|t| matches!(t.status, TaskStatus::Running | TaskStatus::Queued));
                    }
                });
                ui.separator();
                if self.tasks.is_empty() {
                    ui.weak("暂无后台任务");
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for task in &self.tasks {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&task.title);
                                ui.label(format!("[{:?}] {}%", task.status, task.progress_pct));
                                if matches!(task.status, TaskStatus::Running | TaskStatus::Queued)
                                    && ui.button("取消").clicked()
                                {
                                    cancel_req = Some(task.id.clone());
                                }
                            });
                            if let Some(detail) = &task.detail {
                                ui.weak(detail);
                            }
                            if task.status == TaskStatus::Interrupted && task.is_write_task {
                                ui.colored_label(
                                    egui::Color32::from_rgb(217, 119, 6),
                                    "写入任务重启中断，已禁止自动重试，请核查目标状态",
                                );
                            }
                        });
                    }
                });
            });
        self.open = open_flag;
        cancel_req
    }
}
