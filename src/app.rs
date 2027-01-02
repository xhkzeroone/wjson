//! Cửa sổ: tab trên thanh tiêu đề, trang Bắt đầu, thanh công cụ, thanh trạng thái, lệnh, hộp
//! thoại. Nội dung tab tài liệu ở `docview`, tab so sánh ở `compare`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, Event, FontFamily, FontId, Id, Key, KeyboardShortcut, Modifiers, Pos2, Rect,
    RichText, Sense, Ui, vec2,
};
use w11ui::dnd::{Dnd, DndEvent};
use w11ui::icons::{self, Icon};
use w11ui::instance::Instance;
use w11ui::json::highlight::Palette;
use w11ui::json::view::Part;
use w11ui::json::write::{Format as JFormat, Indent};
use w11ui::tabs::{TabEvent, TabIcon};
use w11ui::textinput::{Surrounding, TextInput};
use w11ui::tokens as tk;
use w11ui::{GlobalMenu, ctxmenu};

use crate::compare::{self, CompareTab, Input};
use crate::dialogs;
use crate::doc::{self, Document};
use crate::menu::{self, Action, Entry, MenuState};
use crate::settings::{self, Settings};
use crate::tab::{DocTab, Mode};
use crate::{edit, schema, table};

/// Tệp lớn hơn thế này đọc ở luồng nền.
const READ_BG: u64 = 2 << 20;

pub enum Tab {
    Start(u64),
    Doc(Box<DocTab>),
    Compare(Box<CompareTab>),
}

impl Tab {
    pub fn id(&self) -> u64 {
        match self {
            Tab::Start(id) => *id,
            Tab::Doc(t) => t.id,
            Tab::Compare(t) => t.id,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Tab::Start(_) => tr!("tab.start"),
            Tab::Doc(t) => t.title(),
            Tab::Compare(t) => t.title(),
        }
    }

    pub fn modified(&self) -> bool {
        matches!(self, Tab::Doc(t) if t.doc.modified() && !(t.doc.path.is_none() && t.doc.text.trim().is_empty()))
    }

    fn pristine(&self) -> bool {
        match self {
            Tab::Start(_) => true,
            Tab::Doc(t) => t.is_pristine(),
            Tab::Compare(_) => false,
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Prompt {
    Tab(u64),
    Window,
}

/// Chỗ nhận chữ dán từ clipboard (sau `RequestPaste`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PasteTo {
    NewTab,
    Compare { id: u64, right: bool },
}

pub struct CtxMenu {
    pub pos: Pos2,
    pub fresh: bool,
}

pub struct FontDlg {
    families: Vec<String>,
    filter: String,
    family: String,
    size: f32,
    bg: Option<[u8; 3]>,
    fg: Option<[u8; 3]>,
}

pub struct App {
    pub settings: Settings,
    pub tabs: Vec<Tab>,
    pub active: usize,
    instance: Option<Instance>,
    menu: Option<GlobalMenu<Action>>,
    dnd: Option<Dnd>,
    ti: Option<TextInput>,
    first_frame: bool,
    pub inject: Vec<Event>,
    pub pending: Vec<Action>,
    file_dlg: Option<dialogs::Pending>,
    window: Option<w11ui::filechooser::WindowRef>,
    prompt: Option<Prompt>,
    saving_for_close: bool,
    closing: bool,
    pub error: Option<String>,
    about: bool,
    pub toast: Option<(String, Instant)>,
    last_check: Instant,
    last_title: String,
    zoom_acc: f32,
    recent_checked: Instant,
    pub paste_to: Option<PasteTo>,
    pasted: Vec<(PasteTo, String)>,
    font_dlg: Option<FontDlg>,
    fonts_loaded: HashSet<String>,
    pub ctx_menu: Option<CtxMenu>,
    pub content_rect: Rect,
    /// Ô văn bản của tab đang có focus (cho bộ gõ).
    pub editor_focused: bool,
}

fn cmd() -> Modifiers {
    Modifiers::COMMAND
}

pub fn home() -> PathBuf {
    w11ui::xdg::home_dir()
}

/// `/home/me/x/y.json` → `~/x/y.json`.
pub fn tilde(p: &Path) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Ok(r) if h != Path::new("/") => format!("~/{}", r.display()),
        _ => p.display().to_string(),
    }
}

pub fn spawn_detached(cmd: &str, arg: &std::ffi::OsStr) {
    use std::os::unix::process::CommandExt;
    // the app that opens raises its window (activation token), also when it only adds a tab
    if cmd == "xdg-open" {
        let _ = w11ui::xdg::open_detached(arg);
        return;
    }
    let _ = std::process::Command::new(cmd)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
}

fn spawn_self(args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .args(args)
        .process_group(0)
        .spawn()
        .map(|_| ())
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        settings: Settings,
        files: Vec<PathBuf>,
        compare: bool,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        w11ui::style::install(ctx, &w11ui::style::Options::default());
        // Ctrl+= / Ctrl+- / Ctrl+0 thu phóng tài liệu, không phải cả cửa sổ
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let menu = match GlobalMenu::start(ctx) {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("DBusMenu: {e}");
                None
            }
        };
        let instance = match Instance::listen(crate::APP_ID, ctx) {
            Ok(i) => Some(i),
            Err(e) => {
                eprintln!("instance: {e}");
                None
            }
        };
        let mut app = App {
            settings,
            tabs: vec![],
            active: 0,
            instance,
            menu,
            dnd: None,
            ti: None,
            first_frame: true,
            inject: vec![],
            pending: vec![],
            file_dlg: None,
            window: None,
            prompt: None,
            saving_for_close: false,
            closing: false,
            error: None,
            about: false,
            toast: None,
            last_check: Instant::now(),
            last_title: String::new(),
            zoom_acc: 1.0,
            recent_checked: Instant::now(),
            paste_to: None,
            pasted: vec![],
            font_dlg: None,
            fonts_loaded: HashSet::new(),
            ctx_menu: None,
            content_rect: Rect::NOTHING,
            editor_focused: false,
        };
        let fam = app.settings.font_family.clone();
        app.load_font(ctx, &fam);
        app.open_args(ctx, files, compare);
        if app.tabs.is_empty() {
            app.tabs.push(Tab::Start(crate::tab::next_id()));
        }
        app
    }

    fn open_args(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, compare: bool) {
        if compare && files.len() >= 2 {
            self.compare_files(ctx, &files[0], &files[1]);
            for f in &files[2..] {
                self.open_path(f);
            }
        } else {
            for f in &files {
                self.open_path(f);
            }
        }
    }

    pub fn doc_tab(&mut self) -> Option<&mut DocTab> {
        match self.tabs.get_mut(self.active) {
            Some(Tab::Doc(t)) => Some(t),
            _ => None,
        }
    }

    fn doc_tab_ref(&self) -> Option<&DocTab> {
        match self.tabs.get(self.active) {
            Some(Tab::Doc(t)) => Some(t),
            _ => None,
        }
    }

    pub fn toast(&mut self, s: String) {
        self.toast = Some((s, Instant::now()));
    }

    // -----------------------------------------------------------------------------------------
    // Phông

    fn load_font(&mut self, ctx: &egui::Context, family: &str) {
        if family.is_empty() || !self.fonts_loaded.insert(family.to_string()) {
            return;
        }
        let Some((file, index)) = settings::font_file(family) else {
            return;
        };
        let Ok(bytes) = std::fs::read(&file) else {
            return;
        };
        let mut defs = ctx.fonts(|f| f.definitions().clone());
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        let key = format!("user:{family}");
        defs.font_data.insert(key.clone(), Arc::new(data));
        let mut list = vec![key];
        list.extend(
            defs.families
                .get(&FontFamily::Monospace)
                .cloned()
                .unwrap_or_default(),
        );
        defs.families.insert(FontFamily::Name(family.into()), list);
        ctx.set_fonts(defs);
    }

    /// Phông đơn cách của nội dung, theo thu phóng của tab.
    pub fn mono(&self, ctx: &egui::Context, zoom: u32) -> FontId {
        let size = self.settings.font_size * zoom as f32 / 100.0;
        let fam = &self.settings.font_family;
        let ready = !fam.is_empty()
            && self.fonts_loaded.contains(fam)
            && ctx.fonts(|f| {
                f.families()
                    .contains(&FontFamily::Name(fam.as_str().into()))
            });
        if ready {
            FontId::new(size, FontFamily::Name(fam.as_str().into()))
        } else {
            FontId::monospace(size)
        }
    }

    /// Nền, chữ và bảng màu cú pháp của vùng nội dung.
    pub fn colors(&self, v: &egui::Visuals) -> (Color32, Color32, Palette) {
        let (bg, fg) = w11ui::colortheme::resolve(
            self.settings.bg,
            self.settings.fg,
            v.extreme_bg_color,
            v.text_color(),
        );
        let pal = if self.settings.bg.is_some() {
            Palette::for_bg(bg)
        } else {
            Palette::new(v.dark_mode)
        };
        (bg, fg, pal)
    }

    // -----------------------------------------------------------------------------------------
    // Tab

    pub fn activate(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            self.ctx_menu = None;
        }
    }

    fn next_untitled(&self) -> usize {
        self.tabs
            .iter()
            .filter_map(|t| match t {
                Tab::Doc(d) if d.doc.path.is_none() => Some(d.untitled),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Tab mới ở cuối; trang Bắt đầu / tab trống chưa đụng tới đang hiện thì thay chỗ nó.
    fn place(&mut self, t: Tab) {
        if self.tabs.get(self.active).is_some_and(|x| x.pristine()) {
            self.tabs[self.active] = t;
            let a = self.active;
            self.activate(a);
        } else {
            self.tabs.push(t);
            let n = self.tabs.len() - 1;
            self.activate(n);
        }
    }

    /// "+" và Ctrl+T: trang Bắt đầu ở tab mới, cuối hàng.
    fn start_tab(&mut self) {
        self.tabs.push(Tab::Start(crate::tab::next_id()));
        let n = self.tabs.len() - 1;
        self.activate(n);
    }

    /// Ctrl+N: tài liệu trống ngay.
    pub fn new_doc(&mut self, text: String) {
        let mut t = DocTab::new(
            Document::new(text, None),
            &self.settings,
            self.next_untitled(),
        );
        if t.doc.text.trim().is_empty() {
            t.mode = Mode::Split;
            t.ed.request_focus = true;
        }
        t.doc.saved_generation = if t.doc.text.is_empty() {
            t.doc.generation
        } else {
            0
        };
        let start_like = matches!(self.tabs.get(self.active), Some(Tab::Start(_)));
        if start_like {
            self.tabs[self.active] = Tab::Doc(Box::new(t));
        } else {
            self.tabs.push(Tab::Doc(Box::new(t)));
            self.active = self.tabs.len() - 1;
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t, Tab::Doc(d) if d.doc.path.as_deref() == Some(path.as_path())))
        {
            self.activate(i);
            return;
        }
        if path.is_dir() {
            self.error = Some(tr!("err.is_dir", p = tilde(&path)));
            return;
        }
        let size = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) => {
                self.error = Some(tr!("err.open", p = tilde(&path), e = e));
                return;
            }
        };
        let t = if size > READ_BG {
            DocTab::reading(&path, &self.settings)
        } else {
            match doc::read_text(&path) {
                Ok(text) => {
                    let mut d = Document::new(text, Some(path.clone()));
                    d.disk_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                    DocTab::new(d, &self.settings, 0)
                }
                Err(e) => {
                    self.error = Some(tr!("err.open", p = tilde(&path), e = e));
                    return;
                }
            }
        };
        self.place(Tab::Doc(Box::new(t)));
        self.settings.add_recent(&path);
    }

    pub fn compare_files(&mut self, ctx: &egui::Context, a: &Path, b: &Path) {
        let (l, r) = match (Input::from_file(a), Input::from_file(b)) {
            (Ok(l), Ok(r)) => (l, r),
            (Err(e), _) => {
                self.error = Some(tr!("err.open", p = tilde(a), e = e));
                return;
            }
            (_, Err(e)) => {
                self.error = Some(tr!("err.open", p = tilde(b), e = e));
                return;
            }
        };
        let mut t = CompareTab::new(l, r, &self.settings);
        t.run(ctx);
        self.place(Tab::Compare(Box::new(t)));
    }

    fn close_tab(&mut self, ctx: &egui::Context, i: usize, force: bool) {
        if i >= self.tabs.len() {
            return;
        }
        if !force && self.tabs[i].modified() {
            self.activate(i);
            self.prompt = Some(Prompt::Tab(self.tabs[i].id()));
            return;
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            // tab cuối: cửa sổ đóng, như các app khác
            self.closing = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.tabs.push(Tab::Start(crate::tab::next_id()));
            self.active = 0;
            return;
        }
        let a = if self.active > i || (self.active == i && self.active >= self.tabs.len()) {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.activate(a.min(self.tabs.len() - 1));
    }

    fn find_tab(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id() == id)
    }

    /// Lưu tab `i`; `false` nếu cần tên tệp trước (hộp thoại đã mở).
    fn save(&mut self, ctx: &egui::Context, i: usize, close_after: bool) -> bool {
        let Some(Tab::Doc(t)) = self.tabs.get_mut(i) else {
            return true;
        };
        let Some(p) = t.doc.path.clone() else {
            self.save_as(ctx, i, close_after);
            return false;
        };
        match t.doc.save_to(&p) {
            Ok(()) => {
                t.conflict = false;
                t.missing = false;
                self.settings.add_recent(&p);
                true
            }
            Err(e) => {
                self.error = Some(tr!("err.save", p = tilde(&p), e = e));
                false
            }
        }
    }

    fn save_as(&mut self, ctx: &egui::Context, i: usize, close: bool) {
        if self.file_dlg.is_some() {
            return;
        }
        let Some(Tab::Doc(t)) = self.tabs.get(i) else {
            return;
        };
        let start = match &t.doc.path {
            Some(p) => p.clone(),
            None => {
                let dir = home().join("Documents");
                let dir = if dir.is_dir() { dir } else { home() };
                dir.join(format!("{}.json", t.title()))
            }
        };
        let id = t.id;
        self.file_dlg = Some(dialogs::spawn(
            ctx,
            dialogs::Kind::SaveAs { id, close },
            &start,
            &tr!("act.save_as"),
            self.window,
        ));
    }

    fn start_dir(&self) -> PathBuf {
        self.doc_tab_ref()
            .and_then(|t| t.path())
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(home)
    }

    fn file_dialog(&mut self, ctx: &egui::Context, kind: dialogs::Kind, title: String) {
        if self.file_dlg.is_some() {
            return;
        }
        let start = self.start_dir();
        let start = match &kind {
            dialogs::Kind::ExportCsv(_) => {
                let name = self
                    .doc_tab_ref()
                    .map(|t| t.title())
                    .unwrap_or_else(|| "table".into());
                let stem = Path::new(&name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(name);
                start.join(format!("{stem}.csv"))
            }
            _ => start,
        };
        self.file_dlg = Some(dialogs::spawn(ctx, kind, &start, &title, self.window));
    }

    fn poll_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.file_dlg else { return };
        let Some(paths) = p.poll(ctx) else { return };
        let p = self.file_dlg.take().unwrap();
        let first = paths.first().cloned();
        match p.kind {
            dialogs::Kind::Open => {
                for f in paths {
                    self.open_path(&f);
                }
            }
            dialogs::Kind::SaveAs { id, close } => {
                let i = self.find_tab(id);
                match (first, i) {
                    (Some(f), Some(i)) => {
                        let f = if f.extension().is_none() {
                            f.with_extension("json")
                        } else {
                            f
                        };
                        let Some(Tab::Doc(t)) = self.tabs.get_mut(i) else {
                            return;
                        };
                        match t.doc.save_to(&f) {
                            Ok(()) => {
                                self.settings.add_recent(&f);
                                if close {
                                    self.close_tab(ctx, i, true);
                                }
                                if self.saving_for_close {
                                    self.continue_close(ctx);
                                }
                            }
                            Err(e) => {
                                self.saving_for_close = false;
                                self.error = Some(tr!("err.save", p = tilde(&f), e = e));
                            }
                        }
                    }
                    _ => self.saving_for_close = false,
                }
            }
            dialogs::Kind::ExportCsv(id) => {
                let (Some(f), Some(i)) = (first, self.find_tab(id)) else {
                    return;
                };
                let f = if f.extension().is_none() {
                    f.with_extension("csv")
                } else {
                    f
                };
                if let Tab::Doc(t) = &self.tabs[i]
                    && let Some(d) = t.tree_doc()
                {
                    let csv = table::to_csv(d, &t.table);
                    match doc::write_atomic(&f, csv.as_bytes()) {
                        Ok(()) => self.toast(tr!("toast.exported", p = tilde(&f))),
                        Err(e) => self.error = Some(tr!("err.save", p = tilde(&f), e = e)),
                    }
                }
            }
            dialogs::Kind::CompareSide { id, right } => {
                let (Some(f), Some(i)) = (first, self.find_tab(id)) else {
                    return;
                };
                match Input::from_file(&f) {
                    Ok(inp) => {
                        if let Tab::Compare(t) = &mut self.tabs[i] {
                            if right {
                                t.right = inp;
                            } else {
                                t.left = inp;
                            }
                        }
                    }
                    Err(e) => self.error = Some(tr!("err.open", p = tilde(&f), e = e)),
                }
            }
            dialogs::Kind::CompareWith(id) => {
                let (Some(f), Some(i)) = (first, self.find_tab(id)) else {
                    return;
                };
                let Tab::Doc(t) = &self.tabs[i] else { return };
                let left = Input {
                    text: t.doc.text.as_str().to_string(),
                    path: t.doc.path.clone(),
                    error: None,
                };
                match Input::from_file(&f) {
                    Ok(right) => {
                        let mut c = CompareTab::new(left, right, &self.settings);
                        c.run(ctx);
                        self.tabs.push(Tab::Compare(Box::new(c)));
                        let n = self.tabs.len() - 1;
                        self.activate(n);
                    }
                    Err(e) => self.error = Some(tr!("err.open", p = tilde(&f), e = e)),
                }
            }
            dialogs::Kind::Schema(id) => {
                let (Some(f), Some(i)) = (first, self.find_tab(id)) else {
                    return;
                };
                if let Tab::Doc(t) = &mut self.tabs[i] {
                    t.schema.manual = Some(schema::Source::File(f));
                    t.schema.off = false;
                    t.schema.checked = 0;
                }
            }
        }
    }

    /// Đóng cửa sổ sau "Lưu": lưu tab có tệp, hỏi tên cho phần còn lại.
    fn continue_close(&mut self, ctx: &egui::Context) {
        for i in 0..self.tabs.len() {
            let has_path = matches!(&self.tabs[i], Tab::Doc(t) if t.doc.path.is_some());
            if self.tabs[i].modified() && has_path && !self.save(ctx, i, false) {
                self.saving_for_close = false;
                return;
            }
        }
        if let Some(i) = self.tabs.iter().position(|t| t.modified()) {
            self.saving_for_close = true;
            self.activate(i);
            self.save_as(ctx, i, false);
            return;
        }
        self.saving_for_close = false;
        self.closing = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn reload(&mut self, i: usize) {
        let s = &self.settings;
        let Some(Tab::Doc(t)) = self.tabs.get_mut(i) else {
            return;
        };
        let Some(p) = t.doc.path.clone() else { return };
        let big = std::fs::metadata(&p)
            .map(|m| m.len() > READ_BG)
            .unwrap_or(false);
        let keep = (
            t.mode,
            t.indent,
            t.zoom,
            t.status_bar,
            t.inspector,
            t.untitled,
        );
        let mut n = if big {
            DocTab::reading(&p, s)
        } else {
            match doc::read_text(&p) {
                Ok(text) => {
                    // giữ lịch sử hoàn tác: thay chữ như một bước sửa
                    if *t.doc.text != text {
                        let cur = t.ed.cursor.min(text.len());
                        t.doc.replace_all(text, cur);
                        t.doc.saved_generation = t.doc.generation;
                    }
                    t.doc.disk_mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                    t.conflict = false;
                    t.missing = false;
                    return;
                }
                Err(e) => {
                    self.error = Some(tr!("err.open", p = tilde(&p), e = e));
                    return;
                }
            }
        };
        (
            n.mode,
            n.indent,
            n.zoom,
            n.status_bar,
            n.inspector,
            n.untitled,
        ) = keep;
        n.id = t.id;
        **t = n;
    }

    /// Tệp bị chương trình khác đổi: tab chưa sửa thì đọc lại, đã sửa thì báo.
    fn check_files(&mut self, ctx: &egui::Context) {
        if self.last_check.elapsed() < Duration::from_millis(1000) {
            return;
        }
        self.last_check = Instant::now();
        let mut reload = vec![];
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let Tab::Doc(t) = tab else { continue };
            if t.reading.is_some() {
                continue;
            }
            let Some(p) = t.doc.path.clone() else {
                continue;
            };
            let now = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            if now == t.doc.disk_mtime {
                continue;
            }
            match now {
                None => t.missing = true,
                Some(_) if t.doc.modified() => {
                    t.conflict = true;
                    t.missing = false;
                    t.doc.disk_mtime = now;
                }
                Some(_) => reload.push(i),
            }
            ctx.request_repaint();
        }
        for i in reload {
            self.reload(i);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Lệnh

    fn set_zoom(&mut self, z: u32) {
        let z = z.clamp(30, 400);
        match self.tabs.get_mut(self.active) {
            Some(Tab::Doc(t)) => t.zoom = z,
            Some(Tab::Compare(t)) => t.zoom = z,
            _ => return,
        }
        self.settings.remember(|s| s.zoom = z);
    }

    fn cur_zoom(&self) -> u32 {
        match self.tabs.get(self.active) {
            Some(Tab::Doc(t)) => t.zoom,
            Some(Tab::Compare(t)) => t.zoom,
            _ => 100,
        }
    }

    pub fn set_mode(&mut self, m: Mode) {
        let Some(t) = self.doc_tab() else { return };
        if t.mode == m {
            return;
        }
        t.mode = m;
        // chữ hiện ra: tới nút đang chọn
        if m.shows_text() {
            if let (Some(sel), Some(d)) = (t.tree.selected, t.shown.clone())
                && d.generation == t.doc.generation
                && (sel as usize) < d.doc.len()
            {
                let off = d.doc.member_start(sel);
                t.ed.goto(&t.doc, off);
                t.last_cursor = t.ed.cursor;
            }
            t.ed.request_focus = m == Mode::Text;
        }
        if m == Mode::Table
            && let Some(d) = t.shown.clone()
        {
            let sel = t.tree.selected;
            if t.table.array.is_none() || !t.table.pinned {
                t.table.follow(&d.doc, sel);
            }
            if t.table.array.is_none() {
                t.table.on_parsed(&d.doc, sel);
            }
            if let Some(n) = sel {
                t.table.reveal_node(&d.doc, n);
            }
        }
        if m.shows_tree() {
            t.tree.focus = true;
        }
        self.settings.remember(|s| s.mode = m);
    }

    fn format(&mut self, ctx: &egui::Context, f: JFormat) {
        let Some(t) = self.doc_tab() else { return };
        if t.reformat(f, ctx).is_err() {
            if t.doc.error().is_some() {
                self.error = Some(tr!("err.fix_first"));
                self.pending.push(Action::GotoError);
            }
        } else {
            let msg = if f.indent.is_none() {
                tr!("toast.minified")
            } else {
                tr!("toast.formatted")
            };
            self.toast(msg);
        }
    }

    /// Nút đang chọn và bản parse (đúng với văn bản) của tab.
    fn selected(&mut self) -> Option<(Arc<crate::doc::Parsed>, u32)> {
        let t = self.doc_tab()?;
        let p = t.shown.clone()?;
        let s = t.tree.selected.filter(|&s| (s as usize) < p.doc.len())?;
        Some((p, s))
    }

    pub fn node_action(&mut self, ctx: &egui::Context, a: Action, node: Option<u32>) {
        use Action::*;
        let Some((p, sel)) = self.selected() else {
            return;
        };
        let i = node.unwrap_or(sel);
        let d = &p.doc;
        if i as usize >= d.len() {
            return;
        }
        match a {
            CopyPath => {
                ctx.copy_text(d.path(i));
                self.toast(tr!("toast.copied_path"));
                return;
            }
            CopyValue => {
                let s = match d.kind(i) {
                    w11ui::json::Kind::Str => d.str_value(i).into_owned(),
                    k if k.is_container() => {
                        w11ui::json::write::write_node(d, i, JFormat::minify(), 0)
                    }
                    _ => d.raw(i).to_string(),
                };
                ctx.copy_text(s);
                self.toast(tr!("toast.copied_value"));
                return;
            }
            CopyBlock => {
                let t = self.doc_tab_ref().unwrap();
                let f = JFormat::pretty(t.indent);
                let v = w11ui::json::write::write_node(d, i, f, 0);
                let s = match d.key(i) {
                    Some(k) if d.parent(i).is_some_and(|x| !(d.lines && x == 0)) => {
                        format!("{}: {v}", w11ui::json::quote(&k))
                    }
                    _ => v,
                };
                ctx.copy_text(s);
                self.toast(tr!("toast.copied_block"));
                return;
            }
            _ => {}
        }
        let Some(t) = self.doc_tab() else { return };
        if !t.tree_is_fresh() {
            return;
        }
        if !t.mode.shows_tree() && matches!(a, EditValue | RenameKey) {
            t.mode = Mode::Split;
        }
        let unit = t.unit();
        match a {
            EditValue => {
                if !d.kind(i).is_container() {
                    t.tree.selected = Some(i);
                    t.tree.editing = Some(w11ui::json::view::Editing::new(
                        i,
                        Part::Value,
                        crate::tab::edit_text(d, i, Part::Value),
                    ));
                }
            }
            RenameKey => {
                if d.key(i).is_some() && d.parent(i).is_some_and(|x| !(d.lines && x == 0)) {
                    t.tree.selected = Some(i);
                    t.tree.editing = Some(w11ui::json::view::Editing::new(
                        i,
                        Part::Key,
                        crate::tab::edit_text(d, i, Part::Key),
                    ));
                }
            }
            AddAfter => match d.parent(i) {
                Some(par) => {
                    let key = edit::free_key(d, par);
                    let v = edit::new_value_like(d, par);
                    if let Some((s, off)) = edit::insert_after(d, i, Some(&key), &v, unit) {
                        let part = if d.kind(par) == w11ui::json::Kind::Obj {
                            Part::Key
                        } else {
                            Part::Value
                        };
                        t.apply(s, Some((off, Some(part))));
                    }
                }
                None => {
                    self.node_action(ctx, AddChild, Some(i));
                }
            },
            AddChild => {
                if d.kind(i).is_container() {
                    let key = edit::free_key(d, i);
                    let v = edit::new_value_like(d, i);
                    if let Some((s, off)) = edit::append_child(d, i, Some(&key), &v, unit) {
                        let part = if d.kind(i) == w11ui::json::Kind::Obj {
                            Part::Key
                        } else {
                            Part::Value
                        };
                        t.tree.set_open(i, true);
                        t.apply(s, Some((off, Some(part))));
                    }
                }
            }
            DeleteNode => {
                if let Some(s) = edit::delete(d, i) {
                    let off = d.node(i).start as usize;
                    let at = s.first().map_or(off, |x| x.at);
                    t.apply(s, Some((at, None)));
                }
            }
            _ => {}
        }
    }

    pub fn goto_error(&mut self) {
        let Some(t) = self.doc_tab() else { return };
        let Some(off) = t.doc.error().map(|e| e.offset) else {
            return;
        };
        if !t.mode.shows_text() && t.shown.is_some() {
            t.mode = Mode::Split;
        }
        t.ed.goto(&t.doc, off);
        t.ed.request_focus = true;
    }

    fn next_problem(&mut self) {
        let Some(t) = self.doc_tab() else { return };
        let n = t.schema.problems.len();
        if n == 0 {
            return;
        }
        let k = t.schema.current % n;
        t.schema.current = (k + 1) % n;
        let pr = t.schema.problems[k].clone();
        let Some(p) = t.shown.clone() else { return };
        if (pr.node as usize) < p.doc.len() {
            t.tree.reveal(&p.doc, pr.node);
            t.last_selected = Some(pr.node);
            if t.mode.shows_text() {
                let r = crate::tab::problem_range(&p.doc, &pr);
                t.ed.select_range(&t.doc, r, false);
                t.last_cursor = t.ed.cursor;
            }
        }
        self.toast(format!("{}/{} · {}", k + 1, n, pr.msg));
    }

    fn run(&mut self, ctx: &egui::Context, a: Action) {
        use Action::*;
        let is_doc = self.doc_tab_ref().is_some();
        let text_focus = self.doc_tab_ref().is_some_and(|t| t.mode.shows_text());
        match a {
            NewDoc => self.new_doc(String::new()),
            StartTab => self.start_tab(),
            NewWindow => {
                let _ = spawn_self(&[crate::NEW_WINDOW_ARG.as_ref()]);
            }
            Open => {
                let start = self.start_dir();
                if self.file_dlg.is_none() {
                    self.file_dlg = Some(dialogs::spawn(
                        ctx,
                        dialogs::Kind::Open,
                        &start,
                        &tr!("act.open"),
                        self.window,
                    ));
                }
            }
            OpenRecent(i) => {
                if let Some(p) = self.settings.recent.get(i).cloned() {
                    self.open_path(&p);
                }
            }
            ClearRecent => self.settings.clear_recent(),
            PasteNewTab => {
                self.paste_to = Some(crate::app::PasteTo::NewTab);
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Compare => {
                let t = CompareTab::new(Input::default(), Input::default(), &self.settings);
                self.place(Tab::Compare(Box::new(t)));
            }
            CompareWithFile => {
                if let Some(id) = self.doc_tab_ref().map(|t| t.id) {
                    self.file_dialog(ctx, dialogs::Kind::CompareWith(id), tr!("act.compare_with"));
                }
            }
            Save => {
                let i = self.active;
                self.save(ctx, i, false);
            }
            SaveAs => {
                let i = self.active;
                self.save_as(ctx, i, false);
            }
            ExportCsv => {
                if let Some(t) = self.doc_tab_ref()
                    && t.table.array.is_some()
                {
                    let id = t.id;
                    self.file_dialog(ctx, dialogs::Kind::ExportCsv(id), tr!("act.export_csv"));
                }
            }
            Reload => {
                let i = self.active;
                self.reload(i);
            }
            OpenFolder => {
                if let Some(p) = self.doc_tab_ref().and_then(|t| t.path()) {
                    w11ui::xdg::show_in_folder(p);
                }
            }
            CopyFilePath => {
                if let Some(p) = self.doc_tab_ref().and_then(|t| t.path()) {
                    ctx.copy_text(p.display().to_string());
                    self.toast(tr!("toast.copied_path"));
                }
            }
            CloseTab => {
                let i = self.active;
                self.close_tab(ctx, i, false);
            }
            CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Undo => {
                if let Some(t) = self.doc_tab() {
                    t.undo();
                }
            }
            Redo => {
                if let Some(t) = self.doc_tab() {
                    t.redo();
                }
            }
            Cut | Paste | SelectAll if !text_focus => {}
            Cut => {
                if let Some(t) = self.doc_tab() {
                    t.ed.request_focus = true;
                }
                self.inject.push(Event::Cut);
            }
            Copy => {
                let tree = self.doc_tab_ref().is_some_and(|t| !t.ed.focused);
                if tree {
                    self.node_action(ctx, CopyBlock, None);
                } else {
                    self.inject.push(Event::Copy);
                }
            }
            Paste => {
                if let Some(t) = self.doc_tab() {
                    t.ed.request_focus = true;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            SelectAll => {
                if let Some(t) = self.doc_tab() {
                    let n = t.doc.text.len();
                    t.ed.set_cursor(n, 0);
                    t.ed.request_focus = true;
                }
            }
            Find => {
                if let Some(t) = self.doc_tab() {
                    t.find.open = true;
                    t.find.focus = true;
                    if !t.find.opts.keys && !t.find.opts.values {
                        t.find.opts.keys = true;
                        t.find.opts.values = true;
                    }
                    // chữ đang chọn trong ô văn bản thành câu tìm
                    let sel = t.ed.selection();
                    if t.ed.focused && !sel.is_empty() && sel.len() < 200 {
                        let s = &t.doc.text[sel];
                        if !s.contains('\n') {
                            t.find.opts.query = s.trim_matches('"').to_string();
                        }
                    }
                }
            }
            FindNext | FindPrev => {
                if let Some(t) = self.doc_tab() {
                    if t.find.opts.query.is_empty() {
                        self.pending.push(Find);
                    } else {
                        t.step_hit(a == FindNext);
                    }
                }
            }
            CopyPath | CopyValue | CopyBlock | EditValue | RenameKey | AddAfter | AddChild
            | DeleteNode => self.node_action(ctx, a, None),
            Format => {
                let Some(t) = self.doc_tab_ref() else { return };
                // đã đẹp rồi thì rút gọn (Ctrl+Shift+F bật qua lại)
                let f = if t.is_pretty() {
                    w11ui::json::write::Format::minify()
                } else {
                    w11ui::json::write::Format::pretty(t.indent)
                };
                self.format(ctx, f);
            }
            Minify => self.format(ctx, w11ui::json::write::Format::minify()),
            SortKeys => {
                let Some(t) = self.doc_tab_ref() else { return };
                let f = w11ui::json::write::Format {
                    indent: Some(t.indent),
                    sort_keys: true,
                };
                self.format(ctx, f);
            }
            SetIndent(ind) => {
                let Some(t) = self.doc_tab() else { return };
                let was_pretty = t.is_pretty();
                t.indent = ind;
                if was_pretty {
                    let _ = t.reformat(w11ui::json::write::Format::pretty(ind), ctx);
                }
                self.settings.remember(|s| s.indent = ind);
            }
            GotoError => self.goto_error(),
            NextProblem => self.next_problem(),
            SetMode(m) => self.set_mode(m),
            ExpandAll | CollapseAll | ExpandDepth(_) => {
                let Some(t) = self.doc_tab() else { return };
                if t.mode == Mode::Text {
                    match a {
                        ExpandAll => t.ed.clear_folds(),
                        _ => t.ed.fold_all(&t.doc),
                    }
                    return;
                }
                let Some(p) = t.shown.clone() else { return };
                match a {
                    ExpandAll => t.tree.expand_all(&p.doc),
                    CollapseAll => t.tree.collapse_all(&p.doc),
                    ExpandDepth(n) => {
                        t.tree.expand_to_depth(&p.doc, n);
                        t.open_depth = n;
                        self.settings.remember(|s| s.open_depth = n);
                    }
                    _ => {}
                }
                if let Some(t) = self.doc_tab()
                    && let Some(s) = t.tree.selected
                {
                    t.tree.reveal = Some(s);
                }
            }
            ToggleQuery => {
                if let Some(t) = self.doc_tab() {
                    t.query.open = !t.query.open;
                    t.query.focus = t.query.open;
                }
            }
            ToggleInspector => {
                if let Some(t) = self.doc_tab() {
                    t.inspector = !t.inspector;
                    let v = t.inspector;
                    self.settings.remember(|s| s.inspector = v);
                }
            }
            ToggleStatusBar => {
                let v = match self.tabs.get_mut(self.active) {
                    Some(Tab::Doc(t)) => {
                        t.status_bar = !t.status_bar;
                        t.status_bar
                    }
                    Some(Tab::Compare(t)) => {
                        t.status_bar = !t.status_bar;
                        t.status_bar
                    }
                    _ => return,
                };
                self.settings.remember(|s| s.status_bar = v);
            }
            ToggleMinimap => {
                let v = !self.settings.minimap;
                self.settings.remember(|s| s.minimap = v);
            }
            ZoomIn => self.set_zoom(settings::zoom_step(self.cur_zoom(), true)),
            ZoomOut => self.set_zoom(settings::zoom_step(self.cur_zoom(), false)),
            ZoomReset => self.set_zoom(100),
            FontColors => {
                self.font_dlg = Some(FontDlg {
                    families: settings::font_families(),
                    filter: String::new(),
                    family: self.settings.font_family.clone(),
                    size: self.settings.font_size,
                    bg: self.settings.bg,
                    fg: self.settings.fg,
                });
            }
            SetLanguage(i) => {
                if let Some((code, _)) = w11ui::i18n::LANGUAGES.get(i) {
                    w11ui::i18n::set(code);
                    self.settings.language = code.to_string();
                    let c = code.to_string();
                    self.settings.remember(|s| s.language = c.clone());
                }
            }
            ChooseSchema => {
                if let Some(id) = self.doc_tab_ref().map(|t| t.id) {
                    self.file_dialog(ctx, dialogs::Kind::Schema(id), tr!("act.choose_schema"));
                }
            }
            SchemaAuto => {
                if let Some(t) = self.doc_tab() {
                    t.schema.manual = None;
                    t.schema.off = false;
                    t.schema.checked = 0;
                }
            }
            SchemaOff => {
                if let Some(t) = self.doc_tab() {
                    t.schema.off = !t.schema.off;
                    t.schema.checked = 0;
                }
            }
            About => self.about = true,
            NextTab => {
                let n = self.tabs.len();
                self.activate((self.active + 1) % n);
            }
            PrevTab => {
                let n = self.tabs.len();
                self.activate((self.active + n - 1) % n);
            }
        }
        let _ = is_doc;
        ctx.request_repaint();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use Action::*;
        let c = cmd();
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let ca = Modifiers::COMMAND | Modifiers::ALT;
        let sh = Modifiers::SHIFT;
        let none = Modifiers::NONE;
        let text_field = ctx.memory(|m| m.focused().is_some()) && ctx.egui_wants_keyboard_input();
        let ed_focus = self.doc_tab_ref().is_some_and(|t| t.ed.focused);
        // cụ thể trước: Ctrl+N cũng khớp Ctrl+Shift+N
        let mut list: Vec<(Modifiers, Key, Action)> = vec![
            (cs, Key::N, NewWindow),
            (cs, Key::S, SaveAs),
            (cs, Key::W, CloseWindow),
            (cs, Key::V, PasteNewTab),
            (cs, Key::F, Format),
            (cs, Key::M, Minify),
            (cs, Key::C, CopyPath),
            (cs, Key::D, CompareWithFile),
            (cs, Key::Tab, PrevTab),
            (cs, Key::Equals, ExpandAll),
            (cs, Key::Plus, ExpandAll),
            (cs, Key::Minus, CollapseAll),
            (ca, Key::C, CopyValue),
            (sh, Key::F3, FindPrev),
            (sh, Key::F8, NextProblem),
            (c, Key::N, NewDoc),
            (c, Key::T, StartTab),
            (c, Key::O, Open),
            (c, Key::S, Save),
            (c, Key::W, CloseTab),
            (c, Key::F, Find),
            (c, Key::J, ToggleQuery),
            (c, Key::D, Compare),
            (c, Key::Num1, SetMode(Mode::Tree)),
            (c, Key::Num2, SetMode(Mode::Text)),
            (c, Key::Num3, SetMode(Mode::Split)),
            (c, Key::Num4, SetMode(Mode::Table)),
            (c, Key::Plus, ZoomIn),
            (c, Key::Equals, ZoomIn),
            (c, Key::Minus, ZoomOut),
            (c, Key::Num0, ZoomReset),
            (c, Key::Tab, NextTab),
            (c, Key::PageDown, NextTab),
            (c, Key::PageUp, PrevTab),
            (Modifiers::ALT, Key::P, ToggleInspector),
            (none, Key::F3, FindNext),
            (none, Key::F5, Reload),
            (none, Key::F8, GotoError),
        ];
        // hoàn tác ngoài ô văn bản (cây có focus, hay không gì có focus)
        if !ed_focus && !text_field {
            list.splice(
                0..0,
                [(cs, Key::Z, Redo), (c, Key::Z, Undo), (c, Key::Y, Redo)],
            );
        }
        let mut out = vec![];
        ctx.input_mut(|i| {
            for (m, k, a) in &list {
                if i.consume_shortcut(&KeyboardShortcut::new(*m, *k)) {
                    out.push(*a);
                }
            }
        });
        // Ctrl + lăn chuột
        let z = ctx.input(|i| {
            if i.modifiers.command {
                i.zoom_delta()
            } else {
                1.0
            }
        });
        if z != 1.0 {
            self.zoom_acc *= z;
            if self.zoom_acc > 1.08 {
                out.push(ZoomIn);
                self.zoom_acc = 1.0;
            } else if self.zoom_acc < 1.0 / 1.08 {
                out.push(ZoomOut);
                self.zoom_acc = 1.0;
            }
        }
        self.pending.extend(out);
    }

    fn menu_state(&self) -> MenuState {
        let t = self.doc_tab_ref();
        let fresh = t.and_then(|t| t.fresh());
        let sel = t.and_then(|t| t.tree.selected).filter(|&s| {
            t.and_then(|t| t.tree_doc())
                .is_some_and(|d| (s as usize) < d.len())
        });
        let container = match (t.and_then(|t| t.tree_doc()), sel) {
            (Some(d), Some(s)) => d.kind(s).is_container(),
            _ => false,
        };
        MenuState {
            start: matches!(self.tabs.get(self.active), Some(Tab::Start(_))),
            doc: t.is_some(),
            compare: matches!(self.tabs.get(self.active), Some(Tab::Compare(_))),
            mode: t.map_or(Mode::Tree, |t| t.mode),
            indent: t.map_or(Indent::Two, |t| t.indent),
            query: t.is_some_and(|t| t.query.open),
            inspector: t.is_some_and(|t| t.inspector),
            status_bar: match self.tabs.get(self.active) {
                Some(Tab::Doc(t)) => t.status_bar,
                Some(Tab::Compare(t)) => t.status_bar,
                _ => self.settings.status_bar,
            },
            minimap: self.settings.minimap,
            has_path: t.is_some_and(|t| t.path().is_some()),
            can_undo: t.is_some_and(|t| t.doc.can_undo()),
            can_redo: t.is_some_and(|t| t.doc.can_redo()),
            editable: fresh.is_some() && t.is_some_and(|t| t.tree_is_fresh()),
            node: sel.is_some(),
            container,
            table: t.is_some_and(|t| t.table.array.is_some() && t.tree_doc().is_some()),
            error: t.is_some_and(|t| t.doc.error().is_some()),
            schema_off: t.is_some_and(|t| t.schema.off),
            schema_manual: t.is_some_and(|t| t.schema.manual.is_some()),
            problems: t.is_some_and(|t| !t.schema.problems.is_empty()),
            recent: self.settings.recent.iter().map(|p| tilde(p)).collect(),
            lang: w11ui::i18n::current(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Khung hình

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(d) = &mut self.dnd {
            d.fix_input(raw);
        }
        if let Some(t) = &mut self.ti {
            t.inject(raw);
        }
        raw.events.append(&mut self.inject);
        // chữ dán vào tab mới / ô so sánh, không vào widget đang có focus
        let start = matches!(self.tabs.get(self.active), Some(Tab::Start(_)));
        let target = self.paste_to.or_else(|| {
            (start && ctx.memory(|m| m.focused().is_none())).then_some(PasteTo::NewTab)
        });
        if let Some(target) = target {
            let mut got = None;
            raw.events.retain(|e| match e {
                Event::Paste(s) if got.is_none() => {
                    got = Some(s.clone());
                    false
                }
                _ => true,
            });
            if let Some(s) = got {
                self.pasted.push((target, s));
                self.paste_to = None;
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.first_frame {
            self.first_frame = false;
            match Dnd::new(frame, &ctx) {
                Ok(d) => self.dnd = Some(d),
                Err(e) => eprintln!("{e}"),
            }
            match TextInput::new(frame, &ctx) {
                Ok(t) => self.ti = Some(t),
                Err(e) => eprintln!("{e} (using winit's input method support)"),
            }
        }
        if let Some(m) = &mut self.menu {
            m.attach(frame);
            self.pending.extend(m.poll());
        }
        w11ui::sysconf::poll(&ctx);

        // tệp từ lần chạy `wjson FILE…` sau
        let mut raise = false;
        let mut incoming = vec![];
        if let Some(inst) = &mut self.instance {
            inst.set_focused(ctx.input(|i| i.focused));
            // open one of these again: it comes to this window
            inst.set_open(self.tabs.iter().filter_map(|t| match t {
                Tab::Doc(d) => d.doc.path.as_deref(),
                _ => None,
            }));
            for args in inst.poll_raise(&ctx, frame) {
                raise = true;
                incoming.push(args);
            }
        }
        for args in incoming {
            let compare = args.first().is_some_and(|a| a == "--compare");
            let files: Vec<PathBuf> = args
                .into_iter()
                .filter(|a| a != "--compare")
                .map(PathBuf::from)
                .collect();
            self.open_args(&ctx, files, compare);
        }
        if raise {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }

        // đóng cửa sổ (nút trên thanh tiêu đề, Alt+F4, Ctrl+Shift+W, đăng xuất)
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            if self.tabs.iter().any(|t| t.modified()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.prompt = Some(Prompt::Window);
            } else {
                self.closing = true;
            }
        }

        // chữ dán
        for (target, s) in std::mem::take(&mut self.pasted) {
            match target {
                PasteTo::NewTab => {
                    if s.trim().is_empty() {
                        self.toast(tr!("toast.clipboard_empty"));
                    } else {
                        self.new_doc(s);
                    }
                }
                PasteTo::Compare { id, right } => {
                    if let Some(i) = self.find_tab(id)
                        && let Tab::Compare(t) = &mut self.tabs[i]
                    {
                        let inp = Input {
                            text: s,
                            path: None,
                            error: None,
                        };
                        if right {
                            t.right = inp;
                        } else {
                            t.left = inp;
                        }
                    }
                }
            }
        }

        let modal =
            self.prompt.is_some() || self.error.is_some() || self.about || self.font_dlg.is_some();
        if !modal {
            self.shortcuts(&ctx);
        }
        self.handle_drops(&ctx);
        self.window = w11ui::filechooser::WindowRef::from_frame(frame);
        self.poll_file_dialog(&ctx);
        for a in std::mem::take(&mut self.pending) {
            self.run(&ctx, a);
        }
        self.active = self.active.min(self.tabs.len() - 1);
        // mọi tab: parse nền, tìm, schema
        for t in &mut self.tabs {
            match t {
                Tab::Doc(d) => {
                    if d.poll(&ctx) {
                        ctx.request_repaint();
                    }
                }
                Tab::Compare(c) => {
                    if c.poll() {
                        ctx.request_repaint();
                    }
                }
                Tab::Start(_) => {}
            }
        }
        if let Some(t) = self.doc_tab() {
            t.refresh_find(&ctx);
        }
        self.check_files(&ctx);
        ctx.request_repaint_after(Duration::from_millis(1000));

        let mut out: Vec<Action> = vec![];
        self.title_bar(ui);
        let menus = menu::build(&self.menu_state());
        self.tool_bar(ui, &menus, &mut out);
        let show_status = match self.tabs.get(self.active) {
            Some(Tab::Doc(t)) => t.status_bar,
            Some(Tab::Compare(t)) => t.status_bar,
            _ => false,
        };
        if show_status {
            self.status_bar(ui);
        }
        let (bg, _, _) = self.colors(ui.visuals());
        let start = matches!(self.tabs.get(self.active), Some(Tab::Start(_)));
        let fill = if start {
            ui.visuals()
                .extreme_bg_color
                .lerp_to_gamma(ui.visuals().panel_fill, 0.35)
        } else {
            bg
        };
        let r = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill))
            .show(ui, |ui| self.content(ui));
        self.content_rect = r.response.rect;
        self.context_menu(&ctx);
        self.dialogs(&ctx);
        self.pending.extend(out);

        if let Some(m) = &mut self.menu {
            m.set(menu::global(&menus));
        }

        // bộ gõ: chữ quanh con trỏ của ô văn bản
        if let Some(ti) = &mut self.ti {
            let s = match self.tabs.get(self.active) {
                Some(Tab::Doc(t)) if t.ed.focused => {
                    Some(surrounding(&t.doc.text, t.ed.cursor, t.ed.anchor))
                }
                _ => None,
            };
            let focused = s.is_some() || ctx.egui_wants_keyboard_input();
            ti.update(&ctx, s, focused);
        }

        w11ui::chrome::window_frame(ui);
        let title = tr!("app.title", name = self.tabs[self.active].title());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        if !self.pending.is_empty() || !self.inject.is_empty() {
            ctx.request_repaint();
        }
    }
}

/// Đoạn chữ quanh con trỏ cho bộ gõ (vài KB, không phải cả tệp).
fn surrounding(text: &str, cursor: usize, anchor: usize) -> Surrounding {
    let lo = text.floor_char_boundary(cursor.min(anchor).saturating_sub(1000));
    let hi = text.ceil_char_boundary((cursor.max(anchor) + 1000).min(text.len()));
    let (lo, hi) = if hi - lo > 3800 {
        (
            text.floor_char_boundary(cursor.saturating_sub(1000)),
            text.ceil_char_boundary((cursor + 1000).min(text.len())),
        )
    } else {
        (lo, hi)
    };
    Surrounding {
        text: text[lo..hi].to_string(),
        cursor: cursor.clamp(lo, hi) - lo,
        anchor: anchor.clamp(lo, hi) - lo,
    }
}

impl App {
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let mut paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if let Some(d) = &mut self.dnd {
            for ev in d.poll() {
                if let DndEvent::Drop {
                    paths: p,
                    from_self: false,
                    ..
                } = ev
                {
                    paths.extend(p);
                }
            }
        }
        for p in paths {
            if p.is_file() {
                self.open_path(&p);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui) {
        let titles: Vec<(String, Option<String>, bool, &'static str)> = self
            .tabs
            .iter()
            .map(|t| {
                let tip = match t {
                    Tab::Doc(d) => d.path().map(tilde),
                    _ => None,
                };
                let ext = match t {
                    Tab::Doc(d) if d.tree_doc().is_some_and(|x| x.lines) => "jsonl",
                    _ => "json",
                };
                (t.title(), tip, t.modified(), ext)
            })
            .collect();
        let strip = w11ui::chrome::title_bar(ui, "titlebar", |ui| {
            let tabs: Vec<w11ui::tabs::Tab<'_>> = titles
                .iter()
                .map(|(t, tip, m, ext)| w11ui::tabs::Tab {
                    title: t,
                    tooltip: tip.as_deref(),
                    icon: TabIcon::File(icons::FileKind::Code, (*ext).into()),
                    modified: *m,
                })
                .collect();
            w11ui::tabs::tab_strip_ex(ui, &tabs, self.active, 80.0, None)
        });
        let ctx = ui.ctx().clone();
        for ev in strip.events {
            match ev {
                TabEvent::Select(i) => self.activate(i),
                TabEvent::Close(i) => self.close_tab(&ctx, i, false),
                TabEvent::New => self.start_tab(),
                TabEvent::Move(from, to) => {
                    if from < self.tabs.len() && to < self.tabs.len() {
                        let t = self.tabs.remove(from);
                        self.tabs.insert(to, t);
                        self.active = to;
                    }
                }
                // kéo ra ngoài: tệp đã lưu mở ở cửa sổ mới
                TabEvent::DragOut(i) => {
                    let p = match self.tabs.get(i) {
                        Some(Tab::Doc(t)) if !t.doc.modified() && self.tabs.len() > 1 => {
                            t.path().map(Path::to_path_buf)
                        }
                        _ => None,
                    };
                    if let Some(p) = p
                        && spawn_self(&[crate::NEW_WINDOW_ARG.as_ref(), p.as_os_str()]).is_ok()
                    {
                        self.close_tab(&ctx, i, true);
                    }
                }
            }
        }
    }

    /// Thanh menu (trừ khi Global Menu của Plasma hiện nó) và bên phải các lệnh của tab.
    fn tool_bar(&mut self, ui: &mut Ui, menus: &[(String, Vec<Entry>)], out: &mut Vec<Action>) {
        let global = self.menu.as_ref().is_some_and(|m| m.is_shown());
        let t = self.doc_tab_ref();
        let doc = t.is_some();
        let mode = t.map_or(Mode::Tree, |t| t.mode);
        let (find, query, insp) = t.map_or((false, false, false), |t| {
            (t.find.open, t.query.open, t.inspector)
        });
        let bad = t.is_some_and(|t| t.doc.error().is_some());
        // Thanh công cụ: cao 36, hai đầu 12. Bên phải vẽ trước, phải sang trái; thanh menu lấy
        // phần còn lại nên không bao giờ chạy dưới nó.
        egui::Panel::top("toolbar")
            .exact_size(tk::TOOLBAR_H)
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(tk::margin_bar_single()),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    // trang Bắt đầu, tab so sánh: các lệnh vẫn ở chỗ cũ, mờ đi
                    ui.add_enabled_ui(doc, |ui| {
                        ui.spacing_mut().item_spacing.x = tk::SPACE_2;
                        if icons::button(
                            ui,
                            Icon::PreviewPane,
                            &format!("{} (Alt+P)", tr!("act.inspector")),
                            insp,
                        )
                        .clicked()
                        {
                            out.push(Action::ToggleInspector);
                        }
                        if tool(
                            ui,
                            Glyph::Query,
                            &format!("{} (Ctrl+J)", tr!("act.query")),
                            query,
                        )
                        .clicked()
                        {
                            out.push(Action::ToggleQuery);
                        }
                        if icons::button(
                            ui,
                            Icon::Search,
                            &format!("{} (Ctrl+F)", tr!("act.find")),
                            find,
                        )
                        .clicked()
                        {
                            out.push(Action::Find);
                        }
                        ui.add_space(4.0);
                        tk::vsep(ui);
                        ui.add_space(4.0);
                        for (m, label, keys) in [
                            (Mode::Table, tr!("mode.table"), "Ctrl+4"),
                            (Mode::Split, tr!("mode.split"), "Ctrl+3"),
                            (Mode::Text, tr!("mode.text"), "Ctrl+2"),
                            (Mode::Tree, tr!("mode.tree"), "Ctrl+1"),
                        ] {
                            if segment(ui, m, doc && mode == m)
                                .on_hover_text(format!("{label} ({keys})"))
                                .clicked()
                            {
                                out.push(Action::SetMode(m));
                            }
                        }
                        ui.add_space(4.0);
                        tk::vsep(ui);
                        ui.add_space(4.0);
                        if tool(
                            ui,
                            Glyph::Collapse,
                            &format!("{} (Ctrl+Shift+−)", tr!("act.collapse_all")),
                            false,
                        )
                        .clicked()
                        {
                            out.push(Action::CollapseAll);
                        }
                        if tool(
                            ui,
                            Glyph::Expand,
                            &format!("{} (Ctrl+Shift++)", tr!("act.expand_all")),
                            false,
                        )
                        .clicked()
                        {
                            out.push(Action::ExpandAll);
                        }
                        ui.add_space(4.0);
                        tk::vsep(ui);
                        ui.add_space(4.0);
                        ui.add_enabled_ui(!bad, |ui| {
                            if tool(
                                ui,
                                Glyph::Minify,
                                &format!("{} (Ctrl+Shift+M)", tr!("act.minify")),
                                false,
                            )
                            .clicked()
                            {
                                out.push(Action::Minify);
                            }
                            if tool(
                                ui,
                                Glyph::Format,
                                &format!("{} (Ctrl+Shift+F)", tr!("act.format")),
                                false,
                            )
                            .clicked()
                            {
                                out.push(Action::Format);
                            }
                        });
                    });
                    ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                        if !global {
                            egui::MenuBar::new().ui(ui, |ui| {
                                for (label, entries) in menus {
                                    ui.menu_button(label.replace('_', ""), |ui| {
                                        ctxmenu::begin(ui);
                                        entries_ui(ui, entries, out);
                                    });
                                }
                            });
                        }
                    });
                });
            });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let toast = self
            .toast
            .as_ref()
            .filter(|(_, at)| at.elapsed() < tk::TOAST)
            .map(|(t, _)| t.clone());
        if toast.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
        let zoom = self.cur_zoom();
        let mut act: Vec<Action> = vec![];
        match self.tabs.get_mut(self.active) {
            Some(Tab::Compare(t)) => {
                let path = t.current_path();
                w11ui::chrome::status_bar(ui, "status", |ui| {
                    ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                    let small = |s: String| RichText::new(s).size(tk::TEXT_SMALL);
                    if let Some(l) = toast.or(path) {
                        ui.add(egui::Label::new(small(l)).truncate());
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if crate::widgets::status_item(ui, small(format!("{zoom}%")))
                            .on_hover_text(tr!("act.zoom_reset"))
                            .clicked()
                        {
                            act.push(Action::ZoomReset);
                        }
                    });
                });
            }
            Some(Tab::Doc(t)) => {
                let c = tk::colors(ui.visuals());
                let err = t
                    .doc
                    .error()
                    .map(|e| tr!("status.error_at", l = e.line, c = e.col, msg = e.message()));
                let loading = t
                    .reading
                    .as_ref()
                    .map(|_| tr!("status.reading"))
                    .or_else(|| {
                        t.doc
                            .loading()
                            .filter(|_| t.doc.text.len() > doc::SMALL)
                            .map(|p| tr!("status.parsing", p = (p * 100.0) as u32))
                    });
                let d = t.tree_doc();
                let path = match (d, t.tree.selected) {
                    (Some(d), Some(s)) if (s as usize) < d.len() => Some(d.path(s)),
                    _ => None,
                };
                let flavor = d.map(crate::tab::flavor);
                let count = d.map(|d| d.len());
                let size = t.doc.text.len();
                let ln = t.mode.shows_text().then(|| {
                    let l = t.doc.line_of(t.ed.cursor);
                    let s = t.doc.line_starts.get(l).copied().unwrap_or(0) as usize;
                    let col = t
                        .doc
                        .text
                        .get(s..t.ed.cursor)
                        .map_or(0, |x| x.chars().count());
                    (l + 1, col + 1)
                });
                let schema_label = t.schema.source().map(|s| s.label());
                let schema_err = t.schema.error().map(str::to_string);
                let schema_loading = t.schema.loading.is_some();
                let problems = t.schema.problems.len();
                let missing = t.missing;
                let conflict = t.conflict;
                let indent = menu::indent_name(t.indent);
                w11ui::chrome::status_bar(ui, "status", |ui| {
                    ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                    let small = |s: String| RichText::new(s).size(tk::TEXT_SMALL);
                    if missing {
                        ui.label(small(tr!("status.missing")).color(c.warning));
                    } else if conflict {
                        ui.label(small(tr!("status.conflict")).color(c.warning));
                    }
                    if let Some(l) = toast {
                        ui.add(egui::Label::new(small(l)).truncate());
                    } else if let Some(e) = err {
                        let r = crate::widgets::status_item(ui, small(e).color(c.danger))
                            .on_hover_text(tr!("act.goto_error_tip"));
                        if r.clicked() {
                            act.push(Action::GotoError);
                        }
                    } else if let Some(l) = loading {
                        ui.add(egui::Spinner::new().size(tk::ICON_SM));
                        ui.label(small(l));
                    } else if let Some(p) = path {
                        let r = crate::widgets::status_item(ui, small(p.clone()).monospace())
                            .on_hover_text(tr!("status.copy_path_tip"));
                        if r.clicked() {
                            act.push(Action::CopyPath);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if crate::widgets::status_item(ui, small(format!("{zoom}%")))
                            .on_hover_text(tr!("act.zoom_reset"))
                            .clicked()
                        {
                            act.push(Action::ZoomReset);
                        }
                        if let Some((l, col)) = ln {
                            tk::vsep(ui);
                            ui.label(small(tr!("status.ln_col", l = l, c = col)));
                        }
                        tk::vsep(ui);
                        ui.label(small(indent));
                        if let Some(f) = flavor {
                            tk::vsep(ui);
                            ui.label(small(f.to_string()));
                        }
                        tk::vsep(ui);
                        let sz = match count {
                            Some(n) => tr!(
                                "status.size_nodes",
                                size = compare::human_size(size),
                                n = compare::count(n)
                            ),
                            None => compare::human_size(size),
                        };
                        ui.label(small(sz));
                        if let Some(s) = schema_label {
                            tk::vsep(ui);
                            let (text, color) = if let Some(e) = &schema_err {
                                (
                                    tr!("status.schema_error", s = s),
                                    Some((c.warning, e.clone())),
                                )
                            } else if schema_loading {
                                (tr!("status.schema_loading", s = s), None)
                            } else if problems > 0 {
                                (
                                    tr!("status.schema_problems", s = s, n = problems),
                                    Some((c.warning, tr!("act.next_problem"))),
                                )
                            } else {
                                (tr!("status.schema_ok", s = s), None)
                            };
                            let mut rt = small(text);
                            if let Some((col, _)) = &color {
                                rt = rt.color(*col);
                            }
                            let r = crate::widgets::status_item(ui, rt);
                            let r = match &color {
                                Some((_, tip)) => r.on_hover_text(tip),
                                None => r,
                            };
                            if r.clicked() && problems > 0 {
                                act.push(Action::NextProblem);
                            }
                        }
                    });
                });
            }
            _ => {}
        }
        self.pending.extend(act);
    }

    fn content(&mut self, ui: &mut Ui) {
        match self.tabs.get(self.active) {
            Some(Tab::Start(_)) => self.welcome(ui),
            Some(Tab::Doc(_)) => self.doc_content(ui),
            Some(Tab::Compare(_)) => {
                let (bg, fg, pal) = self.colors(ui.visuals());
                let zoom = self.cur_zoom();
                let font = self.mono(ui.ctx(), zoom);
                let ctx = ui.ctx().clone();
                let i = self.active;
                let Tab::Compare(t) = &mut self.tabs[i] else {
                    return;
                };
                let req = compare::ui(ui, t, &font, &pal, bg, fg);
                let id = t.id;
                for r in req {
                    match r {
                        compare::Request::OpenFile { right } => self.file_dialog(
                            &ctx,
                            dialogs::Kind::CompareSide { id, right },
                            tr!("cmp.open_file"),
                        ),
                        compare::Request::Paste { right } => {
                            self.paste_to = Some(PasteTo::Compare { id, right });
                            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        }
                    }
                }
            }
            None => {}
        }
    }

    fn welcome(&mut self, ui: &mut Ui) {
        if self.recent_checked.elapsed() > Duration::from_secs(2) {
            self.recent_checked = Instant::now();
            self.settings.refresh_recent();
        }
        let recent = self.settings.recent.clone();
        let mut open: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(48.0);
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/wjson.svg"))
                            .fit_to_exact_size(vec2(tk::ICON_HERO, tk::ICON_HERO)),
                    );
                    ui.add_space(tk::SPACE_12);
                    ui.label(
                        RichText::new(tr!("app.name"))
                            .size(tk::TEXT_DISPLAY)
                            .strong(),
                    );
                    ui.label(
                        RichText::new(tr!("welcome.tagline"))
                            .color(tk::colors(ui.visuals()).text_secondary),
                    );
                    ui.add_space(tk::SPACE_24);
                    let bw = 170.0;
                    ui.horizontal(|ui| {
                        // lệnh chính trước (Accent), cách 8, cùng rộng 170
                        ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                        let w = 2.0 * bw + ui.spacing().item_spacing.x;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        if ui
                            .add(w11ui::button::accent(tr!("welcome.open")).min_width(bw))
                            .on_hover_text("Ctrl+O")
                            .clicked()
                        {
                            self.pending.push(Action::Open);
                        }
                        if ui
                            .add(w11ui::button::standard(tr!("welcome.new")).min_width(bw))
                            .on_hover_text("Ctrl+N")
                            .clicked()
                        {
                            self.pending.push(Action::NewDoc);
                        }
                    });
                    ui.add_space(tk::SPACE_8);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = tk::SPACE_8;
                        let w = 2.0 * bw + ui.spacing().item_spacing.x;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        if ui
                            .add(w11ui::button::standard(tr!("welcome.paste")).min_width(bw))
                            .on_hover_text("Ctrl+V")
                            .clicked()
                        {
                            self.pending.push(Action::PasteNewTab);
                        }
                        if ui
                            .add(w11ui::button::standard(tr!("welcome.compare")).min_width(bw))
                            .on_hover_text("Ctrl+D")
                            .clicked()
                        {
                            self.pending.push(Action::Compare);
                        }
                    });
                    ui.add_space(tk::SPACE_32);
                    let w = ui.available_width().min(560.0);
                    ui.allocate_ui_with_layout(
                        vec2(w, 0.0),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(w);
                            // group title of a list: row 28, text_secondary, left on the list's edge
                            let c = tk::colors(ui.visuals());
                            let (hr, _) =
                                ui.allocate_exact_size(vec2(w, tk::ROW_H), Sense::hover());
                            ui.painter().text(
                                egui::pos2(hr.min.x + tk::SPACE_8, hr.center().y),
                                egui::Align2::LEFT_CENTER,
                                tr!("welcome.recent"),
                                FontId::proportional(tk::TEXT_BODY),
                                c.text_secondary,
                            );
                            if recent.is_empty() {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(w, tk::ROW_H), Sense::hover());
                                ui.painter().text(
                                    egui::pos2(r.min.x + tk::SPACE_8, r.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    tr!("welcome.no_recent"),
                                    FontId::proportional(tk::TEXT_BODY),
                                    c.text_secondary,
                                );
                            }
                            for p in &recent {
                                let name = p
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let dir = p.parent().map(tilde).unwrap_or_default();
                                let (rect, resp) = ui
                                    .allocate_exact_size(vec2(w, tk::ROW_2LINE_H), Sense::click());
                                if let Some(f) = icons::subtle_fill(ui, &resp, false) {
                                    ui.painter().rect_filled(
                                        tk::row_fill_rect(rect),
                                        tk::RADIUS_MD,
                                        f,
                                    );
                                }
                                if resp.has_focus() {
                                    tk::paint_focus(ui, tk::row_fill_rect(rect), tk::RADIUS_MD);
                                }
                                let v = ui.visuals();
                                // ListRow: padding 8, icon → text 8
                                let ir = Rect::from_min_size(
                                    egui::pos2(
                                        rect.min.x + tk::SPACE_8,
                                        rect.center().y - tk::ICON_LG / 2.0,
                                    ),
                                    vec2(tk::ICON_LG, tk::ICON_LG),
                                );
                                let ext = p
                                    .extension()
                                    .map(|e| e.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| "json".into());
                                icons::file(ui, ir, icons::FileKind::Code, &ext);
                                let exists = p.exists();
                                let col = if exists {
                                    v.text_color()
                                } else {
                                    v.weak_text_color()
                                };
                                ui.painter().text(
                                    egui::pos2(ir.max.x + tk::SPACE_8, rect.center().y),
                                    egui::Align2::LEFT_BOTTOM,
                                    name,
                                    FontId::proportional(tk::TEXT_BODY),
                                    col,
                                );
                                ui.painter().text(
                                    egui::pos2(ir.max.x + tk::SPACE_8, rect.center().y + 1.0),
                                    egui::Align2::LEFT_TOP,
                                    dir,
                                    FontId::proportional(tk::TEXT_SMALL),
                                    tk::colors(v).text_secondary,
                                );
                                if resp.clicked() {
                                    open = Some(p.clone());
                                }
                            }
                        },
                    );
                });
            });
        if let Some(p) = open {
            self.open_path(&p);
        }
    }

    fn context_menu(&mut self, ctx: &egui::Context) {
        let Some(m) = &mut self.ctx_menu else { return };
        let fresh = std::mem::take(&mut m.fresh);
        let pos = m.pos;
        let mut act: Vec<Action> = vec![];
        let mut chosen = false;
        let (can_undo, can_redo, bad) = self.doc_tab_ref().map_or((false, false, true), |t| {
            (t.doc.can_undo(), t.doc.can_redo(), t.doc.error().is_some())
        });
        let resp = egui::Area::new(Id::unique("wjson_ctxmenu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .constrain(true)
            .show(ctx, |ui| {
                ctxmenu::panel(ui, |ui| {
                    let mut it = |ui: &mut Ui,
                                  icon: Option<Icon>,
                                  label: String,
                                  keys: &str,
                                  a: Action,
                                  on: bool| {
                        if ctxmenu::item(ui, icon, &label, keys, on).clicked() {
                            act.push(a);
                            chosen = true;
                        }
                    };
                    it(ui, None, tr!("act.undo"), "Ctrl+Z", Action::Undo, can_undo);
                    it(ui, None, tr!("act.redo"), "Ctrl+Y", Action::Redo, can_redo);
                    ctxmenu::separator(ui);
                    it(
                        ui,
                        Some(Icon::Cut),
                        tr!("act.cut"),
                        "Ctrl+X",
                        Action::Cut,
                        true,
                    );
                    it(
                        ui,
                        Some(Icon::Copy),
                        tr!("act.copy"),
                        "Ctrl+C",
                        Action::Copy,
                        true,
                    );
                    it(
                        ui,
                        Some(Icon::Paste),
                        tr!("act.paste"),
                        "Ctrl+V",
                        Action::Paste,
                        true,
                    );
                    it(
                        ui,
                        Some(Icon::SelectAll),
                        tr!("act.select_all"),
                        "Ctrl+A",
                        Action::SelectAll,
                        true,
                    );
                    ctxmenu::separator(ui);
                    it(
                        ui,
                        None,
                        tr!("act.format"),
                        "Ctrl+Shift+F",
                        Action::Format,
                        !bad,
                    );
                    it(
                        ui,
                        None,
                        tr!("act.minify"),
                        "Ctrl+Shift+M",
                        Action::Minify,
                        !bad,
                    );
                    it(
                        ui,
                        None,
                        tr!("act.goto_error"),
                        "F8",
                        Action::GotoError,
                        bad,
                    );
                    ctxmenu::separator(ui);
                    it(
                        ui,
                        Some(Icon::Search),
                        tr!("act.find"),
                        "Ctrl+F",
                        Action::Find,
                        true,
                    );
                });
            })
            .response;
        let outside = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !resp.rect.contains(p))
        });
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        if chosen || esc || (outside && !fresh) {
            self.ctx_menu = None;
            if let Some(t) = self.doc_tab() {
                t.ed.request_focus = true;
            }
        }
        // Cắt / chép / dán đi qua ô văn bản (nó có focus ở khung hình sau)
        for a in act {
            match a {
                Action::Copy => self.inject.push(Event::Copy),
                a => self.pending.push(a),
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.about {
            let open = w11ui::chrome::dialog_window(
                ctx,
                "about",
                &tr!("about.title"),
                [420.0, 300.0],
                |ui| {
                    // About: logo 72, name (display), version text_secondary, description, link; centred
                    let c = tk::colors(ui.visuals());
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Image::new(egui::include_image!("../assets/wjson.svg"))
                                .fit_to_exact_size(vec2(tk::ICON_HERO, tk::ICON_HERO)),
                        );
                        ui.add_space(tk::SPACE_8);
                        ui.label(
                            RichText::new(tr!("app.name"))
                                .size(tk::TEXT_DISPLAY)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(tr!("about.version", v = env!("CARGO_PKG_VERSION")))
                                .color(c.text_secondary),
                        );
                        ui.add_space(tk::SPACE_8);
                        ui.label(tr!("about.desc"));
                        ui.add_space(tk::SPACE_4);
                        ui.hyperlink_to(
                            "github.com/xhkzeroone/wjson",
                            env!("CARGO_PKG_REPOSITORY"),
                        );
                        ui.label(
                            RichText::new(tr!("about.license"))
                                .size(tk::TEXT_SMALL)
                                .color(c.text_secondary),
                        );
                    });
                },
            );
            if !open {
                self.about = false;
            }
        }
        self.font_dialog(ctx);
        if let Some(e) = self.error.clone() {
            let mut ok = false;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "error",
                &tr!("app.name"),
                [tk::DIALOG_W, 170.0],
                |ui| {
                    w11ui::chrome::dialog_body(
                        ui,
                        |ui| {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                                crate::widgets::dialog_icon(ui, true);
                                ui.add(egui::Label::new(e.as_str()).wrap());
                            });
                        },
                        |ui| {
                            let b = ui.add(w11ui::button::accent(tr!("dlg.ok")).dialog());
                            if b.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                                ok = true;
                            }
                        },
                    );
                },
            );
            if ok || !open {
                self.error = None;
            }
        }
        if let Some(p) = self.prompt.clone() {
            let names: Vec<String> = match &p {
                Prompt::Tab(id) => self
                    .tabs
                    .iter()
                    .filter(|t| t.id() == *id)
                    .map(|t| t.title())
                    .collect(),
                Prompt::Window => self
                    .tabs
                    .iter()
                    .filter(|t| t.modified())
                    .map(|t| t.title())
                    .collect(),
            };
            if names.is_empty() {
                self.prompt = None;
                return;
            }
            let text = if names.len() == 1 {
                tr!("unsaved.one", name = names[0])
            } else {
                let mut list: Vec<String> =
                    names.iter().take(6).map(|n| format!("• {n}")).collect();
                if names.len() > 6 {
                    list.push("…".into());
                }
                format!(
                    "{}\n{}",
                    tr!("unsaved.many", n = names.len()),
                    list.join("\n")
                )
            };
            let h =
                160.0 + 18.0 * names.len().min(7) as f32 * if names.len() > 1 { 1.0 } else { 0.0 };
            let mut answer: Option<u8> = None;
            let open = w11ui::chrome::dialog_window(
                ctx,
                "unsaved",
                &tr!("app.name"),
                [tk::DIALOG_W, h],
                |ui| {
                    w11ui::chrome::dialog_body(
                        ui,
                        |ui| {
                            // icon 32 · 12 · question (subtitle) + explanation
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = tk::SPACE_12;
                                crate::widgets::dialog_icon(ui, false);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(tr!("unsaved.title"))
                                            .size(tk::TEXT_SUBTITLE)
                                            .strong(),
                                    );
                                    ui.add_space(tk::SPACE_4);
                                    ui.add(egui::Label::new(&text).wrap());
                                });
                            });
                        },
                        |ui| {
                            if ui
                                .add(w11ui::button::standard(tr!("dlg.cancel")).dialog())
                                .clicked()
                            {
                                answer = Some(2);
                            }
                            if ui
                                .add(w11ui::button::standard(tr!("unsaved.dont_save")).dialog())
                                .clicked()
                            {
                                answer = Some(1);
                            }
                            let b = w11ui::button::accent(tr!("unsaved.save")).dialog();
                            if ui.add(b).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                                answer = Some(0);
                            }
                        },
                    );
                },
            );
            if !open {
                answer = Some(2);
            }
            if let Some(a) = answer {
                self.prompt = None;
                match (p, a) {
                    (Prompt::Tab(id), 0) => {
                        if let Some(i) = self.find_tab(id)
                            && self.save(ctx, i, true)
                        {
                            self.close_tab(ctx, i, true);
                        }
                    }
                    (Prompt::Tab(id), 1) => {
                        if let Some(i) = self.find_tab(id) {
                            self.close_tab(ctx, i, true);
                        }
                    }
                    (Prompt::Window, 0) => self.continue_close(ctx),
                    (Prompt::Window, 1) => {
                        self.closing = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Phông chữ và màu (như Notepad): họ phông đơn cách, cỡ, nền / chữ (w11ui::colortheme).
    fn font_dialog(&mut self, ctx: &egui::Context) {
        let Some(dlg) = &mut self.font_dlg else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let v = ctx.global_style().visuals.clone();
        let (dbg, dfg) = (v.extreme_bg_color, v.text_color());
        let open = w11ui::chrome::dialog_window(
            ctx,
            "font",
            &tr!("act.font_colors"),
            [tk::DIALOG_LARGE_W, 560.0],
            |ui| {
                w11ui::chrome::dialog_body(
                    ui,
                    |ui| {
                        let list_h = 150.0;
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = tk::SPACE_16;
                            let fam_w = 360.0;
                            ui.allocate_ui(vec2(fam_w, list_h + 70.0), |ui| {
                                ui.set_width(fam_w);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(tr!("font.family"))
                                            .size(tk::TEXT_SMALL)
                                            .color(tk::colors(ui.visuals()).text_secondary),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut dlg.filter)
                                            .hint_text(tr!("font.filter"))
                                            .desired_width(fam_w),
                                    );
                                    egui::ScrollArea::vertical()
                                        .id_salt("families")
                                        .auto_shrink([false, false])
                                        .max_height(list_h)
                                        .show(ui, |ui| {
                                            if w11ui::check::option(
                                                ui,
                                                dlg.family.is_empty(),
                                                tr!("font.system_mono"),
                                            )
                                            .clicked()
                                            {
                                                dlg.family.clear();
                                            }
                                            let f = dlg.filter.to_lowercase();
                                            for fam in dlg.families.iter().filter(|x| {
                                                f.is_empty() || x.to_lowercase().contains(&f)
                                            }) {
                                                if w11ui::check::option(ui, dlg.family == *fam, fam)
                                                    .clicked()
                                                {
                                                    dlg.family = fam.clone();
                                                }
                                            }
                                        });
                                });
                            });
                            ui.allocate_ui(vec2(120.0, list_h + 70.0), |ui| {
                                ui.set_width(120.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(tr!("font.size"))
                                            .size(tk::TEXT_SMALL)
                                            .color(tk::colors(ui.visuals()).text_secondary),
                                    );
                                    egui::ScrollArea::vertical()
                                        .id_salt("sizes")
                                        .auto_shrink([false, false])
                                        .max_height(list_h + 34.0)
                                        .show(ui, |ui| {
                                            for s in [
                                                9.0, 10.0, 11.0, 12.0, 12.5, 13.0, 14.0, 15.0,
                                                16.0, 18.0, 20.0, 24.0,
                                            ] {
                                                if w11ui::check::option(
                                                    ui,
                                                    dlg.size == s,
                                                    format!("{s}"),
                                                )
                                                .clicked()
                                                {
                                                    dlg.size = s;
                                                }
                                            }
                                        });
                                });
                            });
                        });
                        ui.add_space(tk::SPACE_16);
                        ui.label(
                            RichText::new(tr!("colors.title"))
                                .size(tk::TEXT_SMALL)
                                .color(tk::colors(ui.visuals()).text_secondary),
                        );
                        ui.add_space(tk::SPACE_4);
                        w11ui::colortheme::picker(ui, &mut dlg.bg, &mut dlg.fg, dbg, dfg);
                        ui.add_space(tk::SPACE_12);
                        let (bg, fg) = w11ui::colortheme::resolve(dlg.bg, dlg.fg, dbg, dfg);
                        let pal = if dlg.bg.is_some() {
                            Palette::for_bg(bg)
                        } else {
                            Palette::new(v.dark_mode)
                        };
                        let fam = if dlg.family.is_empty() {
                            FontFamily::Monospace
                        } else {
                            FontFamily::Name(dlg.family.as_str().into())
                        };
                        let fam = if ui.ctx().fonts(|f| f.families().contains(&fam)) {
                            fam
                        } else {
                            FontFamily::Monospace
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .stroke(egui::Stroke::new(
                                1.0,
                                tk::colors(ui.visuals()).stroke_hairline,
                            ))
                            .corner_radius(tk::RADIUS_MD)
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_height(48.0);
                                let job = w11ui::json::highlight::layout_job(
                                    &tr!("font.preview"),
                                    FontId::new(dlg.size, fam),
                                    &pal,
                                );
                                let g = ui.fonts_mut(|f| f.layout_job(job));
                                let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                                ui.painter().galley(r.min, g, fg);
                            });
                    },
                    |ui| {
                        if ui
                            .add(w11ui::button::standard(tr!("dlg.cancel")).dialog())
                            .clicked()
                        {
                            cancel = true;
                        }
                        if ui
                            .add(w11ui::button::accent(tr!("dlg.ok")).dialog())
                            .clicked()
                        {
                            apply = true;
                        }
                    },
                );
            },
        );
        // phông đang xem thử: nạp sẵn
        let fam = self
            .font_dlg
            .as_ref()
            .map(|d| d.family.clone())
            .unwrap_or_default();
        self.load_font(ctx, &fam);
        if apply {
            let d = self.font_dlg.take().unwrap();
            self.settings.font_family = d.family.clone();
            self.settings.font_size = d.size;
            self.settings.bg = d.bg;
            self.settings.fg = d.fg;
            self.settings.remember(|s| {
                s.font_family = d.family.clone();
                s.font_size = d.size;
                s.bg = d.bg;
                s.fg = d.fg;
            });
        } else if cancel || !open {
            self.font_dlg = None;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Biểu tượng tự vẽ

#[derive(Clone, Copy)]
pub enum Glyph {
    Format,
    Minify,
    Expand,
    Collapse,
    Query,
    Text,
}

pub fn paint_glyph(p: &egui::Painter, r: Rect, g: Glyph, c: Color32, accent: Color32) {
    let w = tk::icon_stroke(r.width());
    let s = egui::Stroke::new(w, c);
    let sa = egui::Stroke::new(w, accent);
    let at = |x: f32, y: f32| egui::pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    match g {
        Glyph::Format => {
            // ba dòng thụt dần, dấu { ở đầu
            p.line_segment([at(0.1, 0.22), at(0.9, 0.22)], s);
            p.line_segment([at(0.34, 0.5), at(0.9, 0.5)], sa);
            p.line_segment([at(0.34, 0.78), at(0.9, 0.78)], sa);
            p.add(egui::Shape::line(
                vec![at(0.12, 0.42), at(0.22, 0.64), at(0.12, 0.86)],
                s,
            ));
        }
        Glyph::Minify => {
            // hai mũi tên ép vào một dòng
            p.line_segment([at(0.08, 0.5), at(0.92, 0.5)], sa);
            p.add(egui::Shape::line(
                vec![at(0.36, 0.1), at(0.5, 0.3), at(0.64, 0.1)],
                s,
            ));
            p.add(egui::Shape::line(
                vec![at(0.36, 0.9), at(0.5, 0.7), at(0.64, 0.9)],
                s,
            ));
        }
        Glyph::Expand | Glyph::Collapse => {
            let down = matches!(g, Glyph::Expand);
            for (k, y) in [0.3, 0.62].into_iter().enumerate() {
                let (a, b) = if down { (y, y + 0.16) } else { (y + 0.16, y) };
                let st = if k == 1 { sa } else { s };
                p.add(egui::Shape::line(
                    vec![at(0.2, a), at(0.5, b), at(0.8, a)],
                    st,
                ));
            }
        }
        Glyph::Query => {
            // phễu lọc
            let pts = vec![
                at(0.1, 0.16),
                at(0.9, 0.16),
                at(0.6, 0.52),
                at(0.6, 0.86),
                at(0.4, 0.76),
                at(0.4, 0.52),
            ];
            p.add(egui::Shape::convex_polygon(
                pts.clone(),
                accent.gamma_multiply(0.2),
                egui::Stroke::NONE,
            ));
            p.add(egui::Shape::closed_line(pts, s));
        }
        Glyph::Text => {
            p.rect_stroke(
                Rect::from_min_max(at(0.14, 0.08), at(0.86, 0.92)),
                r.width() * 0.08,
                s,
                egui::StrokeKind::Middle,
            );
            let text = egui::Stroke::new(w * 0.8, accent);
            for (y, x1) in [(0.32, 0.72), (0.5, 0.64), (0.68, 0.72)] {
                p.line_segment([at(0.3, y), at(x1, y)], text);
            }
        }
    }
}

/// Nút biểu tượng tự vẽ, 32 × 30 như `icons::button`.
pub fn tool(ui: &mut Ui, g: Glyph, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(vec2(tk::ICON_BUTTON_W, tk::CONTROL_H), Sense::click());
    let c = tk::colors(ui.visuals());
    if let Some(f) = icons::subtle_fill(ui, &resp, on) {
        ui.painter().rect_filled(rect, tk::RADIUS_MD, f);
    }
    if resp.has_focus() {
        tk::paint_focus(ui, rect, tk::RADIUS_MD);
    }
    let enabled = ui.is_enabled();
    let fg = if !enabled {
        ui.visuals().weak_text_color()
    } else if on {
        c.text_strong
    } else {
        c.text_primary
    };
    let acc = if enabled {
        icons::tone_blue(ui.visuals().dark_mode)
    } else {
        fg
    };
    paint_glyph(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(tk::ICON_MD, tk::ICON_MD)),
        g,
        fg,
        acc,
    );
    resp.on_hover_text(tip)
}

/// Một ô của điều khiển Cây | Văn bản | Song song | Bảng: 34 × 30, cách 2, chỉ biểu tượng.
fn segment(ui: &mut Ui, m: Mode, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, tk::CONTROL_H), Sense::click());
    let c = tk::colors(ui.visuals());
    if let Some(f) = icons::subtle_fill(ui, &resp, on) {
        ui.painter().rect_filled(rect, tk::RADIUS_MD, f);
    }
    if resp.has_focus() {
        tk::paint_focus(ui, rect, tk::RADIUS_MD);
    }
    let enabled = ui.is_enabled();
    let fg = if !enabled {
        ui.visuals().weak_text_color()
    } else if on {
        c.text_strong
    } else {
        c.text_primary
    };
    let ir = Rect::from_center_size(rect.center(), vec2(tk::ICON_MD, tk::ICON_MD));
    let dark = ui.visuals().dark_mode;
    let paint = |icon: Icon| {
        if enabled {
            icons::paint_color(ui.painter(), ir, icon, fg, dark)
        } else {
            icons::paint(ui.painter(), ir, icon, fg)
        }
    };
    match m {
        Mode::Tree => paint(Icon::ViewTree),
        Mode::Split => paint(Icon::SplitRight),
        Mode::Table => paint(Icon::ViewDetails),
        Mode::Text => {
            let acc = if enabled { icons::tone_blue(dark) } else { fg };
            paint_glyph(ui.painter(), ir, Glyph::Text, fg, acc);
        }
    }
    resp
}

fn entry_icon(a: Action) -> Option<Icon> {
    Some(match a {
        Action::StartTab => Icon::NewTab,
        Action::Open => Icon::Open,
        Action::Cut => Icon::Cut,
        Action::Copy => Icon::Copy,
        Action::Paste | Action::PasteNewTab => Icon::Paste,
        Action::Find => Icon::Search,
        Action::Reload => Icon::Refresh,
        Action::CloseTab => Icon::Close,
        Action::About => Icon::Info,
        Action::CopyPath | Action::CopyFilePath => Icon::Link,
        Action::ExportCsv => Icon::Export,
        Action::DeleteNode => Icon::Delete,
        Action::RenameKey => Icon::Rename,
        Action::AddAfter | Action::AddChild => Icon::Plus,
        Action::FontColors => Icon::Settings,
        Action::OpenFolder => Icon::Folder,
        _ => return None,
    })
}

pub fn entries_ui(ui: &mut Ui, entries: &[Entry], out: &mut Vec<Action>) {
    for e in entries {
        match e {
            Entry::Sep => ctxmenu::separator(ui),
            Entry::Sub { label, children } => {
                ctxmenu::submenu(ui, None, label, |ui| entries_ui(ui, children, out));
            }
            Entry::Item {
                label,
                action,
                keys,
                enabled,
                check,
                ..
            } => {
                let icon = match check {
                    Some(true) => Some(Icon::Check),
                    Some(false) => None,
                    None => entry_icon(*action),
                };
                if ctxmenu::item(ui, icon, label, &menu::keys_text(keys), *enabled).clicked() {
                    out.push(*action);
                    ui.close();
                }
            }
        }
    }
}
