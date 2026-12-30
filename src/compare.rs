//! Tab so sánh hai JSON (tệp với tệp, hoặc hai đoạn dán vào). So theo cấu trúc: đổi thứ tự key
//! không tính là khác. Hai cột song song, chỗ thêm / bớt / đổi có màu, danh sách khác biệt bên
//! phải để nhảy tới.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use egui::{Align, Color32, FontId, Id, Key, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use w11ui::icons::{self, Icon};
use w11ui::json::diff::{self, ChangeKind, Comparison, DiffOptions, Status};
use w11ui::json::highlight::{self, Palette};
use w11ui::json::{self as wj, Doc};
use w11ui::tokens as tk;

/// Chữ dài hơn thế này không hiện trong ô nhập (chỉ ghi cỡ tệp).
const EDIT_MAX: usize = 2 << 20;

#[derive(Default)]
pub struct Input {
    pub text: String,
    pub path: Option<PathBuf>,
    pub error: Option<String>,
}

impl Input {
    pub fn from_file(p: &Path) -> Result<Input, String> {
        let text = crate::doc::read_text(p).map_err(|e| e.to_string())?;
        Ok(Input {
            text,
            path: Some(p.to_path_buf()),
            error: None,
        })
    }

    pub fn name(&self) -> Option<String> {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    }
}

pub struct Outcome {
    pub docs: Arc<(Doc, Doc)>,
    pub cmp: Comparison,
}

/// Lỗi parse của hai bên.
type ParseErrors = (Option<String>, Option<String>);

pub struct CompareTab {
    pub id: u64,
    pub left: Input,
    pub right: Input,
    pub result: Option<Outcome>,
    job: Option<Receiver<Result<Outcome, ParseErrors>>>,
    pub editing: bool,
    pub fold_same: bool,
    pub current: Option<usize>,
    scroll_to: Option<usize>,
    pub zoom: u32,
    pub status_bar: bool,
}

fn green(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0x4c, 0xc2, 0x6a)
    } else {
        Color32::from_rgb(0x10, 0x7c, 0x10)
    }
}

pub fn kind_color(k: ChangeKind, v: &egui::Visuals) -> Color32 {
    let c = tk::colors(v);
    match k {
        ChangeKind::Added => green(v.dark_mode),
        ChangeKind::Removed => c.danger,
        ChangeKind::Changed => c.warning,
    }
}

fn kind_glyph(k: ChangeKind) -> &'static str {
    match k {
        ChangeKind::Added => "+",
        ChangeKind::Removed => "−",
        ChangeKind::Changed => "~",
    }
}

impl CompareTab {
    pub fn new(left: Input, right: Input, s: &crate::settings::Settings) -> CompareTab {
        CompareTab {
            id: crate::tab::next_id(),
            left,
            right,
            result: None,
            job: None,
            editing: true,
            fold_same: true,
            current: None,
            scroll_to: None,
            zoom: s.zoom,
            status_bar: s.status_bar,
        }
    }

    pub fn title(&self) -> String {
        match (self.left.name(), self.right.name()) {
            (Some(a), Some(b)) => format!("{a} ↔ {b}"),
            _ => tr!("tab.compare"),
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// So sánh (luồng nền).
    pub fn run(&mut self, ctx: &egui::Context) {
        let (a, b) = (self.left.text.clone(), self.right.text.clone());
        let fold = self.fold_same;
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let opts = wj::Options {
                strict: false,
                lines: wj::Lines::Auto,
                progress: None,
                cancel: None,
            };
            let pa = Doc::parse(a, &opts);
            let pb = Doc::parse(b, &opts);
            let err = |r: &Result<Doc, wj::ParseError>| {
                r.as_ref()
                    .err()
                    .map(|e| tr!("status.error_at", l = e.line, c = e.col, msg = e.message()))
            };
            let r = match (pa, pb) {
                (Ok(a), Ok(b)) => {
                    let cmp = diff::compare(&a, &b, DiffOptions { fold_same: fold });
                    Ok(Outcome {
                        docs: Arc::new((a, b)),
                        cmp,
                    })
                }
                (ra, rb) => Err((err(&ra), err(&rb))),
            };
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.job = Some(rx);
    }

    /// Đổi "chỉ hiện chỗ khác": so lại trên bản đã parse.
    fn refold(&mut self) {
        if let Some(o) = &mut self.result {
            o.cmp = diff::compare(
                &o.docs.0,
                &o.docs.1,
                DiffOptions {
                    fold_same: self.fold_same,
                },
            );
            self.current = None;
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.job else { return false };
        let Ok(r) = rx.try_recv() else { return false };
        self.job = None;
        match r {
            Ok(o) => {
                self.left.error = None;
                self.right.error = None;
                self.current = (!o.cmp.changes.is_empty()).then_some(0);
                self.scroll_to = o.cmp.changes.first().map(|c| c.row);
                self.result = Some(o);
                self.editing = false;
            }
            Err((a, b)) => {
                self.left.error = a;
                self.right.error = b;
                self.editing = true;
            }
        }
        true
    }

    pub fn swap(&mut self, ctx: &egui::Context) {
        std::mem::swap(&mut self.left, &mut self.right);
        if self.result.is_some() {
            self.run(ctx);
        }
    }

    pub fn step(&mut self, forward: bool) {
        let Some(o) = &self.result else { return };
        let n = o.cmp.changes.len();
        if n == 0 {
            return;
        }
        let k = match self.current {
            None => 0,
            Some(k) if forward => (k + 1) % n,
            Some(k) => (k + n - 1) % n,
        };
        self.current = Some(k);
        self.scroll_to = Some(o.cmp.changes[k].row);
    }

    /// Đường dẫn của chỗ khác đang chọn (thanh trạng thái).
    pub fn current_path(&self) -> Option<String> {
        let o = self.result.as_ref()?;
        o.cmp.changes.get(self.current?).map(|c| c.path.clone())
    }
}

/// Lệnh từ tab so sánh cho app (hộp chọn tệp, dán).
pub enum Request {
    OpenFile { right: bool },
    Paste { right: bool },
}

pub fn ui(
    ui: &mut Ui,
    t: &mut CompareTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    fg: Color32,
) -> Vec<Request> {
    let mut req = vec![];
    let ctx = ui.ctx().clone();
    if t.editing || t.result.is_none() {
        inputs(ui, t, font, pal, bg, &mut req);
        if ui.input(|i| i.modifiers.command && i.key_pressed(Key::Enter)) && !t.busy() {
            t.run(&ctx);
        }
    } else {
        result(ui, t, font, pal, bg, fg);
    }
    req
}

fn inputs(
    ui: &mut Ui,
    t: &mut CompareTab,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    req: &mut Vec<Request>,
) {
    let ctx = ui.ctx().clone();
    // dưới cùng: So sánh (Accent), Đổi bên, Xem kết quả
    egui::Panel::bottom(Id::unique(("cmp_buttons", t.id)))
        .exact_size(tk::CONTROL_H + 2.0 * tk::INSET_PANE as f32)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(tk::margin_pane()),
        )
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                let ready =
                    !t.left.text.trim().is_empty() && !t.right.text.trim().is_empty() && !t.busy();
                let b = ui
                    .add_enabled(
                        ready,
                        w11ui::button::accent(tr!("cmp.run")).min_width(tk::BUTTON_MIN_W),
                    )
                    .on_hover_text(tr!("cmp.run_tip"));
                if b.clicked() {
                    t.run(&ctx);
                }
                if ui.add(w11ui::button::standard(tr!("cmp.swap"))).clicked() {
                    std::mem::swap(&mut t.left, &mut t.right);
                }
                if t.result.is_some() && ui.add(w11ui::button::standard(tr!("cmp.back"))).clicked()
                {
                    t.editing = false;
                }
                if t.busy() {
                    ui.add(egui::Spinner::new().size(tk::ICON_SM));
                }
            });
        });
    let w = ui.available_width();
    egui::Panel::left(Id::unique(("cmp_left", t.id)))
        .resizable(false)
        .exact_size((w / 2.0).floor())
        // two halves, 12 apart (6 + 6), pane inset 12 elsewhere
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            right: 6,
            bottom: 0,
            ..tk::margin_pane()
        }))
        .show(ui, |ui| {
            input_ui(ui, t.id, false, &mut t.left, font, pal, bg, req)
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 6,
            bottom: 0,
            ..tk::margin_pane()
        }))
        .show(ui, |ui| {
            input_ui(ui, t.id, true, &mut t.right, font, pal, bg, req)
        });
}

#[allow(clippy::too_many_arguments)]
fn input_ui(
    ui: &mut Ui,
    id: u64,
    right: bool,
    inp: &mut Input,
    font: &FontId,
    pal: &Palette,
    bg: Color32,
    req: &mut Vec<Request>,
) {
    let c = tk::colors(ui.visuals());
    ui.horizontal(|ui| {
        ui.set_height(tk::CONTROL_H);
        ui.spacing_mut().item_spacing.x = tk::SPACE_8;
        let side = if right {
            tr!("cmp.right")
        } else {
            tr!("cmp.left")
        };
        ui.label(RichText::new(side).strong());
        if let Some(n) = inp.name() {
            ui.add(egui::Label::new(RichText::new(n).color(c.text_secondary)).truncate())
                .on_hover_text(
                    inp.path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
        }
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = tk::SPACE_2;
            if icons::button(ui, Icon::Delete, &tr!("cmp.clear"), false).clicked() {
                *inp = Input::default();
            }
            if icons::button(ui, Icon::Paste, &tr!("cmp.paste"), false).clicked() {
                req.push(Request::Paste { right });
            }
            if icons::button(ui, Icon::Open, &tr!("cmp.open_file"), false).clicked() {
                req.push(Request::OpenFile { right });
            }
        });
    });
    ui.add_space(tk::SPACE_4);
    let err_h = if inp.error.is_some() { 24.0 } else { 0.0 };
    let h = (ui.available_height() - err_h).max(60.0);
    if inp.text.len() > EDIT_MAX {
        egui::Frame::new()
            .fill(bg)
            .corner_radius(tk::RADIUS_MD)
            .stroke(Stroke::new(1.0, c.stroke_divider))
            .show(ui, |ui| {
                ui.set_min_size(vec2(ui.available_width(), h));
                ui.centered_and_justified(|ui| {
                    ui.label(tr!("cmp.big", size = human_size(inp.text.len())));
                });
            });
    } else {
        let pal = *pal;
        let font2 = font.clone();
        let mut layouter = move |ui: &Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let mut job = highlight::layout_job(buf.as_str(), font2.clone(), &pal);
            job.wrap.max_width = wrap;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        egui::Frame::new()
            .fill(bg)
            .corner_radius(tk::RADIUS_MD)
            .stroke(Stroke::new(1.0, c.stroke_divider))
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt(("cmp_in", id, right))
                    .max_height(h)
                    .min_scrolled_height(h)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let r = ui.add(
                            egui::TextEdit::multiline(&mut inp.text)
                                .font(font.clone())
                                .code_editor()
                                .frame(egui::Frame::NONE)
                                .desired_width(f32::INFINITY)
                                .desired_rows(((h / 18.0) as usize).max(4))
                                .hint_text(tr!("cmp.hint"))
                                .layouter(&mut layouter),
                        );
                        if r.changed() {
                            inp.error = None;
                        }
                    });
            });
    }
    if let Some(e) = &inp.error {
        ui.add_space(tk::SPACE_4);
        ui.label(RichText::new(e).color(c.danger).size(tk::TEXT_SMALL));
    }
}

/// Số đếm có dấu phân cách hàng nghìn theo ngôn ngữ (vi: 8.400.002, en: 8,400,002).
pub fn count(n: usize) -> String {
    let sep = if w11ui::i18n::current().starts_with("vi") {
        '.'
    } else {
        ','
    };
    let d = n.to_string();
    let mut out = String::new();
    for (k, ch) in d.chars().enumerate() {
        if k > 0 && (d.len() - k).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

pub fn human_size(n: usize) -> String {
    let n = n as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else if n < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

fn result(ui: &mut Ui, t: &mut CompareTab, font: &FontId, pal: &Palette, bg: Color32, fg: Color32) {
    let ctx = ui.ctx().clone();
    let v = ui.visuals().clone();
    let c = tk::colors(&v);
    let Some(o) = &t.result else { return };
    let (na, nr, nc) = (
        o.cmp.count(ChangeKind::Added),
        o.cmp.count(ChangeKind::Removed),
        o.cmp.count(ChangeKind::Changed),
    );
    let equal = o.cmp.is_equal();
    // dải tóm tắt
    let mut refold = false;
    let mut step: Option<bool> = None;
    // a bar like the toolbar: 36 high, 12 at both ends
    egui::Panel::top(Id::unique(("cmp_summary", t.id)))
        .exact_size(tk::TOOLBAR_H)
        .frame(
            egui::Frame::new()
                .fill(v.panel_fill)
                .inner_margin(tk::margin_bar_single()),
        )
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                if equal {
                    ui.label(
                        RichText::new(tr!("cmp.equal"))
                            .color(green(v.dark_mode))
                            .strong(),
                    );
                } else {
                    for (k, n) in [
                        (ChangeKind::Added, na),
                        (ChangeKind::Removed, nr),
                        (ChangeKind::Changed, nc),
                    ] {
                        let label = match k {
                            ChangeKind::Added => tr!("cmp.added", n = n),
                            ChangeKind::Removed => tr!("cmp.removed", n = n),
                            ChangeKind::Changed => tr!("cmp.changed", n = n),
                        };
                        ui.label(
                            RichText::new(format!("{} {label}", kind_glyph(k)))
                                .color(kind_color(k, &v)),
                        );
                    }
                }
                tk::vsep(ui);
                if w11ui::check::checkbox(ui, &mut t.fold_same, tr!("cmp.fold_same")).changed() {
                    refold = true;
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                    if ui
                        .add(w11ui::button::standard(tr!("cmp.edit_inputs")))
                        .clicked()
                    {
                        t.editing = true;
                    }
                    if ui.add(w11ui::button::standard(tr!("cmp.swap"))).clicked() {
                        step = None;
                        t.swap(&ctx);
                    }
                    ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                    if !equal {
                        // two groups: a 1 × 16 line with 6 on each side
                        ui.add_space(tk::SPACE_4);
                        tk::vsep(ui);
                        ui.add_space(tk::SPACE_4);
                        if icons::button(ui, Icon::Down, &tr!("cmp.next"), false).clicked() {
                            step = Some(true);
                        }
                        if icons::button(ui, Icon::Up, &tr!("cmp.prev"), false).clicked() {
                            step = Some(false);
                        }
                    }
                });
            });
        });
    if refold {
        t.refold();
    }
    if let Some(f) = step {
        t.step(f);
    }
    if ui.input(|i| i.key_pressed(Key::F7) || i.key_pressed(Key::F3)) {
        let back = ui.input(|i| i.modifiers.shift);
        t.step(!back);
    }
    let Some(o) = &t.result else { return };
    // danh sách khác biệt
    let mut go: Option<usize> = None;
    if !o.cmp.changes.is_empty() {
        egui::Panel::right(Id::unique(("cmp_list", t.id)))
            .resizable(true)
            .default_size(tk::PANE_W)
            .size_range(tk::PANE_RANGE)
            .frame(
                egui::Frame::new()
                    .fill(v.panel_fill)
                    .inner_margin(tk::margin_pane()),
            )
            .show(ui, |ui| {
                let ui = &mut w11ui::chrome::contained(ui); // chỉ người dùng đổi cỡ panel
                // pane title row: 30, body strong
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), tk::CONTROL_H),
                    egui::Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(tr!("cmp.list", n = o.cmp.changes.len()))
                                .strong()
                                .size(tk::TEXT_BODY),
                        );
                    },
                );
                ui.add_space(tk::SPACE_8);
                let row_h = tk::ROW_H;
                egui::ScrollArea::vertical()
                    .id_salt(("cmp_list_scroll", t.id))
                    .auto_shrink(false)
                    .show_rows(ui, row_h, o.cmp.changes.len(), |ui, range| {
                        for k in range {
                            let ch = &o.cmp.changes[k];
                            let w = ui.available_width();
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                            let sel = t.current == Some(k);
                            if let Some(f) = icons::subtle_fill(ui, &resp, sel) {
                                ui.painter()
                                    .rect_filled(tk::row_fill_rect(rect), tk::RADIUS_MD, f);
                            }
                            if sel {
                                tk::paint_selection_pill(ui, rect);
                            }
                            let col = kind_color(ch.kind, &v);
                            ui.painter().text(
                                pos2(rect.min.x + 18.0, rect.center().y),
                                egui::Align2::CENTER_CENTER,
                                kind_glyph(ch.kind),
                                FontId::monospace(tk::TEXT_BODY),
                                col,
                            );
                            let tr_ = Rect::from_min_max(
                                pos2(rect.min.x + 32.0, rect.min.y),
                                pos2(rect.max.x - 8.0, rect.max.y),
                            );
                            let g = ui.painter().layout_no_wrap(
                                ch.path.clone(),
                                FontId::monospace(tk::TEXT_SMALL),
                                v.text_color(),
                            );
                            ui.painter()
                                .with_clip_rect(tr_.intersect(ui.clip_rect()))
                                .galley(
                                    pos2(tr_.min.x, rect.center().y - g.size().y / 2.0),
                                    g.clone(),
                                    v.text_color(),
                                );
                            let resp = if g.size().x > tr_.width() {
                                resp.on_hover_text(&ch.path)
                            } else {
                                resp
                            };
                            if resp.clicked() {
                                go = Some(k);
                            }
                        }
                    });
            });
    }
    if let Some(k) = go {
        t.current = Some(k);
        t.scroll_to = t.result.as_ref().map(|o| o.cmp.changes[k].row);
    }
    let Some(o) = &t.result else { return };
    // hai cột
    let cur_change = t.current;
    let mut clicked: Option<usize> = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(bg))
        .show(ui, |ui| {
            let row_h = (ui.fonts_mut(|f| f.row_height(font)) + 6.0).round();
            let char_w = ui.fonts_mut(|f| f.glyph_width(font, '0'));
            let full = ui.available_rect_before_wrap();
            let half = (full.width() / 2.0).floor();
            // tiêu đề hai cột
            let head_h = tk::CONTROL_H;
            let head = Rect::from_min_size(full.min, vec2(full.width(), head_h));
            ui.painter().rect_filled(head, 0.0, v.panel_fill);
            let name = |i: &Input, d: &str| i.name().unwrap_or_else(|| d.to_string());
            for (k, label) in [
                (0, name(&t.left, &tr!("cmp.left"))),
                (1, name(&t.right, &tr!("cmp.right"))),
            ] {
                let x = full.min.x + k as f32 * half + 12.0;
                ui.painter().text(
                    pos2(x, head.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(tk::TEXT_SMALL),
                    c.text_secondary,
                );
            }
            ui.painter().hline(
                head.x_range(),
                head.bottom() - 0.5,
                Stroke::new(1.0, c.stroke_divider),
            );
            ui.advance_cursor_after_rect(head);
            let mut area = egui::ScrollArea::vertical()
                .id_salt(("cmp_rows", t.id))
                .auto_shrink(false);
            if let Some(r) = t.scroll_to.take() {
                let view_h = ui.available_height();
                area = area.vertical_scroll_offset((r as f32 * row_h - view_h / 3.0).max(0.0));
            }
            area.show_rows(ui, row_h, o.cmp.rows.len(), |ui, range| {
                for k in range {
                    let row = &o.cmp.rows[k];
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                    let half = (w / 2.0).floor();
                    let ra = Rect::from_min_size(rect.min, vec2(half, row_h));
                    let rb = Rect::from_min_max(pos2(rect.min.x + half, rect.min.y), rect.max);
                    let is_cur = row.change.is_some() && row.change == cur_change;
                    let alpha = if is_cur { 0.34 } else { 0.16 };
                    let tint = |col: Color32| col.gamma_multiply(alpha);
                    match row.status {
                        Status::Removed => {
                            ui.painter().rect_filled(ra, 0.0, tint(c.danger));
                        }
                        Status::Added => {
                            ui.painter().rect_filled(rb, 0.0, tint(green(v.dark_mode)));
                        }
                        Status::Changed => {
                            ui.painter().rect_filled(ra, 0.0, tint(c.warning));
                            ui.painter().rect_filled(rb, 0.0, tint(c.warning));
                        }
                        _ => {}
                    }
                    // bên trống: kẻ chéo nhạt
                    for (side, r) in [(&row.a, ra), (&row.b, rb)] {
                        if side.is_none() && row.status != Status::Same {
                            let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                            let mut x = r.min.x - row_h;
                            while x < r.max.x {
                                p.line_segment(
                                    [pos2(x, r.max.y), pos2(x + row_h, r.min.y)],
                                    Stroke::new(1.0, c.stroke_divider.gamma_multiply(0.5)),
                                );
                                x += 8.0;
                            }
                        }
                    }
                    if is_cur {
                        ui.painter().vline(
                            rect.min.x + 1.5,
                            rect.y_range(),
                            Stroke::new(tk::STROKE_INDICATOR, v.selection.stroke.color),
                        );
                    }
                    ui.painter().vline(
                        rect.min.x + half,
                        rect.y_range(),
                        Stroke::new(1.0, c.stroke_divider),
                    );
                    let indent = row.depth as f32 * 2.0 * char_w;
                    for (side, r) in [(&row.a, ra), (&row.b, rb)] {
                        if let Some(s) = side {
                            let job = highlight::layout_job(&s.text, font.clone(), pal);
                            let g = ui.fonts_mut(|f| f.layout_job(job));
                            let clip = r.shrink2(vec2(10.0, 0.0)).intersect(ui.clip_rect());
                            ui.painter().with_clip_rect(clip).galley(
                                pos2(r.min.x + 12.0 + indent, r.center().y - g.size().y / 2.0),
                                g,
                                fg,
                            );
                        }
                    }
                    if resp.clicked() {
                        clicked = row.change;
                    }
                }
            });
        });
    if let Some(k) = clicked {
        t.current = Some(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(10), "10 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 << 20), "3.0 MB");
        w11ui::i18n::set("en");
        assert_eq!(count(8400002), "8,400,002");
        assert_eq!(count(999), "999");
    }
}
