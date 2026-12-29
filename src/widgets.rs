//! Control nhỏ theo design language của w11ui (`w11ui/docs/design`): trang trống, InfoBar, ô tìm,
//! mục bấm được trên thanh trạng thái, thanh tiến độ mảnh, icon trạng thái của hộp thoại.

use egui::{Align, Color32, FontId, Id, Rect, Response, RichText, Sense, Stroke, Ui, pos2, vec2};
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

/// **SearchBox**: ô cao 30, icon tìm 14 ở lề trái 8 (chữ bắt đầu ở 28), nút xoá × 24 bên phải
/// khi có chữ. Trả response của ô nhập và `true` nếu vừa bấm ×.
pub fn search_box(
    ui: &mut Ui,
    text: &mut String,
    id: Id,
    hint: &str,
    width: f32,
) -> (Response, bool) {
    let has = !text.is_empty();
    let right: i8 = if has { 30 } else { 8 };
    let out = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .desired_width(width - 28.0 - right as f32)
        .margin(egui::Margin {
            left: 28,
            right,
            top: 0,
            bottom: 0,
        })
        .align(egui::Align2::LEFT_CENTER)
        .min_size(vec2(width, tk::CONTROL_H))
        .show(ui);
    w11ui::textinput::field(ui, &out, text);
    let rect = out.response.response.rect;
    let ir = Rect::from_min_size(
        pos2(
            rect.min.x + tk::SPACE_8,
            rect.center().y - tk::ICON_SM / 2.0,
        ),
        vec2(tk::ICON_SM, tk::ICON_SM),
    );
    icons::paint(
        ui.painter(),
        ir,
        Icon::Search,
        tk::colors(ui.visuals()).text_secondary,
    );
    let mut cleared = false;
    if has {
        let br = Rect::from_center_size(
            pos2(rect.max.x - 3.0 - 12.0, rect.center().y),
            vec2(tk::CONTROL_H_COMPACT, tk::CONTROL_H_COMPACT),
        );
        let b = ui.interact(br, id.with("clear"), Sense::click());
        if let Some(f) = icons::subtle_fill(ui, &b, false) {
            ui.painter().rect_filled(br, tk::RADIUS_SM, f);
        }
        let xr = Rect::from_center_size(br.center(), vec2(tk::ICON_XS, tk::ICON_XS));
        icons::paint(
            ui.painter(),
            xr,
            Icon::Close,
            tk::colors(ui.visuals()).text_secondary,
        );
        if b.clicked() {
            text.clear();
            cleared = true;
        }
    }
    (out.response.response, cleared)
}
