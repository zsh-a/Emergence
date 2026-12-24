use crate::theme;
use bevy_egui::egui::{self, Align2, Color32, FontId, Pos2, Stroke};

pub struct Line<'a> {
    pub name: &'a str,
    pub color: Color32,
    pub points: Vec<(u64, f64)>,
}

/// 用 Painter 绘制的折线图，纵轴从零开始。`mark` 标出分支点。
pub fn curves(ui: &mut egui::Ui, height: f32, lines: &[Line], mark: Option<u64>) {
    let size = egui::vec2(ui.available_width(), height);
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let font = FontId::proportional(11.0);
    let area = egui::Rect::from_min_max(
        response.rect.min + egui::vec2(34.0, 18.0),
        response.rect.max - egui::vec2(8.0, 18.0),
    );
    let all = || lines.iter().flat_map(|l| &l.points);
    let (Some(first), Some(last)) = (all().map(|p| p.0).min(), all().map(|p| p.0).max()) else {
        painter.text(area.center(), Align2::CENTER_CENTER, "无样本", font, theme::DIM);
        return;
    };
    // 取到 0.05 的整数倍，避免刻度随数据抖动
    let peak = all().map(|p| p.1).fold(0.0, f64::max);
    let top = ((peak / 0.05).ceil() * 0.05).max(0.05);
    let span = (last - first).max(1) as f64;
    let place = |(x, y): (u64, f64)| {
        Pos2::new(
            area.left() + area.width() * ((x - first) as f64 / span) as f32,
            area.bottom() - area.height() * (y / top) as f32,
        )
    };
    for i in 0..=2 {
        let v = top * f64::from(i) / 2.0;
        let y = place((first, v)).y;
        painter.hline(area.x_range(), y, Stroke::new(1.0, theme::FAINT));
        let at = Pos2::new(area.left() - 5.0, y);
        painter.text(at, Align2::RIGHT_CENTER, format!("{v:.2}"), font.clone(), theme::DIM);
    }
    let label = |x: f32, align, text: String| {
        painter.text(Pos2::new(x, area.bottom() + 4.0), align, text, font.clone(), theme::DIM);
    };
    label(area.left(), Align2::LEFT_TOP, first.to_string());
    label(area.right(), Align2::RIGHT_TOP, format!("第 {last} 轮"));
    if let Some(round) = mark.filter(|r| (first..=last).contains(r)) {
        let x = place((round, 0.0)).x;
        painter.vline(x, area.y_range(), Stroke::new(1.0, theme::WARN));
    }
    let mut x = area.left();
    for line in lines {
        // 点数远多于像素时合并相邻点取平均，不丢掉任何一段
        let group = (line.points.len() / (area.width() as usize / 2).max(1)).max(1);
        let points: Vec<Pos2> = line
            .points
            .chunks(group)
            .map(|c| {
                let mean = c.iter().map(|p| p.1).sum::<f64>() / c.len() as f64;
                place((c[c.len() - 1].0, mean))
            })
            .collect();
        if points.len() == 1 {
            painter.circle_filled(points[0], 2.5, line.color);
        }
        painter.line(points, Stroke::new(1.6, line.color));
        let at = Pos2::new(x, response.rect.top() + 2.0);
        let drawn = painter.text(at, Align2::LEFT_TOP, line.name, font.clone(), line.color);
        x = drawn.right() + 12.0;
    }
    if let Some(p) = response.hover_pos().filter(|p| area.contains(*p)) {
        let round = first + (f64::from((p.x - area.left()) / area.width()) * span).round() as u64;
        response.on_hover_ui_at_pointer(|ui| {
            for line in lines {
                let near = line.points.iter().min_by_key(|q| q.0.abs_diff(round));
                if let Some((r, v)) = near {
                    ui.label(format!("{}｜截至第 {r} 轮的窗口：{v:.4}", line.name));
                }
            }
        });
    }
}
