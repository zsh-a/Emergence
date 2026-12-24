use super::{Action, Draft};
use crate::bridge::{Bridge, Which};
use crate::theme;
use bevy_egui::egui::{self, RichText};
use emergence_runtime::control::{Op, Speed};
use emergence_runtime::view::Phase;

const SPEEDS: [(&str, Speed); 6] = [
    ("1 轮/秒", Speed::Rate(1.0)),
    ("4 轮/秒", Speed::Rate(4.0)),
    ("30 轮/秒", Speed::Rate(30.0)),
    ("300 轮/秒", Speed::Rate(300.0)),
    ("3000 轮/秒", Speed::Rate(3000.0)),
    ("最快", Speed::Max),
];

pub fn show(ui: &mut egui::Ui, bridge: &Bridge, draft: &mut Draft, out: &mut Vec<Action>) {
    let slot = bridge.current();
    let view = &slot.view;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("E01 · 间接交换").size(16.0).strong());
        let phase = match view.phase {
            Phase::Training => "训练",
            Phase::Evaluation => "冻结评估",
        };
        ui.label(format!(
            "{}　种子 {}　{phase}　ε={:.3}",
            view.run.scenario, view.run.seed, view.epsilon
        ));
        ui.separator();
        if bridge.branch.is_some() {
            for (which, name) in [(Which::Main, "父世界"), (Which::Branch, "分支")] {
                if ui.selectable_label(bridge.active == which, name).clicked() {
                    out.push(Action::Switch(which));
                }
            }
            ui.separator();
        }
        if ui.button("打开历史…").clicked() {
            out.push(Action::ToggleLibrary);
        }
        dim_id(ui, &view.run.run_id);
    });
    ui.horizontal(|ui| {
        let can_advance = view.read_only.is_none() && view.storage_error.is_none();
        if view.running {
            if ui.button("暂停").clicked() {
                out.push(Action::Control(Op::Pause));
            }
        } else if ui.add_enabled(can_advance, egui::Button::new("继续")).clicked() {
            out.push(Action::Control(Op::Resume));
        }
        if ui.add_enabled(can_advance && !view.running, egui::Button::new("单步")).clicked() {
            out.push(Action::Control(Op::Step(1)));
        }
        let current = SPEEDS.iter().find(|(_, s)| *s == slot.speed).map_or("自定义", |(n, _)| n);
        egui::ComboBox::from_id_salt("speed").selected_text(current).width(96.0).show_ui(
            ui,
            |ui| {
                for (name, speed) in SPEEDS {
                    if ui.selectable_label(speed == slot.speed, name).clicked() {
                        out.push(Action::Control(Op::SetSpeed(speed)));
                    }
                }
            },
        );
        ui.separator();
        // “已计算”与“已保存”分别显示，避免误以为画面上的数据都已落盘
        ui.label(format!("已计算 {}", view.computed_round));
        let saved = format!("已保存 {}", view.durable_round);
        let behind = view.durable_round < view.computed_round;
        ui.colored_label(if behind { theme::DIM } else { theme::GOOD }, saved);
        ui.label(format!("计划 {} 轮", view.run.training_rounds));
        ui.separator();

        let first = view.run.start_round + 1;
        let any = view.computed_round >= first;
        ui.add_enabled_ui(any && !view.running, |ui| {
            let last = view.computed_round.max(first);
            draft.seek = draft.seek.clamp(first, last);
            ui.add(
                egui::DragValue::new(&mut draft.seek)
                    .range(first..=last)
                    .prefix("第 ")
                    .suffix(" 轮"),
            );
            if ui.button("跳转").clicked() {
                out.push(Action::Current(Op::Seek(Some(draft.seek))));
            }
        });
        if view.historical {
            let text = format!("正在查看历史第 {} 轮", view.displayed_round);
            ui.colored_label(theme::WARN, text);
            if ui.button("回到最新").clicked() {
                out.push(Action::Current(Op::Seek(None)));
            }
        }
    });
    if let Some(e) = &view.storage_error {
        ui.horizontal(|ui| {
            let text = format!(
                "日志写入失败：{e}。未保存的 {} 轮仍在内存中。",
                view.computed_round - view.durable_round
            );
            ui.colored_label(theme::BAD, text);
            if ui.button("重试写入").clicked() {
                out.push(Action::Current(Op::RetryStorage));
            }
        });
    }
    if let Some(reason) = &view.read_only {
        ui.colored_label(theme::BAD, format!("只读：{reason}"));
    }
    if let Some(e) = &slot.error {
        ui.colored_label(theme::BAD, format!("命令未执行：{e}"));
    }
    if slot.unsent() > 0 {
        ui.colored_label(theme::WARN, format!("{} 条命令尚未提交，正在重试", slot.unsent()));
    }
    if let Some(notice) = &view.notice {
        ui.colored_label(theme::WARN, notice);
    }
    ui.add_space(4.0);
}

fn dim_id(ui: &mut egui::Ui, id: &str) {
    ui.label(RichText::new(id).size(11.0).color(theme::DIM))
        .on_hover_text("运行编号，对应 runs 下的目录名");
}
