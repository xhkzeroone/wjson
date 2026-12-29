//! Một tài liệu đang mở: văn bản (nguồn duy nhất), lịch sử hoàn tác, bản parse gần nhất.
//!
//! Mọi thay đổi, dù gõ trong ô văn bản hay sửa trên cây, đều là các *splice* trên văn bản; cây
//! được parse lại sau đó (luồng nền nếu tài liệu lớn). Nhờ vậy phần không sửa giữ nguyên thụt
//! lề, comment và thứ tự như trong tệp gốc.

use std::path::{Path, PathBuf};
use std::sync::Arc;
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
    pub text: Arc<String>,
    pub line_starts: Vec<u32>,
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
            line_starts: vec![],
            max_line: 0,
            text: Arc::new(text),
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
        d.reindex();
        d
    }

    pub fn modified(&self) -> bool {
        self.generation != self.saved_generation
    }

    fn reindex(&mut self) {
        self.line_starts = json::line_starts(&self.text);
        self.max_line = max_line(&self.line_starts, self.text.len());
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
        self.line_starts.len()
    }

    pub fn line_range(&self, l: usize) -> std::ops::Range<usize> {
        let s = self
            .line_starts
            .get(l)
            .copied()
            .unwrap_or(self.text.len() as u32) as usize;
        let e = self
            .line_starts
            .get(l + 1)
            .map_or(self.text.len(), |e| *e as usize - 1);
        s..e.max(s)
    }

    pub fn line_of(&self, off: usize) -> usize {
        json::line_of(&self.line_starts, off)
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
        let big = self.text.len() > 4 * 1024 * 1024;
        let t = Arc::make_mut(&mut self.text);
        for s in splices {
            let end = (s.at + s.del.len()).min(t.len());
            t.replace_range(s.at..end, &s.ins);
            if big {
                // dòng: chỉ sửa phần bị đổi
                let l0 = json::line_of(&self.line_starts, s.at);
                let removed = s.del.bytes().filter(|b| *b == b'\n').count();
                let delta = s.ins.len() as i64 - s.del.len() as i64;
                let mut add: Vec<u32> = vec![];
                for (k, b) in s.ins.bytes().enumerate() {
                    if b == b'\n' {
                        add.push((s.at + k + 1) as u32);
                    }
                }
                let tail_from = l0 + 1 + removed;
                let n = self.line_starts.len();
                for v in &mut self.line_starts[tail_from.min(n)..] {
                    *v = (*v as i64 + delta) as u32;
                }
                self.line_starts
                    .splice(l0 + 1..tail_from.min(self.line_starts.len()), add);
            }
        }
        if big {
            self.max_line = self
                .max_line
                .max(splices.iter().map(|s| s.ins.len()).max().unwrap_or(0));
        } else {
            self.line_starts = json::line_starts(t);
            self.max_line = max_line(&self.line_starts, t.len());
        }
        self.generation += 1;
        self.state = ParseState::Pending;
        self.last_edit = Instant::now();
    }

    /// Thay cả văn bản (định dạng, rút gọn…) thành một bước hoàn tác.
    pub fn replace_all(&mut self, text: String, cursor: usize) {
        let old = self.text.as_str().to_string();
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
                && self.text.len() < SMALL
            {
                j.cancel.store(true, Ordering::Relaxed);
                self.job = None;
            }
            if self.job.is_none() {
                let wait = if self.text.len() < SMALL {
                    Duration::ZERO
                } else if self.text.len() < 8 << 20 {
                    Duration::from_millis(300)
                } else {
                    Duration::from_millis(900)
                };
                let since = self.last_edit.elapsed();
                if since >= wait {
                    if self.text.len() < SMALL {
                        let r =
                            parse_now(self.text.clone(), self.lines, self.generation, None, None);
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
                self.parsed = Some(Arc::new(p));
                if current {
                    self.state = ParseState::Ok;
                }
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
        let text = self.text.clone();
        let lines = self.lines;
        let generation = self.generation;
        let (p2, c2, ctx2) = (progress.clone(), cancel.clone(), ctx.clone());
        let total = text.len();
        let spawned = std::thread::Builder::new()
            .name("wjson-parse".into())
            .spawn(move || {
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
        write_atomic(path, self.text.as_bytes())?;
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
        assert_eq!(d.text.as_str(), "{\"a\": [1,\n2]}");
        assert_eq!(d.line_count(), 2);
        assert!(d.modified());
        assert_eq!(d.undo(), Some((6, 6)));
        assert_eq!(d.text.as_str(), "{\"a\": 1}");
        assert_eq!(d.line_count(), 1);
        assert_eq!(d.redo(), Some((12, 12)));
        assert_eq!(d.text.as_str(), "{\"a\": [1,\n2]}");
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
        assert_eq!(d.text.as_str(), "abc");
        d.undo();
        assert_eq!(d.text.as_str(), "");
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
        let at = d.line_starts[10] as usize;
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
        assert_eq!(d.line_starts, json::line_starts(&d.text));
        d.undo();
        assert_eq!(d.line_starts, json::line_starts(&d.text));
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
