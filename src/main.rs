rust_i18n::i18n!("locales", fallback = "en");

/// Dịch theo khoá, trả `String` (`rust_i18n::t!` trả `Cow`).
macro_rules! tr {
    ($($t:tt)*) => { rust_i18n::t!($($t)*).into_owned() };
}

mod app;
mod compare;
mod dialogs;
mod doc;
mod docview;
mod edit;
mod editor;
mod hints;
mod jq;
mod jsonpath;
mod menu;
mod schema;
mod search;
mod settings;
mod tab;
mod table;
mod value;
mod widgets;

/// Tên thư mục cấu hình, app id, lớp cửa sổ.
pub const APP_ID: &str = "wjson";
/// "Cửa sổ mới": không nhận tệp của lần chạy sau.
pub const NEW_WINDOW_ARG: &str = "--new-window";

fn main() -> eframe::Result {
    let mut files = vec![];
    let mut new_window = false;
    let mut compare = false;
    for a in std::env::args_os().skip(1) {
        if a == NEW_WINDOW_ARG {
            new_window = true;
        } else if a == "--compare" || a == "-d" {
            compare = true;
        } else if a == "--help" || a == "-h" {
            println!("Usage: wjson [--new-window] [--compare A B] [FILE…]");
            return Ok(());
        } else if a == "--version" {
            println!("wjson {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        } else if let Some(s) = a.to_str().and_then(|s| s.strip_prefix("file://")) {
            files.push(std::path::PathBuf::from(percent_decode(s)));
        } else {
            let p = std::path::PathBuf::from(a);
            files.push(std::path::absolute(&p).unwrap_or(p));
        }
    }
    // tệp mà đã có cửa sổ: thành tab ở đó
    if !new_window && !files.is_empty() {
        let mut list: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if compare {
            list.insert(0, "--compare".into());
        }
        if w11ui::instance::forward(APP_ID, &list) {
            return Ok(());
        }
    }
    // ring như wapi (không cần trình biên dịch C); chỉ dùng để tải JSON Schema
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let settings = settings::Settings::load();
    settings::init_language(&settings);
    let opts = w11ui::chrome::native_options("JSON", APP_ID, [1180.0, 780.0]);
    eframe::run_native(
        APP_ID,
        opts,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, files, compare)))),
    )
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
