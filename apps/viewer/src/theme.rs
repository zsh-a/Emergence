use bevy::prelude::Color;
use bevy_egui::egui::{self, Color32, FontData, FontDefinitions, FontFamily};
use std::sync::Arc;

/// 思源黑体，SIL OFL 1.1，许可见 assets/fonts/LICENSE.txt。
pub const FONT: &[u8] = include_bytes!("../assets/fonts/SourceHanSansCN-Regular.otf");

pub const BACKGROUND: Color = Color::srgb(0.071, 0.078, 0.094);
pub const PANEL: Color32 = Color32::from_rgb(27, 30, 37);
pub const TEXT: Color32 = Color32::from_rgb(222, 226, 233);
pub const DIM: Color32 = Color32::from_rgb(142, 150, 165);
pub const FAINT: Color32 = Color32::from_rgb(58, 64, 77);
pub const ACCENT: Color32 = Color32::from_rgb(120, 178, 255);
pub const GOOD: Color32 = Color32::from_rgb(104, 200, 140);
pub const WARN: Color32 = Color32::from_rgb(240, 178, 84);
pub const BAD: Color32 = Color32::from_rgb(236, 110, 104);

/// 品类色与形状一一对应，形状见 [`shape_name`]。取自 Okabe–Ito 色盲友好色。
pub const KIND: [Color32; 4] = [
    Color32::from_rgb(230, 159, 0),
    Color32::from_rgb(86, 180, 233),
    Color32::from_rgb(0, 190, 140),
    Color32::from_rgb(214, 130, 180),
];

pub fn shape_name(kind: u8) -> &'static str {
    ["圆", "方", "三角", "六边"][kind as usize]
}

pub fn bevy(c: Color32) -> Color {
    Color::srgb_u8(c.r(), c.g(), c.b())
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("han".into(), Arc::new(FontData::from_static(FONT)));
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let list = fonts.families.entry(family.clone()).or_default();
        // 等宽字体保留西文数字，中文回退到思源黑体
        let at = if family == FontFamily::Monospace { list.len().min(1) } else { 0 };
        list.insert(at, "han".into());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.visuals.panel_fill = PANEL;
        style.visuals.window_fill = PANEL;
        style.visuals.override_text_color = Some(TEXT);
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        // 数值与标签可能被选中拖动，避免与场景交互混淆
        style.interaction.selectable_labels = false;
    });
}

/// 与场景一致的品类图形，用于面板内的图例和表格。
pub fn paint_kind(painter: &egui::Painter, center: egui::Pos2, r: f32, kind: u8) {
    let color = KIND[kind as usize];
    let polygon = |n: usize, start: f32| {
        (0..n)
            .map(|i| {
                let a = start + std::f32::consts::TAU * i as f32 / n as f32;
                center + r * egui::vec2(a.cos(), -a.sin())
            })
            .collect::<Vec<_>>()
    };
    let fill = |points| {
        painter.add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
    };
    match kind {
        0 => {
            painter.circle_filled(center, r * 0.92, color);
        }
        1 => {
            painter.rect_filled(
                egui::Rect::from_center_size(center, egui::Vec2::splat(r * 1.6)),
                0.0,
                color,
            );
        }
        2 => fill(polygon(3, std::f32::consts::FRAC_PI_2)),
        _ => fill(polygon(6, 0.0)),
    }
}
