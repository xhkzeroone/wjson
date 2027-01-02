//! Tuỳ chọn của app (dùng chung mọi cửa sổ) và giá trị mặc định cho tab mở sau.
//!
//! Chỉ ngôn ngữ, phông và màu (hộp Phông chữ và màu) áp cho cả app. Kiểu xem, thụt lề, thanh
//! trạng thái, khung chi tiết, thu phóng là của từng tab; lựa chọn cuối chỉ được nhớ ở đây làm
//! mặc định cho tab tạo sau.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use w11ui::json::write::Indent;

use crate::tab::Mode;

pub const MAX_RECENT: usize = 15;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub language: String,
    /// Cỡ phông chữ đơn cách (cây và văn bản) ở 100 %.
    pub font_size: f32,
    /// Họ phông; rỗng = phông đơn cách của hệ thống.
    pub font_family: String,
    /// Nền / chữ của vùng nội dung; `None` = theo theme.
    pub bg: Option<[u8; 3]>,
    pub fg: Option<[u8; 3]>,
    // --- mặc định cho tab mới
    pub mode: Mode,
    pub indent: Indent,
    pub status_bar: bool,
    /// The minimap beside the text's scroll bar.
    pub minimap: bool,
    pub inspector: bool,
    pub zoom: u32,
    /// Mở sẵn tới độ sâu này khi mở tệp.
    pub open_depth: usize,
    pub recent: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: String::new(),
            font_size: 12.5,
            font_family: String::new(),
            bg: None,
            fg: None,
            mode: Mode::Tree,
            indent: Indent::Two,
            status_bar: true,
            minimap: false,
            inspector: false,
            zoom: 100,
            open_depth: 2,
            recent: vec![],
        }
    }
}

fn path() -> PathBuf {
    w11ui::xdg::config_home()
        .join(crate::APP_ID)
        .join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = crate::doc::write_atomic(&p, s.as_bytes());
        }
    }

    /// Lên đầu danh sách gần đây (đọc lại danh sách trên đĩa: cửa sổ khác có thể đã thêm).
    pub fn add_recent(&mut self, p: &Path) {
        self.recent = Settings::load().recent;
        self.recent.retain(|x| x != p);
        self.recent.insert(0, p.to_path_buf());
        self.recent.truncate(MAX_RECENT);
        self.save();
    }

    pub fn clear_recent(&mut self) {
        self.recent.clear();
        self.save();
    }

    pub fn refresh_recent(&mut self) {
        self.recent = Settings::load().recent;
    }

    /// Lưu một giá trị mặc định cho tab sau, giữ phần còn lại như trên đĩa.
    pub fn remember(&mut self, f: impl Fn(&mut Settings)) {
        f(self);
        let mut disk = Settings::load();
        f(&mut disk);
        disk.save();
    }
}

pub const ZOOM_STEPS: [u32; 13] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];

pub fn zoom_step(z: u32, up: bool) -> u32 {
    if up {
        ZOOM_STEPS.iter().copied().find(|&s| s > z).unwrap_or(300)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < z)
            .unwrap_or(50)
    }
}

pub fn init_language(s: &Settings) {
    let codes: Vec<&str> = w11ui::i18n::LANGUAGES.iter().map(|(c, _)| *c).collect();
    let lang = if codes.contains(&s.language.as_str()) {
        s.language.clone()
    } else {
        w11ui::i18n::detect(&codes)
    };
    w11ui::i18n::set(&lang);
}

/// Các họ phông đơn cách (fontconfig).
pub fn font_families() -> Vec<String> {
    let out = std::process::Command::new("fc-list")
        .args([":spacing=mono", "family"])
        .output();
    let mut v: Vec<String> = match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.split(',').next())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Err(_) => vec![],
    };
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup();
    v
}

/// Tệp phông fontconfig chọn cho một họ, kèm chỉ số mặt.
pub fn font_file(family: &str) -> Option<(PathBuf, u32)> {
    let o = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}", family])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut it = s.lines();
    let file = PathBuf::from(it.next()?);
    let index = it.next().and_then(|i| i.trim().parse().ok()).unwrap_or(0);
    file.exists().then_some((file, index))
}
