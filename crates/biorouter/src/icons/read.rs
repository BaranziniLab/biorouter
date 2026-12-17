//! Reading an icon: the file's text, its markup, its paths, the whole check, the wire read back,
//! and finding the file in a folder, a `.zip`, a `.brxt` or a workflow.
//!
//! A port of sections 1, 2, 6 and 8 of the website's reader, `landing/scripts/lib/icon-check.mjs`.
//! The text is plain ASCII, read by a small tag reader with ASCII whitespace only, never an XML or
//! SVG engine. Problems name only what Biorouter itself knows (an element or attribute from fixed
//! lists, a character position), never a word or a value from the file, so a file cannot put its
//! own sentences into a report.

use super::colour::{self, hold, measure_contrast, oklab};
use super::measure::{
    self, flatten, jmax, jmin, js_hypot, lookalike, sign_references, weigh, Drawn, P,
};
use super::{
    is_wire_color, is_wire_path, limits, Contrast, Icon, Mark, Measured, Read, ReadOptions,
    Refused, ICON_FILE,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use unicode_normalization::UnicodeNormalization;

type R<T> = Result<T, String>;

fn refuse<T>(text: impl Into<String>) -> R<T> {
    Err(text.into())
}

// ---------------------------------------------------------------------------------------------
// 1. The file: plain ASCII text, a flat list of shapes inside one <svg>, and nothing else.
// ---------------------------------------------------------------------------------------------

const ROOT: &[&str] = &[
    "xmlns",
    "viewBox",
    "color",
    "width",
    "height",
    "fill",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
];

/// The value an attribute of `<svg>` must have, for those that have one.
fn root_wants(key: &str) -> Option<&'static str> {
    Some(match key {
        "xmlns" => "http://www.w3.org/2000/svg",
        "fill" => "none",
        "stroke" => "currentColor",
        "stroke-width" => "1.25",
        "stroke-linecap" => "round",
        "stroke-linejoin" => "round",
        _ => return None,
    })
}

const SHAPES: &[(&str, &[&str])] = &[
    ("path", &["d"]),
    ("circle", &["cx", "cy", "r"]),
    ("ellipse", &["cx", "cy", "rx", "ry"]),
    ("rect", &["x", "y", "width", "height", "rx", "ry"]),
    ("line", &["x1", "y1", "x2", "y2"]),
    ("polyline", &["points"]),
    ("polygon", &["points"]),
];

fn why_element(element: &str) -> Option<&'static str> {
    Some(match element {
        "svg" => "Put every shape straight inside one <svg>.",
        "g" => "Take the shapes out of <g> and put them straight inside <svg>.",
        "text" => "Remove the words: draw the thing itself. Nobody can read letters at 16px.",
        "tspan" | "textPath" => "Remove the words: draw the thing itself.",
        "title" => "Remove <title>: Biorouter names the icon from the package.",
        "desc" => "Remove <desc>: Biorouter names the icon from the package.",
        "metadata" => "Remove <metadata>: an icon carries no text.",
        "script" => "Remove <script>: an icon is only a drawing.",
        "style" => "Remove <style>: use fill and stroke on each shape.",
        "image" => "Remove <image>: draw with lines, an icon may not carry a picture.",
        "use" => "Remove <use>: write the shape out where it is drawn.",
        "symbol" => "Remove <symbol>: write the shape out where it is drawn.",
        "foreignObject" => "Remove <foreignObject>: an icon is only a drawing.",
        "a" => "Remove the link: an icon is only a drawing.",
        "switch" => "Remove <switch>: an icon is only a drawing.",
        "defs" => "Remove <defs>: no gradients, masks, filters or symbols.",
        "clipPath" => "Remove <clipPath>: draw only what shows.",
        "mask" => "Remove <mask>: draw only what shows.",
        "pattern" => "Remove <pattern>: use one flat color.",
        "marker" => "Remove <marker>: draw the arrow head as a line.",
        "filter" => "Remove the filter: an icon is flat lines.",
        "linearGradient" | "radialGradient" | "stop" => "Remove the gradient: use one flat color.",
        "animate" | "animateTransform" | "animateMotion" | "set" => {
            "Remove the animation: an icon stands still."
        }
        _ => return None,
    })
}

fn why_attribute(key: &str) -> Option<&'static str> {
    Some(match key {
        "stroke-width" => "Remove stroke-width: Biorouter draws every line at 1.25px.",
        "stroke-linecap" => "Remove stroke-linecap: every line end is round already.",
        "stroke-linejoin" => "Remove stroke-linejoin: every corner is round already.",
        "stroke-dasharray" => "Remove stroke-dasharray: draw each dash as a short line.",
        "stroke-miterlimit" => "Remove stroke-miterlimit: every corner is round already.",
        "fill-rule" => "Remove fill-rule: fill only small parts, which need no rule.",
        "clip-rule" => "Remove clip-rule: Biorouter does not use it.",
        "transform" => "Remove transform: write the shape with its final numbers.",
        "opacity" => "Remove opacity: a line is either there or not.",
        "fill-opacity" => "Remove fill-opacity: use a solid color.",
        "stroke-opacity" => "Remove stroke-opacity: use a solid color.",
        "style" => "Remove style: use fill and stroke.",
        "class" => "Remove class: nothing uses it.",
        "id" => "Remove id: nothing uses it.",
        "href" => "Remove href: an icon may not point at anything.",
        "xlink:href" => "Remove xlink:href: an icon may not point at anything.",
        "clip-path" => "Remove clip-path: draw only what shows.",
        "mask" => "Remove mask: draw only what shows.",
        "filter" => "Remove filter: an icon is flat lines.",
        "vector-effect" => "Remove vector-effect: Biorouter sets how lines scale.",
        "shape-rendering" => "Remove shape-rendering: Biorouter sets how lines are drawn.",
        "version" => "Remove version: Biorouter does not use it.",
        "xmlns:xlink" => "Remove xmlns:xlink: an icon may not point at anything.",
        "xml:space" => "Remove xml:space: an icon holds no text.",
        "aria-hidden" => "Remove aria-hidden: Biorouter names the icon from the package.",
        "aria-label" => "Remove aria-label: Biorouter names the icon from the package.",
        "role" => "Remove role: Biorouter names the icon from the package.",
        "overflow" => "Remove overflow: the drawing stays inside the grid.",
        "x" => "Remove x: it belongs to <rect> only.",
        "y" => "Remove y: it belongs to <rect> only.",
        "preserveAspectRatio" => "Remove preserveAspectRatio: the grid is always square.",
        _ => return None,
    })
}

fn starts_with_on(key: &str) -> bool {
    key.len() >= 2 && key.as_bytes()[..2].eq_ignore_ascii_case(b"on")
}

/// Bytes to the file's text, or a refusal. Only ASCII (tab, CR, LF and the printable signs) is
/// allowed, after at most one UTF-8 byte order mark.
fn as_text(bytes: &[u8]) -> R<&[u8]> {
    if bytes.len() > limits::BYTES {
        return refuse(
            "The file is over 4 KB. Keep it under 4 KB: fewer shapes, and at most two decimals.",
        );
    }
    let start = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        3
    } else {
        0
    };
    if bytes[start..]
        .iter()
        .any(|&b| !(b == 9 || b == 10 || b == 13 || (32..127).contains(&b)))
    {
        return refuse("Save the file as plain text: letters, digits and the usual signs only, with nothing hidden in it.");
    }
    Ok(&bytes[start..])
}

/// Attributes in the order the file writes them.
#[derive(Default)]
struct Attributes(Vec<(String, String)>);

impl Attributes {
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }
}

struct Shape {
    element: &'static str,
    at: Attributes,
}

struct Markup {
    root: Attributes,
    shapes: Vec<Shape>,
    problems: Vec<String>,
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

struct Cursor<'a> {
    t: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.t.get(self.at).copied()
    }
    fn starts(&self, s: &[u8]) -> bool {
        self.t
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(s))
    }
    fn blank(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
    }
    fn skip(&mut self) -> R<()> {
        self.blank();
        if self.starts(b"<!--") {
            return refuse("Remove the comment: an icon carries no text.");
        }
        Ok(())
    }
    /// `[A-Za-z_][\w:.-]*`
    fn name(&mut self) -> R<String> {
        let start = self.at;
        match self.peek() {
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => self.at += 1,
            _ => return refuse("This is not a readable SVG. Start from the example in the guide."),
        }
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'))
        {
            self.at += 1;
        }
        Ok(String::from_utf8_lossy(&self.t[start..self.at]).into_owned())
    }
    fn attributes(&mut self) -> R<Attributes> {
        let mut found = Attributes::default();
        loop {
            self.blank();
            match self.peek() {
                None | Some(b'>') | Some(b'/') => return Ok(found),
                _ => {}
            }
            let key = self.name()?;
            self.blank();
            if self.peek() != Some(b'=') {
                return refuse("Give every attribute a value in quotes.");
            }
            self.at += 1;
            self.blank();
            let quote = match self.peek() {
                Some(q @ (b'"' | b'\'')) => q,
                _ => return refuse("Give every attribute a value in quotes."),
            };
            self.at += 1;
            let Some(len) = self.t[self.at..].iter().position(|&b| b == quote) else {
                return refuse("Close the quotes after every value.");
            };
            let value = &self.t[self.at..self.at + len];
            if value.iter().any(|&b| b == b'<' || b == b'&') {
                return refuse("Write plain numbers and colors in the attributes: no & and no <.");
            }
            if found.has(&key) {
                return refuse("Write each attribute once.");
            }
            found
                .0
                .push((key, String::from_utf8_lossy(value).into_owned()));
            self.at += len + 1;
        }
    }
}

/// `<?xml version="1.x" encoding="UTF-8" standalone="yes|no"?>`, the only XML line accepted.
fn xml_line(t: &[u8]) -> Option<usize> {
    let mut at = 0;
    let take = |at: &mut usize, s: &[u8]| {
        if t.get(*at..).is_some_and(|rest| rest.starts_with(s)) {
            *at += s.len();
            true
        } else {
            false
        }
    };
    if !take(&mut at, b"<?xml version=\"1.")
        || !(take(&mut at, b"0") || take(&mut at, b"1"))
        || !take(&mut at, b"\"")
    {
        return None;
    }
    let _ = take(&mut at, b" encoding=\"utf-8\"") || take(&mut at, b" encoding=\"UTF-8\"");
    let _ = take(&mut at, b" standalone=\"yes\"") || take(&mut at, b" standalone=\"no\"");
    let _ = take(&mut at, b" ");
    take(&mut at, b"?>").then_some(at)
}

/// The root's attributes and the shapes, or the first reason the file is not that.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
fn read_markup(t: &[u8]) -> R<Markup> {
    let mut c = Cursor { t, at: 0 };
    if let Some(end) = xml_line(t) {
        c.at = end;
    } else if t.starts_with(b"<?") {
        return refuse(
            "Start the file with <svg>, or with <?xml version=\"1.0\"?> and nothing else.",
        );
    }
    c.skip()?;
    let head = &t[c.at.min(t.len())..(c.at + 10).min(t.len())];
    let lower = head.to_ascii_lowercase();
    if lower.starts_with(b"<!doctype") || lower.starts_with(b"<!entity") {
        return refuse("Remove the <!DOCTYPE> line: start the file with <svg>.");
    }
    if c.peek() != Some(b'<') {
        return refuse("Start the file with <svg>.");
    }
    c.at += 1;
    if c.name()? != "svg" {
        return refuse("Start the file with <svg>.");
    }
    let root = c.attributes()?;
    if c.peek() != Some(b'>') {
        return refuse("The icon is empty: draw something inside <svg>.");
    }
    c.at += 1;

    let mut shapes = Vec::new();
    let mut problems = Vec::new();
    loop {
        c.skip()?;
        if c.at >= t.len() {
            return refuse("The file ends early: close it with </svg>.");
        }
        if c.peek() != Some(b'<') {
            return refuse("Remove the text between the shapes: an icon holds shapes only.");
        }
        if c.starts(b"</") {
            c.at += 2;
            if c.name()? != "svg" {
                return refuse("Close the file with </svg>.");
            }
            c.blank();
            if c.peek() != Some(b'>') {
                return refuse("Close the file with </svg>.");
            }
            c.at += 1;
            c.skip()?;
            if c.at < t.len() {
                return refuse("Remove everything after </svg>.");
            }
            return Ok(Markup {
                root,
                shapes,
                problems,
            });
        }
        c.at += 1;
        if matches!(c.peek(), Some(b'!' | b'?')) {
            return refuse("Remove the <! and <? parts inside <svg>: an icon holds shapes only.");
        }
        let name = c.name()?;
        let Some((element, own)) = SHAPES.iter().find(|(e, _)| *e == name) else {
            return refuse(why_element(&name).unwrap_or(
                "Remove the elements Biorouter does not draw: use path, circle, ellipse, rect, line, polyline or polygon.",
            ));
        };
        let found = c.attributes()?;
        if c.peek() == Some(b'/') {
            c.at += 1;
            if c.peek() != Some(b'>') {
                return refuse(format!("Close <{element}> with />."));
            }
            c.at += 1;
        } else {
            c.at += 1;
            c.blank();
            if !c.starts(format!("</{element}").as_bytes()) {
                return refuse(format!("Put nothing inside <{element}>: close it with />."));
            }
            c.at += element.len() + 2;
            c.blank();
            if c.peek() != Some(b'>') {
                return refuse(format!("Put nothing inside <{element}>: close it with />."));
            }
            c.at += 1;
        }
        for (key, _) in &found.0 {
            if key == "fill" || key == "stroke" || own.contains(&key.as_str()) {
                continue;
            }
            if starts_with_on(key) {
                problems.push(format!(
                    "Remove the on... attributes from <{element}>: an icon may not run anything."
                ));
            } else {
                problems.push(why_attribute(key).map(str::to_string).unwrap_or_else(|| {
                    format!("Remove the attributes Biorouter does not use from <{element}>.")
                }));
            }
        }
        shapes.push(Shape { element, at: found });
    }
}

// ---------------------------------------------------------------------------------------------
// 2. The shapes: every one becomes a path in absolute M, L, C, Q, A and Z.
// ---------------------------------------------------------------------------------------------

/// One command of a cleaned path, in absolute numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cmd {
    M(f64, f64),
    L(f64, f64),
    C([f64; 6]),
    Q([f64; 4]),
    /// `rx ry turn large sweep x y`
    A([f64; 7]),
    Z,
}

fn in_range(value: f64) -> R<f64> {
    if !value.is_finite() || value.abs() > limits::NUMBER {
        return refuse("Keep every number on the grid, between -100 and 100.");
    }
    Ok(value)
}

/// The length of the number at the start of `s`: `[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d{1,2})?`.
fn scan_number(s: &[u8]) -> Option<usize> {
    let digit = |i: usize| s.get(i).is_some_and(u8::is_ascii_digit);
    let mut i = 0;
    if matches!(s.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    if digit(i) {
        while digit(i) {
            i += 1;
        }
        if s.get(i) == Some(&b'.') {
            i += 1;
            while digit(i) {
                i += 1;
            }
        }
    } else if s.get(i) == Some(&b'.') && digit(i + 1) {
        i += 1;
        while digit(i) {
            i += 1;
        }
    } else {
        return None;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if digit(j) {
            j += 1;
            if digit(j) {
                j += 1;
            }
            i = j;
        }
    }
    Some(i)
}

fn number_of(text: &str) -> f64 {
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// JavaScript's `String.prototype.trim`: its whitespace and line terminators, the byte order mark
/// among them.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JavaScript's `\s`.
fn is_js_space(c: char) -> bool {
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

/// One attribute's number: `num` in the reference.
fn num(value: &str, what: &str) -> R<f64> {
    let text = js_trim(value);
    let text = text.strip_suffix("px").unwrap_or(text);
    if scan_number(text.as_bytes()) != Some(text.len()) {
        return refuse(format!("Give {what} one plain number."));
    }
    in_range(number_of(text))
}

fn args_of(kind: u8) -> Option<usize> {
    Some(match kind {
        b'M' | b'L' | b'T' => 2,
        b'H' | b'V' => 1,
        b'C' => 6,
        b'S' | b'Q' => 4,
        b'A' => 7,
        b'Z' => 0,
        _ => return None,
    })
}

/// A path's `d`, cleaned to absolute M, L, C, Q, A and Z. Arc flags may be written without a space
/// ("a1 1 0 011.5 2"), so arguments are taken one by one.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub(crate) fn read_path(d: &str) -> R<Vec<Cmd>> {
    let s = d.as_bytes();
    let mut pos = 0usize;
    let strip = |pos: &mut usize| {
        while s
            .get(*pos)
            .is_some_and(|&b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b','))
        {
            *pos += 1;
        }
    };
    let here = |pos: usize| format!("A path stops making sense at character {}.", pos + 1);
    let next = |pos: &mut usize, flag: bool| -> R<f64> {
        strip(pos);
        let rest = &s[*pos..];
        let len = if flag {
            matches!(rest.first(), Some(b'0' | b'1')).then_some(1)
        } else {
            scan_number(rest)
        };
        let Some(len) = len else {
            return refuse(here(*pos));
        };
        let value = number_of(std::str::from_utf8(&rest[..len]).unwrap_or(""));
        *pos += len;
        in_range(value)
    };
    if js_trim(d).is_empty() {
        return refuse("A path has no drawing in it.");
    }
    let mut out: Vec<Cmd> = Vec::new();
    let (mut x, mut y, mut sx, mut sy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    // The last control point, for S and T.
    let mut last: Option<P> = None;
    let mut last_kind = 0u8;
    let mut command = 0u8;
    loop {
        strip(&mut pos);
        if pos >= s.len() {
            break;
        }
        let b = s[pos];
        if b.is_ascii_alphabetic() {
            command = b;
            pos += 1;
        } else if command == 0 || command.eq_ignore_ascii_case(&b'z') {
            return refuse(here(pos));
        }
        let kind = command.to_ascii_uppercase();
        let Some(count) = args_of(kind) else {
            return refuse(format!(
                "A path uses {}, which is not a drawing command.",
                command as char
            ));
        };
        if out.is_empty() && kind != b'M' {
            return refuse("Start every path with M.");
        }
        if out.len() >= 4 * limits::SEGMENTS {
            return refuse(
                "The lines have too many points. Keep it under 120: draw simpler curves.",
            );
        }
        let own = command != kind;
        let (bx, by) = if own { (x, y) } else { (0.0, 0.0) };
        let mut v = [0.0f64; 7];
        for (i, slot) in v.iter_mut().enumerate().take(count) {
            *slot = next(&mut pos, kind == b'A' && (i == 3 || i == 4))?;
        }
        match kind {
            b'M' => {
                x = in_range(bx + v[0])?;
                y = in_range(by + v[1])?;
                (sx, sy) = (x, y);
                out.push(Cmd::M(x, y));
                // Further pairs are lines.
                command = if own { b'l' } else { b'L' };
            }
            b'Z' => {
                out.push(Cmd::Z);
                (x, y) = (sx, sy);
            }
            b'H' | b'V' | b'L' => {
                match kind {
                    b'H' => x = in_range(bx + v[0])?,
                    b'V' => y = in_range(by + v[0])?,
                    _ => {
                        x = in_range(bx + v[0])?;
                        y = in_range(by + v[1])?;
                    }
                }
                out.push(Cmd::L(x, y));
            }
            b'C' | b'S' => {
                let first = if kind == b'C' {
                    [bx + v[0], by + v[1]]
                } else {
                    match last {
                        Some(l) if matches!(last_kind, b'C' | b'S') => {
                            [2.0 * x - l[0], 2.0 * y - l[1]]
                        }
                        _ => [x, y],
                    }
                };
                let rest = if kind == b'C' { &v[2..6] } else { &v[0..4] };
                let control = [in_range(bx + rest[0])?, in_range(by + rest[1])?];
                last = Some(control);
                x = in_range(bx + rest[2])?;
                y = in_range(by + rest[3])?;
                out.push(Cmd::C([
                    in_range(first[0])?,
                    in_range(first[1])?,
                    control[0],
                    control[1],
                    x,
                    y,
                ]));
            }
            b'Q' | b'T' => {
                let control = if kind == b'Q' {
                    [bx + v[0], by + v[1]]
                } else {
                    match last {
                        Some(l) if matches!(last_kind, b'Q' | b'T') => {
                            [2.0 * x - l[0], 2.0 * y - l[1]]
                        }
                        _ => [x, y],
                    }
                };
                let control = [in_range(control[0])?, in_range(control[1])?];
                last = Some(control);
                let rest = if kind == b'Q' { &v[2..4] } else { &v[0..2] };
                x = in_range(bx + rest[0])?;
                y = in_range(by + rest[1])?;
                out.push(Cmd::Q([control[0], control[1], x, y]));
            }
            _ => {
                x = in_range(bx + v[5])?;
                y = in_range(by + v[6])?;
                out.push(Cmd::A([v[0].abs(), v[1].abs(), v[2], v[3], v[4], x, y]));
            }
        }
        last_kind = kind;
    }
    Ok(out)
}

/// `text.split(/[ \t\r\n,]+/)`, empty ends kept.
fn split_points(text: &str) -> Vec<&str> {
    let sep = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n' | ',');
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_sep = false;
    for (i, c) in text.char_indices() {
        if sep(c) {
            if !in_sep {
                out.push(text.get(start..i).unwrap_or(""));
                in_sep = true;
            }
        } else if in_sep {
            start = i;
            in_sep = false;
        }
    }
    out.push(if in_sep {
        ""
    } else {
        text.get(start..).unwrap_or("")
    });
    out
}

fn shape_path(shape: &Shape) -> R<Vec<Cmd>> {
    let element = shape.element;
    let at = &shape.at;
    let n = |key: &str, fallback: f64| -> R<f64> {
        match at.get(key) {
            Some(value) => num(value, key),
            None => Ok(fallback),
        }
    };
    let oval = |cx: f64, cy: f64, rx: f64, ry: f64| -> R<Vec<Cmd>> {
        if !(rx > 0.0 && ry > 0.0) {
            return refuse(format!("Give <{element}> a radius above 0."));
        }
        Ok(vec![
            Cmd::M(cx - rx, cy),
            Cmd::A([rx, ry, 0.0, 1.0, 1.0, cx + rx, cy]),
            Cmd::A([rx, ry, 0.0, 1.0, 1.0, cx - rx, cy]),
            Cmd::Z,
        ])
    };
    match element {
        "path" => read_path(at.get("d").unwrap_or("")),
        "circle" => {
            let (cx, cy, r) = (n("cx", 0.0)?, n("cy", 0.0)?, n("r", 0.0)?);
            oval(cx, cy, r, r)
        }
        "ellipse" => {
            let (cx, cy, rx, ry) = (n("cx", 0.0)?, n("cy", 0.0)?, n("rx", 0.0)?, n("ry", 0.0)?);
            oval(cx, cy, rx, ry)
        }
        "line" => Ok(vec![
            Cmd::M(n("x1", 0.0)?, n("y1", 0.0)?),
            Cmd::L(n("x2", 0.0)?, n("y2", 0.0)?),
        ]),
        "rect" => {
            let (x, y, w, h) = (
                n("x", 0.0)?,
                n("y", 0.0)?,
                n("width", 0.0)?,
                n("height", 0.0)?,
            );
            if !(w > 0.0 && h > 0.0) {
                return refuse("Give <rect> a width and a height above 0.");
            }
            let ry_first = n("ry", 0.0)?;
            let r0 = jmin(n("rx", ry_first)?, w / 2.0);
            let rx_first = n("rx", 0.0)?;
            let r1 = jmin(n("ry", rx_first)?, h / 2.0);
            if !(r0 > 0.0 && r1 > 0.0) {
                return Ok(vec![
                    Cmd::M(x, y),
                    Cmd::L(x + w, y),
                    Cmd::L(x + w, y + h),
                    Cmd::L(x, y + h),
                    Cmd::Z,
                ]);
            }
            let turn = |tx: f64, ty: f64| Cmd::A([r0, r1, 0.0, 0.0, 1.0, tx, ty]);
            Ok(vec![
                Cmd::M(x + r0, y),
                Cmd::L(x + w - r0, y),
                turn(x + w, y + r1),
                Cmd::L(x + w, y + h - r1),
                turn(x + w - r0, y + h),
                Cmd::L(x + r0, y + h),
                turn(x, y + h - r1),
                Cmd::L(x, y + r1),
                turn(x + r0, y),
                Cmd::Z,
            ])
        }
        _ => {
            let text = js_trim(at.get("points").unwrap_or(""));
            let points = if text.is_empty() {
                Vec::new()
            } else {
                split_points(text)
                    .into_iter()
                    .map(|v| num(v, "points"))
                    .collect::<R<Vec<f64>>>()?
            };
            if points.len() < 4 || points.len() % 2 != 0 {
                return refuse(format!("Give <{element}> pairs of numbers in points."));
            }
            let mut path: Vec<Cmd> = points
                .chunks(2)
                .enumerate()
                .map(|(i, p)| {
                    if i == 0 {
                        Cmd::M(p[0], p[1])
                    } else {
                        Cmd::L(p[0], p[1])
                    }
                })
                .collect();
            if element == "polygon" {
                path.push(Cmd::Z);
            }
            Ok(path)
        }
    }
}

/// A number as the page receives it: at most three decimals, no leading zero, never `-0`.
pub(crate) fn tidy(v: f64) -> String {
    let r = colour::js_round(v * 1000.0) / 1000.0;
    let r = if r == 0.0 || r.is_nan() { 0.0 } else { r };
    let text = format!("{r}");
    if let Some(rest) = text.strip_prefix("0.") {
        format!(".{rest}")
    } else if let Some(rest) = text.strip_prefix("-0.") {
        format!("-.{rest}")
    } else {
        text
    }
}

/// A cleaned path as the page receives it.
pub(crate) fn write_path(path: &[Cmd]) -> String {
    let mut out = String::new();
    let mut put = |letter: char, values: &[f64]| {
        out.push(letter);
        for (i, v) in values.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&tidy(*v));
        }
    };
    for c in path {
        match c {
            Cmd::M(x, y) => put('M', &[*x, *y]),
            Cmd::L(x, y) => put('L', &[*x, *y]),
            Cmd::C(v) => put('C', v),
            Cmd::Q(v) => put('Q', v),
            Cmd::A(v) => put('A', v),
            Cmd::Z => put('Z', &[]),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// 6. The whole check.
// ---------------------------------------------------------------------------------------------

fn hex(value: &str) -> Option<String> {
    let text = js_trim(value).to_ascii_lowercase();
    let b = text.as_bytes();
    let all_hex = |s: &[u8]| s.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    if b.len() == 7 && b[0] == b'#' && all_hex(&b[1..]) {
        return Some(text);
    }
    if b.len() == 4 && b[0] == b'#' && all_hex(&b[1..]) {
        let mut out = String::from("#");
        for c in text.chars().skip(1) {
            out.push(c);
            out.push(c);
        }
        return Some(out);
    }
    None
}

fn refused(problems: Vec<String>, notes: Vec<String>) -> Refused {
    let mut shown: Vec<String> = Vec::new();
    for p in problems {
        if !shown.contains(&p) {
            shown.push(p);
        }
    }
    if shown.len() > limits::PROBLEMS {
        shown.truncate(limits::PROBLEMS);
        shown.push("Fix these first: there may be more.".to_string());
    }
    Refused {
        problems: shown,
        notes,
    }
}

struct Marked {
    path: Vec<Cmd>,
    drawn: Drawn,
}

/// Reads one `icon.svg`, given as its bytes.
///
/// `Ok` carries what travels to the page, the notes for the maker, the file in its clean form and
/// what was measured. `Err` carries at most three problems, then "Fix these first".
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub fn read_icon(source: &[u8], options: &ReadOptions<'_>) -> Result<Read, Refused> {
    // Reading the text is one unit a byte.
    measure::work(source.len().min(limits::BYTES + 1) as u64);
    let one = |problem: String| Refused {
        problems: vec![problem],
        notes: Vec::new(),
    };
    let text = as_text(source).map_err(one)?;
    let markup = read_markup(text).map_err(one)?;
    let mut problems = markup.problems;
    let mut notes: Vec<String> = Vec::new();

    for (key, value) in &markup.root.0 {
        if !ROOT.contains(&key.as_str()) {
            problems.push(if starts_with_on(key) {
                "Remove the on... attributes from <svg>: an icon may not run anything.".to_string()
            } else {
                why_attribute(key).map(str::to_string).unwrap_or_else(|| {
                    "Remove the attributes Biorouter does not use from <svg>.".to_string()
                })
            });
        } else if let Some(want) = root_wants(key) {
            if value != want {
                problems.push(format!("Write {key}=\"{want}\" on <svg>."));
            }
        }
    }
    if !markup.root.get("viewBox").is_some_and(view_box_is_the_grid) {
        problems.push("Draw on a 16 by 16 grid: write viewBox=\"0 0 16 16\".".to_string());
    }
    let chosen = markup.root.get("color");
    let color = chosen.and_then(hex);
    match (chosen, &color) {
        (None, _) => problems.push(
            "Choose the tile color: write color=\"#2a7d75\", or any hex color, on <svg>."
                .to_string(),
        ),
        (Some(_), None) => {
            problems.push("Write color as a hex color, such as #2a7d75.".to_string())
        }
        _ => {}
    }

    let mut accents: Vec<String> = Vec::new();
    let mut paint = |value: &str, what: &str| -> R<Option<u8>> {
        let text = js_trim(value);
        if text == "none" {
            return Ok(None);
        }
        if text.eq_ignore_ascii_case("currentcolor") {
            return Ok(Some(0));
        }
        let Some(own) = hex(text) else {
            return refuse(format!(
                "Write {what} as none, currentColor or a hex color."
            ));
        };
        if !accents.contains(&own) {
            accents.push(own.clone());
        }
        Ok(Some(
            (accents.iter().position(|a| *a == own).unwrap_or(0) + 1).min(255) as u8,
        ))
    };

    if markup.shapes.is_empty() {
        problems.push("The icon is empty: draw something inside <svg>.".to_string());
    }
    if markup.shapes.len() > limits::SHAPES {
        problems.push(format!(
            "The icon has {} shapes. Keep it to {}, and aim for 2 to 5.",
            markup.shapes.len(),
            limits::SHAPES
        ));
    }
    let mut marks: Vec<Marked> = Vec::new();
    for shape in markup.shapes.iter().take(limits::SHAPES) {
        let mark = (|| -> R<Marked> {
            let path = shape_path(shape)?;
            let fill = paint(shape.at.get("fill").unwrap_or("none"), "fill")?;
            let stroke = paint(shape.at.get("stroke").unwrap_or("currentColor"), "stroke")?;
            if fill.is_none() && stroke.is_none() {
                return refuse(format!(
                    "Remove the <{}> with no fill and no stroke: nobody can see it.",
                    shape.element
                ));
            }
            if stroke.is_some_and(|s| s > 0) {
                return refuse("Give an accent color to a small filled part, not to a line: a thin colored line disappears at 16px.");
            }
            let parts = flatten(&path)?;
            Ok(Marked {
                path,
                drawn: Drawn {
                    parts,
                    stroke,
                    fill,
                },
            })
        })();
        match mark {
            Ok(mark) => marks.push(mark),
            Err(problem) => problems.push(problem),
        }
    }
    if accents.len() > limits::ACCENTS {
        problems.push(format!(
            "The icon uses {} colors of its own. Keep it to {} besides the tile color.",
            accents.len(),
            limits::ACCENTS
        ));
    }
    let count: usize = marks.iter().map(|m| m.path.len()).sum();
    if count > limits::SEGMENTS {
        problems.push(format!(
            "The lines have {count} points. Keep it under {}: draw simpler curves.",
            limits::SEGMENTS
        ));
    }
    // Nothing below can help a file with a problem above, and the numbers below are bounded by it.
    let color = match color {
        Some(color) if problems.is_empty() && !marks.is_empty() => color,
        _ => return Err(refused(problems, notes)),
    };

    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for m in &marks {
        for part in &m.drawn.parts {
            for &[x, y] in part {
                bounds = [
                    jmin(bounds[0], x),
                    jmin(bounds[1], y),
                    jmax(bounds[2], x),
                    jmax(bounds[3], y),
                ];
            }
        }
    }
    let [from, to] = limits::EDGE;
    if !(bounds[0] >= from - 0.01
        && bounds[1] >= from - 0.01
        && bounds[2] <= to + 0.01
        && bounds[3] <= to + 0.01)
    {
        problems.push(format!(
            "The drawing runs from {} to {}. Keep every line between {from} and {to}, so it has air in the tile.",
            tidy(jmin(bounds[0], bounds[1])),
            tidy(jmax(bounds[2], bounds[3]))
        ));
        return Err(refused(problems, notes));
    }
    let span = jmax(bounds[2] - bounds[0], bounds[3] - bounds[1]);
    if span < limits::SPAN {
        problems.push(format!(
            "The drawing is only {} units across. Make it 11 to 13, as wide or tall as its neighbors.",
            tidy(span)
        ));
    } else if span < limits::FILL {
        notes.push(format!(
            "It is {} units across, a little small beside its neighbors, which are 11 to 13.",
            tidy(span)
        ));
    }

    // The page receives every mark as one absolute path; it has to fit the page's own gate.
    let wire: Vec<String> = marks.iter().map(|m| write_path(&m.path)).collect();
    if wire.iter().any(|d| !is_wire_path(d)) {
        problems.push(
            "One shape has too many fine curves to send: draw simpler curves, or split it in two."
                .to_string(),
        );
    }

    let drawn: Vec<Drawn> = marks.into_iter().map(|m| m.drawn).collect();
    let weight = weigh(&drawn);
    let line = measure::LINE;
    let area =
        (jmin(bounds[2] - bounds[0], 16.0) + line) * (jmin(bounds[3] - bounds[1], 16.0) + line);
    let share = weight.black / area;
    if weight.black < limits::INK {
        problems.push(
            "There is too little to see at 16px. Draw the thing itself with lines, not a few dots."
                .to_string(),
        );
    }
    // The share of its own box only says something about a drawing with some width both ways.
    let thin = jmin(bounds[2] - bounds[0], bounds[3] - bounds[1]) < 4.0;
    if weight.closed > limits::CLOSED
        || (share > limits::SHARE && !thin && weight.solid <= limits::SOLID && span >= limits::SPAN)
    {
        problems.push("At 16px the lines run together. Leave at least 2 units between lines, or take a shape out.".to_string());
    }
    if weight.solid > limits::SOLID {
        problems.push(
            "Too much of it is solid. Draw the outline, and fill only a small part.".to_string(),
        );
    }
    for (i, m) in drawn.iter().enumerate() {
        if m.fill.is_some_and(|f| f > 0) && weight.own[i] < limits::ACCENT_AREA {
            problems.push("Make each colored part bigger, at least a dot of radius 1: smaller ones disappear at 16px.".to_string());
        }
    }
    // Likeness costs the most, so it is asked only of a drawing that is otherwise good.
    if problems.is_empty() {
        if let Some(like) = lookalike(
            &drawn,
            sign_references().iter().chain(options.own.iter()),
            options.self_id,
        ) {
            problems.push(if like.self_id.is_none() {
                format!("This looks like {}. Draw a thing from the work instead.", like.name)
            } else {
                format!(
                    "This looks like {}, one of Biorouter's own. Draw a thing from your own work instead.",
                    like.name
                )
            });
        }
    }
    if !problems.is_empty() {
        return Err(refused(problems, notes));
    }

    let held_color = hold(&color, colour::TILE);
    let held: Vec<String> = accents.iter().map(|a| hold(a, colour::ACCENT)).collect();
    let (line_contrast, accent_contrast) = measure_contrast(&held_color, &held);
    // The bands make both true for every hue; this is the guard if a theme moves.
    if line_contrast < 4.5 {
        problems.push("Choose another tile color: the lines are hard to see on it.".to_string());
    }
    if accent_contrast.iter().any(|v| *v < 3.0) {
        problems.push("Choose another accent color: it is hard to see on the tile.".to_string());
    }
    if !problems.is_empty() {
        return Err(refused(problems, notes));
    }
    // A difference one can see.
    let moved = |a: &str, b: &str| {
        let (p, q) = (oklab(a), oklab(b));
        js_hypot(&[p[0] - q[0], p[1] - q[1], p[2] - q[2]]) > 0.02
    };
    if moved(&held_color, &color) {
        notes.push(format!(
            "The tile color {color} is drawn as {held_color}, to sit with the others."
        ));
    }
    for (i, a) in accents.iter().enumerate() {
        if moved(&held[i], a) {
            notes.push(format!(
                "The color {a} is drawn as {}, so it shows on light and dark.",
                held[i]
            ));
        }
    }
    if drawn.len() > 6 {
        notes.push(format!(
            "It has {} shapes. Most icons here have 2 to 5.",
            drawn.len()
        ));
    }
    if !options.listed.is_empty() {
        if let Some(twin) = lookalike(&drawn, options.listed.iter(), None) {
            notes.push(format!(
                "It looks a lot like the icon of {}. Add the one detail that tells them apart.",
                twin.name
            ));
        }
    }

    let icon = Icon {
        color: held_color,
        accents: held,
        marks: drawn
            .iter()
            .zip(&wire)
            .map(|(m, d)| Mark {
                d: d.clone(),
                stroke: m.stroke,
                fill: m.fill,
            })
            .collect(),
    };
    let paint_name = |index: u8| {
        if index == 0 {
            "currentColor".to_string()
        } else {
            accents[index as usize - 1].clone()
        }
    };
    let mut clean = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" color=\"{color}\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n"
    );
    for m in &icon.marks {
        clean.push_str(&format!("  <path d=\"{}\"", m.d));
        if let Some(fill) = m.fill {
            clean.push_str(&format!(" fill=\"{}\"", paint_name(fill)));
        }
        if m.stroke.is_none() {
            clean.push_str(" stroke=\"none\"");
        }
        clean.push_str("/>\n");
    }
    clean.push_str("</svg>\n");
    let measured = Measured {
        closed: weight.closed,
        black: weight.black,
        solid: weight.solid,
        share,
        span,
        shapes: icon.marks.len(),
        points: count,
        contrast: Contrast {
            line: line_contrast,
            accents: accent_contrast,
        },
        bounds,
    };
    Ok(Read {
        icon,
        notes,
        clean,
        measured,
    })
}

/// `^[ \t\r\n]*0[ \t\r\n,]+0[ \t\r\n,]+16[ \t\r\n,]+16[ \t\r\n]*$`
fn view_box_is_the_grid(value: &str) -> bool {
    let s = value.as_bytes();
    let mut i = 0;
    let ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let sep = |b: u8| ws(b) || b == b',';
    while s.get(i).copied().is_some_and(ws) {
        i += 1;
    }
    for (k, word) in [&b"0"[..], b"0", b"16", b"16"].iter().enumerate() {
        if k > 0 {
            let start = i;
            while s.get(i).copied().is_some_and(sep) {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
        if !s.get(i..).is_some_and(|rest| rest.starts_with(word)) {
            return false;
        }
        i += word.len();
    }
    while s.get(i).copied().is_some_and(ws) {
        i += 1;
    }
    i == s.len()
}

/// An icon as the page receives it (the route, `icons.json`, a cache on disk), checked as if it were
/// a file. Anything not exactly the reader's own output is refused, so a swapped map shows only what
/// a file could. On success the icon is the value as given.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub fn read_wire_icon(
    value: &serde_json::Value,
    options: &ReadOptions<'_>,
) -> Result<Read, Refused> {
    use serde_json::Value;
    let no = |why: &str| Refused {
        problems: vec![why.to_string()],
        notes: Vec::new(),
    };
    let Some(object) = value.as_object() else {
        return Err(no("An icon is an object."));
    };
    if object
        .keys()
        .any(|k| !matches!(k.as_str(), "color" | "accents" | "marks"))
    {
        return Err(no("An icon holds color, accents and marks only."));
    }
    let color = match object.get("color") {
        Some(Value::String(c)) if is_wire_color(c) => c.clone(),
        _ => return Err(no("An icon color is a lower case hex color.")),
    };
    let accents: Vec<String> = match object.get("accents") {
        None => Vec::new(),
        Some(Value::Array(list))
            if list.len() <= limits::ACCENTS
                && list.iter().all(|a| a.as_str().is_some_and(is_wire_color)) =>
        {
            list.iter()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect()
        }
        _ => return Err(no("Accents are up to two lower case hex colors.")),
    };
    let marks = match object.get("marks") {
        Some(Value::Array(list)) if !list.is_empty() && list.len() <= limits::SHAPES => list,
        _ => return Err(no("An icon has 1 to 10 marks.")),
    };
    let mut shapes = String::new();
    let mut given: Vec<Mark> = Vec::new();
    for m in marks {
        // An array is an object in JavaScript: an empty one has no `d`, a full one has other keys.
        let fields = match m {
            Value::Object(fields) => fields,
            Value::Array(items) if items.is_empty() => {
                return Err(no("A mark is a plain absolute path."))
            }
            _ => return Err(no("A mark holds d, stroke and fill only.")),
        };
        if fields
            .keys()
            .any(|k| !matches!(k.as_str(), "d" | "stroke" | "fill"))
        {
            return Err(no("A mark holds d, stroke and fill only."));
        }
        let d = match fields.get("d") {
            Some(Value::String(d)) if is_wire_path(d) => d.clone(),
            _ => return Err(no("A mark is a plain absolute path.")),
        };
        let stroke = match fields.get("stroke") {
            None => None,
            Some(v) if v.as_f64() == Some(0.0) => Some(0u8),
            Some(_) => return Err(no("A mark is stroked in the line color or not at all.")),
        };
        let fill = match fields.get("fill") {
            None => None,
            Some(v) => match v.as_f64() {
                Some(0.0) => Some(0u8),
                Some(f) if f.fract() == 0.0 && f >= 1.0 && f <= accents.len() as f64 => {
                    Some(f as u8)
                }
                _ => return Err(no("A mark is filled with the line color or an accent.")),
            },
        };
        if stroke.is_none() && fill.is_none() {
            return Err(no("A mark has a stroke or a fill."));
        }
        shapes.push_str(&format!("<path d=\"{d}\""));
        if let Some(f) = fill {
            let name = if f == 0 {
                "currentColor"
            } else {
                accents[f as usize - 1].as_str()
            };
            shapes.push_str(&format!(" fill=\"{name}\""));
        }
        if stroke.is_none() {
            shapes.push_str(" stroke=\"none\"");
        }
        shapes.push_str("/>");
        given.push(Mark { d, stroke, fill });
    }
    let text = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\" color=\"{color}\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{shapes}</svg>"
    );
    let mut result = read_icon(text.as_bytes(), options)?;
    // Colors already held may move by one step of 8 bits when held again; anything more is not the
    // reader's output.
    let step = |a: &str, b: &str| {
        let (p, q) = (colour::rgb(a), colour::rgb(b));
        (0..3).all(|i| (p[i] - q[i]).abs() <= 1.5 / 255.0)
    };
    let same = step(&result.icon.color, &color)
        && result.icon.accents.len() == accents.len()
        && result
            .icon
            .accents
            .iter()
            .zip(&accents)
            .all(|(a, b)| step(a, b))
        && result
            .icon
            .marks
            .iter()
            .zip(&given)
            .all(|(a, b)| a.d == b.d);
    if !same {
        return Err(no("The icon is not in the form Biorouter writes."));
    }
    result.icon = Icon {
        color,
        accents,
        marks: given,
    };
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// 8. Finding the icons: a file, a folder, a .zip or .brxt, a workflow. Never more than 4,097
//    bytes of an icon are read, never through a link, never from anything but a plain file.
// ---------------------------------------------------------------------------------------------

/// A name that a person meant as `icon.svg` but is not exactly it: `ICON.svg`, `icon.svg ` with a
/// space, `icon.svg::$DATA`, a look-alike letter.
pub fn almost_icon_name(name: &str) -> bool {
    if name == ICON_FILE {
        return false;
    }
    let folded: String = name.nfkc().collect::<String>().to_lowercase();
    let trimmed = folded.trim_end_matches(|c: char| is_js_space(c) || matches!(c, '.' | ':' | '$'));
    let trimmed = match trimmed
        .len()
        .checked_sub(7)
        .and_then(|at| trimmed.get(at..).map(|tail| (at, tail)))
    {
        Some((at, tail)) if tail.eq_ignore_ascii_case("::$data") => {
            trimmed.get(..at).unwrap_or(trimmed)
        }
        _ => trimmed,
    };
    trimmed.replace('\u{131}', "i") == ICON_FILE
}

/// The bytes of a plain file, and what identifies this version of it.
#[derive(Debug, Clone)]
pub struct Plain {
    pub bytes: Vec<u8>,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// At most `limit` bytes of a plain file, or the end of the sentence saying why it cannot be read
/// ("is a link. ..."). Links are never followed, and a FIFO, a device, a folder or a file linked from
/// elsewhere is never read.
pub fn read_plain(path: &Path, limit: usize) -> Result<Plain, &'static str> {
    const LINK: &str = "is a link. Put the icon itself there, not a link to it.";
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error)
                if matches!(error.raw_os_error(), Some(libc::ELOOP) | Some(libc::EMLINK)) =>
            {
                return Err(LINK)
            }
            Err(_) => return Err("cannot be opened."),
        }
    };
    #[cfg(not(unix))]
    let file = {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(LINK),
            Ok(_) => {}
            Err(_) => return Err("cannot be opened."),
        }
        match std::fs::File::open(path) {
            Ok(file) => file,
            Err(_) => return Err("cannot be opened."),
        }
    };
    let meta = file.metadata().map_err(|_| "cannot be opened.")?;
    if !meta.is_file() {
        return Err("is not a plain file.");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err("is linked from somewhere else. Put a copy of its own there.");
        }
    }
    let mut bytes = Vec::with_capacity(limit.min(1 << 20));
    file.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot be opened.")?;
    Ok(Plain {
        bytes,
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// One icon found in a path, with the label a person reads, and its bytes or why it was not read.
#[derive(Debug, Clone)]
pub struct FoundIcon {
    pub label: String,
    pub source: Result<Vec<u8>, String>,
}

/// Every icon a path holds, and the notes about icons it should hold.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub found: Vec<FoundIcon>,
    pub notes: Vec<String>,
}

struct ZipEntry {
    name: String,
    ascii: bool,
    link: bool,
    folder: bool,
    method: u16,
    size: u32,
    local: u32,
}

fn u16_at(z: &[u8], at: usize) -> Option<u16> {
    z.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(z: &[u8], at: usize) -> Option<u32> {
    z.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The entries of a `.zip` or `.brxt` from its central directory.
fn zip_entries(z: &[u8]) -> Result<Vec<ZipEntry>, &'static str> {
    let mut end = None;
    if z.len() >= 22 {
        let lowest = z.len().saturating_sub(22 + 65535);
        for i in (lowest..=z.len() - 22).rev() {
            if u32_at(z, i) == Some(0x0605_4b50) {
                end = Some(i);
                break;
            }
        }
    }
    let Some(end) = end else {
        return Err("is not a zip archive.");
    };
    let total = u16_at(z, end + 10).unwrap_or(0);
    let mut at = u32_at(z, end + 16).unwrap_or(0) as usize;
    let mut entries = Vec::new();
    for _ in 0..total {
        if at + 46 > z.len() || u32_at(z, at) != Some(0x0201_4b50) {
            return Err("is not a readable zip archive.");
        }
        let field = |offset: usize| u16_at(z, at + offset).unwrap_or(0);
        let (method, name_length, extra, comment) = (
            field(10),
            field(28) as usize,
            field(30) as usize,
            field(32) as usize,
        );
        let size = u32_at(z, at + 20).unwrap_or(0);
        let external = u32_at(z, at + 38).unwrap_or(0);
        let local = u32_at(z, at + 42).unwrap_or(0);
        let raw = &z[(at + 46).min(z.len())..(at + 46 + name_length).min(z.len())];
        let name = String::from_utf8_lossy(raw).into_owned();
        let kind = (external >> 16) & 0o170000;
        entries.push(ZipEntry {
            folder: name.ends_with('/') || kind == 0o040000,
            ascii: raw.iter().all(|&b| (32..127).contains(&b)),
            link: kind == 0o120000,
            name,
            method,
            size,
            local,
        });
        at += 46 + name_length + extra + comment;
    }
    Ok(entries)
}

/// At most `limit` bytes of an entry, or nothing when it cannot be read. An entry that inflates past
/// `limit` reads as `limit` zero bytes, as the reference's does, so the size refusal names it;
/// inflation stops there whatever the header claims.
fn zip_read(z: &[u8], e: &ZipEntry, limit: usize) -> Option<Vec<u8>> {
    let local = e.local as usize;
    if local + 30 > z.len() || u32_at(z, local) != Some(0x0403_4b50) {
        return None;
    }
    let start = local + 30 + u16_at(z, local + 26)? as usize + u16_at(z, local + 28)? as usize;
    let data = &z[start.min(z.len())..(start + e.size as usize).min(z.len())];
    match e.method {
        0 => Some(data[..data.len().min(limit)].to_vec()),
        8 => {
            let mut inflate = flate2::Decompress::new(false);
            let mut out: Vec<u8> = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let (seen, made) = (inflate.total_in() as usize, inflate.total_out());
                let status = inflate
                    .decompress(
                        &data[seen.min(data.len())..],
                        &mut buf,
                        flate2::FlushDecompress::None,
                    )
                    .ok()?;
                let new = (inflate.total_out() - made) as usize;
                out.extend_from_slice(&buf[..new]);
                if out.len() > limit {
                    return Some(vec![0; limit]);
                }
                if status == flate2::Status::StreamEnd {
                    return Some(out);
                }
                if new == 0 && inflate.total_in() as usize == seen {
                    // The stream stops before its end: the archive is cut short.
                    return None;
                }
            }
        }
        _ => None,
    }
}

/// The icon text of a workflow: the block under `icon: |`.
fn workflow_icon(text: &str) -> Option<Result<String, &'static str>> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let start = lines.iter().position(|l| l.starts_with("icon:"))?;
    let head = lines[start]
        .get("icon:".len()..)
        .unwrap_or("")
        .trim_matches(|c| c == ' ' || c == '\t');
    let block = head == "|" || head == "|-" || head == "|+";
    if !block {
        return Some(Err(
            "Write the icon as a block: icon: | with the SVG lines indented below it.",
        ));
    }
    let mut body: Vec<&str> = Vec::new();
    let mut indent: Option<usize> = None;
    for line in &lines[start + 1..] {
        if js_trim(line).is_empty() {
            body.push("");
            continue;
        }
        let own = line.bytes().take_while(|&b| b == b' ').count();
        let indent = *indent.get_or_insert(own);
        if own < indent || own == 0 {
            break;
        }
        body.push(line.get(indent..).unwrap_or(""));
    }
    Some(Ok(format!("{}\n", js_trim(&body.join("\n")))))
}

/// A label inside a folder, written with this computer's separator (`demo\Icon.svg` on Windows,
/// `demo/Icon.svg` elsewhere), as the website's copy writes it with `path.join`. A person can find
/// the file by it. An entry in an archive keeps the archive's own `/`.
fn label_join(label: &str, name: &str) -> String {
    Path::new(label).join(name).to_string_lossy().into_owned()
}

/// Every icon a path holds, with a label, and the notes about icons it should hold. The path is an
/// `icon.svg`, a skill or bundle folder (to three levels down), a `.zip` or `.brxt`, or a workflow
/// YAML.
#[allow(clippy::too_many_lines)] // a port kept in the shape of `check.mjs`, to read beside it
pub fn find_icons(path: &Path) -> Found {
    let mut out = Found::default();
    let shown = path.to_string_lossy().into_owned();
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| shown.clone());
    let Ok(stat) = std::fs::symlink_metadata(path) else {
        out.notes.push(format!("{shown}: not found."));
        return out;
    };
    let lower = shown.to_ascii_lowercase();
    if stat.is_dir() {
        walk(path, &base, 0, &mut out);
    } else if lower.ends_with(".zip") || lower.ends_with(".brxt") {
        let whole = match read_plain(path, 64 * 1024 * 1024) {
            Ok(plain) => plain.bytes,
            Err(why) => {
                out.notes.push(format!("{shown} {why}"));
                return out;
            }
        };
        let entries = match zip_entries(&whole) {
            Ok(entries) => entries,
            Err(why) => {
                out.notes.push(format!("{shown} {why}"));
                return out;
            }
        };
        let key = |e: &ZipEntry| e.name.strip_suffix('/').unwrap_or(&e.name).to_lowercase();
        let mut names: HashMap<String, String> = HashMap::new();
        let mut collide: Vec<String> = Vec::new();
        for e in &entries {
            let k = key(e);
            if names.get(&k).is_some_and(|n| *n != e.name) && !collide.contains(&k) {
                collide.push(k.clone());
            }
            names.insert(k, e.name.clone());
        }
        if !collide.is_empty() {
            out.notes.push(format!(
                "{base}: two entries differ only in capital letters, so which one is installed depends on the computer. Keep one."
            ));
        }
        for e in &entries {
            let name = e.name.strip_suffix('/').unwrap_or(&e.name);
            let leaf = name.rsplit('/').next().unwrap_or(name);
            if !e.ascii || leaf != ICON_FILE {
                if almost_icon_name(leaf) || (!e.ascii && leaf.to_lowercase().contains("icon")) {
                    out.notes.push(format!(
                        "{base}: an entry is named almost but not exactly icon.svg. Rename it icon.svg."
                    ));
                }
                continue;
            }
            if e.name.split('/').any(|s| s == ".." || s == ".") {
                out.notes.push(format!(
                    "{base}: an icon.svg sits outside the package. Put it in the package's own folder."
                ));
                continue;
            }
            let label = e.name.clone();
            let source = if collide.contains(&key(e)) {
                Err(format!(
                    "{label} has a twin that differs only in capital letters. Keep one."
                ))
            } else if e.link {
                Err(format!("{label} is a link. Put the icon itself there."))
            } else if e.folder {
                Err(format!("{label} is a folder. icon.svg must be a file."))
            } else {
                zip_read(&whole, e, limits::BYTES + 1)
                    .ok_or_else(|| format!("{label} cannot be read from the archive."))
            };
            out.found.push(FoundIcon { label, source });
        }
    } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        let text = match read_plain(path, 1024 * 1024) {
            Ok(plain) => String::from_utf8_lossy(&plain.bytes).into_owned(),
            Err(why) => {
                out.notes.push(format!("{shown} {why}"));
                return out;
            }
        };
        match workflow_icon(&text) {
            None => out
                .notes
                .push(format!("{base}: has no icon yet, so it shows a plain one.")),
            Some(Err(why)) => out.found.push(FoundIcon {
                label: base.clone(),
                source: Err(format!("{base}: {why}")),
            }),
            Some(Ok(text)) => out.found.push(FoundIcon {
                label: base.clone(),
                source: Ok(text.into_bytes()),
            }),
        }
    } else {
        let source = read_plain(path, limits::BYTES + 1)
            .map(|plain| plain.bytes)
            .map_err(|why| format!("{shown} {why}"));
        out.found.push(FoundIcon {
            label: shown,
            source,
        });
    }
    if out.found.is_empty() && out.notes.is_empty() {
        out.notes.push(format!("{base}: no icon.svg found."));
    }
    let mut seen: Vec<String> = Vec::new();
    out.notes.retain(|n| {
        if seen.contains(n) {
            false
        } else {
            seen.push(n.clone());
            true
        }
    });
    out
}

fn sorted_names(folder: &Path) -> Option<Vec<(std::ffi::OsString, String)>> {
    let mut names: Vec<(std::ffi::OsString, String)> = std::fs::read_dir(folder)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| {
            let name = e.file_name();
            let shown = name.to_string_lossy().into_owned();
            (name, shown)
        })
        .collect();
    names.sort_by(|a, b| a.1.cmp(&b.1));
    Some(names)
}

fn walk(folder: &Path, label: &str, depth: usize, out: &mut Found) {
    let Some(names) = sorted_names(folder) else {
        return;
    };
    let here = names
        .iter()
        .any(|(raw, _)| raw.as_encoded_bytes() == ICON_FILE.as_bytes());
    for (_, name) in &names {
        if almost_icon_name(name) {
            out.notes.push(format!(
                "{}: rename it icon.svg, exactly.",
                label_join(label, name)
            ));
        }
    }
    if here {
        let shown = label_join(label, ICON_FILE);
        let source = read_plain(&folder.join(ICON_FILE), limits::BYTES + 1)
            .map(|plain| plain.bytes)
            .map_err(|why| format!("{shown} {why}"));
        out.found.push(FoundIcon {
            label: shown,
            source,
        });
    } else if depth == 0 && names.iter().any(|(_, n)| n == "SKILL.md") {
        out.notes.push(format!(
            "{label}: has no icon.svg yet, so it shows a plain one."
        ));
    }
    if depth < 3 {
        for (raw, name) in &names {
            if name.starts_with('.') {
                continue;
            }
            let child = folder.join(raw);
            if std::fs::symlink_metadata(&child).is_ok_and(|m| m.is_dir()) {
                walk(&child, &label_join(label, name), depth + 1, out);
            }
        }
    }
}

/// What a folder's `icon.svg` gave.
#[derive(Debug, Clone)]
pub enum FolderIcon {
    /// No entry named `icon.svg`, or no folder.
    Missing,
    /// An entry named almost but not exactly `icon.svg` ("rename it icon.svg"). It is never read.
    NearName,
    /// `icon.svg` is a link, a FIFO, a device, a folder or linked from elsewhere: one sentence. It is
    /// never read.
    NotPlain(String),
    /// Read: accepted or refused.
    Read(Arc<Result<Read, Refused>>),
}

impl FolderIcon {
    /// The icon, when the folder's file was accepted.
    pub fn icon(&self) -> Option<&Icon> {
        match self {
            FolderIcon::Read(result) => result.as_ref().as_ref().ok().map(|r| &r.icon),
            _ => None,
        }
    }
}

/// The entry named byte for byte `icon.svg` in a folder, opened without following links.
fn folder_file(folder: &Path) -> Result<Option<Plain>, FolderIcon> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Err(FolderIcon::Missing);
    };
    let mut near = false;
    let mut exact = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.as_encoded_bytes() == ICON_FILE.as_bytes() {
            exact = true;
        } else if almost_icon_name(&name.to_string_lossy()) {
            near = true;
        }
    }
    if !exact {
        return Err(if near {
            FolderIcon::NearName
        } else {
            FolderIcon::Missing
        });
    }
    match read_plain(&folder.join(ICON_FILE), limits::BYTES + 1) {
        Ok(plain) => Ok(Some(plain)),
        Err(why) => Err(FolderIcon::NotPlain(format!("{ICON_FILE} {why}"))),
    }
}

/// Reads a folder's `icon.svg`, with no cache.
pub fn icon_in_folder(folder: &Path, options: &ReadOptions<'_>) -> FolderIcon {
    match folder_file(folder) {
        Ok(Some(plain)) => FolderIcon::Read(Arc::new(read_icon(&plain.bytes, options))),
        Ok(None) => FolderIcon::Missing,
        Err(other) => other,
    }
}

/// A cached answer, shared between readers.
pub type CachedIcon = FolderIcon;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    digest: [u8; 32],
    self_id: Option<String>,
}

/// Folder icons read with Biorouter's own icons as references, kept by path, size, modification time
/// and content hash for the life of the process. No file watcher: a changed file has a new key.
pub struct IconCache {
    entries: Mutex<HashMap<CacheKey, Arc<Result<Read, Refused>>>>,
}

impl Default for IconCache {
    fn default() -> Self {
        IconCache {
            entries: Mutex::new(HashMap::new()),
        }
    }
}

/// Entries kept before the cache starts again; a few hundred items is the expected size.
const CACHE_ENTRIES: usize = 4096;

impl IconCache {
    /// The process's own cache.
    pub fn global() -> &'static IconCache {
        static CACHE: once_cell::sync::Lazy<IconCache> =
            once_cell::sync::Lazy::new(IconCache::default);
        &CACHE
    }

    /// A folder's `icon.svg`, read once per version of the file. `self_id` names the item
    /// (`skill:<id>`, `extension:<id>`) when it may be one of Biorouter's own.
    pub fn icon_in_folder(&self, folder: &Path, self_id: Option<&str>) -> FolderIcon {
        let plain = match folder_file(folder) {
            Ok(Some(plain)) => plain,
            Ok(None) => return FolderIcon::Missing,
            Err(other) => return other,
        };
        let key = CacheKey {
            path: folder.join(ICON_FILE),
            len: plain.len,
            modified: plain.modified,
            digest: Sha256::digest(&plain.bytes).into(),
            self_id: self_id.map(str::to_string),
        };
        if let Some(hit) = self.entries.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return FolderIcon::Read(hit);
        }
        let mut options = super::ReadOptions::with_own_icons();
        options.self_id = self_id;
        let result = Arc::new(read_icon(&plain.bytes, &options));
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= CACHE_ENTRIES {
                entries.clear();
            }
            entries.insert(key, result.clone());
        }
        FolderIcon::Read(result)
    }

    /// How many versions of files the cache holds.
    pub fn len(&self) -> usize {
        self.entries.lock().map(|m| m.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
