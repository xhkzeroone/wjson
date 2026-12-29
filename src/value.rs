//! Chuyển nút của tài liệu thành `serde_json::Value` (giữ thứ tự key) cho jq và JSON Schema.

use serde_json::{Map, Number, Value};
use w11ui::json::{Doc, Kind};

pub fn number(raw: &str) -> Value {
    if let Ok(i) = raw.parse::<i64>() {
        return Value::Number(i.into());
    }
    if let Ok(u) = raw.parse::<u64>() {
        return Value::Number(u.into());
    }
    match w11ui::json::parse_number(raw).and_then(Number::from_f64) {
        Some(n) => Value::Number(n),
        None => Value::Null,
    }
}

pub fn to_value(d: &Doc, i: u32) -> Value {
    match d.kind(i) {
        Kind::Null => Value::Null,
        Kind::Bool => Value::Bool(d.raw(i) == "true"),
        Kind::Num => number(d.raw(i)),
        Kind::Str => Value::String(d.str_value(i).into_owned()),
        Kind::Arr => Value::Array(d.children(i).map(|c| to_value(d, c)).collect()),
        Kind::Obj => {
            let mut m = Map::new();
            for c in d.children(i) {
                m.insert(
                    d.key(c).map(|k| k.into_owned()).unwrap_or_default(),
                    to_value(d, c),
                );
            }
            Value::Object(m)
        }
    }
}

/// Giá trị JSON viết theo thụt lề `unit`.
pub fn pretty(v: &Value, unit: &str) -> String {
    let mut buf = Vec::new();
    let f = serde_json::ser::PrettyFormatter::with_indent(unit.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, f);
    use serde::Serialize;
    let _ = v.serialize(&mut ser);
    String::from_utf8(buf).unwrap_or_default()
}

/// Một dòng, cắt bớt nếu dài.
pub fn short(v: &Value, max: usize) -> String {
    let s = v.to_string();
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert() {
        let d = Doc::parse_str("{b: 1, a: [1.5, 'x', null, true, 0x10, 18446744073709551615]}")
            .unwrap();
        let v = to_value(&d, 0);
        assert_eq!(
            v.to_string(),
            r#"{"b":1,"a":[1.5,"x",null,true,16.0,18446744073709551615]}"#
        );
        assert_eq!(
            pretty(&serde_json::json!({"a": [1]}), "  "),
            "{\n  \"a\": [\n    1\n  ]\n}"
        );
    }
}
