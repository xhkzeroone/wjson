//! Xem một mảng (thường là mảng các object) thành bảng: cột là hợp các key, bấm tiêu đề để sắp
//! xếp, kéo mép tiêu đề để đổi bề rộng, xuất CSV. Chỉ các hàng đang thấy được vẽ.

use std::cmp::Ordering;

use egui::{Align2, Color32, FontId, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use w11ui::json::highlight::Palette;
use w11ui::json::{Doc, Kind};

/// Cột tối đa; số hàng xét để tìm cột.
const MAX_COLS: usize = 300;
const SCAN_ROWS: usize = 50_000;

#[derive(Default)]
pub struct TableState {
    pub array: Option<u32>,
    /// Đường dẫn (JSON Pointer) của mảng, để giữ sau khi parse lại.
    ptr: Option<String>,
    /// Người dùng chọn mảng này (không tự đổi theo nút chọn).
    pub pinned: bool,
    pub cols: Vec<String>,
    /// Có phần tử không phải object: thêm cột "giá trị".
    pub scalar: bool,
    /// Các hàng (nút con của mảng) theo thứ tự đang hiện.
    pub order: Vec<u32>,
    /// (cột, tăng dần); cột 0 = cột giá trị nếu có, rồi tới các key.
    pub sort: Option<(usize, bool)>,
    pub widths: Vec<f32>,
    pub selected: Option<u32>,
    pub scroll_to: Option<usize>,
}

/// Mảng gần nhất để hiện thành bảng, từ nút `sel` đi lên.
pub fn pick(d: &Doc, sel: Option<u32>) -> Option<u32> {
    if d.is_empty() {
        return None;
    }
    let objs =
        |a: u32| d.kind(a) == Kind::Arr && d.children(a).take(20).any(|c| d.kind(c) == Kind::Obj);
    if let Some(s) = sel.filter(|&s| (s as usize) < d.len()) {
        let mut chain = vec![s];
        chain.extend(d.ancestors(s));
        if let Some(&a) = chain.iter().find(|&&a| objs(a)) {
            return Some(a);
        }
        if let Some(&a) = chain
            .iter()
            .find(|&&a| d.kind(a) == Kind::Arr && !(d.lines && a == 0))
        {
            return Some(a);
        }
    }
    if d.kind(0) == Kind::Arr {
        return Some(0);
    }
    // mảng các object đầu tiên ở tầng 1–2
    for c in d.children(0) {
        if objs(c) {
            return Some(c);
        }
        if d.kind(c) == Kind::Obj
            && let Some(g) = d.children(c).find(|&g| objs(g))
        {
            return Some(g);
        }
    }
    None
}

#[derive(PartialEq, PartialOrd)]
enum SortKey {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Container(u32),
}

fn rank(k: &SortKey) -> u8 {
    match k {
        SortKey::Null => 0,
        SortKey::Bool(_) => 1,
        SortKey::Num(_) => 2,
        SortKey::Str(_) => 3,
        SortKey::Container(_) => 4,
    }
}

fn sort_key(d: &Doc, i: u32) -> SortKey {
    match d.kind(i) {
        Kind::Null => SortKey::Null,
        Kind::Bool => SortKey::Bool(d.raw(i) == "true"),
        Kind::Num => SortKey::Num(d.num(i).unwrap_or(0.0)),
        Kind::Str => SortKey::Str(d.str_value(i).to_lowercase()),
        _ => SortKey::Container(d.node(i).len),
    }
}

fn cmp_keys(a: &SortKey, b: &SortKey) -> Ordering {
    rank(a)
        .cmp(&rank(b))
        .then_with(|| a.partial_cmp(b).unwrap_or(Ordering::Equal))
}

impl TableState {
    pub fn set_array(&mut self, d: &Doc, a: Option<u32>) {
        self.array = a.filter(|&a| (a as usize) < d.len() && d.kind(a) == Kind::Arr);
        self.ptr = self.array.map(|a| d.pointer(a));
        self.rebuild(d);
    }

    /// Sau khi parse lại.
    pub fn on_parsed(&mut self, d: &Doc, sel: Option<u32>) {
        let a = match &self.ptr {
            Some(p) => d
                .resolve_pointer(p)
                .filter(|&a| d.kind(a) == Kind::Arr)
                .or_else(|| pick(d, sel)),
            None => pick(d, sel),
        };
        self.array = a;
        self.ptr = a.map(|a| d.pointer(a));
        let sort = self.sort;
        let old_cols = std::mem::take(&mut self.cols);
        let old_w = std::mem::take(&mut self.widths);
        self.rebuild(d);
        // giữ bề rộng cột theo tên
        for (k, c) in self.cols.iter().enumerate() {
            if let Some(j) = old_cols.iter().position(|o| o == c)
                && let (Some(w), Some(ow)) = (
                    self.widths.get_mut(k + 1 + self.scalar as usize),
                    old_w.get(j + 1 + self.scalar as usize),
                )
            {
                *w = *ow;
            }
        }
        if let Some((c, asc)) = sort
            && c < self.col_count()
        {
            self.sort_by(d, c, asc);
        }
    }

    /// Nút chọn đổi: theo nó nếu người dùng chưa ghim mảng.
    pub fn follow(&mut self, d: &Doc, sel: Option<u32>) {
        if self.pinned {
            return;
        }
        let a = pick(d, sel);
        if a != self.array {
            self.sort = None;
            self.set_array(d, a);
        }
    }

    fn rebuild(&mut self, d: &Doc) {
        self.cols.clear();
        self.scalar = false;
        self.order.clear();
        self.sort = None;
        let Some(a) = self.array else {
            self.widths.clear();
            return;
        };
        let mut seen = std::collections::HashSet::new();
        for (n, r) in d.children(a).enumerate() {
            if n < SCAN_ROWS {
                if d.kind(r) == Kind::Obj {
                    for c in d.children(r) {
                        if self.cols.len() >= MAX_COLS {
                            break;
                        }
                        if let Some(k) = d.key(c)
                            && !seen.contains(k.as_ref())
                        {
                            seen.insert(k.to_string());
                            self.cols.push(k.into_owned());
                        }
                    }
                } else {
                    self.scalar = true;
                }
            }
            self.order.push(r);
        }
        self.widths = vec![56.0; self.col_count() + 1];
    }

    /// Số cột dữ liệu (không tính cột số thứ tự).
    pub fn col_count(&self) -> usize {
        self.cols.len() + self.scalar as usize
    }

    pub fn col_name(&self, c: usize) -> String {
        if self.scalar {
            if c == 0 {
                return tr!("table.value");
            }
            return self.cols[c - 1].clone();
        }
        self.cols[c].clone()
    }

    /// Nút của ô (hàng `r`, cột dữ liệu `c`).
    pub fn cell(&self, d: &Doc, r: u32, c: usize) -> Option<u32> {
        if self.scalar {
            if c == 0 {
                return (d.kind(r) != Kind::Obj).then_some(r);
            }
            return (d.kind(r) == Kind::Obj)
                .then(|| d.member(r, &self.cols[c - 1]))
                .flatten();
        }
        (d.kind(r) == Kind::Obj)
            .then(|| d.member(r, &self.cols[c]))
            .flatten()
    }

    pub fn sort_by(&mut self, d: &Doc, c: usize, asc: bool) {
        let mut keyed: Vec<(Option<SortKey>, u32)> = self
            .order
            .iter()
            .map(|&r| (self.cell(d, r, c).map(|x| sort_key(d, x)), r))
            .collect();
        keyed.sort_by(|a, b| match (&a.0, &b.0) {
            // ô trống luôn ở cuối
            (None, None) => a.1.cmp(&b.1),
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(x), Some(y)) => {
                let o = cmp_keys(x, y);
                (if asc { o } else { o.reverse() }).then(a.1.cmp(&b.1))
            }
        });
        self.order = keyed.into_iter().map(|(_, r)| r).collect();
        self.sort = Some((c, asc));
    }

    /// Bấm tiêu đề: tăng → giảm → như tài liệu.
    pub fn toggle_sort(&mut self, d: &Doc, c: usize) {
        match self.sort {
            Some((x, true)) if x == c => self.sort_by(d, c, false),
            Some((x, false)) if x == c => {
                self.order.sort_unstable();
                self.sort = None;
            }
            _ => self.sort_by(d, c, true),
        }
    }

    /// Cuộn tới hàng chứa nút `i`.
    pub fn reveal_node(&mut self, d: &Doc, i: u32) {
        let Some(a) = self.array else { return };
        let row = std::iter::once(i)
            .chain(d.ancestors(i))
            .find(|&x| d.parent(x) == Some(a));
        if let Some(r) = row
            && let Some(k) = self.order.iter().position(|&x| x == r)
        {
            self.scroll_to = Some(k);
            self.selected = Some(i);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// CSV

fn csv_field(out: &mut String, s: &str) {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

fn cell_text(d: &Doc, i: u32) -> String {
    match d.kind(i) {
        Kind::Str => d.str_value(i).into_owned(),
        Kind::Null => String::new(),
        Kind::Num | Kind::Bool => d.raw(i).to_string(),
        _ => w11ui::json::write::write_node(d, i, w11ui::json::write::Format::minify(), 0),
    }
}

/// Bảng (theo thứ tự đang hiện) thành CSV, dòng kết thúc bằng CRLF như RFC 4180.
pub fn to_csv(d: &Doc, st: &TableState) -> String {
    let mut out = String::new();
    let n = st.col_count();
    for c in 0..n {
        if c > 0 {
            out.push(',');
        }
        csv_field(&mut out, &st.col_name(c));
    }
    out.push_str("\r\n");
    for &r in &st.order {
        for c in 0..n {
            if c > 0 {
                out.push(',');
            }
            if let Some(x) = st.cell(d, r, c) {
                csv_field(&mut out, &cell_text(d, x));
            }
        }
        out.push_str("\r\n");
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Vẽ

pub enum Event {
    Select(u32),
}

fn short(d: &Doc, i: u32) -> String {
    match d.kind(i) {
        Kind::Str => {
            let s = d.str_value(i);
            let mut t: String = s
                .chars()
                .take(200)
                .map(|c| if c == '\n' { '↵' } else { c })
                .collect();
            if s.chars().count() > 200 {
                t.push('…');
            }
            t
        }
        Kind::Obj | Kind::Arr => w11ui::json::view::preview(d, i, 60),
        _ => d.raw(i).to_string(),
    }
}

fn color(d: &Doc, i: u32, pal: &Palette, fg: Color32) -> Color32 {
    match d.kind(i) {
        Kind::Str => fg,
        Kind::Num => pal.num,
        Kind::Bool => pal.bool,
        Kind::Null => pal.null,
        _ => pal.meta,
    }
}

pub fn show(
    ui: &mut Ui,
    id: Id,
    d: &Doc,
    st: &mut TableState,
    font: &FontId,
    pal: &Palette,
    fg: Color32,
) -> Vec<Event> {
    let mut ev = vec![];
    let Some(_arr) = st.array else { return ev };
    let c = w11ui::tokens::colors(ui.visuals());
    // Table: rows 28 (taller only when the font is zoomed), column titles 22, small, text_secondary
    let row_h = (ui.fonts_mut(|f| f.row_height(font)) + 10.0)
        .round()
        .max(w11ui::tokens::ROW_H);
    let head_h = 22.0;
    let char_w = ui.fonts_mut(|f| f.glyph_width(font, '0'));
    let head_font = FontId::proportional(w11ui::tokens::TEXT_SMALL);
    let ncols = st.col_count();
    // bề rộng ban đầu theo nội dung
    if st.widths.len() != ncols + 1 {
        st.widths = vec![56.0; ncols + 1];
    }
    if st.widths.iter().skip(1).all(|w| *w == 56.0) && ncols > 0 {
        let digits = st.order.len().max(1).ilog10() as f32 + 1.0;
        st.widths[0] = (digits * char_w + 24.0).max(44.0);
        for k in 0..ncols {
            let mut chars = st.col_name(k).chars().count() + 3;
            for &r in st.order.iter().take(100) {
                if let Some(x) = st.cell(d, r, k) {
                    chars = chars.max(short(d, x).chars().count().min(48));
                }
            }
            st.widths[k + 1] = (chars as f32 * char_w + 20.0).clamp(56.0, 380.0);
        }
    }
    let total_w: f32 = st.widths.iter().sum();
    let nrows = st.order.len();
    let mut area = egui::ScrollArea::both()
        .auto_shrink(false)
        .id_salt(id.with("scroll"));
    if let Some(k) = st.scroll_to.take() {
        let y = k as f32 * row_h;
        let view_h = ui.available_height();
        let cur =
            egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(id.with("scroll")))
                .map(|s| s.clamped_offset().y);
        if !cur.is_some_and(|o| y >= o && y + 2.0 * row_h <= o + view_h) {
            area = area.vertical_scroll_offset((y - view_h / 3.0).max(0.0));
        }
    }
    let mut sort_click = None;
    let mut resize: Option<(usize, f32)> = None;
    area.show_viewport(ui, |ui, vp| {
        let content = vec2(
            total_w.max(ui.available_width()),
            head_h + nrows as f32 * row_h,
        );
        let (rect, _) = ui.allocate_exact_size(content, Sense::hover());
        let o = rect.min;
        let p = ui.painter().clone();
        let first = (((vp.min.y - head_h).max(0.0) / row_h).floor() as usize).saturating_sub(1);
        let last = ((((vp.max.y - head_h).max(0.0) / row_h).ceil() as usize) + 1).min(nrows);
        let xs: Vec<f32> = st
            .widths
            .iter()
            .scan(0.0, |acc, w| {
                let x = *acc;
                *acc += w;
                Some(x)
            })
            .collect();
        for k in first..last {
            let r = st.order[k];
            let y = o.y + head_h + k as f32 * row_h;
            let row_rect = Rect::from_min_size(pos2(o.x, y), vec2(content.x, row_h));
            let row_sel = st.selected.is_some_and(|s| s == r || d.is_within(s, r));
            if row_sel {
                p.rect_filled(row_rect, 0.0, c.accent_tint);
            } else if ui.rect_contains_pointer(row_rect) {
                p.rect_filled(row_rect, 0.0, c.subtle_hover);
            }
            p.hline(
                row_rect.x_range(),
                row_rect.bottom() - 0.5,
                Stroke::new(1.0, c.stroke_hairline),
            );
            // số thứ tự (vị trí trong mảng)
            let idx = d.node(r).idx;
            let cell0 = Rect::from_min_size(pos2(o.x + xs[0], y), vec2(st.widths[0], row_h));
            p.text(
                pos2(cell0.right() - 8.0, cell0.center().y),
                Align2::RIGHT_CENTER,
                idx.to_string(),
                font.clone(),
                pal.meta,
            );
            for col in 0..ncols {
                let cr = Rect::from_min_size(
                    pos2(o.x + xs[col + 1], y),
                    vec2(st.widths[col + 1], row_h),
                );
                if cr.right() < o.x + vp.min.x || cr.left() > o.x + vp.max.x {
                    continue;
                }
                let resp = ui.interact(cr, id.with(("cell", r, col)), Sense::click());
                let node = st.cell(d, r, col);
                if let Some(x) = node {
                    let sel = st.selected == Some(x);
                    if sel {
                        p.rect_stroke(
                            cr.shrink(1.0),
                            2.0,
                            Stroke::new(1.5, ui.visuals().selection.stroke.color),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let text = short(d, x);
                    let g = ui.painter().layout_no_wrap(
                        text.clone(),
                        font.clone(),
                        color(d, x, pal, fg),
                    );
                    let clip = cr.shrink2(vec2(8.0, 0.0));
                    let num = d.kind(x) == Kind::Num;
                    let gx = if num {
                        clip.right() - g.size().x
                    } else {
                        clip.left()
                    };
                    p.with_clip_rect(clip.intersect(p.clip_rect())).galley(
                        pos2(gx.max(clip.left()), cr.center().y - g.size().y / 2.0),
                        g.clone(),
                        fg,
                    );
                    let resp = if g.size().x > clip.width() {
                        resp.on_hover_text(text)
                    } else {
                        resp
                    };
                    if resp.clicked() {
                        st.selected = Some(x);
                        ev.push(Event::Select(x));
                    }
                } else if resp.clicked() {
                    st.selected = Some(r);
                    ev.push(Event::Select(r));
                }
            }
        }
        // tiêu đề dính ở trên
        let hy = o.y + vp.min.y;
        let head = Rect::from_min_size(pos2(o.x, hy), vec2(content.x, head_h));
        p.rect_filled(head, 0.0, ui.visuals().panel_fill);
        p.hline(
            head.x_range(),
            head.bottom() - 0.5,
            Stroke::new(1.0, c.stroke_divider),
        );
        p.text(
            pos2(o.x + st.widths[0] - 8.0, head.center().y),
            Align2::RIGHT_CENTER,
            "#",
            head_font.clone(),
            c.text_secondary,
        );
        for col in 0..ncols {
            let cr = Rect::from_min_size(
                pos2(o.x + xs[col + 1], hy),
                vec2(st.widths[col + 1], head_h),
            );
            let resp = ui.interact(cr, id.with(("head", col)), Sense::click());
            if resp.hovered() {
                p.rect_filled(cr, 0.0, c.subtle_hover);
            }
            let name = st.col_name(col);
            let clip = cr.shrink2(vec2(8.0, 0.0));
            let g = ui
                .painter()
                .layout_no_wrap(name.clone(), head_font.clone(), c.text_secondary);
            let gw = g.size().x;
            p.with_clip_rect(clip.intersect(p.clip_rect())).galley(
                pos2(clip.left(), cr.center().y - g.size().y / 2.0),
                g,
                c.text_secondary,
            );
            // sorted column: chevron 10 next to the name (up = ascending)
            if let Some((x, asc)) = st.sort
                && x == col
            {
                let cx = (clip.left() + gw + 6.0 + 5.0).min(clip.right() - 5.0);
                let (cy, h) = (cr.center().y, 2.5);
                let dy = if asc { -h } else { h };
                let stroke = Stroke::new(w11ui::tokens::icon_stroke(10.0), c.text_secondary);
                p.line_segment([pos2(cx - 4.0, cy - dy), pos2(cx, cy + dy)], stroke);
                p.line_segment([pos2(cx, cy + dy), pos2(cx + 4.0, cy - dy)], stroke);
            }
            p.vline(
                cr.left(),
                cr.y_range().shrink(4.0),
                Stroke::new(1.0, c.stroke_divider),
            );
            if resp
                .on_hover_text(tr!("table.sort_tip", c = name))
                .clicked()
            {
                sort_click = Some(col);
            }
            // mép phải: kéo để đổi bề rộng
            let edge = Rect::from_center_size(pos2(cr.right(), cr.center().y), vec2(8.0, head_h));
            let er = ui
                .interact(edge, id.with(("edge", col)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeColumn);
            if er.dragged() {
                resize = Some((col + 1, er.drag_delta().x));
            }
        }
    });
    if let Some((k, dx)) = resize {
        st.widths[k] = (st.widths[k] + dx).clamp(40.0, 1200.0);
    }
    if let Some(col) = sort_click {
        st.toggle_sort(d, col);
    }
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &str = r#"{"meta": 1, "users": [
        {"id": 2, "name": "Lan", "tags": ["a"]},
        {"id": 10, "name": "Bình, \"B\"", "city": "Huế"},
        {"id": 1, "name": "an"}
    ]}"#;

    #[test]
    fn columns_sort_and_csv() {
        let d = Doc::parse_str(USERS).unwrap();
        let mut st = TableState::default();
        st.on_parsed(&d, None);
        assert_eq!(d.path(st.array.unwrap()), "$.users");
        assert_eq!(st.cols, ["id", "name", "tags", "city"]);
        assert!(!st.scalar);
        st.toggle_sort(&d, 0);
        let ids: Vec<String> = st
            .order
            .iter()
            .map(|&r| d.raw(st.cell(&d, r, 0).unwrap()).to_string())
            .collect();
        assert_eq!(ids, ["1", "2", "10"]);
        st.toggle_sort(&d, 0);
        let ids: Vec<String> = st
            .order
            .iter()
            .map(|&r| d.raw(st.cell(&d, r, 0).unwrap()).to_string())
            .collect();
        assert_eq!(ids, ["10", "2", "1"]);
        // ô trống ở cuối, chữ không phân biệt hoa thường
        st.sort_by(&d, 3, true);
        assert_eq!(
            st.cell(&d, st.order[0], 3)
                .map(|c| d.str_value(c).into_owned()),
            Some("Huế".into())
        );
        st.sort_by(&d, 1, true);
        let names: Vec<String> = st
            .order
            .iter()
            .map(|&r| d.str_value(st.cell(&d, r, 1).unwrap()).into_owned())
            .collect();
        assert_eq!(names, ["an", "Bình, \"B\"", "Lan"]);
        st.toggle_sort(&d, 0);
        st.toggle_sort(&d, 0);
        st.toggle_sort(&d, 0);
        assert_eq!(st.sort, None);
        assert_eq!(
            to_csv(&d, &st),
            "id,name,tags,city\r\n2,Lan,\"[\"\"a\"\"]\",\r\n10,\"Bình, \"\"B\"\"\",,Huế\r\n1,an,,\r\n"
        );
    }

    #[test]
    fn scalars_and_pick() {
        let d = Doc::parse_str(r#"[1, {"a": 2}, "x"]"#).unwrap();
        let mut st = TableState::default();
        st.on_parsed(&d, None);
        assert!(st.scalar);
        assert_eq!(st.col_count(), 2);
        assert_eq!(to_csv(&d, &st), "value,a\r\n1,\r\n,2\r\nx,\r\n");
        let d = Doc::parse_str(r#"{"a": {"list": [{"x": 1}]}, "b": [1, 2]}"#).unwrap();
        assert_eq!(pick(&d, None).map(|a| d.path(a)), Some("$.a.list".into()));
        let b1 = d.resolve_path("$.b[1]").unwrap();
        assert_eq!(pick(&d, Some(b1)).map(|a| d.path(a)), Some("$.b".into()));
    }
}
