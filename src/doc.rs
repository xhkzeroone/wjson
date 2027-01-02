//! Một tài liệu đang mở: văn bản (nguồn duy nhất), lịch sử hoàn tác, bản parse gần nhất.
//!
//! Văn bản là một *rope* (`ropey`): gõ một phím chỉ sửa một khúc vài KB, dù tệp hàng trăm MB,
//! thay vì dời cả phần sau con trỏ. Ô văn bản đọc thẳng từ rope (từng dòng, từng đoạn). Chuỗi
//! liền ([`Document::text`]) chỉ dựng khi cần cả văn bản (lưu, định dạng, tìm trên chữ) và giữ
//! tới lần sửa sau; parse nền nhận một bản sao của rope (gần như không tốn) và tự dựng chuỗi
//! trong luồng của nó.
//!
//! Mọi thay đổi, dù gõ trong ô văn bản hay sửa trên cây, đều là các *splice* trên văn bản; cây
//! được parse lại sau đó (luồng nền nếu tài liệu lớn). Nhờ vậy phần không sửa giữ nguyên thụt
//! lề, comment và thứ tự như trong tệp gốc.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ropey::Rope;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use w11ui::json::{self, Doc, Lines, ParseError};

/// Dưới cỡ này parse ngay trong khung hình.
pub const SMALL: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct Splice {
    pub at: usize,
    pub del: String,
    pub ins: String,
}

#[derive(Clone, Debug)]
struct Step {
    splices: Vec<Splice>,
    before: (usize, usize),
    after: (usize, usize),
    at: Instant,
    typing: bool,
}

/// Kết quả parse đi kèm những gì cần tính từ nó (khối gấp được theo dòng).
pub struct Parsed {
    pub doc: Doc,
    /// (dòng đầu, dòng cuối) của mỗi object / mảng trải nhiều dòng, theo dòng đầu tăng dần.
    pub folds: Vec<(u32, u32)>,
    /// Văn bản ứng với `generation` nào.
    pub generation: u64,
}

pub enum ParseState {
    /// Chưa có kết quả cho văn bản hiện tại.
    Pending,
    Ok,
    Err(ParseError),
}

pub struct Job {
    pub generation: u64,
    pub total: usize,
    pub progress: Arc<AtomicUsize>,
    pub cancel: Arc<AtomicBool>,
    rx: Receiver<(Result<Parsed, ParseError>, u64)>,
}

pub struct Document {
    rope: Rope,
    /// Cả văn bản thành một chuỗi, dựng khi được hỏi, bỏ khi sửa.
    flat: RefCell<Option<Arc<String>>>,
    /// Độ dài dòng dài nhất (byte), để biết bề rộng cuộn ngang.
    pub max_line: usize,
    pub path: Option<PathBuf>,
    pub generation: u64,
    pub saved_generation: u64,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Bản parse gần nhất thành công (có thể cũ hơn văn bản: xem `fresh`).
    pub parsed: Option<Arc<Parsed>>,
    pub state: ParseState,
    pub job: Option<Job>,
    last_edit: Instant,
    pub lines: Lines,
    /// Lần cuối biết mtime của tệp trên đĩa.
    pub disk_mtime: Option<std::time::SystemTime>,
}

/// Khối gấp được: object / mảng có dòng đóng khác dòng mở.
pub fn fold_regions(doc: &Doc) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = vec![];
    for n in &doc.nodes {
        if !n.kind.is_container() || n.len == 0 {
            continue;
        }
        let a = doc.line_of(n.start as usize) as u32;
        let b = doc.line_of((n.end as usize).saturating_sub(1)) as u32;
        if b > a {
            // một dòng chỉ một khối (cái ngoài cùng)
            if out.last().is_some_and(|l| l.0 == a) {
                continue;
            }
            out.push((a, b));
        }
    }
    out
}

fn parse_now(
    text: Arc<String>,
    lines: Lines,
    generation: u64,
    progress: Option<&AtomicUsize>,
    cancel: Option<&AtomicBool>,
) -> Result<Parsed, ParseError> {
    let doc = Doc::parse(
        text,
        &json::Options {
            strict: false,
            lines,
            progress,
            cancel,
        },
    )?;
    let folds = fold_regions(&doc);
    Ok(Parsed {
        doc,
        folds,
        generation,
    })
}

pub fn lines_for(path: Option<&Path>) -> Lines {
    let ext = path
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jsonl" | "ndjson" | "jsonlines" => Lines::On,
        _ => Lines::Auto,
    }
}

impl Document {
    pub fn new(text: String, path: Option<PathBuf>) -> Document {
        let lines = lines_for(path.as_deref());
        let mut d = Document {
            rope: Rope::new(),
            flat: RefCell::new(None),
            max_line: 0,
            path,
            generation: 1,
            saved_generation: 1,
            undo: vec![],
            redo: vec![],
            parsed: None,
            state: ParseState::Pending,
            job: None,
            last_edit: Instant::now() - Duration::from_secs(10),
            lines,
            disk_mtime: None,
        };
        d.set_text(text);
        d
    }

    /// Thay cả văn bản, không vào lịch sử (đọc tệp, tải lại).
    pub fn set_text(&mut self, text: String) {
        let starts = json::line_starts(&text);
        self.max_line = max_line(&starts, text.len());
        self.rope = Rope::from_str(&text);
        *self.flat.borrow_mut() = Some(Arc::new(text));
    }

    /// Cả văn bản thành một chuỗi (dựng một lần cho tới lần sửa sau: tránh gọi mỗi khung hình
    /// với tài liệu lớn, dùng [`Document::slice`] / [`Document::line_range`]).
    pub fn text(&self) -> Arc<String> {
        let mut f = self.flat.borrow_mut();
        f.get_or_insert_with(|| Arc::new(rope_string(&self.rope))).clone()
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    /// Chữ của khoảng byte `r` (mượn khi nằm trong một khúc của rope).
    pub fn slice(&self, r: Range<usize>) -> Cow<'_, str> {
        let n = self.len();
        let (a, b) = (self.floor(r.start.min(n)), self.floor(r.end.min(n)));
        let s = self.rope.byte_slice(a..b.max(a));
        match s.as_str() {
            Some(x) => Cow::Borrowed(x),
            None => Cow::Owned(s.to_string()),
        }
    }

    /// Chữ quanh byte `i` (tới `NEAR` byte mỗi bên, theo ranh giới ký tự) và vị trí của nó.
    pub fn near(&self, i: usize) -> (Cow<'_, str>, usize) {
        let a = self.floor(i.saturating_sub(NEAR));
        (self.slice(a..i + NEAR), a)
    }

    /// Đầu dòng `r` (tối đa `NEAR` byte: dòng rất dài không phải chép cả).
    pub fn line_head(&self, r: Range<usize>) -> Cow<'_, str> {
        self.slice(r.start..r.end.min(r.start + NEAR))
    }

    /// Byte thứ `i`.
    pub fn byte(&self, i: usize) -> u8 {
        self.rope.byte(i)
    }

    /// Ranh giới ký tự tại hoặc trước byte `i`.
    pub fn floor(&self, i: usize) -> usize {
        let i = i.min(self.len());
        self.rope.char_to_byte(self.rope.byte_to_char(i))
    }

    /// Byte sau `k` ký tự tính từ byte `i` (dừng ở `end`).
    pub fn chars_after(&self, i: usize, k: usize, end: usize) -> usize {
        let c = self.rope.byte_to_char(self.floor(i)) + k;
        self.rope.char_to_byte(c.min(self.rope.len_chars())).min(end)
    }

    /// Số ký tự trong khoảng byte `r`.
    pub fn count_chars(&self, r: Range<usize>) -> usize {
        let n = self.len();
        self.rope.byte_to_char(r.end.min(n)) - self.rope.byte_to_char(r.start.min(n))
    }

    /// Chữ trắng hết (tài liệu nhỏ; tài liệu lớn thì không).
    pub fn is_blank(&self) -> bool {
        self.len() < 4096 && self.slice(0..self.len()).trim().is_empty()
    }

    pub fn modified(&self) -> bool {
        self.generation != self.saved_generation
    }

    /// Bản parse ứng đúng với văn bản hiện tại?
    pub fn fresh(&self) -> Option<&Doc> {
        self.parsed
            .as_ref()
            .filter(|p| p.generation == self.generation)
            .map(|p| &p.doc)
    }

    pub fn folds(&self) -> &[(u32, u32)] {
        self.parsed
            .as_ref()
            .filter(|p| p.generation == self.generation)
            .map_or(&[], |p| &p.folds)
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Khoảng byte của dòng `l` (không gồm `\n`).
    pub fn line_range(&self, l: usize) -> Range<usize> {
        let n = self.rope.len_lines();
        if l >= n {
            return self.len()..self.len();
        }
        let s = self.rope.line_to_byte(l);
        let e = if l + 1 < n { self.rope.line_to_byte(l + 1) - 1 } else { self.len() };
        s..e.max(s)
    }

    pub fn line_of(&self, off: usize) -> usize {
        self.rope.byte_to_line(off.min(self.len()))
    }

    /// Áp các splice (theo thứ tự, vị trí tính trên văn bản đã áp các splice trước), ghi vào
    /// lịch sử. `typing`: gộp với bước gõ liền trước.
    pub fn edit(
        &mut self,
        splices: Vec<Splice>,
        before: (usize, usize),
        after: (usize, usize),
        typing: bool,
    ) {
        if splices.is_empty() {
            return;
        }
        self.apply(&splices);
        let now = Instant::now();
        let merge = typing
            && self.redo.is_empty()
            && self.undo.last().is_some_and(|s| {
                s.typing
                    && now.duration_since(s.at) < Duration::from_millis(1200)
                    && s.after == before
            });
        self.redo.clear();
        if merge {
            let s = self.undo.last_mut().unwrap();
            s.splices.extend(splices);
            s.after = after;
            s.at = now;
        } else {
            self.undo.push(Step {
                splices,
                before,
                after,
                at: now,
                typing,
            });
            if self.undo.len() > 2000 {
                self.undo.remove(0);
            }
        }
    }

    fn apply(&mut self, splices: &[Splice]) {
        *self.flat.borrow_mut() = None;
        for sp in splices {
            let n = self.len();
            let at = sp.at.min(n);
            let end = (sp.at + sp.del.len()).min(n);
            let (ca, cb) = (self.rope.byte_to_char(at), self.rope.byte_to_char(end));
            self.rope.remove(ca..cb);
            self.rope.insert(ca, &sp.ins);
        }
        // dòng dài nhất: chỉ có thể dài thêm (bề rộng cuộn ngang; tài liệu nhỏ thì tính lại)
        if self.len() > 4 * 1024 * 1024 {
            self.max_line = self
                .max_line
                .max(splices.iter().map(|s| s.ins.len()).max().unwrap_or(0));
        } else {
            self.max_line = self.rope.lines().map(|l| l.len_bytes()).max().unwrap_or(0);
        }
        self.generation += 1;
        self.state = ParseState::Pending;
        self.last_edit = Instant::now();
    }

    /// Thay cả văn bản (định dạng, rút gọn…) thành một bước hoàn tác.
    pub fn replace_all(&mut self, text: String, cursor: usize) {
        let old = self.text().as_str().to_string();
        let n = text.len();
        self.edit(
            vec![Splice {
                at: 0,
                del: old,
                ins: text,
            }],
            (cursor, cursor),
            (cursor.min(n), cursor.min(n)),
            false,
        );
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Hoàn tác: trả vùng chọn trước bước đó.
    pub fn undo(&mut self) -> Option<(usize, usize)> {
        let s = self.undo.pop()?;
        let inv: Vec<Splice> = s
            .splices
            .iter()
            .rev()
            .map(|x| Splice {
                at: x.at,
                del: x.ins.clone(),
                ins: x.del.clone(),
            })
            .collect();
        self.apply(&inv);
        let sel = s.before;
        self.redo.push(s);
        Some(sel)
    }

    pub fn redo(&mut self) -> Option<(usize, usize)> {
        let s = self.redo.pop()?;
        self.apply(&s.splices.clone());
        let sel = s.after;
        self.undo.push(s);
        Some(sel)
    }

    /// Gọi mỗi khung hình: nhận kết quả parse nền, bắt đầu parse khi văn bản đã đổi.
    /// Trả `true` khi vừa có kết quả mới.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut got = false;
        if let Some(j) = &self.job {
            if let Ok((r, generation)) = j.rx.try_recv() {
                self.job = None;
                got = true;
                self.take_result(r, generation);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if matches!(self.state, ParseState::Pending) {
            if let Some(j) = &self.job
                && j.generation != self.generation
                && self.len() < SMALL
            {
                j.cancel.store(true, Ordering::Relaxed);
                self.job = None;
            }
            if self.job.is_none() {
                let wait = if self.len() < SMALL {
                    Duration::ZERO
                } else if self.len() < 8 << 20 {
                    Duration::from_millis(300)
                } else {
                    Duration::from_millis(900)
                };
                let since = self.last_edit.elapsed();
                if since >= wait {
                    if self.len() < SMALL {
                        let r =
                            parse_now(self.text(), self.lines, self.generation, None, None);
                        let g = self.generation;
                        self.take_result(r, g);
                        got = true;
                    } else {
                        self.spawn(ctx);
                    }
                } else {
                    ctx.request_repaint_after(wait - since);
                }
            }
        }
        got
    }

    fn take_result(&mut self, r: Result<Parsed, ParseError>, generation: u64) {
        let current = generation == self.generation;
        match r {
            Ok(p) => {
                if current {
                    self.state = ParseState::Ok;
                    // the string the parse was made from is the text: no need to make it again
                    let mut f = self.flat.borrow_mut();
                    if f.is_none() {
                        *f = Some(p.doc.text.clone());
                    }
                }
                self.parsed = Some(Arc::new(p));
            }
            Err(e) => {
                if current {
                    self.state = ParseState::Err(e);
                }
            }
        }
    }

    fn spawn(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let progress = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        // the rope is copied (its chunks are shared), the string made in the thread
        let flat = self.flat.borrow().clone();
        let rope = self.rope.clone();
        let lines = self.lines;
        let generation = self.generation;
        let (p2, c2, ctx2) = (progress.clone(), cancel.clone(), ctx.clone());
        let total = self.len();
        let spawned = std::thread::Builder::new()
            .name("wjson-parse".into())
            .spawn(move || {
                let text = flat.unwrap_or_else(|| Arc::new(rope_string(&rope)));
                let r = parse_now(text, lines, generation, Some(&p2), Some(&c2));
                let _ = tx.send((r, generation));
                ctx2.request_repaint();
            });
        if spawned.is_ok() {
            self.job = Some(Job {
                generation,
                total,
                progress,
                cancel,
                rx,
            });
        }
    }

    /// Đang parse lần đầu (chưa có gì để hiện)?
    pub fn loading(&self) -> Option<f32> {
        let j = self.job.as_ref()?;
        let p = j.progress.load(Ordering::Relaxed) as f32 / j.total.max(1) as f32;
        Some(p.clamp(0.0, 1.0))
    }

    pub fn error(&self) -> Option<&ParseError> {
        match &self.state {
            ParseState::Err(e) => Some(e),
            _ => None,
        }
    }

    pub fn save_to(&mut self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, self.text().as_bytes())?;
        self.path = Some(path.to_path_buf());
        self.saved_generation = self.generation;
        self.disk_mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let l = lines_for(Some(path));
        if l != self.lines {
            self.lines = l;
            self.state = ParseState::Pending;
            self.generation += 1;
            self.saved_generation = self.generation;
        }
        Ok(())
    }
}

/// Bytes of text around a place that word moves, indent checks and the input method look at.
pub const NEAR: usize = 4096;

fn rope_string(r: &Rope) -> String {
    let mut s = String::with_capacity(r.len_bytes());
    for c in r.chunks() {
        s.push_str(c);
    }
    s
}

fn max_line(starts: &[u32], len: usize) -> usize {
    let mut m = 0;
    for w in starts.windows(2) {
        m = m.max((w[1] - w[0]) as usize);
    }
    if let Some(l) = starts.last() {
        m = m.max(len - *l as usize);
    }
    m
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.wjson-{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    // giữ quyền của tệp cũ
    if let Ok(m) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Đọc tệp thành văn bản (UTF-8; byte hỏng thành �; bỏ BOM để giữ nguyên khi lưu thì không).
pub fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_undo_redo() {
        let mut d = Document::new("{\"a\": 1}".into(), None);
        d.edit(
            vec![Splice {
                at: 6,
                del: "1".into(),
                ins: "[1,\n2]".into(),
            }],
            (6, 6),
            (12, 12),
            false,
        );
        assert_eq!(d.text().as_str(), "{\"a\": [1,\n2]}");
        assert_eq!(d.line_count(), 2);
        assert!(d.modified());
        assert_eq!(d.undo(), Some((6, 6)));
        assert_eq!(d.text().as_str(), "{\"a\": 1}");
        assert_eq!(d.line_count(), 1);
        assert_eq!(d.redo(), Some((12, 12)));
        assert_eq!(d.text().as_str(), "{\"a\": [1,\n2]}");
    }

    #[test]
    fn typing_merges() {
        let mut d = Document::new(String::new(), None);
        for (i, c) in "abc".chars().enumerate() {
            d.edit(
                vec![Splice {
                    at: i,
                    del: String::new(),
                    ins: c.to_string(),
                }],
                (i, i),
                (i + 1, i + 1),
                true,
            );
        }
        assert_eq!(d.text().as_str(), "abc");
        d.undo();
        assert_eq!(d.text().as_str(), "");
    }

    #[test]
    fn big_line_index_stays_right() {
        let line = "{\"k\": \"vvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvvv\"},\n";
        let mut t = String::from("[\n");
        while t.len() < 5 * 1024 * 1024 {
            t.push_str(line);
        }
        t.push_str("{}]\n");
        let mut d = Document::new(t, None);
        let at = d.line_range(10).start;
        d.edit(
            vec![Splice {
                at,
                del: line.into(),
                ins: "1,\n2,\n".into(),
            }],
            (at, at),
            (at, at),
            false,
        );
        let check = |d: &Document| {
            let t = d.text();
            let starts = json::line_starts(&t);
            assert_eq!(d.line_count(), starts.len());
            for l in [0, 5, 10, 11, 12, 1000, starts.len() - 1] {
                assert_eq!(d.line_range(l).start, starts[l] as usize, "{l}");
                assert_eq!(d.line_of(starts[l] as usize + 1), l);
            }
        };
        check(&d);
        d.undo();
        check(&d);
    }

    #[test]
    fn rope_reads_match_the_string() {
        let t: String = (0..3000).map(|i| format!("\"dòng {i}\": \"{}\",\r\n", "é😀".repeat(i % 5))).collect();
        let d = Document::new(t.clone(), None);
        assert_eq!(*d.text(), t);
        assert_eq!(d.len(), t.len());
        for (b, _) in t.char_indices().step_by(977) {
            assert_eq!(d.floor(b + 1), t.floor_char_boundary(b + 1));
            let (w, at) = d.near(b);
            assert_eq!(&t[at..at + w.len()], w.as_ref());
            assert_eq!(d.slice(b..b + 50), &t[b..t.floor_char_boundary(b + 50)]);
            let next = t[b..].char_indices().nth(3).map_or(t.len(), |(i, _)| b + i);
            assert_eq!(d.chars_after(b, 3, t.len()), next);
            assert_eq!(d.count_chars(0..b), t[..b].chars().count());
        }
        let starts = json::line_starts(&t);
        for l in [0, 1, 500, 2999, 3000] {
            let r = d.line_range(l);
            assert_eq!(r.start, starts[l] as usize);
            assert_eq!(d.line_of(r.start), l);
        }
        assert_eq!(d.line_count(), starts.len());
        assert!(!d.is_blank());
        assert!(Document::new(" \n\t".into(), None).is_blank());
    }

    #[test]
    fn folds() {
        let p = parse_now(
            Arc::new("{\n \"a\": [\n  1\n ], \"b\": {}\n}".into()),
            Lines::Auto,
            1,
            None,
            None,
        )
        .unwrap();
        assert_eq!(p.folds, vec![(0, 4), (1, 3)]);
    }
}
