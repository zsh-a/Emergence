//! 决策检查器：当时知道什么、为什么这样选、哪段经历改变了选择。

use super::{Action, Selection, dim, heading};
use crate::bridge::Slot;
use crate::theme;
use bevy_egui::egui::{self, RichText};
use emergence_runtime::chain::Chain;
use emergence_runtime::core::{Action as Act, EventKind};
use emergence_runtime::history::{Inspection, Source};

fn act(a: Act) -> &'static str {
    match a {
        Act::Keep => "保留",
        Act::Accept => "同意",
    }
}

fn kind(ui: &mut egui::Ui, k: u8) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
    theme::paint_kind(ui.painter(), rect.center(), 7.0, k);
    ui.label(format!("G{k}"));
}

pub fn show(ui: &mut egui::Ui, slot: &Slot, selection: &Selection, out: &mut Vec<Action>) {
    let view = &slot.view;
    let agent = selection.agent;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("居民 {agent}")).size(18.0).strong());
        if let Some(spec) = view.run.agents.iter().find(|a| a.id == agent) {
            ui.label("补货");
            kind(ui, spec.supply.0);
            ui.label("目标");
            kind(ui, spec.target.0);
        }
    });
    egui::ComboBox::from_id_salt("agent")
        .selected_text(format!("切换居民（当前 {agent}）"))
        .show_ui(ui, |ui| {
            for spec in &view.run.agents {
                let label = format!("{} · 组{}", spec.id, spec.group);
                if ui.selectable_label(spec.id == agent, label).clicked() {
                    out.push(Action::Goto { round: view.displayed_round, agent: spec.id });
                }
            }
        });

    if let Some(chain) = &selection.pinned {
        pinned_chain(ui, chain, view.displayed_round, out);
    }
    if view.displayed_round <= view.run.start_round {
        dim(ui, "本运行还没有决策。按“单步”推进一轮。");
        return;
    }
    if !slot.animated() {
        dim(ui, "快进中。暂停后显示逐次决策。");
        return;
    }
    // 播放时允许显示稍早一轮，标题始终写明轮次；暂停后必须与画面一致
    let found = slot
        .inspection
        .as_ref()
        .filter(|i| i.agent == agent && (view.running || i.round == view.displayed_round));
    let Some(i) = found else {
        dim(ui, "正在读取…");
        return;
    };
    ui.label(format!("第 {} 轮的决策", i.round));
    observation(ui, slot, i, selection, out);
    reason(ui, i, i.round <= view.run.scripted_rounds);
    result(ui, slot, i, out);
    learning(ui, i);
    if let Some((q, z)) = &i.table {
        q_table(ui, i, q, z);
    }
}

fn observation(
    ui: &mut egui::Ui,
    slot: &Slot,
    i: &Inspection,
    selection: &Selection,
    out: &mut Vec<Action>,
) {
    heading(ui, "当时知道了什么？");
    let o = &i.choice.obs;
    ui.horizontal(|ui| {
        ui.label("自己持有");
        kind(ui, o.own.0);
        ui.add_space(8.0);
        ui.label("对方展示");
        kind(ui, o.shown.0);
        if o.shown == o.target {
            ui.colored_label(theme::GOOD, "本人可消费");
        }
    });
    let legal = if o.legal()[1] { "保留、同意" } else { "仅保留（同类物品）" };
    ui.label(format!("合法动作：{legal}"));
    let mut on = selection.omniscient;
    if ui.checkbox(&mut on, "显示观察者信息").changed() {
        out.push(Action::Omniscient(on));
    }
    if !selection.omniscient {
        return;
    }
    let view = &slot.view;
    egui::Frame::new().stroke(egui::Stroke::new(1.0, theme::WARN)).inner_margin(6.0).show(
        ui,
        |ui| {
            ui.colored_label(theme::WARN, "以下内容该居民当时看不到");
            let record = view.record.as_ref().filter(|r| r.round == i.round);
            let me = view.run.agents.iter().position(|a| a.id == i.agent);
            if let (Some(r), Some(me)) = (record, me)
                && let Some(other) = r.partner(me)
            {
                let spec = &view.run.agents[other];
                let c = &r.choices[other];
                ui.horizontal(|ui| {
                    ui.label(format!("对方是 {}（组{}），目标", spec.id, spec.group));
                    kind(ui, spec.target.0);
                });
                ui.label(format!("对方选择：{}", act(c.action)));
                if let Some([keep, accept]) = c.q {
                    ui.label(format!("对方估值：保留 {keep:.4}　同意 {accept:.4}"));
                }
            }
            let mut stock = [0; 4];
            view.held.iter().for_each(|h| stock[h.kind.index()] += 1);
            ui.label(format!(
                "本轮结束时全局存量：G0 {}　G1 {}　G2 {}　G3 {}",
                stock[0], stock[1], stock[2], stock[3]
            ));
        },
    );
}

fn reason(ui: &mut egui::Ui, i: &Inspection, scripted: bool) {
    heading(ui, "为什么选这个动作？");
    let c = &i.choice;
    let legal = c.obs.legal();
    egui::Grid::new("choice").num_columns(4).striped(true).show(ui, |ui| {
        for h in ["动作", "选择前 Q", "实际概率", ""] {
            dim(ui, h);
        }
        ui.end_row();
        for a in Act::ALL {
            let k = a.index();
            ui.label(act(a));
            ui.label(match c.q {
                _ if !legal[k] => "不合法".into(),
                Some(q) => format!("{:+.5}", q[k]),
                None => "无估值".into(),
            });
            ui.label(format!("{:.3}", c.probabilities[k]));
            if c.action == a {
                ui.colored_label(theme::ACCENT, "← 已选");
            }
            ui.end_row();
        }
    });
    if scripted {
        ui.colored_label(theme::WARN, "本轮动作由手工轨迹指定，没有经过采样");
        return;
    }
    let mut notes = Vec::new();
    if c.tied {
        notes.push("两个动作估值并列，在并列项中均匀采样".to_owned());
    }
    if c.q.is_some() {
        notes.push(if !c.explored {
            "未进入探索分支".into()
        } else {
            let best = c.q.is_some_and(|q| q[c.action.index()] >= q[1 - c.action.index()]);
            let suffix = if best { "，抽到的恰好也是最大值动作" } else { "" };
            format!("进入探索分支{suffix}")
        });
    }
    ui.label(notes.join("；"));
}

fn result(ui: &mut egui::Ui, slot: &Slot, i: &Inspection, out: &mut Vec<Action>) {
    heading(ui, "结算结果");
    let record = slot.view.recent.iter().find(|r| r.round == i.round);
    for e in record.iter().flat_map(|r| &r.events).filter(|e| e.kind.involves(i.agent)) {
        let text = match &e.kind {
            EventKind::SameKind { .. } => "同类物品，只能保留".into(),
            EventKind::Declined { agents, accepted } => {
                let me = usize::from(agents[1] == i.agent);
                // 只陈述本人能看到的结果
                if accepted[me] {
                    "对方拒绝，未成交".into()
                } else {
                    "本人选择保留，未成交".to_owned()
                }
            }
            EventKind::Exchanged { agents, given } => {
                let me = usize::from(agents[1] == i.agent);
                format!("成交：交出 {}，得到 {}", given[me], given[1 - me])
            }
            EventKind::Consumed { item, .. } => format!("消费 {item}，奖励 1"),
            EventKind::Replenished { item, .. } => format!("补货 {item}，下轮可交换"),
            EventKind::Encounter { .. } | EventKind::Intent { .. } => continue,
        };
        ui.horizontal(|ui| {
            dim(ui, e.id.to_string());
            ui.label(text);
        });
    }
    if let Some(chain) = &i.chain {
        let text = format!("回溯取得链（{} 次中转）", chain.relays());
        if ui.button(text).clicked() {
            out.push(Action::Pin(Some(chain.clone())));
        }
    }
}

fn pinned_chain(ui: &mut egui::Ui, chain: &Chain, displayed: u64, out: &mut Vec<Action>) {
    heading(ui, "取得链");
    egui::Frame::new().stroke(egui::Stroke::new(1.0, theme::ACCENT)).inner_margin(6.0).show(
        ui,
        |ui| {
            if !chain.complete {
                ui.colored_label(theme::WARN, "更早的记录不在本运行内，请到父运行查看");
            }
            for link in &chain.links {
                let last = link.round == chain.consumed_round;
                let text = format!(
                    "第 {} 轮　{} → {}{}",
                    link.round,
                    link.gave,
                    link.got,
                    if last { "（消费）" } else { "" }
                );
                if ui.selectable_label(link.round == displayed, text).clicked() {
                    out.push(Action::Goto { round: link.round, agent: chain.agent });
                }
            }
            if ui.button("收起").clicked() {
                out.push(Action::Pin(None));
            }
        },
    );
}

fn learning(ui: &mut egui::Ui, i: &Inspection) {
    heading(ui, "哪段经历改变了选择？");
    if i.table.is_none() {
        dim(ui, "该策略不学习。");
        return;
    }
    match &i.update {
        None => dim(ui, "本次决策尚无更新：要等下一动作采样，或该居民当前不学习。"),
        Some((u, source)) => {
            ui.label(format!(
                "δ = {} + {:.3} × {:.5} − {:.5} = {:+.5}",
                u.reward, u.discount, u.q_next, u.q, u.delta
            ));
            let entries = u.entries.as_ref().map_or(0, Vec::len);
            dim(ui, format!("本次更新按资格迹改动了 {entries} 个表项"));
            if *source == Source::Replayed {
                ui.colored_label(theme::WARN, "原始日志未保存表项，以下由确定性重演得到");
            }
        }
    }
    if i.attribution.is_empty() {
        return;
    }
    let name = format!("{}→{}，{}", i.choice.obs.own, i.choice.obs.shown, act(i.choice.action));
    ui.label(format!("本次动作的估值（{name}）直到下次消费的变化："));
    egui::Grid::new("attribution").num_columns(5).striped(true).show(ui, |ui| {
        for h in ["轮次", "奖励", "δ", "资格迹", "Q 前 → 后"] {
            dim(ui, h);
        }
        ui.end_row();
        for a in &i.attribution {
            ui.label(a.round.to_string());
            let color = if a.reward > 0.0 { theme::GOOD } else { theme::TEXT };
            ui.colored_label(color, a.reward.to_string());
            ui.label(format!("{:+.4}", a.delta));
            ui.label(format!("{:.4}", a.trace));
            ui.label(format!("{:.5} → {:.5}", a.before, a.after));
            ui.end_row();
        }
    });
}

fn q_table(ui: &mut egui::Ui, i: &Inspection, q: &[f32], z: &[f32]) {
    heading(ui, "选择前的 Q 表");
    dim(ui, "行为持有品，列为展示品。上：保留，下：同意。下划线表示资格迹大于 0.01。");
    let current = i.choice.obs.state();
    egui::Grid::new("q").num_columns(5).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("");
        for k in 0..4 {
            ui.horizontal(|ui| kind(ui, k));
        }
        ui.end_row();
        for own in 0..4usize {
            ui.horizontal(|ui| kind(ui, own as u8));
            for shown in 0..4usize {
                let s = own * 4 + shown;
                let cell = |a: usize| {
                    let mut text = RichText::new(format!("{:+.4}", q[s * 2 + a])).size(12.0);
                    if z[s * 2 + a] > 0.01 {
                        text = text.underline();
                    }
                    let better = q[s * 2 + a] > q[s * 2 + 1 - a];
                    text.color(if better { theme::TEXT } else { theme::DIM })
                };
                let stroke = if s == current { theme::ACCENT } else { egui::Color32::TRANSPARENT };
                egui::Frame::new().stroke(egui::Stroke::new(1.5, stroke)).inner_margin(2.0).show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(cell(0));
                            if own == shown {
                                dim(ui, "不合法");
                            } else {
                                ui.label(cell(1));
                            }
                        });
                    },
                );
            }
            ui.end_row();
        }
    });
}
