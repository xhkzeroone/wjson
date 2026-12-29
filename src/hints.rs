//! Gợi ý theo giá trị: ô màu cạnh `"#ff8800"`, ngày giờ cạnh timestamp, liên kết bấm mở được,
//! và các bộ giải mã cho khung chi tiết (base64, JWT, màu, ngày).

use base64::Engine;
use chrono::{DateTime, Local, TimeZone, Utc};
use egui::Color32;
use w11ui::json::view::Hint;
use w11ui::json::{Doc, Kind};

/// Màu CSS dạng `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)`.
pub fn color(s: &str) -> Option<Color32> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
        let d = |x: u8| x * 17;
        return match h.len() {
            3 => Some(Color32::from_rgb(d(v(0, 1)?), d(v(1, 1)?), d(v(2, 1)?))),
            4 => Some(Color32::from_rgba_unmultiplied(
                d(v(0, 1)?),
                d(v(1, 1)?),
                d(v(2, 1)?),
                d(v(3, 1)?),
            )),
            6 => Some(Color32::from_rgb(v(0, 2)?, v(2, 2)?, v(4, 2)?)),
            8 => Some(Color32::from_rgba_unmultiplied(
                v(0, 2)?,
                v(2, 2)?,
                v(4, 2)?,
                v(6, 2)?,
            )),
            _ => None,
        };
    }
    let l = s.to_ascii_lowercase();
    let inner = l
        .strip_prefix("rgba(")
        .or_else(|| l.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let ch = |p: &str| -> Option<u8> {
        if let Some(x) = p.strip_suffix('%') {
            Some((x.parse::<f32>().ok()?.clamp(0.0, 100.0) * 2.55).round() as u8)
        } else {
            Some(p.parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8)
        }
    };
    let a = match parts.get(3) {
        Some(p) => match p.strip_suffix('%') {
            Some(x) => (x.parse::<f32>().ok()? * 2.55).round() as u8,
            None => (p.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8,
        },
        None => 255,
    };
    Some(Color32::from_rgba_unmultiplied(
        ch(parts[0])?,
        ch(parts[1])?,
        ch(parts[2])?,
        a,
    ))
}

/// Timestamp Unix (giây có 10 chữ số, mili giây 13 chữ số, từ năm 2000 tới 2100).
pub fn timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let t = raw.trim();
    if !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = t.parse().ok()?;
    match t.len() {
        10 if (946_684_800..4_102_444_800).contains(&v) => Utc.timestamp_opt(v, 0).single(),
        13 if (946_684_800_000..4_102_444_800_000).contains(&v) => {
            Utc.timestamp_millis_opt(v).single()
        }
        _ => None,
    }
}

pub fn local_time(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

pub fn is_url(s: &str) -> bool {
    let l = s.trim();
    (l.starts_with("https://")
        || l.starts_with("http://")
        || l.starts_with("ftp://")
        || l.starts_with("mailto:"))
        && !l.contains(char::is_whitespace)
        && l.len() > 8
}

pub fn is_jwt(s: &str) -> bool {
    let p: Vec<&str> = s.split('.').collect();
    p.len() == 3
        && s.starts_with("eyJ")
        && p[..2].iter().all(|x| {
            !x.is_empty()
                && x.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// Chuỗi trông như base64 (đủ dài, đúng bảng chữ, giải mã ra được).
pub fn base64_bytes(s: &str) -> Option<Vec<u8>> {
    let t = s.trim();
    if t.len() < 12 || t.contains(char::is_whitespace) {
        return None;
    }
    let url = t.contains('-') || t.contains('_');
    let ok = t.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || b == b'='
            || if url {
                b == b'-' || b == b'_'
            } else {
                b == b'+' || b == b'/'
            }
    });
    if !ok {
        return None;
    }
    // chữ thường toàn chữ cái (một từ dài) không phải base64
    if t.bytes().all(|b| b.is_ascii_alphabetic()) && t.len() < 24 {
        return None;
    }
    let trimmed = t.trim_end_matches('=');
    let e = if url {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
    } else {
        base64::engine::general_purpose::STANDARD_NO_PAD
    };
    e.decode(trimmed).ok()
}

/// Gợi ý cho một hàng của cây.
pub fn hint(d: &Doc, i: u32) -> Option<Hint> {
    match d.kind(i) {
        Kind::Str => {
            let s = d.str_value(i);
            if s.len() > 2048 {
                return None;
            }
            if let Some(c) = color(&s) {
                return Some(Hint {
                    color: Some(c),
                    ..Default::default()
                });
            }
            if is_url(&s) {
                return Some(Hint {
                    link: Some(s.trim().to_string()),
                    ..Default::default()
                });
            }
            if is_jwt(&s) {
                return Some(Hint {
                    note: Some("JWT".into()),
                    ..Default::default()
                });
            }
            if let Some(t) = timestamp(&s) {
                return Some(Hint {
                    note: Some(local_time(t)),
                    ..Default::default()
                });
            }
            None
        }
        Kind::Num => timestamp(d.raw(i)).map(|t| Hint {
            note: Some(local_time(t)),
            ..Default::default()
        }),
        _ => None,
    }
}

/// Một mục giải mã trong khung chi tiết.
pub struct Decoded {
    pub title: String,
    pub body: String,
    /// `body` là JSON (tô màu).
    pub json: bool,
}

fn pretty_json(bytes: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    Some(crate::value::pretty(&v, "  "))
}

fn hex_preview(b: &[u8]) -> String {
    let mut s = String::new();
    for (k, chunk) in b.chunks(16).take(16).enumerate() {
        s.push_str(&format!("{:04x}  ", k * 16));
        for x in chunk {
            s.push_str(&format!("{x:02x} "));
        }
        s.push('\n');
    }
    if b.len() > 256 {
        s.push('…');
    }
    s
}

/// Các cách xem khác của giá trị nút `i`.
pub fn decode(d: &Doc, i: u32) -> Vec<Decoded> {
    let mut out = vec![];
    match d.kind(i) {
        Kind::Num => {
            if let Some(t) = timestamp(d.raw(i)) {
                out.push(Decoded {
                    title: tr!("hint.local"),
                    body: local_time(t),
                    json: false,
                });
                out.push(Decoded {
                    title: "UTC".into(),
                    body: t.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                    json: false,
                });
            }
        }
        Kind::Str => {
            let s = d.str_value(i);
            if let Some(c) = color(&s) {
                let [r, g, b, a] = c.to_srgba_unmultiplied();
                out.push(Decoded {
                    title: tr!("hint.color"),
                    body: format!(
                        "rgb({r}, {g}, {b}){}",
                        if a < 255 {
                            format!(" · alpha {:.2}", a as f32 / 255.0)
                        } else {
                            String::new()
                        }
                    ),
                    json: false,
                });
            }
            if let Ok(t) = DateTime::parse_from_rfc3339(s.trim()) {
                out.push(Decoded {
                    title: tr!("hint.local"),
                    body: t
                        .with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string(),
                    json: false,
                });
            }
            if let Some(t) = timestamp(&s) {
                out.push(Decoded {
                    title: tr!("hint.local"),
                    body: local_time(t),
                    json: false,
                });
            }
            if is_jwt(&s) {
                let parts: Vec<&str> = s.split('.').collect();
                let e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                for (k, title) in [(0, tr!("hint.jwt_header")), (1, tr!("hint.jwt_payload"))] {
                    if let Ok(b) = e.decode(parts[k].trim_end_matches('=')) {
                        let body = pretty_json(&b)
                            .unwrap_or_else(|| String::from_utf8_lossy(&b).into_owned());
                        out.push(Decoded {
                            title,
                            body,
                            json: true,
                        });
                    }
                }
                // exp / iat / nbf thành ngày giờ
                if let Ok(b) = e.decode(parts[1].trim_end_matches('='))
                    && let Ok(serde_json::Value::Object(m)) =
                        serde_json::from_slice::<serde_json::Value>(&b)
                {
                    let mut lines = vec![];
                    for k in ["iat", "nbf", "exp"] {
                        if let Some(t) = m
                            .get(k)
                            .and_then(|v| v.as_i64())
                            .and_then(|v| Utc.timestamp_opt(v, 0).single())
                        {
                            let mut l = format!("{k}: {}", local_time(t));
                            if k == "exp" && t < Utc::now() {
                                l.push_str(&format!("  ({})", tr!("hint.expired")));
                            }
                            lines.push(l);
                        }
                    }
                    if !lines.is_empty() {
                        out.push(Decoded {
                            title: tr!("hint.jwt_times"),
                            body: lines.join("\n"),
                            json: false,
                        });
                    }
                }
                out.push(Decoded {
                    title: tr!("hint.jwt_sig"),
                    body: tr!("hint.jwt_unverified"),
                    json: false,
                });
            } else if let Some(b) = base64_bytes(&s) {
                if let Some(j) = pretty_json(&b) {
                    out.push(Decoded {
                        title: tr!("hint.base64_json"),
                        body: j,
                        json: true,
                    });
                } else if let Ok(t) = std::str::from_utf8(&b) {
                    if t.chars().all(|c| !c.is_control() || c.is_whitespace()) {
                        out.push(Decoded {
                            title: tr!("hint.base64_text"),
                            body: t.to_string(),
                            json: false,
                        });
                    }
                } else {
                    out.push(Decoded {
                        title: tr!("hint.base64_bin", n = b.len()),
                        body: hex_preview(&b),
                        json: false,
                    });
                }
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(color("#ff8800"), Some(Color32::from_rgb(255, 136, 0)));
        assert_eq!(color("#f80"), Some(Color32::from_rgb(255, 136, 0)));
        assert_eq!(
            color("rgb(10, 20, 30)"),
            Some(Color32::from_rgb(10, 20, 30))
        );
        assert!(color("rgba(10,20,30,0.5)").is_some());
        assert_eq!(color("#zzz"), None);
        assert_eq!(color("#12345"), None);
    }

    #[test]
    fn timestamps_and_links() {
        assert!(timestamp("1714558920").is_some());
        assert!(timestamp("1714558920123").is_some());
        assert!(timestamp("12345").is_none());
        assert!(timestamp("9999999999").is_none());
        assert!(is_url("https://example.com/a?b=1"));
        assert!(!is_url("http://a b"));
    }

    #[test]
    fn jwt_and_base64() {
        // {"alg":"HS256","typ":"JWT"}.{"sub":"1","exp":1714558920}
        let jwt =
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxIiwiZXhwIjoxNzE0NTU4OTIwfQ.c2ln";
        assert!(is_jwt(jwt));
        let d = Doc::parse_str(&format!(
            "{{\"t\": \"{jwt}\", \"b\": \"eyJhIjogMX0=\", \"x\": \"aGVsbG8gd29ybGQh\"}}"
        ))
        .unwrap();
        let t = d.member(0, "t").unwrap();
        let dec = decode(&d, t);
        assert!(dec.iter().any(|x| x.body.contains("\"alg\": \"HS256\"")));
        assert!(dec.iter().any(|x| x.body.contains("exp:")));
        let b = decode(&d, d.member(0, "b").unwrap());
        assert_eq!(b[0].body, "{\n  \"a\": 1\n}");
        let x = decode(&d, d.member(0, "x").unwrap());
        assert_eq!(x[0].body, "hello world!");
        assert!(base64_bytes("hello").is_none());
    }
}
