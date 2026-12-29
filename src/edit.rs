//! Sửa trên cây thành các splice trên văn bản gốc: chỉ chỗ sửa đổi, phần còn lại (thụt lề, comment,
//! thứ tự key) giữ nguyên. Phần tử thêm vào thụt theo anh em của nó.

use w11ui::json::{self, Doc, Kind};

use crate::doc::Splice;

/// Văn bản người dùng gõ cho một giá trị: JSON hợp lệ thì giữ, không thì là chuỗi.
pub fn literal(typed: &str) -> String {
    let t = typed.trim();
    if !t.is_empty()
        && json::Doc::parse(
            t.to_string(),
            &json::Options {
                lines: json::Lines::Off,
                ..Default::default()
            },
        )
        .is_ok()
    {
        t.to_string()
    } else {
        json::quote(typed)
    }
}

fn line_indent(text: &str, off: usize) -> &str {
    let ls = text[..off].rfind('\n').map_or(0, |p| p + 1);
    let line = &text[ls..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// Thụt lề của các con trong `c`: `None` nếu `c` nằm gọn một dòng (thêm vào cùng dòng).
fn child_indent(d: &Doc, c: u32, unit: &str) -> Option<String> {
    let n = d.node(c);
    let text = d.text.as_str();
    let start_line = d.line_of(n.start as usize);
    if let Some(first) = d.children(c).next() {
        let ms = d.member_start(first);
        if d.line_of(ms) == start_line {
            return None;
        }
        return Some(line_indent(text, ms).to_string());
    }
    // rỗng: cả tài liệu một dòng thì viết liền
    if d.line_starts.len() <= 1 {
        return None;
    }
    Some(format!("{}{unit}", line_indent(text, n.start as usize)))
}

/// Thêm thụt `ind` vào các dòng sau dòng đầu của một giá trị nhiều dòng.
fn reindent(v: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for (k, line) in v.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
            let rest = line
                .strip_prefix(from)
                .unwrap_or(line.trim_start_matches([' ', '\t']));
            if !rest.is_empty() || !line.is_empty() {
                out.push_str(to);
            }
            out.push_str(rest);
        } else {
            out.push_str(line);
        }
    }
    out
}

fn member_text(key: Option<&str>, value: &str) -> String {
    match key {
        Some(k) => format!("{}: {value}", json::quote(k)),
        None => value.to_string(),
    }
}

pub fn set_value(d: &Doc, i: u32, text: &str) -> Vec<Splice> {
    let n = d.node(i);
    let ind = line_indent(&d.text, d.member_start(i));
    let v = reindent(text, "", ind);
    vec![Splice {
        at: n.start as usize,
        del: d.raw(i).to_string(),
        ins: v,
    }]
}

pub fn rename_key(d: &Doc, i: u32, key: &str) -> Option<Vec<Splice>> {
    let r = d.key_span(i)?;
    Some(vec![Splice {
        at: r.start,
        del: d.text[r].to_string(),
        ins: json::quote(key),
    }])
}

/// Thêm sau anh em `i`. `key` cho object (bỏ qua với mảng).
pub fn insert_after(
    d: &Doc,
    i: u32,
    key: Option<&str>,
    value: &str,
    unit: &str,
) -> Option<(Vec<Splice>, usize)> {
    let p = d.parent(i)?;
    let n = d.node(i);
    let at = n.end as usize;
    let key = if d.kind(p) == Kind::Obj {
        key.or(Some("key"))
    } else {
        None
    };
    if d.lines && p == 0 {
        let m = member_text(None, value);
        let ins = format!("\n{m}");
        return Some((
            vec![Splice {
                at,
                del: String::new(),
                ins,
            }],
            at + 1,
        ));
    }
    let ins = match child_indent(d, p, unit) {
        None => format!(", {}", member_text(key, value)),
        Some(ind) => format!(",\n{ind}{}", member_text(key, &reindent(value, "", &ind))),
    };
    let start = at
        + ins
            .find(|c: char| c == '"' || !(c == ',' || c.is_whitespace()))
            .unwrap_or(0);
    Some((
        vec![Splice {
            at,
            del: String::new(),
            ins,
        }],
        start,
    ))
}

/// Thêm vào cuối object / mảng `c`.
pub fn append_child(
    d: &Doc,
    c: u32,
    key: Option<&str>,
    value: &str,
    unit: &str,
) -> Option<(Vec<Splice>, usize)> {
    let n = d.node(c);
    if !n.kind.is_container() {
        return None;
    }
    if let Some(last) = d.children(c).last() {
        return insert_after(d, last, key, value, unit);
    }
    let key = if n.kind == Kind::Obj {
        key.or(Some("key"))
    } else {
        None
    };
    let inner = n.start as usize + 1..n.end as usize - 1;
    let ins = match child_indent(d, c, unit) {
        None => member_text(key, value),
        Some(ind) => {
            let outer = line_indent(&d.text, n.start as usize);
            format!(
                "\n{ind}{}\n{outer}",
                member_text(key, &reindent(value, "", &ind))
            )
        }
    };
    let start = inner.start + ins.len() - ins.trim_start().len();
    Some((
        vec![Splice {
            at: inner.start,
            del: d.text[inner].to_string(),
            ins,
        }],
        start,
    ))
}

/// Khoảng cần xoá để bỏ nút `i` (cả dấu phẩy và khoảng trắng đi kèm).
fn delete_range(d: &Doc, i: u32) -> Option<std::ops::Range<usize>> {
    let p = d.parent(i)?;
    let n = d.node(i);
    let text = d.text.as_bytes();
    let ms = d.member_start(i);
    if d.lines && p == 0 {
        let ls = d.line_starts[d.line_of(ms)] as usize;
        let le = d.line_of(n.end as usize);
        let e = d
            .line_starts
            .get(le + 1)
            .map_or(text.len(), |x| *x as usize);
        return Some(ls..e);
    }
    let kids: Vec<u32> = d.children(p).collect();
    let k = kids.iter().position(|&x| x == i)?;
    if let Some(&next) = kids.get(k + 1) {
        return Some(ms..d.member_start(next));
    }
    // sau nút: dấu phẩy cuối (JSONC)?
    let mut e = n.end as usize;
    let mut j = e;
    while j < text.len() && (text[j] as char).is_whitespace() {
        j += 1;
    }
    if text.get(j) == Some(&b',') {
        e = j + 1;
    }
    if k > 0 {
        let prev = d.node(kids[k - 1]);
        return Some(prev.end as usize..e);
    }
    let pn = d.node(p);
    // con duy nhất: rỗng luôn
    Some(pn.start as usize + 1..pn.end as usize - 1)
}

pub fn delete(d: &Doc, i: u32) -> Option<Vec<Splice>> {
    let r = delete_range(d, i)?;
    Some(vec![Splice {
        at: r.start,
        del: d.text[r].to_string(),
        ins: String::new(),
    }])
}

/// Kéo `i` thả trước / sau / vào `t`. Trả các splice (áp theo thứ tự) và vị trí mới (byte) của
/// phần tử đã dời.
pub fn move_node(
    d: &Doc,
    i: u32,
    t: u32,
    place: w11ui::json::view::Place,
    unit: &str,
) -> Option<(Vec<Splice>, usize)> {
    use w11ui::json::view::Place;
    if d.is_within(t, i) || d.parent(i).is_none() {
        return None;
    }
    let n = d.node(i);
    let value = &d.text[n.start as usize..n.end as usize];
    let old_ind = line_indent(&d.text, d.member_start(i)).to_string();
    let key = d.key(i).map(|k| k.into_owned());
    // chỗ đến
    let (dest_parent, anchor) = match place {
        Place::Into if d.kind(t).is_container() => (t, None),
        Place::Into | Place::After => (d.parent(t)?, Some((t, false))),
        Place::Before => (d.parent(t)?, Some((t, true))),
    };
    let dest_obj = d.kind(dest_parent) == Kind::Obj;
    let key = if dest_obj {
        let k = key.unwrap_or_else(|| "key".into());
        // key trùng trong object đích (trừ chính nó): thêm hậu tố
        let taken = |k: &str| {
            d.children(dest_parent)
                .any(|c| c != i && d.key(c).as_deref() == Some(k))
        };
        let mut k2 = k.clone();
        let mut n = 2;
        while dest_parent != d.parent(i)? && taken(&k2) {
            k2 = format!("{k}_{n}");
            n += 1;
        }
        Some(k2)
    } else {
        None
    };
    // giá trị nhiều dòng: bỏ thụt cũ, chỗ đến thụt lại theo anh em mới
    let value = reindent(value, &old_ind, "");
    let (ins_at, ins) = match anchor {
        None => {
            let (s, _) = append_child(d, dest_parent, key.as_deref(), &value, unit)?;
            let s = s.into_iter().next()?;
            (s.at, s)
        }
        Some((a, before)) => {
            if before {
                // trước `a`: chèn "member, " vào đầu a
                let at = d.member_start(a);
                let ins = if d.lines && dest_parent == 0 {
                    format!("{}\n", member_text(None, &value))
                } else {
                    match child_indent(d, dest_parent, unit) {
                        None => format!("{}, ", member_text(key.as_deref(), &value)),
                        Some(ind) => format!(
                            "{},\n{ind}",
                            member_text(key.as_deref(), &reindent(&value, "", &ind))
                        ),
                    }
                };
                (
                    at,
                    Splice {
                        at,
                        del: String::new(),
                        ins,
                    },
                )
            } else {
                let (s, _) = insert_after(d, a, key.as_deref(), &value, unit)?;
                let s = s.into_iter().next()?;
                (s.at, s)
            }
        }
    };
    let del = delete_range(d, i)?;
    let del_s = Splice {
        at: del.start,
        del: d.text[del.clone()].to_string(),
        ins: String::new(),
    };
    if ins_at >= del.end {
        let shift = del.len();
        let new_at = ins_at - shift;
        let lead = ins.ins.len() - ins.ins.trim_start_matches([',', ' ', '\n', '\t']).len();
        // splice sau áp trước: vị trí của splice trước không đổi
        Some((vec![ins, del_s], new_at + lead))
    } else if ins_at <= del.start {
        let lead = ins.ins.len() - ins.ins.trim_start_matches([',', ' ', '\n', '\t']).len();
        let ins_len = ins.ins.len();
        let del_s = Splice {
            at: del.start + ins_len,
            ..del_s
        };
        Some((vec![ins, del_s], ins_at + lead))
    } else {
        // mép xoá có dấu phẩy chung với chỗ chèn: không dời
        None
    }
}

/// Giá trị mặc định cho phần tử mới, theo kiểu của anh em đầu.
pub fn new_value_like(d: &Doc, container: u32) -> String {
    match d.children(container).next().map(|c| d.kind(c)) {
        Some(Kind::Str) => "\"\"".into(),
        Some(Kind::Num) => "0".into(),
        Some(Kind::Bool) => "false".into(),
        Some(Kind::Obj) => "{}".into(),
        Some(Kind::Arr) => "[]".into(),
        _ => "null".into(),
    }
}

/// Key chưa dùng trong object `c`: `key`, `key_2`, …
pub fn free_key(d: &Doc, c: u32) -> String {
    let mut k = "key".to_string();
    let mut n = 2;
    while d
        .children(c)
        .any(|x| d.key(x).as_deref() == Some(k.as_str()))
    {
        k = format!("key_{n}");
        n += 1;
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;
    use w11ui::json::view::Place;

    fn apply(t: &str, s: Vec<Splice>) -> String {
        let mut t = t.to_string();
        for x in s {
            assert_eq!(&t[x.at..x.at + x.del.len()], x.del);
            t.replace_range(x.at..x.at + x.del.len(), &x.ins);
        }
        t
    }

    const PRETTY: &str =
        "{\n    \"a\": 1,\n    \"b\": [\n        true\n    ],\n    // c\n    \"c\": \"x\"\n}";

    #[test]
    fn values_and_keys() {
        let d = Doc::parse_str(PRETTY).unwrap();
        let a = d.member(0, "a").unwrap();
        assert_eq!(
            apply(PRETTY, set_value(&d, a, "{\"z\": 2}")),
            PRETTY.replace("\"a\": 1", "\"a\": {\"z\": 2}")
        );
        assert_eq!(
            apply(PRETTY, rename_key(&d, a, "tên mới").unwrap()),
            PRETTY.replace("\"a\"", "\"tên mới\"")
        );
        assert_eq!(literal("12"), "12");
        assert_eq!(literal("Lan Anh"), "\"Lan Anh\"");
        assert_eq!(literal("\"x\""), "\"x\"");
        assert_eq!(literal("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn insert_keeps_indent() {
        let d = Doc::parse_str(PRETTY).unwrap();
        let a = d.member(0, "a").unwrap();
        let (s, _) = insert_after(&d, a, Some("n"), "null", "  ").unwrap();
        let out = apply(PRETTY, s);
        assert!(
            out.contains("\"a\": 1,\n    \"n\": null,\n    \"b\""),
            "{out}"
        );
        Doc::parse_str(&out).unwrap();
        let b = d.member(0, "b").unwrap();
        let (s, _) = append_child(&d, b, None, "false", "    ").unwrap();
        let out = apply(PRETTY, s);
        assert!(out.contains("        true,\n        false\n    ]"), "{out}");
        // một dòng
        let t = r#"{"a":[],"b":{}}"#;
        let d = Doc::parse_str(t).unwrap();
        let (s, _) = append_child(&d, d.member(0, "a").unwrap(), None, "1", "  ").unwrap();
        assert_eq!(apply(t, s), r#"{"a":[1],"b":{}}"#);
        let (s, _) = append_child(&d, 0, Some("c"), "2", "  ").unwrap();
        assert_eq!(apply(t, s), r#"{"a":[],"b":{}, "c": 2}"#);
    }

    #[test]
    fn delete_handles_commas() {
        let d = Doc::parse_str(PRETTY).unwrap();
        for (k, want) in [
            (
                "a",
                "{\n    \"b\": [\n        true\n    ],\n    // c\n    \"c\": \"x\"\n}",
            ),
            (
                "c",
                "{\n    \"a\": 1,\n    \"b\": [\n        true\n    ]\n}",
            ),
        ] {
            let out = apply(PRETTY, delete(&d, d.member(0, k).unwrap()).unwrap());
            assert_eq!(out, want);
        }
        let t = "[1, 2,]";
        let d = Doc::parse_str(t).unwrap();
        assert_eq!(apply(t, delete(&d, d.child(0, 1).unwrap()).unwrap()), "[1]");
        let t = "{\"only\": 1}";
        let d = Doc::parse_str(t).unwrap();
        assert_eq!(apply(t, delete(&d, 1).unwrap()), "{}");
        let t = "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n";
        let d = Doc::parse_str(t).unwrap();
        assert_eq!(
            apply(t, delete(&d, d.child(0, 1).unwrap()).unwrap()),
            "{\"a\":1}\n{\"a\":3}\n"
        );
    }

    #[test]
    fn moves() {
        let t = "[\n  1,\n  2,\n  3\n]";
        let d = Doc::parse_str(t).unwrap();
        let one = d.child(0, 0).unwrap();
        let three = d.child(0, 2).unwrap();
        let (s, _) = move_node(&d, one, three, Place::After, "  ").unwrap();
        assert_eq!(apply(t, s), "[\n  2,\n  3,\n  1\n]");
        let (s, _) = move_node(&d, three, one, Place::Before, "  ").unwrap();
        assert_eq!(apply(t, s), "[\n  3,\n  1,\n  2\n]");
        // vào object khác, thụt lại
        let t =
            "{\n  \"a\": {\n    \"x\": [\n      1\n    ]\n  },\n  \"b\": {\n    \"y\": 2\n  }\n}";
        let d = Doc::parse_str(t).unwrap();
        let x = d.member(d.member(0, "a").unwrap(), "x").unwrap();
        let b = d.member(0, "b").unwrap();
        let (s, _) = move_node(&d, x, b, Place::Into, "  ").unwrap();
        let out = apply(t, s);
        assert_eq!(
            out,
            "{\n  \"a\": {},\n  \"b\": {\n    \"y\": 2,\n    \"x\": [\n      1\n    ]\n  }\n}"
        );
        // không thả vào chính nó
        assert!(move_node(&d, d.member(0, "a").unwrap(), x, Place::Before, "  ").is_none());
    }
}
