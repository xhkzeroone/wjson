//! Ô soạn văn bản JSON: chỉ dựng các dòng đang hiện (tệp hàng trăm MB vẫn mượt), số dòng,
//! gấp khối theo cấu trúc, tô màu, gạch chân lỗi, tô kết quả tìm.
//!
//! Không dùng `TextEdit` của egui: nó dựng lại cả văn bản mỗi lần sửa. Ô này tự lo con trỏ, vùng
//! chọn, bàn phím, chuột, bộ gõ (IME commit) và cuộn (vị trí cuộn tính theo dòng, nên không mất
//! chính xác ở tệp hàng triệu dòng như toạ độ f32).

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, LayoutJob};
use egui::{
    Color32, Event, FontId, Galley, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, TextFormat, Ui,
    pos2, vec2,
};
use w11ui::json::highlight::{self, Palette, State, Tok};

use crate::doc::{Document, Splice};

/// Dòng dài hơn thế này chỉ dựng phần đang thấy.
const LONG: usize = 4096;
/// Dòng dài hơn thế này (ký tự) bị cắt khi hiện.
pub const CAP: usize = 200_000;
const SCROLLBAR: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkKind {
    Hit,
    Current,
    Error,
    Warning,
}

#[derive(Clone, Debug)]
pub struct Mark {
    pub range: Range<usize>,
    pub kind: MarkKind,
    pub msg: Option<Arc<str>>,
}

pub struct Look<'a> {
    pub font: FontId,
    pub bg: Color32,
    pub fg: Color32,
    pub pal: Palette,
    /// Đã sắp xếp theo vị trí, không chồng nhau.
    pub marks: &'a [Mark],
    /// Vùng của nút đang chọn trên cây (tô nhạt).
    pub node: Option<Range<usize>>,
    pub indent: &'a str,
    pub line_numbers: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reveal {
    Cursor,
    /// Đưa dòng này vào giữa.
    Center(usize),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Drag {
    #[default]
    None,
    Select,
    VBar(f32),
    HBar(f32),
}

pub struct Ed {
    pub cursor: usize,
    pub anchor: usize,
    want_x: Option<f32>,
    /// Dòng (hàng hiện) ở đỉnh, có phần lẻ.
    pub top: f64,
    pub left: f32,
    /// Khối đang gấp: dòng đầu → dòng cuối.
    pub folded: BTreeMap<u32, u32>,
    vis: Option<Vec<u32>>,
    vis_dirty: bool,
    pub reveal: Option<Reveal>,
    pub request_focus: bool,
    pub focused: bool,
    drag: Drag,
    clicks: (f64, usize, u8),
    /// Con trỏ vừa đổi do người dùng (bấm, phím): app đồng bộ cây.
    pub user_moved: bool,
    view_rows: usize,
    pub rect: Rect,
    /// Show the minimap (View › Minimap, set by the app each frame).
    pub minimap: bool,
    map_drag: w11ui::minimap::Drag,
}

impl Default for Ed {
    fn default() -> Self {
        Ed {
            cursor: 0,
            anchor: 0,
            want_x: None,
            top: 0.0,
            left: 0.0,
            folded: BTreeMap::new(),
            vis: None,
            vis_dirty: false,
            reveal: None,
            request_focus: false,
            focused: false,
            drag: Drag::None,
            clicks: (0.0, 0, 0),
            user_moved: false,
            view_rows: 0,
            rect: Rect::NOTHING,
            minimap: false,
            map_drag: Default::default(),
        }
    }
}

fn fmt(font: &FontId, color: Color32) -> TextFormat {
    TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    }
}

/// Một dòng đã dựng (hoặc một khúc của dòng dài).
struct LineLayout {
    /// Byte (tuyệt đối) đầu và cuối khúc.
    b0: usize,
    b1: usize,
    /// x (trong nội dung, chưa trừ cuộn) của đầu khúc.
    x0: f32,
    galley: Arc<Galley>,
    /// Byte đầu các ký tự trong khúc (tương đối), để đổi byte ↔ ký tự.
    chars: Vec<u32>,
    /// Phần "⋯ }" của dòng gấp: x bắt đầu.
    fold_x: Option<f32>,
}

impl LineLayout {
    fn char_of(&self, abs: usize) -> usize {
        let rel = abs.saturating_sub(self.b0) as u32;
        self.chars.partition_point(|&c| c < rel)
    }

    fn x_of(&self, abs: usize) -> f32 {
        if abs < self.b0 {
            return self.x0;
        }
        let c = self.char_of(abs.min(self.b1));
        self.x0 + self.galley.pos_from_cursor(CCursor::new(c)).min.x
    }

    fn byte_at(&self, x: f32) -> usize {
        if let Some(fx) = self.fold_x
            && x >= fx
        {
            return self.b1;
        }
        let c = self.galley.cursor_from_pos(vec2(x - self.x0, 0.0)).index.0;
        let c = c.min(self.chars.len());
        self.b0 + self.chars.get(c).map_or(self.b1 - self.b0, |v| *v as usize)
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn prev_char(t: &str, i: usize) -> usize {
    if i == 0 {
        return 0;
    }
    let mut j = i - 1;
    while j > 0 && !t.is_char_boundary(j) {
        j -= 1;
    }
    j
}

fn next_char(t: &str, i: usize) -> usize {
    if i >= t.len() {
        return t.len();
    }
    let mut j = i + 1;
    while j < t.len() && !t.is_char_boundary(j) {
        j += 1;
    }
    j
}

fn word_left(t: &str, i: usize) -> usize {
    let mut j = i;
    while j > 0 {
        let p = prev_char(t, j);
        if !t[p..j].chars().all(char::is_whitespace) {
            break;
        }
        j = p;
    }
    if j == 0 {
        return 0;
    }
    let p = prev_char(t, j);
    let w = t[p..j].chars().all(is_word);
    if !w {
        return p;
    }
    while j > 0 {
        let p = prev_char(t, j);
        if !t[p..j].chars().all(is_word) {
            break;
        }
        j = p;
    }
    j
}

fn word_right(t: &str, i: usize) -> usize {
    let mut j = i;
    while j < t.len() {
        let n = next_char(t, j);
        if !t[j..n].chars().all(char::is_whitespace) {
            break;
        }
        j = n;
    }
    if j >= t.len() {
        return t.len();
    }
    let n = next_char(t, j);
    if !t[j..n].chars().all(is_word) {
        return n;
    }
    while j < t.len() {
        let n = next_char(t, j);
        if !t[j..n].chars().all(is_word) {
            break;
        }
        j = n;
    }
    j
}

/// Từ quanh byte `i` (nhấp đúp): chữ, hoặc cả chuỗi nếu trong chuỗi ngắn.
fn word_at(t: &str, i: usize) -> Range<usize> {
    let mut a = i.min(t.len());
    let mut b = a;
    while a > 0 {
        let p = prev_char(t, a);
        if !t[p..a].chars().all(is_word) {
            break;
        }
        a = p;
    }
    while b < t.len() {
        let n = next_char(t, b);
        if !t[b..n].chars().all(is_word) {
            break;
        }
        b = n;
    }
    if a == b {
        b = next_char(t, b);
    }
    a..b
}

/// The helpers above on the document: on the text around `i` (a window of a few KB).
fn prev_char_d(doc: &Document, i: usize) -> usize {
    let (t, b) = doc.near(i);
    b + prev_char(&t, i - b)
}

fn next_char_d(doc: &Document, i: usize) -> usize {
    let (t, b) = doc.near(i);
    b + next_char(&t, (i - b).min(t.len()))
}

fn word_left_d(doc: &Document, i: usize) -> usize {
    let (t, b) = doc.near(i);
    b + word_left(&t, i - b)
}

fn word_right_d(doc: &Document, i: usize) -> usize {
    let (t, b) = doc.near(i);
    b + word_right(&t, (i - b).min(t.len()))
}

fn word_at_d(doc: &Document, i: usize) -> Range<usize> {
    let (t, b) = doc.near(i);
    let r = word_at(&t, (i - b).min(t.len()));
    b + r.start..b + r.end
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
}

impl Ed {
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn set_cursor(&mut self, c: usize, a: usize) {
        self.cursor = c;
        self.anchor = a;
        self.want_x = None;
    }

    /// Văn bản đã đổi ở dòng `line`: bỏ `removed` dòng, thêm `added` dòng. Dời các khối gấp.
    pub fn on_lines_changed(&mut self, line: usize, removed: usize, added: usize) {
        if self.folded.is_empty() {
            return;
        }
        let delta = added as i64 - removed as i64;
        let old = std::mem::take(&mut self.folded);
        for (s, e) in old {
            let (s, e) = (s as usize, e as usize);
            if s > line + removed {
                self.folded
                    .insert((s as i64 + delta) as u32, (e as i64 + delta) as u32);
            } else if s >= line && s <= line + removed {
                // dòng gấp bị sửa: mở ra
            } else if e < line {
                self.folded.insert(s as u32, e as u32);
            } else if e >= line + removed {
                self.folded
                    .insert(s as u32, (e as i64 + delta).max(s as i64 + 1) as u32);
            }
        }
        self.vis_dirty = true;
    }

    pub fn clear_folds(&mut self) {
        self.folded.clear();
        self.vis_dirty = true;
    }

    /// Gấp mọi khối sâu từ `depth` trở lên (0 = gấp hết trừ gốc).
    pub fn fold_all(&mut self, doc: &Document) {
        self.folded.clear();
        if let Some(p) = doc.parsed.as_ref() {
            for (k, &(s, e)) in p.folds.iter().enumerate() {
                if k == 0 && s == 0 {
                    continue;
                }
                self.folded.insert(s, e);
            }
        }
        self.vis_dirty = true;
        self.ensure_visible(doc, self.cursor);
    }

    pub fn toggle_fold(&mut self, doc: &Document, line: usize) {
        if self.folded.remove(&(line as u32)).is_none()
            && let Some(&(s, e)) = doc.folds().iter().find(|f| f.0 as usize == line)
        {
            self.folded.insert(s, e);
            // con trỏ trong khối vừa gấp: lên dòng đầu
            let cl = doc.line_of(self.cursor);
            if cl > s as usize && cl <= e as usize {
                let r = doc.line_range(s as usize);
                self.set_cursor(r.end, r.end);
            }
        }
        self.vis_dirty = true;
    }

    fn rebuild_vis(&mut self, n_lines: usize) {
        self.vis_dirty = false;
        if self.folded.is_empty() {
            self.vis = None;
            return;
        }
        let mut v = Vec::with_capacity(n_lines);
        let mut l = 0u32;
        for (&s, &e) in &self.folded {
            if (s as usize) >= n_lines || s < l {
                continue;
            }
            v.extend(l..=s);
            l = e + 1;
        }
        if (l as usize) < n_lines {
            v.extend(l..n_lines as u32);
        }
        self.vis = Some(v);
    }

    fn rows(&self, n_lines: usize) -> usize {
        self.vis.as_ref().map_or(n_lines, |v| v.len())
    }

    fn row_line(&self, r: usize) -> usize {
        self.vis
            .as_ref()
            .map_or(r, |v| v.get(r).copied().unwrap_or(0) as usize)
    }

    fn line_row(&self, l: usize) -> usize {
        match &self.vis {
            None => l,
            Some(v) => match v.binary_search(&(l as u32)) {
                Ok(r) => r,
                Err(r) => r.saturating_sub(1),
            },
        }
    }

    /// Mở các khối gấp đang che dòng của byte `off`.
    pub fn ensure_visible(&mut self, doc: &Document, off: usize) {
        let l = doc.line_of(off) as u32;
        let hide: Vec<u32> = self
            .folded
            .iter()
            .filter(|&(&s, &e)| l > s && l <= e)
            .map(|(&s, _)| s)
            .collect();
        if !hide.is_empty() {
            for s in hide {
                self.folded.remove(&s);
            }
            self.vis_dirty = true;
        }
    }

    /// Chọn khoảng `r` và cuộn tới (giữa màn hình).
    pub fn select_range(&mut self, doc: &Document, r: Range<usize>, focus: bool) {
        self.ensure_visible(doc, r.start);
        self.anchor = r.start;
        self.cursor = r.end;
        self.want_x = None;
        self.reveal = Some(Reveal::Center(doc.line_of(r.start)));
        if focus {
            self.request_focus = true;
        }
    }

    pub fn goto(&mut self, doc: &Document, off: usize) {
        let off = off.min(doc.len());
        self.ensure_visible(doc, off);
        self.set_cursor(off, off);
        self.reveal = Some(Reveal::Center(doc.line_of(off)));
    }

    fn layout(
        &self,
        ui: &Ui,
        doc: &Document,
        look: &Look,
        line: usize,
        char_w: f32,
        view_w: f32,
    ) -> LineLayout {
        let r = doc.line_range(line);
        let mut end = r.end;
        if end > r.start && doc.byte(end - 1) == b'\r' {
            end -= 1;
        }
        let (b0, b1, x0) = if end - r.start > LONG {
            // chỉ phần đang thấy (coi mỗi ký tự rộng char_w), tìm theo ký tự trên rope
            let c0 = ((self.left / char_w) as usize).saturating_sub(40);
            let c1 = (c0 + (view_w / char_w) as usize + 80).min(CAP);
            let b0 = doc.chars_after(r.start, c0, end);
            let (b0, c0) = if b0 >= end { (r.start, 0) } else { (b0, c0) };
            (b0, doc.chars_after(r.start, c1, end), c0 as f32 * char_w)
        } else {
            (r.start, end, 0.0)
        };
        let slice_s = doc.slice(b0..b1);
        let slice = slice_s.as_ref();
        // trạng thái đầu khúc: trong comment khối / trong chuỗi
        let mut st = State::Normal;
        if let Some(p) = doc
            .parsed
            .as_ref()
            .filter(|p| p.generation == doc.generation)
        {
            let d = &p.doc;
            let k = d.comments.partition_point(|c| (c.1 as usize) <= b0);
            if d.comments.get(k).is_some_and(|c| (c.0 as usize) < b0) {
                st = State::BlockComment;
            } else if b0 > r.start {
                let n = d.node_at(b0);
                let nd = d.node(n);
                if nd.kind == w11ui::json::Kind::Str
                    && (nd.start as usize) < b0
                    && b0 < nd.end as usize
                {
                    st = State::Str {
                        quote: doc.byte(nd.start as usize),
                        key: false,
                    };
                } else if let Some(ks) = d.key_span(n)
                    && ks.start < b0
                    && b0 < ks.end
                {
                    st = State::Str {
                        quote: doc.byte(ks.start),
                        key: true,
                    };
                }
            }
        }
        let mut toks = vec![];
        highlight::tokens(slice, st, &mut toks);
        let mut job = LayoutJob::default();
        for (tr, t) in toks {
            let col = if t == Tok::Punct || t == Tok::Space {
                look.fg
            } else {
                look.pal.of(t)
            };
            job.append(&slice[tr], 0.0, fmt(&look.font, col));
        }
        let chars: Vec<u32> = slice.char_indices().map(|(i, _)| i as u32).collect();
        // dòng gấp: "⋯" và chữ của dòng đóng
        let mut fold_x = None;
        let mut fold_tail = None;
        if let Some(&e) = self.folded.get(&(line as u32)) {
            let er = doc.line_range(e as usize);
            let tail = doc.line_head(er).trim().to_string();
            fold_tail = Some(tail);
        }
        if let Some(tail) = fold_tail {
            let g = ui.fonts_mut(|f| f.layout_job(job.clone()));
            fold_x = Some(x0 + g.size().x);
            job.append(" ⋯ ", 0.0, fmt(&look.font, look.pal.meta));
            job.append(&tail, 0.0, fmt(&look.font, look.fg));
        }
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        LineLayout {
            b0,
            b1,
            x0,
            galley,
            chars,
            fold_x,
        }
    }

    /// Vẽ và xử lý nhập. Trả `true` nếu văn bản đã đổi.
    pub fn ui(&mut self, ui: &mut Ui, id: Id, doc: &mut Document, look: &Look) -> bool {
        let rect = ui.available_rect_before_wrap();
        self.rect = rect;
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        ui.allocate_rect(rect, Sense::hover());
        let font = look.font.clone();
        let row_h = (ui.fonts_mut(|f| f.row_height(&font)) * 1.3).round();
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let n_lines = doc.line_count();
        let digits = n_lines.max(1).ilog10() as usize + 1;
        let fold_w = 16.0;
        let gutter = if look.line_numbers {
            12.0 + digits.max(2) as f32 * char_w + 8.0 + fold_w
        } else {
            8.0 + fold_w
        };
        // the minimap between the text and the scroll bar (not when the editor is too narrow)
        let map_w = if self.minimap && rect.width() > gutter + 300.0 {
            w11ui::minimap::WIDTH + 4.0
        } else {
            0.0
        };
        let text_rect = Rect::from_min_max(
            pos2(rect.left() + gutter, rect.top()),
            pos2(rect.right() - SCROLLBAR - map_w, rect.bottom() - SCROLLBAR),
        );
        let map_rect = Rect::from_min_max(
            pos2(rect.right() - SCROLLBAR - w11ui::minimap::WIDTH, rect.top()),
            pos2(rect.right() - SCROLLBAR, rect.bottom() - SCROLLBAR),
        );
        let view_w = text_rect.width().max(10.0);
        self.view_rows = ((text_rect.height() / row_h) as usize).max(1);
        if self.vis_dirty
            || self
                .vis
                .as_ref()
                .is_some_and(|v| v.last().is_some_and(|l| *l as usize >= n_lines))
        {
            self.rebuild_vis(n_lines);
        }
        self.cursor = self.cursor.min(doc.len());
        self.anchor = self.anchor.min(doc.len());

        if self.request_focus {
            self.request_focus = false;
            resp.request_focus();
        }
        self.focused = resp.has_focus();
        self.user_moved = false;
        let mut changed = false;
        if self.focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
            changed |= self.keyboard(ui, doc, look, char_w, view_w);
        }

        // chuột
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let now = ui.input(|i| i.time);
        let vbar = Rect::from_min_max(
            pos2(rect.right() - SCROLLBAR, rect.top()),
            pos2(rect.right(), rect.bottom() - SCROLLBAR),
        );
        let hbar = Rect::from_min_max(
            pos2(text_rect.left(), rect.bottom() - SCROLLBAR),
            pos2(rect.right() - SCROLLBAR, rect.bottom()),
        );
        let rows = self.rows(n_lines);
        let content_w = (doc.max_line.min(CAP) as f32 + 4.0) * char_w;
        if resp.drag_started() || resp.clicked() || resp.double_clicked() || resp.triple_clicked() {
            resp.request_focus();
        }
        if let Some(p) = pointer.filter(|_| {
            resp.drag_started()
                || resp.is_pointer_button_down_on()
                    && self.drag == Drag::None
                    && ui.input(|i| i.pointer.primary_pressed())
        }) {
            if map_w > 0.0 && map_rect.contains(p) {
                // the minimap's
            } else if vbar.contains(p) {
                self.drag = Drag::VBar(p.y);
            } else if hbar.contains(p) && content_w > view_w {
                self.drag = Drag::HBar(p.x);
            } else if p.x < text_rect.left() {
                // rãnh: mũi tên gấp, hoặc chọn cả dòng
                let r = (self.top + ((p.y - rect.top()) / row_h) as f64) as usize;
                if r < rows {
                    let l = self.row_line(r);
                    if p.x >= text_rect.left() - fold_w - 2.0
                        && doc.folds().iter().any(|f| f.0 as usize == l)
                    {
                        self.toggle_fold(doc, l);
                    } else {
                        let lr = doc.line_range(l);
                        let end = (lr.end + 1).min(doc.len());
                        self.set_cursor(end, lr.start);
                        self.user_moved = true;
                    }
                }
            } else if let Some(off) = self.hit(ui, doc, look, p, text_rect, row_h, char_w, view_w) {
                let shift = ui.input(|i| i.modifiers.shift);
                // nhấp đôi / ba
                let same = (now - self.clicks.0) < 0.4 && self.clicks.1.abs_diff(off) <= 1;
                let count = if same { (self.clicks.2 % 3) + 1 } else { 1 };
                self.clicks = (now, off, count);
                match count {
                    2 => {
                        let w = word_at_d(doc, off);
                        self.set_cursor(w.end, w.start);
                    }
                    3 => {
                        let lr = doc.line_range(doc.line_of(off));
                        self.set_cursor((lr.end + 1).min(doc.len()), lr.start);
                    }
                    _ => {
                        if shift {
                            self.cursor = off;
                        } else {
                            self.set_cursor(off, off);
                        }
                    }
                }
                self.drag = Drag::Select;
                self.user_moved = true;
            }
        }
        if resp.dragged()
            && let Some(p) = pointer
        {
            match self.drag {
                Drag::Select => {
                    if let Some(off) = self.hit(ui, doc, look, p, text_rect, row_h, char_w, view_w)
                    {
                        if self.clicks.2 <= 1 {
                            self.cursor = off;
                        }
                        self.user_moved = true;
                    }
                    // kéo ra ngoài: cuộn
                    if p.y < text_rect.top() {
                        self.top -= 1.0;
                    } else if p.y > text_rect.bottom() {
                        self.top += 1.0;
                    }
                    if p.x > text_rect.right() {
                        self.left += char_w * 2.0;
                    } else if p.x < text_rect.left() && self.left > 0.0 {
                        self.left = (self.left - char_w * 2.0).max(0.0);
                    }
                }
                Drag::VBar(y0) => {
                    let track = vbar.height();
                    let per_px = rows as f64 / track.max(1.0) as f64;
                    self.top += (p.y - y0) as f64 * per_px;
                    self.drag = Drag::VBar(p.y);
                }
                Drag::HBar(x0) => {
                    let per_px = content_w / hbar.width().max(1.0);
                    self.left += (p.x - x0) * per_px;
                    self.drag = Drag::HBar(p.x);
                }
                Drag::None => {}
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag = Drag::None;
        }
        // bánh xe
        if ui.rect_contains_pointer(rect) {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d.y != 0.0 {
                self.top -= (d.y / row_h) as f64;
            }
            if d.x != 0.0 {
                self.left -= d.x;
            }
        }

        // con trỏ vào khung
        if let Some(rv) = self.reveal.take() {
            match rv {
                Reveal::Cursor => {
                    let r = self.line_row(doc.line_of(self.cursor)) as f64;
                    if r < self.top {
                        self.top = r;
                    } else if r + 1.0 > self.top + self.view_rows as f64 {
                        self.top = r + 1.0 - self.view_rows as f64;
                    }
                }
                Reveal::Center(l) => {
                    let r = self.line_row(l) as f64;
                    if r < self.top || r + 1.0 > self.top + self.view_rows as f64 {
                        self.top = (r - self.view_rows as f64 / 3.0).max(0.0);
                    }
                }
            }
            let l = doc.line_of(self.cursor);
            let lay = self.layout(ui, doc, look, l, char_w, view_w);
            let x = lay.x_of(self.cursor);
            if x < self.left {
                self.left = (x - char_w * 4.0).max(0.0);
            } else if x > self.left + view_w - char_w * 2.0 {
                self.left = x - view_w + char_w * 8.0;
            }
        }
        let max_top = (rows as f64 - (self.view_rows as f64 / 2.0)).max(0.0);
        self.top = self.top.clamp(0.0, max_top);
        self.left = self.left.clamp(0.0, (content_w - view_w * 0.5).max(0.0));

        // ---- vẽ
        let painter = ui.painter_at(rect);
        let c = w11ui::tokens::colors(ui.visuals());
        painter.rect_filled(rect, 0.0, look.bg);
        let dark = w11ui::colortheme::is_dark(look.bg);
        // selected text: accent_tint (translucent, so it works on any background colour chosen)
        let sel_col = c.accent_tint;
        let cur_line_col = if dark {
            Color32::from_white_alpha(10)
        } else {
            Color32::from_black_alpha(10)
        };
        let num_col = look.fg.gamma_multiply(0.45);
        let num_cur = look.fg.gamma_multiply(0.85);
        let first = self.top.floor() as usize;
        let frac = (self.top - first as f64) as f32;
        let sel = self.selection();
        let cursor_line = doc.line_of(self.cursor);
        let folds = doc.folds();
        let text_clip = Rect::from_min_max(
            text_rect.min,
            pos2(text_rect.max.x, rect.bottom() - SCROLLBAR),
        );
        let tp = ui.painter_at(text_clip);
        let mut hover_msg: Option<Arc<str>> = None;
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|p| text_rect.contains(*p));
        for k in 0..=self.view_rows + 1 {
            let r = first + k;
            if r >= rows {
                break;
            }
            let line = self.row_line(r);
            let y = text_rect.top() + (k as f32 - frac) * row_h;
            let row_rect = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), row_h));
            if line == cursor_line && self.focused {
                painter.rect_filled(
                    Rect::from_min_max(pos2(rect.left(), y), pos2(text_rect.right(), y + row_h)),
                    0.0,
                    cur_line_col,
                );
            }
            let lay = self.layout(ui, doc, look, line, char_w, view_w);
            let ox = text_rect.left() - self.left;
            let ty = y + (row_h - lay.galley.size().y) / 2.0;
            // vùng nút đang chọn
            if let Some(nr) = &look.node {
                let lr = doc.line_range(line);
                if nr.start <= lr.end && nr.end > lr.start {
                    let a = lay.x_of(nr.start.max(lay.b0));
                    let b = if nr.end > lay.b1 {
                        lay.x0 + lay.galley.size().x + char_w
                    } else {
                        lay.x_of(nr.end)
                    };
                    let w = c.accent.gamma_multiply(0.10);
                    tp.rect_filled(
                        Rect::from_min_max(pos2(ox + a, y), pos2(ox + b, y + row_h)),
                        0.0,
                        w,
                    );
                }
            }
            // kết quả tìm, lỗi
            let lr = doc.line_range(line);
            let from = look.marks.partition_point(|m| m.range.end <= lr.start);
            for m in &look.marks[from..] {
                if m.range.start > lr.end.max(lr.start + 1) {
                    break;
                }
                let a = ox + lay.x_of(m.range.start.max(lay.b0));
                let mut b = ox + lay.x_of(m.range.end.min(lay.b1));
                if b - a < char_w {
                    b = a + char_w;
                }
                match m.kind {
                    MarkKind::Hit | MarkKind::Current => {
                        let col = c.warning.gamma_multiply(if m.kind == MarkKind::Current {
                            0.55
                        } else {
                            0.25
                        });
                        tp.rect_filled(
                            Rect::from_min_max(pos2(a, y + 1.0), pos2(b, y + row_h - 1.0)),
                            2.0,
                            col,
                        );
                    }
                    MarkKind::Error | MarkKind::Warning => {
                        let col = if m.kind == MarkKind::Error {
                            c.danger
                        } else {
                            c.warning
                        };
                        w11ui::json::view::squiggle(&tp, a, b, ty + lay.galley.size().y - 1.0, col);
                        if let Some(h) = hover
                            && h.y >= y
                            && h.y < y + row_h
                            && h.x >= a
                            && h.x <= b
                        {
                            hover_msg = m.msg.clone();
                        }
                    }
                }
            }
            // vùng chọn
            if sel.start != sel.end && sel.start <= lr.end && sel.end > lr.start {
                let a = ox + lay.x_of(sel.start.max(lay.b0));
                let b = if sel.end > lr.end {
                    ox + lay.x_of(lay.b1) + char_w * 0.6
                } else {
                    ox + lay.x_of(sel.end.min(lay.b1))
                };
                tp.rect_filled(
                    Rect::from_min_max(pos2(a, y), pos2(b, y + row_h)),
                    0.0,
                    sel_col,
                );
            }
            tp.galley(pos2(ox + lay.x0, ty), lay.galley.clone(), look.fg);
            if let Some(fx) = lay.fold_x {
                let chip = Rect::from_min_size(
                    pos2(ox + fx + char_w * 0.4, y + 3.0),
                    vec2(char_w * 2.2, row_h - 6.0),
                );
                tp.rect_stroke(
                    chip,
                    3.0,
                    Stroke::new(1.0, look.pal.meta.gamma_multiply(0.6)),
                    egui::StrokeKind::Inside,
                );
            }
            // con trỏ
            if self.focused
                && line == cursor_line
                && self.cursor >= lay.b0.min(lr.start)
                && self.cursor <= lay.b1.max(lr.end)
            {
                let x = ox + lay.x_of(self.cursor);
                tp.line_segment(
                    [pos2(x, y + 2.0), pos2(x, y + row_h - 2.0)],
                    Stroke::new(1.5, look.fg),
                );
                ui.output_mut(|o| {
                    let r = Rect::from_min_size(pos2(x, y), vec2(2.0, row_h));
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect,
                        cursor_rect: r,
                        should_interrupt_composition: false,
                    });
                });
            }
            // rãnh: số dòng, mũi tên gấp
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(rect.left(), y),
                    pos2(text_rect.left() - 2.0, y + row_h),
                ),
                0.0,
                look.bg,
            );
            if look.line_numbers {
                let nc = if line == cursor_line {
                    num_cur
                } else {
                    num_col
                };
                painter.text(
                    pos2(text_rect.left() - fold_w - 8.0, row_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    (line + 1).to_string(),
                    font.clone(),
                    nc,
                );
            }
            let has_fold = folds.binary_search_by_key(&(line as u32), |f| f.0).is_ok();
            let is_folded = self.folded.contains_key(&(line as u32));
            if has_fold || is_folded {
                let cr = Rect::from_center_size(
                    pos2(text_rect.left() - fold_w / 2.0 - 2.0, row_rect.center().y),
                    vec2(10.0, 10.0),
                );
                let gutter_hover = hover.is_none()
                    && ui.rect_contains_pointer(Rect::from_min_max(
                        rect.min,
                        pos2(text_rect.left(), rect.bottom()),
                    ));
                if is_folded || gutter_hover {
                    let ic = if is_folded {
                        w11ui::icons::Icon::ChevronRight
                    } else {
                        w11ui::icons::Icon::ChevronDown
                    };
                    w11ui::icons::paint(&painter, cr, ic, look.fg.gamma_multiply(0.7));
                }
            }
        }
        if let Some(m) = hover_msg {
            resp.clone().on_hover_text(m.to_string());
        }
        if ui.rect_contains_pointer(text_rect) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }

        // minimap
        if map_w > 0.0 {
            let marks = [
                c.warning.gamma_multiply(0.6),
                c.warning,
                c.danger,
                c.warning.gamma_multiply(0.8),
            ];
            let view = w11ui::minimap::View { first: self.top as f32, count: self.view_rows as f32 };
            let mut src = MapSrc { ed: self, doc, look, rows, marks, first: 0, pre: vec![] };
            src.prepare(w11ui::minimap::lines_needed(map_rect.height(), &view, rows));
            let mut drag = self.map_drag;
            let go = w11ui::minimap::show(ui, map_rect, &src, &view, &mut drag, look.fg, look.bg);
            self.map_drag = drag;
            if let Some(r) = go {
                self.top = (r as f64).clamp(0.0, max_top);
                ui.ctx().request_repaint();
            }
        }

        // thanh cuộn
        let bar_col = c.text_secondary.gamma_multiply(0.45);
        if rows > self.view_rows {
            let track = vbar.shrink2(vec2(2.0, 2.0));
            let h = (track.height() * self.view_rows as f32 / rows as f32).max(24.0);
            let t = (self.top / max_top.max(1.0)) as f32;
            let y = track.top() + (track.height() - h) * t.clamp(0.0, 1.0);
            painter.rect_filled(
                Rect::from_min_size(pos2(track.left(), y), vec2(track.width(), h)),
                3.0,
                bar_col,
            );
        }
        if content_w > view_w {
            let track = hbar.shrink2(vec2(2.0, 2.0));
            let w = (track.width() * view_w / content_w).max(24.0);
            let t = self.left / (content_w - view_w * 0.5).max(1.0);
            let x = track.left() + (track.width() - w) * t.clamp(0.0, 1.0);
            painter.rect_filled(
                Rect::from_min_size(pos2(x, track.top()), vec2(w, track.height())),
                3.0,
                bar_col,
            );
        }
        if changed {
            ui.ctx().request_repaint();
        }
        changed
    }

    /// Byte dưới điểm `p`.
    #[allow(clippy::too_many_arguments)]
    fn hit(
        &self,
        ui: &Ui,
        doc: &Document,
        look: &Look,
        p: Pos2,
        text_rect: Rect,
        row_h: f32,
        char_w: f32,
        view_w: f32,
    ) -> Option<usize> {
        let rows = self.rows(doc.line_count());
        let r = (self.top + ((p.y - text_rect.top()) / row_h) as f64).max(0.0) as usize;
        let r = r.min(rows.saturating_sub(1));
        let line = self.row_line(r);
        let lay = self.layout(ui, doc, look, line, char_w, view_w);
        let x = p.x - text_rect.left() + self.left;
        Some(lay.byte_at(x))
    }

    fn replace(&mut self, doc: &mut Document, r: Range<usize>, ins: String, typing: bool) {
        let before = (self.cursor, self.anchor);
        let del = doc.slice(r.clone()).into_owned();
        let l0 = doc.line_of(r.start);
        let removed = del.bytes().filter(|b| *b == b'\n').count();
        let added = ins.bytes().filter(|b| *b == b'\n').count();
        let end = r.start + ins.len();
        doc.edit(
            vec![Splice {
                at: r.start,
                del,
                ins,
            }],
            before,
            (end, end),
            typing,
        );
        self.on_lines_changed(l0, removed, added);
        self.set_cursor(end, end);
    }

    fn keyboard(
        &mut self,
        ui: &Ui,
        doc: &mut Document,
        look: &Look,
        char_w: f32,
        view_w: f32,
    ) -> bool {
        let events = ui.input(|i| i.events.clone());
        let mut changed = false;
        for e in events {
            match e {
                Event::Text(t) | Event::Ime(egui::ImeEvent::Commit(t)) => {
                    if t.is_empty() || t.chars().any(|c| c.is_control() && c != '\t') {
                        continue;
                    }
                    let sel = self.selection();
                    // gõ dấu đóng ở dòng chỉ có khoảng trắng: lùi một cấp
                    if (t == "}" || t == "]") && sel.is_empty() {
                        let lr = doc.line_range(doc.line_of(self.cursor));
                        let before = doc.slice(lr.start.max(self.cursor.saturating_sub(crate::doc::NEAR))..self.cursor);
                        let before = before.as_ref();
                        if !before.is_empty()
                            && before.trim().is_empty()
                            && before.ends_with(look.indent)
                        {
                            let r = self.cursor - look.indent.len()..self.cursor;
                            self.replace(doc, r, t, true);
                            changed = true;
                            continue;
                        }
                    }
                    self.replace(doc, sel, t, true);
                    changed = true;
                }
                Event::Paste(t) => {
                    let sel = self.selection();
                    self.replace(doc, sel, t.replace("\r\n", "\n"), false);
                    changed = true;
                }
                Event::Copy => {
                    let s = self.selection();
                    if !s.is_empty() {
                        ui.ctx().copy_text(doc.slice(s).into_owned());
                    }
                }
                Event::Cut => {
                    let s = self.selection();
                    if !s.is_empty() {
                        ui.ctx().copy_text(doc.slice(s.clone()).into_owned());
                        self.replace(doc, s, String::new(), false);
                        changed = true;
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    changed |= self.key(ui, doc, look, key, modifiers, char_w, view_w);
                }
                _ => {}
            }
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn key(
        &mut self,
        ui: &Ui,
        doc: &mut Document,
        look: &Look,
        key: Key,
        m: Modifiers,
        char_w: f32,
        view_w: f32,
    ) -> bool {
        let text_len = doc.len();
        let shift = m.shift;
        let cmd = m.command;
        let mut moved: Option<usize> = None;
        let mut keep_x = false;
        let cur = self.cursor;
        match key {
            Key::ArrowLeft => {
                let s = self.selection();
                moved = Some(if !shift && !s.is_empty() {
                    s.start
                } else if cmd {
                    word_left_d(doc, cur)
                } else {
                    prev_char_d(doc, cur)
                });
            }
            Key::ArrowRight => {
                let s = self.selection();
                moved = Some(if !shift && !s.is_empty() {
                    s.end
                } else if cmd {
                    word_right_d(doc, cur)
                } else {
                    next_char_d(doc, cur)
                });
            }
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown => {
                if cmd && matches!(key, Key::ArrowUp | Key::ArrowDown) {
                    self.top += if key == Key::ArrowUp { -1.0 } else { 1.0 };
                    return false;
                }
                let n = doc.line_count();
                let row = self.line_row(doc.line_of(cur)) as i64;
                let step = match key {
                    Key::ArrowUp => -1,
                    Key::ArrowDown => 1,
                    Key::PageUp => -(self.view_rows as i64 - 1).max(1),
                    _ => (self.view_rows as i64 - 1).max(1),
                };
                let target = (row + step).clamp(0, self.rows(n) as i64 - 1) as usize;
                let x = match self.want_x {
                    Some(x) => x,
                    None => {
                        let lay = self.layout(ui, doc, look, doc.line_of(cur), char_w, view_w);
                        lay.x_of(cur)
                    }
                };
                if matches!(key, Key::PageUp | Key::PageDown) {
                    self.top += step as f64;
                }
                let lay = self.layout(ui, doc, look, self.row_line(target), char_w, view_w);
                let off = if target as i64 == row {
                    if step < 0 { 0 } else { text_len }
                } else {
                    lay.byte_at(x)
                };
                moved = Some(off);
                self.want_x = Some(x);
                keep_x = true;
            }
            Key::Home => {
                if cmd {
                    moved = Some(0);
                } else {
                    let lr = doc.line_range(doc.line_of(cur));
                    let ind = lr.start + leading_ws(&doc.line_head(lr.clone())).len();
                    moved = Some(if cur == ind { lr.start } else { ind });
                }
            }
            Key::End => {
                moved = Some(if cmd {
                    text_len
                } else {
                    let l = doc.line_of(cur);
                    match self.folded.get(&(l as u32)) {
                        Some(&e) => doc.line_range(e as usize).end,
                        None => doc.line_range(l).end,
                    }
                });
            }
            Key::A if cmd => {
                self.anchor = 0;
                self.cursor = text_len;
                self.user_moved = true;
                return false;
            }
            Key::Z if cmd => {
                let r = if shift { doc.redo() } else { doc.undo() };
                if let Some((c, a)) = r {
                    self.clear_folds();
                    self.set_cursor(c.min(doc.len()), a.min(doc.len()));
                    self.reveal = Some(Reveal::Cursor);
                    return true;
                }
                return false;
            }
            Key::Y if cmd => {
                if let Some((c, a)) = doc.redo() {
                    self.clear_folds();
                    self.set_cursor(c.min(doc.len()), a.min(doc.len()));
                    self.reveal = Some(Reveal::Cursor);
                    return true;
                }
                return false;
            }
            Key::Backspace => {
                let s = self.selection();
                let r = if !s.is_empty() {
                    s
                } else if cmd {
                    word_left_d(doc, cur)..cur
                } else {
                    // trong phần thụt: xoá cả một cấp
                    let lr = doc.line_range(doc.line_of(cur));
                    let before = doc.slice(lr.start.max(cur.saturating_sub(crate::doc::NEAR))..cur);
                    let before = before.as_ref();
                    if !before.is_empty()
                        && before.trim().is_empty()
                        && before.ends_with(look.indent)
                        && look.indent.len() > 1
                    {
                        cur - look.indent.len()..cur
                    } else {
                        prev_char_d(doc, cur)..cur
                    }
                };
                if !r.is_empty() {
                    self.ensure_visible(doc, r.start);
                    self.replace(doc, r, String::new(), true);
                    self.reveal = Some(Reveal::Cursor);
                    return true;
                }
                return false;
            }
            Key::Delete => {
                let s = self.selection();
                let r = if !s.is_empty() {
                    s
                } else if cmd {
                    cur..word_right_d(doc, cur)
                } else {
                    cur..next_char_d(doc, cur)
                };
                if !r.is_empty() {
                    // xoá dòng gấp: mở trước
                    self.ensure_visible(doc, r.end);
                    self.replace(doc, r, String::new(), true);
                    self.reveal = Some(Reveal::Cursor);
                    return true;
                }
                return false;
            }
            Key::Enter => {
                let lr = doc.line_range(doc.line_of(cur));
                let ind = leading_ws(&doc.line_head(lr.clone())).to_string();
                let before_s = doc.slice(lr.start.max(cur.saturating_sub(crate::doc::NEAR))..cur);
                let after_s = doc.slice(cur..lr.end.min(cur + crate::doc::NEAR));
                let before = before_s.trim_end();
                let after = after_s.trim_start();
                let opens = before.ends_with('{') || before.ends_with('[');
                let closes = after.starts_with('}') || after.starts_with(']');
                let sel = self.selection();
                let (ins, back) = if opens && closes {
                    let a = format!("\n{ind}{}", look.indent);
                    let b = format!("\n{ind}");
                    let back = b.len();
                    (a + &b, back)
                } else if opens {
                    (format!("\n{ind}{}", look.indent), 0)
                } else {
                    (format!("\n{ind}"), 0)
                };
                self.replace(doc, sel, ins, false);
                self.cursor -= back;
                self.anchor = self.cursor;
                self.reveal = Some(Reveal::Cursor);
                return true;
            }
            Key::Tab => {
                let sel = self.selection();
                let l0 = doc.line_of(sel.start);
                let l1 = doc.line_of(sel.end);
                if shift || l1 > l0 {
                    // thụt / lùi các dòng đã chọn
                    let mut splices = vec![];
                    let mut shift_total: i64 = 0;
                    for l in l0..=l1 {
                        let lr = doc.line_range(l);
                        let at = (lr.start as i64 + shift_total) as usize;
                        if shift {
                            let head = doc.line_head(lr.clone());
                            let ws = leading_ws(&head);
                            let n = if ws.starts_with('\t') {
                                1
                            } else {
                                ws.len().min(look.indent.len().max(1))
                            };
                            if n > 0 {
                                splices.push(Splice {
                                    at,
                                    del: ws[..n].to_string(),
                                    ins: String::new(),
                                });
                                shift_total -= n as i64;
                            }
                        } else {
                            splices.push(Splice {
                                at,
                                del: String::new(),
                                ins: look.indent.to_string(),
                            });
                            shift_total += look.indent.len() as i64;
                        }
                    }
                    if !splices.is_empty() {
                        let before = (self.cursor, self.anchor);
                        let a = doc.line_range(l0).start;
                        doc.edit(splices, before, before, false);
                        let e = doc.line_range(l1).end;
                        self.set_cursor(e, a);
                        return true;
                    }
                    return false;
                }
                self.replace(doc, sel, look.indent.to_string(), true);
                return true;
            }
            Key::Escape => {
                self.anchor = self.cursor;
            }
            _ => return false,
        }
        if let Some(off) = moved {
            let off = off.min(text_len);
            self.cursor = off;
            if !shift {
                self.anchor = off;
            }
            if !keep_x {
                self.want_x = None;
            }
            self.ensure_visible(doc, off);
            self.reveal = Some(Reveal::Cursor);
            self.user_moved = true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let t = "{\"name\": \"Lan Anh\"}";
        assert_eq!(word_right(t, 0), 1);
        assert_eq!(word_right(t, 2), 6);
        assert_eq!(word_left(t, 6), 2);
        assert_eq!(word_at(t, 3), 2..6);
        assert_eq!(prev_char("aé", 3), 1);
        assert_eq!(next_char("éa", 0), 2);
    }

    #[test]
    fn folds_follow_edits() {
        let mut e = Ed::default();
        e.folded.insert(10, 20);
        e.folded.insert(2, 4);
        e.on_lines_changed(5, 0, 3);
        assert_eq!(
            e.folded.iter().map(|(a, b)| (*a, *b)).collect::<Vec<_>>(),
            vec![(2, 4), (13, 23)]
        );
        e.rebuild_vis(40);
        assert_eq!(e.rows(40), 40 - 2 - 10);
        assert_eq!(e.row_line(3), 5);
        assert_eq!(e.line_row(5), 3);
        // sửa dòng đầu khối: khối mở ra
        e.on_lines_changed(13, 0, 0);
        assert_eq!(e.folded.len(), 1);
    }
}

/// The rows of the editor (folded blocks left out) for the minimap: text, colors, marks.
struct MapSrc<'a> {
    ed: &'a Ed,
    doc: &'a Document,
    look: &'a Look<'a>,
    rows: usize,
    /// Colors of the marks: hit, current hit, error, warning.
    marks: [Color32; 4],
    /// The rows the minimap may draw (from `first`): their bytes and text, taken from the rope.
    first: usize,
    pre: Vec<(Range<usize>, String)>,
}

impl MapSrc<'_> {
    /// Take rows `want` from the document: the first few hundred bytes of each (what can show).
    fn prepare(&mut self, want: Range<usize>) {
        self.first = want.start;
        self.pre = want
            .map(|i| {
                let r = self.doc.line_range(self.ed.row_line(i));
                let mut t = self.doc.line_head(r.start..r.end.min(r.start + 4 * w11ui::minimap::WIDTH as usize)).into_owned();
                if t.ends_with('\r') {
                    t.pop();
                }
                (r.start..r.start + t.len(), t)
            })
            .collect();
    }

    fn range(&self, i: usize) -> Range<usize> {
        i.checked_sub(self.first)
            .and_then(|k| self.pre.get(k))
            .map_or(0..0, |p| p.0.clone())
    }
}

impl w11ui::minimap::Lines for MapSrc<'_> {
    fn total(&self) -> usize {
        self.rows
    }
    fn line(&self, i: usize) -> Option<&str> {
        let k = i.checked_sub(self.first)?;
        self.pre.get(k).map(|p| p.1.as_str())
    }
    fn colors(&self, _: usize, t: &str, out: &mut Vec<(Range<usize>, Color32)>) {
        let mut toks = vec![];
        highlight::tokens(t, State::Normal, &mut toks);
        out.extend(
            toks.into_iter()
                .filter(|(_, k)| *k != Tok::Punct && *k != Tok::Space)
                .map(|(r, k)| (r, self.look.pal.of(k))),
        );
    }
    fn blocks(&self, i: usize, t: &str, out: &mut Vec<(Range<usize>, Color32)>) {
        let r = self.range(i);
        let marks = self.look.marks;
        let from = marks.partition_point(|m| m.range.end <= r.start);
        for m in &marks[from..] {
            if m.range.start > r.end {
                break;
            }
            let col = self.marks[match m.kind {
                MarkKind::Hit => 0,
                MarkKind::Current => 1,
                MarkKind::Error => 2,
                MarkKind::Warning => 3,
            }];
            let a = m.range.start.max(r.start) - r.start;
            let b = (m.range.end.min(r.end) - r.start).max(a + 1).min(t.len().max(a + 1));
            out.push((a..b, col));
        }
    }
}
