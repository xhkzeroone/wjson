//! Trạng thái của từng tab. Mọi tuỳ chọn hiển thị (kiểu xem, thụt lề, thanh trạng thái, khung
//! chi tiết, thu phóng…) là của riêng tab; lựa chọn cuối chỉ làm mặc định cho tab mở sau.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use w11ui::json::view::{self, Part, TreeState};
use w11ui::json::write::{self, Format, Indent};
use w11ui::json::{Doc, Kind};

use crate::doc::{Document, Parsed, SMALL, Splice};
use crate::editor::{self, Ed, MarkKind};
use crate::settings::Settings;
use crate::table::TableState;
use crate::{schema, search};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Tree,
    Text,
    Split,
    Table,
}

impl Mode {
    pub fn shows_tree(self) -> bool {
        matches!(self, Mode::Tree | Mode::Split)
    }

    pub fn shows_text(self) -> bool {
        matches!(self, Mode::Text | Mode::Split)
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

// ---------------------------------------------------------------------------------------------
// Tìm

#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub focus: bool,
    pub opts: search::Opts,
    /// Kết quả trên cây (theo thứ tự tài liệu).
    pub hits: Vec<search::Hit>,
    /// Nút có kết quả, tăng dần (cho cây).
    pub nodes: Vec<u32>,
    /// Tài liệu chưa parse được: kết quả trên văn bản.
    pub text_hits: Vec<Range<usize>>,
    pub current: usize,
    pub error: Option<String>,
    pub job: Option<search::Job>,
    /// Kết quả hiện tại ứng với (điều kiện, generation) nào.
    pub done: Option<(search::Opts, u64)>,
    /// Đi tới kết quả `current` khi có kết quả.
    pub reveal: bool,
}

pub const HIT_LIMIT: usize = 1_000_000;
/// Mở sẵn các nhánh chứa kết quả khi số kết quả không quá thế này.
const AUTO_OPEN: usize = 20_000;

// ---------------------------------------------------------------------------------------------
// Truy vấn

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum QueryLang {
    #[default]
    JsonPath,
    Jq,
}

pub enum QueryOut {
    Nodes(Vec<u32>),
    /// Kết quả jq: mỗi giá trị một chuỗi JSON đẹp.
    Values(Vec<String>),
}

#[derive(Default)]
pub struct Query {
    pub open: bool,
    pub focus: bool,
    pub lang: QueryLang,
    pub text: String,
    pub out: Option<Result<QueryOut, String>>,
    /// Lần chạy: (ngôn ngữ, chữ, generation).
    pub ran: Option<(QueryLang, String, u64)>,
    pub job: Option<Receiver<(u64, Result<QueryOut, String>)>>,
    pub started: Option<Instant>,
    pub selected: Option<usize>,
}

// ---------------------------------------------------------------------------------------------
// Schema

#[derive(Default)]
pub struct SchemaState {
    /// Nhận ra từ tài liệu.
    pub detected: Option<schema::Source>,
    /// Người dùng chọn (thay cho cái nhận ra).
    pub manual: Option<schema::Source>,
    /// Bỏ kiểm (người dùng tắt).
    pub off: bool,
    /// Schema đã đọc, của nguồn nào.
    pub loaded: Option<(schema::Source, Result<Arc<serde_json::Value>, String>)>,
    pub loading: Option<(schema::Source, schema::Loading)>,
    pub problems: Vec<schema::Problem>,
    pub marks: HashMap<u32, Vec<view::Mark>>,
    /// generation đã kiểm.
    pub checked: u64,
    pub job: Option<Receiver<(u64, Vec<schema::Problem>)>>,
    pub current: usize,
}

impl SchemaState {
    pub fn source(&self) -> Option<&schema::Source> {
        if self.off {
            return None;
        }
        self.manual.as_ref().or(self.detected.as_ref())
    }

    pub fn error(&self) -> Option<&str> {
        match &self.loaded {
            Some((s, Err(e))) if Some(s) == self.source() => Some(e),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------

/// Đang đọc tệp lớn ở luồng nền.
pub struct Reading {
    pub path: PathBuf,
    pub rx: Receiver<Result<Document, String>>,
}

pub struct DocTab {
    pub id: u64,
    pub doc: Document,
    /// "Không tên N".
    pub untitled: usize,
    pub mode: Mode,
    pub indent: Indent,
    pub sort_keys: bool,
    pub status_bar: bool,
    pub inspector: bool,
    pub zoom: u32,
    pub open_depth: usize,
    pub tree: TreeState,
    pub ed: Ed,
    /// Bản parse cây đang hiện.
    pub shown: Option<Arc<Parsed>>,
    pub find: Find,
    pub query: Query,
    pub schema: SchemaState,
    pub table: TableState,
    /// Sau lần parse tới: chọn nút ở byte này (và bắt đầu sửa phần này).
    pub select_after: Option<(usize, Option<Part>)>,
    pub reading: Option<Reading>,
    /// Tệp trên đĩa đã đổi khi tab có thay đổi chưa lưu.
    pub conflict: bool,
    pub missing: bool,
    pub format_job: Option<(u64, Receiver<String>)>,
    /// Dấu của ô văn bản, tính lại khi đổi khoá.
    pub ed_marks: (u64, Vec<editor::Mark>),
    /// Lần cuối nút chọn trên cây đổi (để đồng bộ với văn bản).
    pub last_selected: Option<u32>,
    /// Ô văn bản: lần cuối đồng bộ ở byte này.
    pub last_cursor: usize,
    /// Màn hình tải hiện từ lúc nào (chỉ báo chỉ hiện sau 300 ms).
    pub loading_since: Option<std::time::Instant>,
}

impl DocTab {
    pub fn new(doc: Document, s: &Settings, untitled: usize) -> DocTab {
        DocTab {
            id: next_id(),
            doc,
            untitled,
            mode: s.mode,
            indent: s.indent,
            sort_keys: false,
            status_bar: s.status_bar,
            inspector: s.inspector,
            zoom: s.zoom,
            open_depth: s.open_depth,
            tree: TreeState::default(),
            ed: Ed::default(),
            shown: None,
            find: Find::default(),
            query: Query::default(),
            schema: SchemaState::default(),
            table: TableState::default(),
            select_after: None,
            reading: None,
            conflict: false,
            missing: false,
            format_job: None,
            ed_marks: (u64::MAX, vec![]),
            last_selected: None,
            last_cursor: usize::MAX,
            loading_since: None,
        }
    }

    /// Tab đọc tệp ở luồng nền (tệp lớn).
    pub fn reading(path: &Path, s: &Settings) -> DocTab {
        let (tx, rx) = channel();
        let p = path.to_path_buf();
        std::thread::spawn(move || {
            let r = crate::doc::read_text(&p)
                .map_err(|e| e.to_string())
                .map(|t| {
                    let mut d = Document::new(t, Some(p.clone()));
                    d.disk_mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                    d
                });
            let _ = tx.send(r);
        });
        let mut t = DocTab::new(Document::new(String::new(), Some(path.to_path_buf())), s, 0);
        t.reading = Some(Reading {
            path: path.to_path_buf(),
            rx,
        });
        t
    }

    pub fn path(&self) -> Option<&Path> {
        self.doc.path.as_deref()
    }

    pub fn title(&self) -> String {
        match self.path().and_then(|p| p.file_name()) {
            Some(n) => n.to_string_lossy().into_owned(),
            None => tr!("tab.untitled", n = self.untitled.max(1)),
        }
    }

    /// Tab mới tinh: chưa có chữ, chưa sửa, chưa có tệp.
    pub fn is_pristine(&self) -> bool {
        self.doc.path.is_none()
            && self.doc.text.is_empty()
            && !self.doc.can_undo()
            && self.reading.is_none()
    }

    pub fn fresh(&self) -> Option<&Doc> {
        self.doc.fresh()
    }

    /// Bản parse đang hiện trên cây (có thể cũ hơn văn bản).
    pub fn tree_doc(&self) -> Option<&Doc> {
        self.shown.as_ref().map(|p| &p.doc)
    }

    /// Cây đúng với văn bản (cho sửa trên cây).
    pub fn tree_is_fresh(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|p| p.generation == self.doc.generation)
    }

    /// Thụt lề cho chỗ thêm mới: theo tệp, không thì theo tab.
    pub fn unit(&self) -> &'static str {
        let head = &self.doc.text[..self.doc.text.len().min(64 * 1024)];
        let head = &head[..head.floor_char_boundary(head.len())];
        write::detect_indent(head).unwrap_or(self.indent).unit()
    }

    /// Tài liệu trống (chỉ khoảng trắng).
    pub fn is_blank(&self) -> bool {
        self.doc.text.len() < 4096 && self.doc.text.trim().is_empty()
    }

    // -----------------------------------------------------------------------------------------

    /// Gọi mỗi khung hình. Trả `true` khi có gì mới để vẽ.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        if let Some(r) = &self.reading {
            match r.rx.try_recv() {
                Ok(Ok(d)) => {
                    self.doc = d;
                    self.reading = None;
                    changed = true;
                }
                Ok(Err(e)) => {
                    // để app báo lỗi; tab giữ đường dẫn
                    self.reading = None;
                    self.doc.text = Arc::new(String::new());
                    self.missing = true;
                    eprintln!("read: {e}");
                    changed = true;
                }
                Err(_) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return false;
                }
            }
        }
        if self.doc.poll(ctx) {
            changed = true;
        }
        let new = self.doc.parsed.clone();
        if let Some(new) = new {
            let differs = self.shown.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &new));
            if differs {
                self.on_parsed(new);
                changed = true;
            }
        }
        if let Some((g, rx)) = &self.format_job
            && let Ok(text) = rx.try_recv()
        {
            let g = *g;
            self.format_job = None;
            if g == self.doc.generation && text != *self.doc.text {
                self.replace_text(text);
            }
            changed = true;
        }
        changed |= self.poll_find(ctx);
        changed |= self.poll_query();
        changed |= self.poll_schema(ctx);
        changed
    }

    fn on_parsed(&mut self, new: Arc<Parsed>) {
        match &self.shown {
            Some(old) => self.tree.remap(&old.doc, &new.doc),
            None => {
                self.tree = TreeState::new(&new.doc, self.open_depth);
                if self.doc.text.len() > 64 << 20 {
                    // tệp rất lớn: ô văn bản gấp sẵn như cây
                    self.ed.clear_folds();
                }
            }
        }
        self.shown = Some(new.clone());
        if new.generation == self.doc.generation {
            if let Some((off, part)) = self.select_after.take() {
                let d = &new.doc;
                if !d.is_empty() {
                    let mut i = d.node_at(off);
                    // chỗ thêm: con trỏ ở key, node_at có thể ra cha
                    if let Some(c) = d
                        .children(i)
                        .find(|&c| d.member_start(c) == off || d.node(c).start as usize == off)
                    {
                        i = c;
                    }
                    self.tree.reveal(d, i);
                    self.tree.focus = true;
                    if let Some(p) = part {
                        let p = if p == Part::Key && d.node(i).key == w11ui::json::NONE {
                            Part::Value
                        } else {
                            p
                        };
                        if p == Part::Value && d.kind(i).is_container() {
                        } else {
                            let text = edit_text(d, i, p);
                            self.tree.editing = Some(view::Editing::new(i, p, text));
                        }
                    }
                }
            }
            self.table.on_parsed(&new.doc, self.tree.selected);
            self.schema.detected = schema::detect(&new.doc, self.doc.path.as_deref());
        }
        self.ed_marks.0 = u64::MAX;
    }

    /// Áp các splice làm một bước hoàn tác. `select`: byte của nút cần chọn sau lần parse tới.
    pub fn apply(&mut self, splices: Vec<Splice>, select: Option<(usize, Option<Part>)>) {
        if splices.is_empty() {
            return;
        }
        if splices.len() == 1 {
            let s = &splices[0];
            let line = self.doc.line_of(s.at);
            let removed = s.del.bytes().filter(|b| *b == b'\n').count();
            let added = s.ins.bytes().filter(|b| *b == b'\n').count();
            self.ed.on_lines_changed(line, removed, added);
        } else {
            self.ed.clear_folds();
        }
        let before = (self.ed.cursor, self.ed.anchor);
        let after_off = select.map_or(splices[0].at, |s| s.0);
        self.doc
            .edit(splices, before, (after_off, after_off), false);
        let n = self.doc.text.len();
        let c = after_off.min(n);
        self.ed.set_cursor(c, c);
        self.last_cursor = c;
        self.select_after = select;
    }

    /// Thay cả văn bản (định dạng…), giữ nút đang chọn theo đường dẫn.
    pub fn replace_text(&mut self, text: String) {
        self.ed.clear_folds();
        let cur = self.ed.cursor.min(text.len());
        self.doc.replace_all(text, cur);
        self.ed.set_cursor(0, 0);
        self.ed.top = 0.0;
    }

    pub fn undo(&mut self) {
        if let Some((c, a)) = self.doc.undo() {
            self.after_history(c, a);
        }
    }

    pub fn redo(&mut self) {
        if let Some((c, a)) = self.doc.redo() {
            self.after_history(c, a);
        }
    }

    fn after_history(&mut self, c: usize, a: usize) {
        let n = self.doc.text.len();
        let (c, a) = (c.min(n), a.min(n));
        let (c, a) = (floor(&self.doc.text, c), floor(&self.doc.text, a));
        self.ed.clear_folds();
        self.ed.set_cursor(c, a);
        self.ed.reveal = Some(editor::Reveal::Cursor);
        self.select_after = Some((c, None));
    }

    /// Định dạng đẹp / rút gọn. Lỗi cú pháp: `Err` với vị trí.
    pub fn reformat(&mut self, f: Format, ctx: &egui::Context) -> Result<(), ()> {
        let Some(p) = self
            .doc
            .parsed
            .clone()
            .filter(|p| p.generation == self.doc.generation)
        else {
            return Err(());
        };
        if self.doc.text.len() < SMALL {
            let text = write::write(&p.doc, f);
            if text != *self.doc.text {
                self.replace_text(text);
            }
        } else {
            let (tx, rx) = channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(write::write(&p.doc, f));
                c.request_repaint();
            });
            self.format_job = Some((self.doc.generation, rx));
        }
        Ok(())
    }

    /// Văn bản đã ở dạng đẹp với thụt lề của tab?
    pub fn is_pretty(&self) -> bool {
        let Some(d) = self.fresh() else { return false };
        if self.doc.text.len() > SMALL {
            return false;
        }
        write::write(
            d,
            Format {
                indent: Some(self.indent),
                sort_keys: self.sort_keys,
            },
        ) == *self.doc.text
    }

    // -----------------------------------------------------------------------------------------
    // Tìm

    /// Chạy lại tìm nếu điều kiện hay tài liệu đã đổi.
    pub fn refresh_find(&mut self, ctx: &egui::Context) {
        let f = &mut self.find;
        if !f.open && f.opts.query.is_empty() {
            return;
        }
        let g = self.doc.generation;
        if f.done
            .as_ref()
            .is_some_and(|(o, dg)| *o == f.opts && *dg == g)
        {
            return;
        }
        if f.job.is_some() {
            return;
        }
        if f.opts.query.is_empty() {
            f.hits.clear();
            f.nodes.clear();
            f.text_hits.clear();
            f.error = None;
            f.done = Some((f.opts.clone(), g));
            self.ed_marks.0 = u64::MAX;
            return;
        }
        match self.doc.parsed.clone().filter(|p| p.generation == g) {
            Some(p) if self.doc.text.len() < SMALL => {
                let o = f.opts.clone();
                let r = search::find(&p.doc, &o, HIT_LIMIT);
                self.take_hits(o, g, r);
            }
            Some(p) => f.job = Some(search::spawn(p, f.opts.clone(), ctx.clone())),
            None if matches!(self.doc.state, crate::doc::ParseState::Err(_)) => {
                // không parse được: tìm trên chữ
                let r = search::find_text(&self.doc.text, &f.opts, HIT_LIMIT);
                f.hits.clear();
                f.nodes.clear();
                match r {
                    Ok(h) => {
                        f.text_hits = h;
                        f.error = None;
                    }
                    Err(e) => {
                        f.text_hits.clear();
                        f.error = Some(e);
                    }
                }
                f.current = f.current.min(f.text_hits.len().saturating_sub(1));
                f.done = Some((f.opts.clone(), g));
                self.ed_marks.0 = u64::MAX;
            }
            None => {}
        }
    }

    fn poll_find(&mut self, _ctx: &egui::Context) -> bool {
        let Some(rx) = &self.find.job else {
            return false;
        };
        let Ok((o, g, r)) = rx.try_recv() else {
            return false;
        };
        self.find.job = None;
        self.take_hits(o, g, r);
        true
    }

    fn take_hits(&mut self, o: search::Opts, g: u64, r: Result<Vec<search::Hit>, String>) {
        let f = &mut self.find;
        f.text_hits.clear();
        match r {
            Ok(h) => {
                f.error = None;
                f.nodes = h.iter().map(|h| h.node).collect();
                f.nodes.dedup();
                f.hits = h;
            }
            Err(e) => {
                f.error = Some(e);
                f.hits.clear();
                f.nodes.clear();
            }
        }
        let changed_query = f
            .done
            .as_ref()
            .is_none_or(|(old, _)| old.query != o.query || old.regex != o.regex);
        f.done = Some((o, g));
        if changed_query {
            f.current = 0;
            f.reveal = true;
        }
        f.current = f.current.min(f.hits.len().saturating_sub(1));
        // mở sẵn các nhánh có kết quả
        if let Some(d) = self
            .shown
            .as_ref()
            .filter(|p| p.generation == g)
            .map(|p| &p.doc)
            && f.hits.len() <= AUTO_OPEN
        {
            for h in &f.hits {
                let anc: Vec<u32> = d.ancestors(h.node).collect();
                for a in anc {
                    if !self.tree.is_open(a) {
                        self.tree.set_open(a, true);
                    }
                }
            }
        }
        self.ed_marks.0 = u64::MAX;
    }

    pub fn hit_count(&self) -> usize {
        if self.find.text_hits.is_empty() {
            self.find.hits.len()
        } else {
            self.find.text_hits.len()
        }
    }

    /// Khoảng chữ của một kết quả trên cây.
    pub fn hit_range(d: &Doc, h: search::Hit) -> Range<usize> {
        if h.on_key
            && let Some(r) = d.key_span(h.node)
        {
            return r;
        }
        let n = d.node(h.node);
        n.start as usize..n.end as usize
    }

    /// Đi tới kết quả thứ `k`.
    pub fn goto_hit(&mut self, k: usize) {
        let n = self.hit_count();
        if n == 0 {
            return;
        }
        let k = k % n;
        self.find.current = k;
        self.ed_marks.0 = u64::MAX;
        if let Some(r) = self.find.text_hits.get(k).cloned() {
            self.ed.select_range(&self.doc, r, false);
            return;
        }
        let h = self.find.hits[k];
        let Some(p) = self.shown.clone() else { return };
        if p.generation != self.doc.generation {
            return;
        }
        self.tree.reveal(&p.doc, h.node);
        self.last_selected = Some(h.node);
        if self.mode.shows_text() {
            let r = DocTab::hit_range(&p.doc, h);
            self.ed.select_range(&self.doc, r, false);
            self.last_cursor = self.ed.cursor;
        }
        if self.mode == Mode::Table {
            self.table.reveal_node(&p.doc, h.node);
        }
    }

    /// Kết quả đầu tiên sau (hoặc trước) vị trí hiện tại.
    pub fn step_hit(&mut self, forward: bool) {
        let n = self.hit_count();
        if n == 0 {
            return;
        }
        self.find.reveal = false;
        let k = if forward {
            (self.find.current + 1) % n
        } else {
            (self.find.current + n - 1) % n
        };
        self.goto_hit(k);
    }

    // -----------------------------------------------------------------------------------------
    // Truy vấn

    pub fn run_query(&mut self, ctx: &egui::Context) {
        let q = &mut self.query;
        let text = q.text.trim().to_string();
        if text.is_empty() {
            q.out = None;
            q.ran = None;
            return;
        }
        let Some(p) = self
            .doc
            .parsed
            .clone()
            .filter(|p| p.generation == self.doc.generation)
        else {
            q.out = Some(Err(tr!("query.need_valid")));
            return;
        };
        let lang = q.lang;
        q.ran = Some((lang, text.clone(), p.generation));
        q.selected = None;
        let (tx, rx) = channel();
        let c = ctx.clone();
        let g = p.generation;
        std::thread::spawn(move || {
            let r = match lang {
                QueryLang::JsonPath => crate::jsonpath::Query::parse(&text)
                    .map(|qq| QueryOut::Nodes(qq.run(&p.doc)))
                    .map_err(|e| tr!("query.at", n = e.at + 1, msg = e.msg)),
                QueryLang::Jq => {
                    let v = crate::value::to_value(&p.doc, 0);
                    let inputs: Vec<serde_json::Value> = if p.doc.lines {
                        match v {
                            serde_json::Value::Array(a) => a,
                            v => vec![v],
                        }
                    } else {
                        vec![v]
                    };
                    let mut out = vec![];
                    let mut err = None;
                    for input in &inputs {
                        match crate::jq::run(&text, input) {
                            Ok(vs) => {
                                for v in vs {
                                    if out.len() >= 100_000 {
                                        break;
                                    }
                                    out.push(crate::value::pretty(&v, "  "));
                                }
                            }
                            Err(e) => {
                                err = Some(e.0);
                                break;
                            }
                        }
                    }
                    match err {
                        Some(e) => Err(e),
                        None => Ok(QueryOut::Values(out)),
                    }
                }
            };
            let _ = tx.send((g, r));
            c.request_repaint();
        });
        q.job = Some(rx);
        q.started = Some(Instant::now());
    }

    fn poll_query(&mut self) -> bool {
        let Some(rx) = &self.query.job else {
            return false;
        };
        let Ok((_g, r)) = rx.try_recv() else {
            return false;
        };
        self.query.job = None;
        self.query.out = Some(r);
        true
    }

    // -----------------------------------------------------------------------------------------
    // Schema

    fn poll_schema(&mut self, ctx: &egui::Context) -> bool {
        let mut changed = false;
        let s = &mut self.schema;
        if let Some((src, rx)) = &s.loading
            && let Ok((got, r)) = rx.try_recv()
        {
            if got == *src {
                s.loaded = Some((got, r));
                s.checked = 0;
            }
            s.loading = None;
            changed = true;
        }
        let want = s.source().cloned();
        let Some(want) = want else {
            if !s.problems.is_empty() || !s.marks.is_empty() {
                s.problems.clear();
                s.marks.clear();
                self.ed_marks.0 = u64::MAX;
                changed = true;
            }
            return changed;
        };
        let have = s.loaded.as_ref().is_some_and(|(x, _)| *x == want);
        if !have {
            if s.loading.as_ref().is_none_or(|(x, _)| *x != want) {
                match &want {
                    schema::Source::Builtin(_) => {
                        let r = schema::load(&want).map(Arc::new);
                        s.loaded = Some((want.clone(), r));
                        s.checked = 0;
                    }
                    _ => {
                        s.loading =
                            Some((want.clone(), schema::spawn_load(want.clone(), ctx.clone())))
                    }
                }
            }
            return changed;
        }
        if let Some(rx) = &s.job {
            if let Ok((g, problems)) = rx.try_recv() {
                s.job = None;
                if g == self.doc.generation {
                    s.checked = g;
                    let d = self.shown.as_ref().map(|p| &p.doc);
                    s.marks.clear();
                    if let Some(d) = d {
                        for p in &problems {
                            if (p.node as usize) < d.len() {
                                s.marks.entry(p.node).or_default().push(view::Mark {
                                    message: p.msg.clone(),
                                    on_key: p.on_key,
                                    warning: true,
                                });
                            }
                        }
                    }
                    s.problems = problems;
                    s.current = s.current.min(s.problems.len().saturating_sub(1));
                    self.ed_marks.0 = u64::MAX;
                    changed = true;
                }
            }
            return changed;
        }
        let g = self.doc.generation;
        if s.checked == g {
            return changed;
        }
        let Some(p) = self.doc.parsed.clone().filter(|p| p.generation == g) else {
            return changed;
        };
        let Some((_, Ok(schema))) = &s.loaded else {
            s.checked = g;
            return changed;
        };
        let schema = schema.clone();
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = schema::validate(&p.doc, &schema);
            let _ = tx.send((p.generation, r));
            c.request_repaint();
        });
        s.job = Some(rx);
        changed
    }

    // -----------------------------------------------------------------------------------------
    // Dấu trên ô văn bản

    /// Dấu cho ô văn bản (lỗi cú pháp, lỗi schema, kết quả tìm), đã sắp xếp, không chồng.
    pub fn editor_marks(&mut self) -> &[editor::Mark] {
        let key = self.doc.generation.wrapping_mul(1_000_003)
            ^ (self.find.current as u64) << 40
            ^ self.find.hits.len() as u64
            ^ (self.find.text_hits.len() as u64) << 20
            ^ (self.schema.problems.len() as u64) << 50;
        if self.ed_marks.0 == key {
            return &self.ed_marks.1;
        }
        let mut v: Vec<editor::Mark> = vec![];
        let text = &self.doc.text;
        if let Some(e) = self.doc.error() {
            let a = e.offset.min(text.len());
            let mut b = a + text[a..].chars().next().map_or(0, |c| c.len_utf8());
            if b == a {
                // cuối tệp: gạch ký tự trước
                let p = text[..a].char_indices().next_back().map_or(0, |(i, _)| i);
                b = a;
                if p < a {
                    v.push(editor::Mark {
                        range: p..a,
                        kind: MarkKind::Error,
                        msg: Some(e.message().into()),
                    });
                }
            } else {
                v.push(editor::Mark {
                    range: a..b,
                    kind: MarkKind::Error,
                    msg: Some(e.message().into()),
                });
            }
            let _ = b;
        }
        if let Some(d) = self
            .shown
            .as_ref()
            .filter(|p| p.generation == self.doc.generation)
            .map(|p| &p.doc)
        {
            for p in self.schema.problems.iter().take(20_000) {
                if p.node as usize >= d.len() {
                    continue;
                }
                let r = problem_range(d, p);
                v.push(editor::Mark {
                    range: r,
                    kind: MarkKind::Warning,
                    msg: Some(p.msg.clone().into()),
                });
            }
            let cur = self.find.current;
            for (k, h) in self.find.hits.iter().enumerate() {
                let kind = if k == cur {
                    MarkKind::Current
                } else {
                    MarkKind::Hit
                };
                v.push(editor::Mark {
                    range: DocTab::hit_range(d, *h),
                    kind,
                    msg: None,
                });
            }
        }
        let cur = self.find.current;
        for (k, r) in self.find.text_hits.iter().enumerate() {
            let kind = if k == cur {
                MarkKind::Current
            } else {
                MarkKind::Hit
            };
            v.push(editor::Mark {
                range: r.clone(),
                kind,
                msg: None,
            });
        }
        self.ed_marks = (key, merge_marks(v));
        &self.ed_marks.1
    }
}

fn floor(s: &str, i: usize) -> usize {
    s.floor_char_boundary(i)
}

/// Chữ để sửa một phần của nút: key (đã giải mã) hoặc giá trị JSON nguyên văn.
pub fn edit_text(d: &Doc, i: u32, p: Part) -> String {
    match p {
        Part::Key => d.key(i).map(|k| k.into_owned()).unwrap_or_default(),
        Part::Value => d.raw(i).to_string(),
    }
}

/// Vùng gạch chân của lỗi schema: key, giá trị lá, hoặc dấu mở của object / mảng.
pub fn problem_range(d: &Doc, p: &schema::Problem) -> Range<usize> {
    let n = d.node(p.node);
    if (p.on_key || n.kind.is_container())
        && let Some(r) = d.key_span(p.node)
    {
        return r;
    }
    if n.kind.is_container() {
        return n.start as usize..n.start as usize + 1;
    }
    n.start as usize..n.end as usize
}

fn prio(k: MarkKind) -> u8 {
    match k {
        MarkKind::Current => 3,
        MarkKind::Hit => 2,
        MarkKind::Error => 1,
        MarkKind::Warning => 0,
    }
}

/// Sắp xếp và cắt các dấu chồng nhau (dấu ưu tiên cao giữ nguyên).
pub fn merge_marks(mut v: Vec<editor::Mark>) -> Vec<editor::Mark> {
    v.retain(|m| m.range.start < m.range.end);
    v.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(prio(b.kind).cmp(&prio(a.kind)))
    });
    let mut out: Vec<editor::Mark> = Vec::with_capacity(v.len());
    for mut m in v {
        if let Some(last) = out.last_mut()
            && m.range.start < last.range.end
        {
            if prio(m.kind) > prio(last.kind) {
                last.range.end = m.range.start;
                if last.range.start >= last.range.end {
                    out.pop();
                }
            } else {
                m.range.start = last.range.end;
                if m.range.start >= m.range.end {
                    continue;
                }
            }
        }
        out.push(m);
    }
    out
}

/// Loại tài liệu để hiện ở thanh trạng thái.
pub fn flavor(d: &Doc) -> &'static str {
    use w11ui::json::Ext;
    if d.lines {
        return "JSON Lines";
    }
    let json5 = d
        .exts
        .iter()
        .any(|(_, e)| !matches!(e, Ext::Comment | Ext::TrailingComma));
    if json5 {
        "JSON5"
    } else if !d.exts.is_empty() || !d.comments.is_empty() {
        "JSONC"
    } else {
        "JSON"
    }
}

/// Chữ ngắn mô tả nút: `{12}`, `[3]`, `chuỗi · 12 ký tự`.
pub fn describe(d: &Doc, i: u32) -> String {
    let n = d.node(i);
    match n.kind {
        Kind::Obj => tr!("node.object", n = n.len),
        Kind::Arr => tr!("node.array", n = n.len),
        Kind::Str => tr!("node.string", n = d.str_value(i).chars().count()),
        Kind::Num => tr!("node.number"),
        Kind::Bool => tr!("node.bool"),
        Kind::Null => "null".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(a: usize, b: usize, kind: MarkKind) -> editor::Mark {
        editor::Mark {
            range: a..b,
            kind,
            msg: None,
        }
    }

    #[test]
    fn marks_do_not_overlap() {
        let out = merge_marks(vec![
            m(0, 10, MarkKind::Warning),
            m(4, 6, MarkKind::Hit),
            m(5, 8, MarkKind::Current),
            m(20, 22, MarkKind::Error),
        ]);
        let r: Vec<_> = out.iter().map(|m| (m.range.clone(), m.kind)).collect();
        assert_eq!(
            r,
            vec![
                (0..4, MarkKind::Warning),
                (4..5, MarkKind::Hit),
                (5..8, MarkKind::Current),
                (20..22, MarkKind::Error)
            ]
        );
    }

    #[test]
    fn flavors() {
        assert_eq!(flavor(&Doc::parse_str("{\"a\": 1}").unwrap()), "JSON");
        assert_eq!(
            flavor(&Doc::parse_str("{\"a\": 1, // x\n}").unwrap()),
            "JSONC"
        );
        assert_eq!(flavor(&Doc::parse_str("{a: 'x'}").unwrap()), "JSON5");
        assert_eq!(
            flavor(&Doc::parse_str("{\"a\":1}\n{\"a\":2}\n").unwrap()),
            "JSON Lines"
        );
    }
}
