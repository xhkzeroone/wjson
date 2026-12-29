//! Tìm theo key và / hoặc giá trị (chữ thường hoặc regex), trên tài liệu đã parse. Tài liệu lớn:
//! chạy ở luồng nền.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use regex::{Regex, RegexBuilder};
use w11ui::json::{Doc, Kind};

use crate::doc::Parsed;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Opts {
    pub query: String,
    pub keys: bool,
    pub values: bool,
    pub regex: bool,
    pub case: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub node: u32,
    pub on_key: bool,
}

enum M {
    Plain(String, bool),
    Re(Regex),
}

impl M {
    fn new(o: &Opts) -> Result<M, String> {
        if o.regex {
            RegexBuilder::new(&o.query)
                .case_insensitive(!o.case)
                .build()
                .map(M::Re)
                .map_err(|e| e.to_string())
        } else if o.case {
            Ok(M::Plain(o.query.clone(), true))
        } else {
            Ok(M::Plain(o.query.to_lowercase(), false))
        }
    }

    fn is(&self, s: &str) -> bool {
        match self {
            M::Plain(q, true) => s.contains(q.as_str()),
            M::Plain(q, false) => {
                if s.is_ascii() && q.is_ascii() {
                    // không cấp phát cho chữ ASCII
                    s.as_bytes()
                        .windows(q.len().max(1))
                        .any(|w| w.eq_ignore_ascii_case(q.as_bytes()))
                        || q.is_empty()
                } else {
                    s.to_lowercase().contains(q.as_str())
                }
            }
            M::Re(r) => r.is_match(s),
        }
    }
}

/// Mọi chỗ khớp, theo thứ tự trong tài liệu (tối đa `limit`).
pub fn find(d: &Doc, o: &Opts, limit: usize) -> Result<Vec<Hit>, String> {
    if o.query.is_empty() {
        return Ok(vec![]);
    }
    let m = M::new(o)?;
    let mut out = vec![];
    for i in 0..d.len() as u32 {
        if o.keys
            && let Some(k) = d.key(i)
            && m.is(&k)
        {
            out.push(Hit {
                node: i,
                on_key: true,
            });
            if out.len() >= limit {
                break;
            }
            continue;
        }
        if o.values && !d.kind(i).is_container() {
            let v = if d.kind(i) == Kind::Str {
                d.str_value(i)
            } else {
                std::borrow::Cow::Borrowed(d.raw(i))
            };
            if m.is(&v) {
                out.push(Hit {
                    node: i,
                    on_key: false,
                });
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// Tìm trên chữ (tài liệu chưa parse được).
pub fn find_text(
    text: &str,
    o: &Opts,
    limit: usize,
) -> Result<Vec<std::ops::Range<usize>>, String> {
    if o.query.is_empty() {
        return Ok(vec![]);
    }
    let re = if o.regex {
        RegexBuilder::new(&o.query)
            .case_insensitive(!o.case)
            .build()
            .map_err(|e| e.to_string())?
    } else {
        RegexBuilder::new(&regex::escape(&o.query))
            .case_insensitive(!o.case)
            .build()
            .map_err(|e| e.to_string())?
    };
    Ok(re
        .find_iter(text)
        .filter(|m| !m.is_empty())
        .take(limit)
        .map(|m| m.range())
        .collect())
}

pub type Job = Receiver<(Opts, u64, Result<Vec<Hit>, String>)>;

/// Tìm ở luồng nền; kết quả kèm `generation` của bản parse.
pub fn spawn(p: Arc<Parsed>, o: Opts, ctx: egui::Context) -> Job {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = find(&p.doc, &o, 1_000_000);
        let _ = tx.send((o, p.generation, r));
        ctx.request_repaint();
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_values_regex() {
        let d =
            Doc::parse_str(r#"{"name": "Lan", "city": "Huế", "n": 12, "nested": {"Name": "x"}}"#)
                .unwrap();
        let o = |q: &str, k, v, re, c| Opts {
            query: q.into(),
            keys: k,
            values: v,
            regex: re,
            case: c,
        };
        let paths = |h: Vec<Hit>| {
            h.into_iter()
                .map(|h| (d.path(h.node), h.on_key))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths(find(&d, &o("name", true, false, false, false), 100).unwrap()),
            [("$.name".into(), true), ("$.nested.Name".into(), true)]
        );
        assert_eq!(
            paths(find(&d, &o("name", true, false, false, true), 100).unwrap()),
            [("$.name".into(), true)]
        );
        assert_eq!(
            paths(find(&d, &o("huế", false, true, false, false), 100).unwrap()),
            [("$.city".into(), false)]
        );
        assert_eq!(
            paths(find(&d, &o("^1\\d$", false, true, true, false), 100).unwrap()),
            [("$.n".into(), false)]
        );
        assert!(find(&d, &o("(", false, true, true, false), 100).is_err());
        assert_eq!(
            find(&d, &o("a", true, true, false, false), 1)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            find_text(
                "{\"a\": [1, 2,, ]} A",
                &o("a", false, true, false, false),
                10
            )
            .unwrap(),
            [2..3, 17..18]
        );
    }
}
