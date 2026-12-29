//! Control nhỏ theo design language của w11ui (`w11ui/docs/design`): trang trống, InfoBar, ô tìm,
//! mục bấm được trên thanh trạng thái, thanh tiến độ mảnh, icon trạng thái của hộp thoại.

use egui::{Align, Color32, FontId, Rect, Response, RichText, Sense, Stroke, Ui, pos2, vec2};
use w11ui::icons::{self, Icon};
use w11ui::tokens as tk;

/// Icon trạng thái: vòng tròn có một ký tự ("?" câu hỏi, "!" lỗi / cảnh báo) màu `color`.
pub fn status_glyph(ui: &Ui, rect: Rect, color: Color32, ch: char) {
    let p = ui.painter();
    let r = rect.width().min(rect.height()) / 2.0 - tk::icon_stroke(rect.width()) / 2.0;
    p.circle_stroke(
        rect.center(),
        r,
        Stroke::new(tk::icon_stroke(rect.width()), color),
    );
    let size = (rect.height() * 0.6).round();
    p.text(
        rect.center() + vec2(0.0, 0.5),
        egui::Align2::CENTER_CENTER,
        ch,
        FontId::proportional(size),
        color,
    );
}

/// Icon 32 bên trái hộp thoại (**Dialog**): câu hỏi = vòng accent "?", lỗi = vòng `danger` "!".
pub fn dialog_icon(ui: &mut Ui, error: bool) {
    let c = tk::colors(ui.visuals());
    let (r, _) = ui.allocate_exact_size(vec2(tk::ICON_XL, tk::ICON_XL), Sense::hover());
    if error {
        status_glyph(ui, r, c.danger, '!');
    } else {
        status_glyph(ui, r, c.accent, '?');
    }
}

/// **EmptyState**: icon 32 `text_secondary` cách đỉnh vùng 40, tiêu đề 15 đậm cách icon 12, một câu
/// `text_secondary` cách 4. `top` là phần lề trên vùng đã có sẵn.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, line: &str, top: f32) {
    ui.add_space((tk::SPACE_32 + tk::SPACE_8 - top).max(0.0));
    ui.vertical_centered(|ui| {
        let c = tk::colors(ui.visuals());
        let (r, _) = ui.allocate_exact_size(vec2(tk::ICON_XL, tk::ICON_XL), Sense::hover());
        icons::paint(ui.painter(), r, icon, c.text_secondary);
        ui.add_space(tk::SPACE_12 - ui.spacing().item_spacing.y);
        ui.label(RichText::new(title).strong().size(tk::TEXT_SUBTITLE));
        ui.add_space(tk::SPACE_4 - ui.spacing().item_spacing.y);
        ui.add(egui::Label::new(RichText::new(line).color(c.text_secondary)).wrap());
    });
}

/// **InfoBar** trải hết chiều ngang dưới thanh công cụ (không bo): icon 16 màu trạng thái, tiêu
/// đề đậm + một câu (`text_primary`), hành động dồn phải. `actions` nhận ui `right_to_left`.
pub fn info_bar(
    ui: &mut Ui,
    color: Color32,
    glyph: char,
    title: &str,
    text: &str,
    actions: impl FnOnce(&mut Ui),
) {
    tk::infobar_frame(ui.visuals(), color, false).show(ui, |ui| {
        let w = ui.available_width();
        ui.set_width(w);
        ui.allocate_ui_with_layout(
            vec2(w, tk::CONTROL_H),
            egui::Layout::right_to_left(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                actions(ui);
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(tk::ICON_MD, tk::ICON_MD), Sense::hover());
                    status_glyph(ui, r, color, glyph);
                    ui.label(RichText::new(title).strong());
                    ui.add(egui::Label::new(text).truncate());
                });
            },
        );
    });
}

/// Mục bấm được trên thanh trạng thái: trông như chữ, rê chuột hiện nền Subtle (cao 24, bo 4).
pub fn status_item(ui: &mut Ui, text: RichText) -> Response {
    // 4 around the text: the text itself stays where a plain label would be, near the edge
    let pad = tk::SPACE_4;
    let max = (ui.available_width() - pad * 2.0).max(40.0);
    let g = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        max,
        egui::TextStyle::Body,
    );
    let (rect, resp) = ui.allocate_exact_size(
        vec2(g.size().x + pad * 2.0, tk::CONTROL_H_COMPACT),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        if let Some(f) = icons::subtle_fill(ui, &resp, false) {
            ui.painter().rect_filled(rect, tk::RADIUS_SM, f);
        }
        if resp.has_focus() {
            tk::paint_focus(ui, rect, tk::RADIUS_SM);
        }
        let col = ui.visuals().text_color();
        ui.painter().galley(
            pos2(rect.min.x + pad, rect.center().y - g.size().y / 2.0),
            g,
            col,
        );
    }
    resp
}

/// Thanh tiến độ của **Loading**: 3 px, bo 2, nền `stroke_hairline`, phần đã xong màu accent.
pub fn progress_line(ui: &mut Ui, p: f32, width: f32) {
    let c = tk::colors(ui.visuals());
    let (r, _) = ui.allocate_exact_size(vec2(width, 3.0), Sense::hover());
    ui.painter()
        .rect_filled(r, tk::RADIUS_XS, c.stroke_hairline);
    let done = Rect::from_min_size(r.min, vec2(r.width() * p.clamp(0.0, 1.0), r.height()));
    ui.painter().rect_filled(done, tk::RADIUS_XS, c.accent);
}
