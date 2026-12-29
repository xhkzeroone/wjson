//! Hộp chọn tệp (Mở, Lưu thành, Xuất CSV, chọn tệp để so sánh, chọn schema) qua
//! `w11ui::filechooser`: hộp thoại của desktop qua xdg-desktop-portal, hoặc hộp thoại của w11ui
//! khi không có portal.

use std::path::{Path, PathBuf};

use w11ui::filechooser::{self, FileChooser, Outcome, WindowRef};
use w11ui::filedialog::Filter;

pub enum Kind {
    Open,
    /// Lưu thành cho tab `id`; đóng tab sau đó nếu `close`.
    SaveAs {
        id: u64,
        close: bool,
    },
    ExportCsv(u64),
    /// Chọn tệp cho bên `right` của tab so sánh `id`.
    CompareSide {
        id: u64,
        right: bool,
    },
    /// So sánh tab `id` với một tệp.
    CompareWith(u64),
    Schema(u64),
}

pub struct Pending {
    pub kind: Kind,
    inner: filechooser::Pending,
}

impl Pending {
    /// Gọi mỗi khung hình. `Some(paths)` khi hộp thoại đóng (rỗng = huỷ).
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Vec<PathBuf>> {
        Some(match self.inner.poll(ctx)? {
            Outcome::Accepted(s) => s.paths,
            Outcome::Cancelled => vec![],
        })
    }
}

fn json_filter() -> Filter {
    Filter::globs(
        tr!("dlg.filter_json"),
        &[
            "*.json",
            "*.jsonc",
            "*.json5",
            "*.jsonl",
            "*.ndjson",
            "*.geojson",
            "*.har",
            "*.webmanifest",
            "*.babelrc",
            "*.eslintrc",
        ],
    )
}

fn filters(kind: &Kind) -> Vec<Filter> {
    let all = Filter::globs(tr!("dlg.filter_all"), &["*"]);
    match kind {
        Kind::ExportCsv(_) => vec![Filter::globs(tr!("dlg.filter_csv"), &["*.csv"]), all],
        Kind::Schema(_) => vec![
            Filter::globs(tr!("dlg.filter_schema"), &["*.json", "*.schema.json"]),
            all,
        ],
        _ => vec![
            json_filter(),
            Filter::globs(tr!("dlg.filter_jsonl"), &["*.jsonl", "*.ndjson"]),
            all,
        ],
    }
}

/// `start`: thư mục khi mở, đường dẫn đầy đủ khi lưu. `window`: cửa sổ app, để hộp thoại là con.
pub fn spawn(
    ctx: &egui::Context,
    kind: Kind,
    start: &Path,
    title: &str,
    window: Option<WindowRef>,
) -> Pending {
    let fc = match kind {
        Kind::Open => FileChooser::open().multiple(true).directory(start),
        Kind::CompareSide { .. } | Kind::CompareWith(_) | Kind::Schema(_) => {
            FileChooser::open().directory(start)
        }
        _ => FileChooser::save().path(start),
    };
    let fc = fc
        .title(title)
        .filters(filters(&kind))
        .remember(crate::APP_ID);
    Pending {
        kind,
        inner: fc.spawn(ctx, window),
    }
}
