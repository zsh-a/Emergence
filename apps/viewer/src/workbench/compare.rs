//! 对照侧栏：学习曲线、分支创建与差值。

use super::plot::{Line, curves};
use super::{Action, Draft, Selection, dim, heading};
use crate::bridge::{Bridge, Slot};
use crate::theme;
use bevy_egui::egui;
use emergence_runtime::control::Op;
use emergence_runtime::metrics::Ratio;
use emergence_runtime::run::Change;
use emergence_runtime::view::{CURVE_WINDOW, CurvePoint};

fn line<'a>(
    slot: &Slot,
    name: &'a str,
    color: egui::Color32,
    get: fn(&CurvePoint) -> Ratio,
) -> Line<'a> {
    let points =
        slot.view.curve.iter().filter_map(|p| Some((p.end_round, get(p).value()?))).collect();
    Line { name, color, points }
}

pub fn show(
    ui: &mut egui::Ui,
    bridge: &Bridge,
    selection: &Selection,
    draft: &mut Draft,
    out: &mut Vec<Action>,
) {
    let branch = bridge.branch.as_ref();
    let mark = branch.map(|b| b.view.run.start_round);
    for (title, get) in [
        ("每人每轮消费率", (|p| p.consumption) as fn(&CurvePoint) -> Ratio),
        ("中转接受率", |p| p.relay_acceptance),
    ] {
        heading(ui, title);
        let mut lines = vec![line(&bridge.main, "当前世界", theme::ACCENT, get)];
        if let Some(b) = branch {
            lines[0].name = "父世界";
            lines.push(line(b, "分支", theme::WARN, get));
        }
        curves(ui, 130.0, &lines, mark);
    }
    dim(ui, format!("每点为 {CURVE_WINDOW} 轮窗口。训练期数值包含探索，不能当作冻结评估结果。"));

    if let Some(b) = branch {
        difference(ui, &bridge.main, b);
        let mut linked = bridge.linked;
        if ui.checkbox(&mut linked, "暂停、单步与速度同时作用于两个世界").changed()
        {
            out.push(Action::Link(linked));
        }
        if ui.button("关闭分支").on_hover_text("分支记录保留在磁盘上").clicked() {
            out.push(Action::CloseBranch);
        }
    }
    fork(ui, bridge.current(), selection, draft, out);
}

fn difference(ui: &mut egui::Ui, main: &Slot, branch: &Slot) {
    heading(ui, "分支后的差值");
    let info = &branch.view.run;
    let Some(origin) = &info.branch else { return };
    ui.label(format!("第 {} 轮起：{}", origin.round, origin.change));
    // 只比较两个世界都已走完、且完全位于分支点之后的窗口
    let end = main.view.curve.len().min(branch.view.curve.len());
    let begin = info.start_round.div_ceil(CURVE_WINDOW) as usize;
    if begin >= end {
        dim(ui, "无样本：两个世界在分支后都要走完至少一个窗口");
        return;
    }
    let sum = |s: &Slot| {
        let mut total = CurvePoint::default();
        s.view.curve[begin..end].iter().for_each(|p| total.merge(p));
        total
    };
    let (a, b) = (sum(main), sum(branch));
    egui::Grid::new("difference").num_columns(4).striped(true).show(ui, |ui| {
        for h in ["", "父世界", "分支", "分支 − 父"] {
            dim(ui, h);
        }
        ui.end_row();
        for (name, x, y) in [
            ("消费率", a.consumption, b.consumption),
            ("中转接受率", a.relay_acceptance, b.relay_acceptance),
        ] {
            let show = |v: Option<f64>| v.map_or("无样本".into(), |v| format!("{v:.4}"));
            ui.label(name);
            ui.label(show(x.value())).on_hover_text(x.text());
            ui.label(show(y.value())).on_hover_text(y.text());
            ui.label(match (x.value(), y.value()) {
                (Some(x), Some(y)) => format!("{:+.4}", y - x),
                _ => "无样本".into(),
            });
            ui.end_row();
        }
    });
    let rounds = (end - begin) as u64 * CURVE_WINDOW;
    dim(
        ui,
        format!(
            "样本：{rounds} 轮 × {} 人，1 对世界。单对世界只供定位原因，结论请用 CLI 批跑。",
            info.agents.len()
        ),
    );
}

fn fork(
    ui: &mut egui::Ui,
    slot: &Slot,
    selection: &Selection,
    draft: &mut Draft,
    out: &mut Vec<Action>,
) {
    let view = &slot.view;
    heading(ui, "从当前画面创建分支");
    let replace = Change::ReplaceWithRandom(selection.agent);
    // 替换对象始终跟随当前选中的居民
    if matches!(draft.change, Change::ReplaceWithRandom(_)) {
        draft.change = replace.clone();
    }
    egui::ComboBox::from_id_salt("change")
        .selected_text(draft.change.label())
        .width(ui.available_width() - 12.0)
        .show_ui(ui, |ui| {
            for change in [
                Change::NoTraces,
                Change::NoExploration,
                Change::Freeze,
                replace,
                Change::Alpha(0.3),
                Change::Gamma(0.0),
                Change::None,
            ] {
                let label = change.label();
                ui.selectable_value(&mut draft.change, change, label);
            }
        });
    match &mut draft.change {
        Change::Alpha(v) => {
            ui.add(egui::Slider::new(v, 0.01..=1.0).text("α"));
        }
        Change::Gamma(v) => {
            ui.add(egui::Slider::new(v, 0.0..=0.99).text("γ"));
        }
        _ => {}
    }
    dim(ui, draft.change.state_note());
    let mut before = draft.fork_round.is_some();
    let displayed = view.displayed_round;
    let earlier = displayed > view.run.start_round;
    ui.add_enabled_ui(earlier, |ui| {
        ui.checkbox(&mut before, "从本轮选择之前分支").on_hover_text(
            "勾选后从上一轮结算完的边界开始，本轮的选择会重新采样；否则保留本轮结果",
        );
    });
    let round = if before && earlier { displayed - 1 } else { displayed };
    draft.fork_round = before.then_some(round);
    let ready = !view.running && slot.forking.is_none();
    let button = egui::Button::new(format!("在第 {round} 轮边界创建分支"));
    if ui.add_enabled(ready, button).on_disabled_hover_text("请先暂停").clicked() {
        out.push(Action::Current(Op::Fork { round, change: draft.change.clone() }));
    }
    if slot.forking.is_some() {
        dim(ui, "正在从检查点重演…");
    }
}
