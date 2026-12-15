//! JavaScript's own reading and printing of values, where the look layer depends on it.
//!
//! The page runs `figure/look.mjs`; the tool result is written by `look.rs`. Both must say the same
//! words, and those words hold numbers, so a number is printed here as `String(x)` prints it, a string
//! is cut by UTF-16 units as `slice` cuts it, and text becomes a number only where `Number` makes one.

use serde_json::{Map, Number, Value};

/// `String(x)` for a number: the shortest digits that read back, with an exponent only at the far ends.
pub fn number_text(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let printed = format!("{:e}", x.abs());
    let (digits, exponent) = printed.split_once('e').unwrap_or((&printed, "0"));
    let digits: String = digits.chars().filter(|c| *c != '.').collect();
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    let count = digits.len() as i32;
    let body = if count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - count) as usize))
    } else if 0 < point && point <= 21 {
        let (whole, part) = digits.split_at(point as usize);
        format!("{whole}.{part}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat(-point as usize))
    } else {
        let power = point - 1;
        let sign = if power < 0 { '-' } else { '+' };
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        format!("{first}{dot}{rest}e{sign}{}", power.abs())
    };
    if x < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

/// `Number(x.toFixed(places))`. A tie goes away from zero, where Rust's own formatting takes the even digit.
pub fn fixed(x: f64, places: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let exact = format!("{:.40}", x.abs());
    let Some((whole, part)) = exact.split_once('.') else {
        return x;
    };
    let (kept, dropped) = part.split_at(places);
    let tie = dropped
        .strip_prefix('5')
        .is_some_and(|rest| rest.bytes().all(|b| b == b'0'));
    let rounded = if tie {
        let up = format!("{whole}{kept}").parse::<u128>().unwrap_or(0) + 1;
        up as f64 / 10f64.powi(places as i32)
    } else {
        format!("{:.places$}", x.abs()).parse().unwrap_or(x.abs())
    };
    if x < 0.0 {
        -rounded
    } else {
        rounded
    }
}

/// `Math.round`: a half goes up, also below zero.
pub fn round(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `x.toExponential(1)` with `e+` written `e`.
pub fn exponential(x: f64) -> String {
    if !x.is_finite() {
        return number_text(x);
    }
    let exact = format!("{:.40e}", x.abs());
    let (digits, exponent) = exact.split_once('e').unwrap_or((&exact, "0"));
    let mut power = exponent.parse::<i32>().unwrap_or(0);
    let first_two: u32 = digits
        .chars()
        .filter(char::is_ascii_digit)
        .take(2)
        .collect::<String>()
        .parse()
        .unwrap_or(0);
    let up = digits.as_bytes().get(3).is_some_and(|b| *b >= b'5');
    let mut tenths = first_two + u32::from(up);
    if tenths == 100 {
        tenths = 10;
        power += 1;
    }
    let sign = if x < 0.0 { "-" } else { "" };
    format!("{sign}{}.{}e{power}", tenths / 10, tenths % 10)
}

/// What `\s` matches and `trim` takes away.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `Number(text)`, with NaN for text that is no number.
pub fn parse_number(text: &str) -> f64 {
    let text = text.trim_matches(is_space);
    if text.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    match text.strip_prefix(['+', '-']).unwrap_or(text) {
        "Infinity" if text.starts_with('-') => f64::NEG_INFINITY,
        "Infinity" => f64::INFINITY,
        rest if rest.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) =>
        {
            text.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// `Number(value)`.
pub fn to_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_number(s),
        Value::Array(_) => parse_number(&text(value)),
        Value::Object(_) => f64::NAN,
    }
}

/// `String(value)`.
pub fn text(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), number_text),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|x| if x.is_null() { String::new() } else { text(x) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `JSON.stringify(value)`.
pub fn json(value: &Value) -> String {
    match value {
        Value::Number(_) => {
            let printed = text(value);
            if matches!(printed.as_str(), "NaN" | "Infinity" | "-Infinity") {
                "null".into()
            } else {
                printed
            }
        }
        Value::Array(items) => {
            format!("[{}]", items.iter().map(json).collect::<Vec<_>>().join(","))
        }
        Value::Object(map) => {
            let parts = map
                .iter()
                .map(|(k, v)| format!("{}:{}", Value::from(k.as_str()), json(v)))
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(","))
        }
        _ => value.to_string(),
    }
}

/// `!!value`.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// A JSON number that is whole when the value is, as JavaScript writes it.
pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
        return Value::from(x as i64);
    }
    Number::from_f64(x).map_or(Value::Null, Value::Number)
}

pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, most)`, never splitting a character.
pub fn cut(text: &str, most: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= most
        })
        .collect()
}

/// `Object.entries(value)`, also for a list.
pub fn entries(value: &Value) -> Vec<(String, &Value)> {
    match value {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect(),
        _ => Vec::new(),
    }
}

/// `{...map, ...more}`: a key that is already there keeps its place and takes the new value.
pub fn lay_over(map: &mut Map<String, Value>, more: &Map<String, Value>) {
    for (key, value) in more {
        map.insert(key.clone(), value.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        for (x, want) in [
            (0.0, "0"),
            (12.0, "12"),
            (-0.5, "-0.5"),
            (1e-10, "1e-10"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1234.5, "1234.5"),
        ] {
            assert_eq!(number_text(x), want);
        }
        assert_eq!(fixed(0.125, 2), 0.13);
        assert_eq!(fixed(2.5, 0), 3.0);
        assert_eq!(fixed(1.005, 2), 1.0);
        assert_eq!(fixed(-0.125, 2), -0.13);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(exponential(2.2e-10), "2.2e-10");
        assert_eq!(exponential(125_000.0), "1.3e5");
        assert_eq!(exponential(9.96e7), "1.0e8");
        assert_eq!(exponential(-1e5), "-1.0e5");
    }

    #[test]
    fn text_becomes_a_number_only_where_javascript_makes_one() {
        assert_eq!(parse_number(" 12 "), 12.0);
        assert_eq!(parse_number(""), 0.0);
        assert_eq!(parse_number("0x10"), 16.0);
        assert_eq!(parse_number("1e-3"), 0.001);
        assert_eq!(parse_number(".5"), 0.5);
        for text in ["inf", "nan", "1_000", "1 2", "12px", "--1", "infinity"] {
            assert!(parse_number(text).is_nan(), "{text}");
        }
    }

    #[test]
    fn json_is_written_without_spaces_and_with_whole_numbers() {
        assert_eq!(
            json(&json!({"b": 1.0, "a": ["x\"y", null, true, 0.5]})),
            r#"{"b":1,"a":["x\"y",null,true,0.5]}"#
        );
        assert_eq!(text(&json!([1, null, "a"])), "1,,a");
        assert_eq!(cut("a\u{1f600}b", 2), "a");
        assert_eq!(len("a\u{1f600}"), 3);
    }
}
