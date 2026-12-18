// The `custom` kind: the model's own HTML, CSS and script, drawn in the page
// every other figure uses.
//
// This file is `include!`d into mod.rs and shares its imports. A custom view has
// the trust of any other figure: an opaque origin with no network, no app
// access and no nested page. The checks below are not that boundary. They turn
// a view that could only come out blank into a message the model can act on.

const MAX_CUSTOM_HTML: usize = 64 * 1024;
const MAX_CUSTOM_CSS: usize = 32 * 1024;
const MAX_CUSTOM_SCRIPT: usize = 256 * 1024;
/// As much as another figure keeps of its own data (`MAX_FIGURE_SOURCE`).
const MAX_CUSTOM_INPUT: usize = 512 * 1024;
const MAX_CUSTOM_TITLE: usize = 160;
const MAX_CUSTOM_CAPTION: usize = 600;

const CUSTOM_IS_OFFLINE: &str =
    "Custom views run offline. Put the data in `script` and name libraries in `libraries`.";

/// The page's frame, which `custom_template.html` puts after every style of the view's own: no ground, card, edge,
/// shadow or filter on the page, the figure (`#figure`) or the one element that wraps the whole view (marked
/// `data-fig-frame` by the page), and the figure's font on the page and its own title and caption. Nothing inside the
/// wrapper is touched, so a diagram's boxes keep their edges and a sequence keeps its font. `custom_findings` names
/// what it replaces. A drawing's own line under its own title, once that title is hidden, is printed under the page's
/// (`p.fig-sub`), so the band the two take is the frame's and nothing of the view is drawn over them.
const CUSTOM_FRAME: &str = "html { background: var(--fig-ground) !important }
html:is(.fig-hosted, .fig-panel), body, main.fig, #figure, #figure > [data-fig-frame] { background: transparent !important; border: 0 !important; border-radius: 0 !important; box-shadow: none !important; filter: none !important }
html, body, main.fig, #figure, #figure > [data-fig-frame]:not(:focus-visible) { outline: 0 !important }
html, body, main.fig, main.fig > :is(h1, p), #figure { font-family: var(--fig-font) !important }
main.fig > h1 { color: var(--fig-ink) }
main.fig > p.fig-sub { margin: -4px 0 12px }";

/// The frame a figure draws in, in pixels: about this wide on a phone, and at most this wide in the chat and the panel.
const CUSTOM_FRAME_PHONE: f64 = 340.0;
const CUSTOM_FRAME_WIDEST: f64 = 740.0;

/// Words a heading may add to or drop from the title and still say it; the page's own list is the same.
const TITLE_FILLER: &str = "a an and at by for from in of on or the to versus vs with";

/// The most the findings add to "Custom view created.", in characters.
const MAX_CUSTOM_FINDINGS: usize = 400;

/// CSS's named colors, which a view writes where the figure's own belong.
const NAMED_COLORS: &[&str] = &[
    "aliceblue", "antiquewhite", "aqua", "aquamarine", "azure", "beige", "bisque", "black", "blanchedalmond",
    "blue", "blueviolet", "brown", "burlywood", "cadetblue", "chartreuse", "chocolate", "coral",
    "cornflowerblue", "cornsilk", "crimson", "cyan", "darkblue", "darkcyan", "darkgoldenrod", "darkgray",
    "darkgreen", "darkgrey", "darkkhaki", "darkmagenta", "darkolivegreen", "darkorange", "darkorchid",
    "darkred", "darksalmon", "darkseagreen", "darkslateblue", "darkslategray", "darkslategrey",
    "darkturquoise", "darkviolet", "deeppink", "deepskyblue", "dimgray", "dimgrey", "dodgerblue",
    "firebrick", "floralwhite", "forestgreen", "fuchsia", "gainsboro", "ghostwhite", "gold", "goldenrod",
    "gray", "green", "greenyellow", "grey", "honeydew", "hotpink", "indianred", "indigo", "ivory", "khaki",
    "lavender", "lavenderblush", "lawngreen", "lemonchiffon", "lightblue", "lightcoral", "lightcyan",
    "lightgoldenrodyellow", "lightgray", "lightgreen", "lightgrey", "lightpink", "lightsalmon",
    "lightseagreen", "lightskyblue", "lightslategray", "lightslategrey", "lightsteelblue", "lightyellow",
    "lime", "limegreen", "linen", "magenta", "maroon", "mediumaquamarine", "mediumblue", "mediumorchid",
    "mediumpurple", "mediumseagreen", "mediumslateblue", "mediumspringgreen", "mediumturquoise",
    "mediumvioletred", "midnightblue", "mintcream", "mistyrose", "moccasin", "navajowhite", "navy",
    "oldlace", "olive", "olivedrab", "orange", "orangered", "orchid", "palegoldenrod", "palegreen",
    "paleturquoise", "palevioletred", "papayawhip", "peachpuff", "peru", "pink", "plum", "powderblue",
    "purple", "rebeccapurple", "red", "rosybrown", "royalblue", "saddlebrown", "salmon", "sandybrown",
    "seagreen", "seashell", "sienna", "silver", "skyblue", "slateblue", "slategray", "slategrey", "snow",
    "springgreen", "steelblue", "tan", "teal", "thistle", "tomato", "turquoise", "violet", "wheat", "white",
    "whitesmoke", "yellow", "yellowgreen",
];

/// A view's parts, read apart: its styles, its markup with no style or script in it, and its scripts.
struct CustomParts {
    styles: Vec<String>,
    markup: String,
    scripts: Vec<String>,
}

impl CustomParts {
    fn of(data: &CustomData) -> Self {
        use regex::Regex;
        use std::sync::LazyLock;
        static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").unwrap());
        static STYLE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?is)<style\b[^>]*>(.*?)</style\s*>").unwrap());
        static SCRIPT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?is)<script\b[^>]*>(.*?)</script\s*>").unwrap());
        let html = COMMENT.replace_all(&data.html, "");
        let mut styles: Vec<String> = data.css.iter().cloned().collect();
        styles.extend(STYLE.captures_iter(&html).map(|found| found[1].to_owned()));
        let mut scripts: Vec<String> = SCRIPT.captures_iter(&html).map(|found| found[1].to_owned()).collect();
        scripts.extend(data.script.iter().cloned());
        let markup = SCRIPT.replace_all(&STYLE.replace_all(&html, ""), "").into_owned();
        Self { styles, markup, scripts }
    }
}

/// The element that wraps the whole view, as the page marks it: the one element at the top of the markup, when it is
/// a `div` or a `section`. Its tag, id and classes, and where its opening tag starts.
struct CustomWrapper {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    at: usize,
}

fn custom_wrapper(markup: &str) -> Option<CustomWrapper> {
    use regex::Regex;
    use std::sync::LazyLock;
    // Tags a document carries that the page drops before the view is drawn.
    static SHELL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<!doctype[^>]*>|</?(?:html|head|body|meta|link|base)\b[^>]*>|<title\b.*?</title\s*>")
            .unwrap()
    });
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<(/?)([a-z][\w-]*)\b([^>]*)>").unwrap());
    let shell: Vec<(usize, usize)> = SHELL.find_iter(markup).map(|m| (m.start(), m.end())).collect();
    let tags: Vec<_> = TAG
        .captures_iter(markup)
        .filter(|tag| {
            let at = tag.get(0).unwrap().start();
            !shell.iter().any(|(start, end)| (*start..*end).contains(&at))
        })
        .collect();
    let first = tags.first()?;
    let tag = first[2].to_lowercase();
    if !first[1].is_empty() || !["div", "section"].contains(&tag.as_str()) {
        return None;
    }
    // Its own closing tag, counting the same tags inside it; after that, no other element.
    let mut depth = 0;
    let mut closed = None;
    for (i, other) in tags.iter().enumerate() {
        if other[2].eq_ignore_ascii_case(&tag) && !other[3].trim_end().ends_with('/') {
            depth += if other[1].is_empty() { 1 } else { -1 };
            if depth == 0 {
                closed = Some(i);
                break;
            }
        }
    }
    if tags.iter().skip(closed? + 1).any(|other| other[1].is_empty()) {
        return None;
    }
    let attribute = |name: &str| custom_attributes(&first[3]).into_iter().find(|(key, _)| key == name).map(|(_, v)| v);
    Some(CustomWrapper {
        tag,
        id: attribute("id").map(|id| id.trim().to_owned()),
        classes: attribute("class").map_or_else(Vec::new, |c| c.split_whitespace().map(str::to_owned).collect()),
        at: first.get(0).unwrap().start(),
    })
}

/// An opening tag's attributes, names in lower case.
fn custom_attributes(text: &str) -> Vec<(String, String)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)([A-Za-z_:][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).unwrap()
    });
    ATTRIBUTE
        .captures_iter(text)
        .map(|found| {
            let value = found.iter().skip(2).flatten().next().map_or("", |m| m.as_str());
            (found[1].to_lowercase(), value.to_owned())
        })
        .collect()
}

/// A style's rules: each selector of a list, and the declarations it carries, names in lower case.
fn custom_rules(css: &str) -> Vec<(String, Vec<(String, String)>)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
    static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([^{}]*)\{([^{}]*)\}").unwrap());
    let css = COMMENT.replace_all(css, "");
    let mut rules = Vec::new();
    for rule in RULE.captures_iter(&css) {
        let declarations = custom_declarations(&rule[2]);
        for selector in rule[1].split(',').map(str::trim).filter(|s| !s.is_empty() && !s.starts_with('@')) {
            rules.push((selector.to_owned(), declarations.clone()));
        }
    }
    rules
}

fn custom_declarations(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(name, value)| {
            let value = value.trim();
            let value = value.strip_suffix("!important").unwrap_or(value).trim();
            (name.trim().to_lowercase(), value.to_owned())
        })
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect()
}

/// What a selector's last compound names of the frame: the page itself (whose font the page sets too), the one
/// wrapper, or neither.
#[derive(Clone, Copy, PartialEq)]
enum CustomFrame {
    Page,
    Wrapper,
}

fn custom_frame_of(selector: &str, wrapper: Option<&CustomWrapper>) -> Option<CustomFrame> {
    let last = selector.rsplit(|c: char| c.is_whitespace() || "> + ~".contains(c)).next()?.to_lowercase();
    if [":root", "html", "body", "main", "main.fig", ".fig", "#figure", "div#figure"].contains(&last.as_str()) {
        return Some(CustomFrame::Page);
    }
    let wrapper = wrapper?;
    if last.contains([':', '[', '*']) {
        return None;
    }
    // `div.a.b#c`: a tag, then ids and classes.
    let tag_end = last.find(['.', '#']).unwrap_or(last.len());
    let (tag, rest) = last.split_at(tag_end);
    if !tag.is_empty() && tag != wrapper.tag {
        return None;
    }
    // Each `#id` and `.class` the compound names must be the wrapper's own.
    let mut names = rest.match_indices(['.', '#']).peekable();
    let mut any = false;
    while let Some((at, mark)) = names.next() {
        let end = names.peek().map_or(rest.len(), |(next, _)| *next);
        let name = rest.get(at + 1..end).unwrap_or_default();
        let own = match mark {
            "#" => wrapper.id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(name)),
            _ => wrapper.classes.iter().any(|class| class.eq_ignore_ascii_case(name)),
        };
        if name.is_empty() || !own {
            return None;
        }
        any = true;
    }
    any.then_some(CustomFrame::Wrapper)
}

/// A title's words, as the page compares them: lower case, letters and digits only, no filler words.
fn custom_title_words(text: &str) -> String {
    let filler: Vec<&str> = TITLE_FILLER.split(' ').collect();
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && !filler.contains(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The words that carry a line's meaning, as the page reads them: two letters or more, and not a number.
fn custom_main_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in custom_title_words(text).split(' ') {
        if word.chars().count() > 1 && !word.chars().all(char::is_numeric) && !words.iter().any(|seen| seen == word) {
            words.push(word.to_owned());
        }
    }
    words
}

/// Whether a heading says the title again in other words, as the page decides it: two of the title's main words and
/// one more at most. "Clustered expression heatmap" restates "Clustered heatmap of 15 genes"; a second new word says
/// something new.
fn custom_restates(title: &[String], line: &str) -> bool {
    let own = custom_main_words(line);
    let shared = own.iter().filter(|word| title.contains(word)).count();
    shared >= 2 && own.len() - shared <= 1
}

/// What a view writes that the figure style does not, collected from all of its parts.
#[derive(Default)]
struct CustomSeen {
    /// Colors written as hex, `rgb()`, `hsl()` or a name: the first spelling of each, and how it compares.
    colors: Vec<(String, String)>,
    /// Font sizes in pixels, and whether each is SVG text.
    sizes: Vec<(f64, bool)>,
    /// The widest fixed `viewBox` the view gives an `svg`.
    view_width: f64,
    /// The widest width in pixels the view fixes on a part of itself, which the frame cuts rather than shrinks.
    fixed_width: f64,
    /// Font families other than the figure's, by their first name.
    fonts: Vec<String>,
    /// What the frame replaces, and where the view set it.
    replaced: Vec<&'static str>,
    replaced_on: Vec<String>,
    repeats_title: bool,
}

impl CustomSeen {
    fn color(&mut self, shown: &str) {
        let mut same = shown.to_lowercase().split_whitespace().collect::<String>();
        // `#fff` is `#ffffff`.
        if same.starts_with('#') && matches!(same.len(), 4 | 5) {
            same = same.chars().take(1).chain(same.chars().skip(1).flat_map(|c| [c, c])).collect();
        }
        if !self.colors.iter().any(|(_, seen)| *seen == same) {
            self.colors.push((shown.trim().to_owned(), same));
        }
    }

    /// Every color in a CSS value. Names count only where the property takes a color.
    fn colors_in_value(&mut self, property: &str, value: &str) {
        use regex::Regex;
        use std::sync::LazyLock;
        static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b[a-z]+\b").unwrap());
        if property.starts_with("font") || property.starts_with("--") || property == "content" {
            return;
        }
        let value = custom_without_references(value);
        self.colors_in_code(&value);
        let takes_color = ["color", "fill", "stroke", "background", "border", "outline", "shadow", "caret", "accent", "decoration", "rule"]
            .iter()
            .any(|word| property.contains(word));
        if takes_color {
            for name in NAME.find_iter(&value) {
                if NAMED_COLORS.contains(&name.as_str().to_lowercase().as_str()) {
                    self.color(name.as_str());
                }
            }
        }
    }

    /// Hex, `rgb()` and `hsl()` colors anywhere in a text.
    fn colors_in_code(&mut self, text: &str) {
        use regex::Regex;
        use std::sync::LazyLock;
        static HEX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|[^\w#&$])(#[0-9a-fA-F]{3,8})\b").unwrap());
        static FUNCTION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\b(?:rgba?|hsla?)\(\s*[\d.]+[^()]*\)").unwrap());
        // A selector a script looks up is not a color: `querySelector('#bad')`.
        static LOOKUP: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?:querySelector(?:All)?|select(?:All)?|closest|matches)\(\s*['"`]$"#).unwrap()
        });
        let mut found: Vec<(usize, String)> = Vec::new();
        for hex in HEX.captures_iter(text) {
            let hex = hex.get(1).unwrap();
            let before = text.get(..hex.start()).unwrap_or_default();
            if matches!(hex.len() - 1, 3 | 4 | 6 | 8) && !LOOKUP.is_match(before) {
                found.push((hex.start(), hex.as_str().to_owned()));
            }
        }
        found.extend(FUNCTION.find_iter(text).map(|m| (m.start(), m.as_str().to_owned())));
        found.sort();
        for (_, color) in found {
            self.color(&color);
        }
    }

    /// A font size as CSS writes it, in pixels: `px`, `pt`, or a bare number where SVG takes one.
    fn size(&mut self, value: &str, svg: bool, bare: bool) {
        use regex::Regex;
        use std::sync::LazyLock;
        static SIZE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)^\s*(\d+(?:\.\d+)?)\s*(px|pt)?\s*$").unwrap());
        let Some(found) = SIZE.captures(value) else { return };
        let Ok(number) = found[1].parse::<f64>() else { return };
        let px = match found.get(2).map(|unit| unit.as_str().to_lowercase()) {
            Some(unit) if unit == "pt" => number * 4.0 / 3.0,
            Some(_) => number,
            None if bare => number,
            None => return,
        };
        // A size of 0 hides words on purpose.
        if px >= 1.0 {
            self.sizes.push((px, svg));
        }
    }

    fn family(&mut self, value: &str) {
        if let Some(name) = custom_foreign_font(value) {
            if !self.fonts.contains(&name) {
                self.fonts.push(name);
            }
        }
    }

    fn view_box(&mut self, value: &str) {
        let numbers: Vec<f64> = value
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|n| n.parse().ok())
            .collect();
        if let [_, _, width, _] = numbers[..] {
            self.view_width = self.view_width.max(width);
        }
    }
}

/// A pixel length (`44px`), or nothing for any other unit.
fn custom_px(value: &str) -> Option<f64> {
    value.trim().strip_suffix("px")?.trim().parse().ok().filter(|px: &f64| px.is_finite())
}

/// The width one rule or one element's own style fixes, in pixels: a `width` no `max-width` in percent lets shrink, a
/// `min-width`, or the least a grid's columns and gaps take (`34px repeat(12, minmax(44px, 1fr))` with a 5px gap is
/// 622). Zero where it fixes none.
fn custom_fixed_width(declarations: &[(String, String)]) -> f64 {
    let value = |name: &str| declarations.iter().rev().find(|(property, _)| property == name).map(|(_, value)| value.as_str());
    let shrinks = value("max-width").is_some_and(|max| max.contains('%') || max.contains("vw"));
    let gap = value("column-gap")
        .or_else(|| value("gap").map(|gap| gap.split_whitespace().last().unwrap_or(gap)))
        .and_then(custom_px)
        .unwrap_or(0.0);
    let mut width = value("min-width").and_then(custom_px).unwrap_or(0.0);
    if !shrinks {
        width = width.max(value("width").and_then(custom_px).unwrap_or(0.0));
    }
    if let Some(columns) = value("grid-template-columns") {
        let (least, tracks) = custom_grid_least(columns);
        if tracks > 0 {
            width = width.max(least + gap * (tracks - 1) as f64);
        }
    }
    width
}

/// The least width a grid's track list takes and how many tracks it has: a track's own pixels, or a `minmax()`'s
/// least; `repeat(n, …)` counts n times. A track that grows from nothing (`1fr`, `auto`) takes none.
fn custom_grid_least(tracks: &str) -> (f64, usize) {
    // The tracks at the outer level, a function and its arguments as one.
    let mut items: Vec<String> = Vec::new();
    let (mut depth, mut item) = (0usize, String::new());
    for c in tracks.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c.is_whitespace() && depth == 0 {
            if !item.is_empty() {
                items.push(std::mem::take(&mut item));
            }
        } else {
            item.push(c);
        }
    }
    items.extend((!item.is_empty()).then_some(item));
    let (mut least, mut count) = (0.0, 0usize);
    for item in items {
        let lower = item.to_ascii_lowercase();
        let inner = |name: &str| lower.strip_prefix(name).and_then(|rest| rest.strip_suffix(')')).map(str::to_owned);
        if let Some(inner) = inner("repeat(") {
            let Some((times, track)) = inner.split_once(',') else { continue };
            // `auto-fill` and `auto-fit` make as many as fit, so at least one.
            let times = times.trim().parse::<usize>().unwrap_or(1).min(1000);
            let (one, tracks) = custom_grid_least(track);
            least += one * times as f64;
            count += tracks * times;
        } else if let Some(inner) = inner("minmax(") {
            least += inner.split(',').next().and_then(custom_px).unwrap_or(0.0);
            count += 1;
        } else if !lower.starts_with('[') {
            least += custom_px(&lower).unwrap_or(0.0);
            count += 1;
        }
    }
    (least, count)
}

/// `var(...)` and `url(...)` taken out of a value: a `var(--fig-ink, #333)` uses the figure's color, and
/// `url(#fade)` names a pattern.
fn custom_without_references(text: &str) -> String {
    use regex::Regex;
    use std::sync::LazyLock;
    static REFERENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:var|url)\((?:[^()]|\([^()]*\))*\)").unwrap());
    REFERENCE.replace_all(text, " ").into_owned()
}

/// The first name of a font family list that is not the figure's, or nothing: the figure's own font, a keyword, a
/// value worked out by a script, or a monospace family (a sequence keeps its letters lined up).
fn custom_foreign_font(value: &str) -> Option<String> {
    let value = value.trim().trim_matches(['\'', '"', '`']).trim();
    let lower = value.to_lowercase();
    if lower.is_empty()
        || lower.starts_with("var(")
        || lower.contains("${")
        || ["inherit", "initial", "unset", "revert"].contains(&lower.as_str())
        || ["mono", "courier", "consolas", "menlo"].iter().any(|word| lower.contains(word))
    {
        return None;
    }
    let first = value.split(',').next()?.trim().trim_matches(['\'', '"']).trim();
    (!first.is_empty()).then(|| first.to_owned())
}

/// What a frame declaration sets that the page replaces, by the word a person reads: the page's ground, edge, shadow
/// and filter on the page and the wrapper, and its font on the page.
fn custom_replaced(property: &str, value: &str, frame: CustomFrame) -> Option<&'static str> {
    let lower = value.to_lowercase();
    // `0`, `0px 0`: nothing drawn. `0 2px 8px #0003` is a shadow.
    let zero = lower.split_whitespace().all(|token| {
        token.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').parse::<f64>().is_ok_and(|n| n == 0.0)
    });
    let unset = zero || ["none", "transparent", "inherit", "initial", "unset"].contains(&lower.as_str());
    match property {
        _ if unset => None,
        "background" | "background-color" | "background-image" => Some("background"),
        "border-radius" => Some("rounded corners"),
        p if p.starts_with("border") && !p.contains("radius") => Some("border"),
        "box-shadow" => Some("shadow"),
        p if p.starts_with("outline") => Some("outline"),
        "filter" => Some("filter"),
        "font-family" if frame == CustomFrame::Page && custom_foreign_font(value).is_some() => Some("font"),
        "font" if frame == CustomFrame::Page
            && custom_shorthand(value).is_some_and(|(_, family)| custom_foreign_font(&family).is_some()) =>
        {
            Some("font")
        }
        _ => None,
    }
}

/// The size and the family a `font` shorthand gives: `600 12px/1.4 system-ui, sans-serif`.
fn custom_shorthand(value: &str) -> Option<(String, String)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static SHORTHAND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|\s)(\d+(?:\.\d+)?(?:px|pt))(?:\s*/\s*[\d.]+[a-z%]*)?\s+(.+)$").unwrap()
    });
    let found = SHORTHAND.captures(value)?;
    Some((found[1].to_owned(), found[2].to_owned()))
}

/// What a custom view does that the figure style does not, in sentences the model reads after "Custom view created.":
/// colors of its own, text too small to read, a font of its own, a frame the page replaces, a heading that repeats
/// the title. Never a refusal, at most `MAX_CUSTOM_FINDINGS` characters, and nothing for a view that keeps to the
/// style. It reads what the view writes, not how the page draws it, so it is a reminder and not the boundary.
#[allow(clippy::too_many_lines)]
fn custom_findings(data: &CustomData, libraries: &[CustomLibrary]) -> String {
    use regex::Regex;
    use std::sync::LazyLock;
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<([a-z][\w-]*)\b([^>]*)>").unwrap());
    static SVG_SELECTOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|[\s>+~(])(?:svg|text|tspan|textpath)\b").unwrap());
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<h[1-3]\b[^>]*>(.*?)</h[1-3]\s*>").unwrap());
    static SVG_TEXT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<text\b([^>]*)>(.*?)</text\s*>").unwrap());
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
    // In a script: the words it prints, and the sizes, families, view boxes and named colors it sets.
    static PRINTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:\.text\(|\.textContent\s*=|\.innerText\s*=)\s*(?:'([^'\n]*)'|"([^"\n]*)"|`([^`]*)`)"#)
            .unwrap()
    });
    static SCRIPT_SIZE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(font-size|fontsize)\\?['"]?\s*[:,=]\s*\\?['"]?\s*(\d+(?:\.\d+)?)\s*(px|pt)?\b"#).unwrap()
    });
    static SCRIPT_FAMILY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)font-?family\\?['"]?\s*[:,=]\s*\\?['"]([^'"\\]+)"#).unwrap());
    static SCRIPT_FONT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bfont\s*[:=]\s*['"]([^'"]*\d(?:px|pt)[^'"]*)['"]"#).unwrap());
    static SCRIPT_VIEW_BOX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)viewbox\\?['"]?\s*[:,=]\s*\\?['"]([-\d.,\s]+)['"\\]"#).unwrap());
    static SCRIPT_WIDTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:\.style\.(?:min)?width\s*=\s*|\.style\(\s*['"](?:min-)?width['"]\s*,\s*)['"`](\d+(?:\.\d+)?)px"#).unwrap()
    });
    static SCRIPT_NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)[\w-]*(?:fill|stroke|colou?r|background)[\w-]*\\?['"]?\s*[:,=]\s*\\?['"]([a-z]+)\\?['"]"#)
            .unwrap()
    });
    const SVG_TAGS: &[&str] = &["svg", "g", "text", "tspan", "textpath"];
    const COLOR_ATTRIBUTES: &[&str] =
        &["fill", "stroke", "color", "stop-color", "flood-color", "lighting-color", "bgcolor"];

    let parts = CustomParts::of(data);
    let wrapper = custom_wrapper(&parts.markup);
    let mut seen = CustomSeen::default();
    // One declaration: what the frame replaces is said once, as such; the rest is read for colors, sizes and fonts.
    let declaration = |seen: &mut CustomSeen, property: &str, value: &str, frame: Option<CustomFrame>, on: &dyn Fn() -> String, svg: bool| {
        if let Some(what) = frame.and_then(|frame| custom_replaced(property, value, frame)) {
            if !seen.replaced.contains(&what) {
                seen.replaced.push(what);
            }
            if !seen.replaced_on.contains(&on()) {
                seen.replaced_on.push(on());
            }
            // The page replaces a font's family, not its size.
            if let Some((size, _)) = (property == "font").then(|| custom_shorthand(value)).flatten() {
                seen.size(&size, svg, false);
            }
            return;
        }
        seen.colors_in_value(property, value);
        match property {
            "font-size" => seen.size(value, svg, false),
            "font-family" => seen.family(value),
            "font" => {
                if let Some((size, family)) = custom_shorthand(value) {
                    seen.size(&size, svg, false);
                    seen.family(&family);
                }
            }
            _ => {}
        }
    };

    // Styles: what each rule sets, and on what. A selector's fixed width is the least its rules give it: a rule for a
    // narrow window (`@media (max-width: 720px)`) is the one that holds on a phone.
    let mut fixed: Vec<(String, f64)> = Vec::new();
    for style in &parts.styles {
        for (selector, declarations) in custom_rules(style) {
            let frame = custom_frame_of(&selector, wrapper.as_ref());
            let svg = SVG_SELECTOR.is_match(&selector);
            for (property, value) in &declarations {
                declaration(&mut seen, property, value, frame, &|| selector.clone(), svg);
            }
            let width = custom_fixed_width(&declarations);
            match fixed.iter_mut().find(|(seen, _)| *seen == selector) {
                Some((_, least)) if width > 0.0 => *least = least.min(width),
                Some(_) => {}
                None if width > 0.0 => fixed.push((selector.clone(), width)),
                None => {}
            }
        }
    }
    seen.fixed_width = fixed.iter().map(|(_, width)| *width).fold(0.0, f64::max);

    // Markup: each element's own style and the attributes SVG draws with.
    for tag in TAG.captures_iter(&parts.markup) {
        let name = tag[1].to_lowercase();
        let svg = SVG_TAGS.contains(&name.as_str());
        let frame = wrapper
            .as_ref()
            .is_some_and(|w| w.at == tag.get(0).unwrap().start())
            .then_some(CustomFrame::Wrapper);
        for (attribute, value) in custom_attributes(&tag[2]) {
            match attribute.as_str() {
                "style" => {
                    let declarations = custom_declarations(&value);
                    seen.fixed_width = seen.fixed_width.max(custom_fixed_width(&declarations));
                    for (property, value) in declarations {
                        declaration(&mut seen, &property, &value, frame, &|| format!("the outer {name}"), svg);
                    }
                }
                // An `svg` of a width in pixels keeps it, whatever its viewBox.
                "width" if name == "svg" => {
                    let width = custom_px(&value).or_else(|| value.trim().parse().ok()).unwrap_or(0.0);
                    seen.fixed_width = seen.fixed_width.max(width);
                }
                "font-size" => seen.size(&value, true, true),
                "font-family" => seen.family(&value),
                "viewbox" => seen.view_box(&value),
                color if COLOR_ATTRIBUTES.contains(&color) => seen.colors_in_value("color", &value),
                _ => {}
            }
        }
    }

    // Scripts: the colors, sizes, families and view boxes they write.
    for script in &parts.scripts {
        let code = custom_without_references(script);
        seen.colors_in_code(&code);
        for named in SCRIPT_NAMED.captures_iter(&code) {
            if NAMED_COLORS.contains(&named[1].to_lowercase().as_str()) {
                seen.color(&named[1]);
            }
        }
        for size in SCRIPT_SIZE.captures_iter(script) {
            let unit = size.get(3).map_or("", |unit| unit.as_str());
            // `font-size` is an attribute's name, so SVG text; `fontSize` a style's.
            seen.size(&format!("{}{unit}", &size[2]), size[1].contains('-'), true);
        }
        for family in SCRIPT_FAMILY.captures_iter(script) {
            seen.family(&family[1]);
        }
        for font in SCRIPT_FONT.captures_iter(script) {
            if let Some((size, family)) = custom_shorthand(&font[1]) {
                seen.size(&size, false, false);
                seen.family(&family);
            }
        }
        for view_box in SCRIPT_VIEW_BOX.captures_iter(script) {
            seen.view_box(&view_box[1]);
        }
        for width in SCRIPT_WIDTH.captures_iter(script) {
            seen.fixed_width = seen.fixed_width.max(width[1].parse().unwrap_or(0.0));
        }
    }

    // A heading of the view's own that says the title again: an `h1` to `h3`, an element of class `title`, an SVG
    // text, or words a script prints. A heading, a `title` and the first bold or large SVG text may say it in other
    // words too (`headings`), as the page reads the first large or bold line above the drawing.
    let title = custom_title_words(&data.title);
    if !title.is_empty() {
        let mut printed: Vec<String> = Vec::new();
        let mut headings: Vec<String> = Vec::new();
        let opening = |attributes: &str| {
            custom_attributes(attributes).iter().any(|(name, value)| match name.as_str() {
                "font-size" => value.trim_end_matches("px").trim().parse::<f64>().is_ok_and(|px| px >= 16.0),
                "font-weight" => value == "bold" || value.parse::<f64>().is_ok_and(|weight| weight >= 600.0),
                "class" => value.split_whitespace().any(|class| class.contains("title") || class.contains("head")),
                "style" => custom_declarations(value).iter().any(|(property, value)| {
                    (property == "font-weight" && (value == "bold" || value.parse::<f64>().is_ok_and(|weight| weight >= 600.0)))
                        || (property == "font-size" && value.trim_end_matches("px").trim().parse::<f64>().is_ok_and(|px| px >= 16.0))
                }),
                _ => false,
            })
        };
        for text in std::iter::once(&parts.markup).chain(&parts.scripts) {
            let found: Vec<String> = HEADING.captures_iter(text).map(|found| found[1].to_owned()).collect();
            headings.extend(found.iter().cloned());
            printed.extend(found);
            let texts: Vec<_> = SVG_TEXT.captures_iter(text).collect();
            if let Some(first) = texts.iter().find(|found| opening(&found[1])) {
                headings.push(first[2].to_owned());
            }
            printed.extend(texts.iter().map(|found| found[2].to_owned()));
            for tag in TAG.captures_iter(text) {
                let class = custom_attributes(&tag[2]).into_iter().find(|(name, _)| name == "class");
                if class.is_some_and(|(_, class)| class.split_whitespace().any(|class| class == "title")) {
                    // ASCII case only, so a place in the folded text is the same place in the text.
                    let rest = text.get(tag.get(0).unwrap().end()..).unwrap_or_default();
                    let close = rest.to_ascii_lowercase().find(&format!("</{}", tag[1].to_ascii_lowercase()));
                    let words = rest.get(..close.unwrap_or(rest.len())).unwrap_or(rest).to_owned();
                    headings.push(words.clone());
                    printed.push(words);
                }
            }
        }
        for script in &parts.scripts {
            printed.extend(
                PRINTED.captures_iter(script).filter_map(|found| found.iter().skip(1).flatten().next().map(|m| m.as_str().to_owned())),
            );
        }
        let plain = |words: &str| MARKUP.replace_all(words, " ").replace("&amp;", "&").replace("&nbsp;", " ");
        let main = custom_main_words(&data.title);
        seen.repeats_title = printed.iter().any(|words| format!(" {} ", custom_title_words(&plain(words))).contains(&format!(" {title} ")))
            || headings.iter().any(|words| custom_restates(&main, &plain(words)));
    }

    custom_sentences(&seen, custom_failures(data, libraries))
}

/// A view's script as tree-sitter reads it: the names it declares at its top level, the bundled libraries it calls
/// without checking for them, and where it first stops parsing (line and column, from 1).
#[derive(Default)]
struct CustomScript {
    names: Vec<String>,
    calls: Vec<CustomLibrary>,
    broken: Option<(usize, usize)>,
}

/// Read one classic script. The page runs each in a function of its own and lends these names to the window, so a
/// name such as `top` or `status` never meets the window's own.
#[allow(clippy::too_many_lines)]
fn custom_script(code: &str) -> CustomScript {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_javascript::LANGUAGE.into())
        .expect("the compiled JavaScript grammar is valid");
    let mut read = CustomScript::default();
    let Some(tree) = parser.parse(code, None) else {
        read.broken = Some((1, 1));
        return read;
    };
    fn pattern(node: tree_sitter::Node, code: &str, names: &mut Vec<String>) {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                if let Ok(name) = node.utf8_text(code.as_bytes()) {
                    if !names.iter().any(|seen| seen == name) {
                        names.push(name.to_owned());
                    }
                }
            }
            "pair_pattern" => node.child_by_field_name("value").into_iter().for_each(|n| pattern(n, code, names)),
            "assignment_pattern" | "object_assignment_pattern" => {
                node.child_by_field_name("left").into_iter().for_each(|n| pattern(n, code, names))
            }
            "object_pattern" | "array_pattern" | "rest_pattern" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    pattern(child, code, names);
                }
            }
            _ => {}
        }
    }
    let declarators = |node: tree_sitter::Node, names: &mut Vec<String>| {
        let mut cursor = node.walk();
        for declarator in node.named_children(&mut cursor).filter(|n| n.kind() == "variable_declarator") {
            declarator.child_by_field_name("name").into_iter().for_each(|n| pattern(n, code, names));
        }
    };
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        match statement.kind() {
            "lexical_declaration" | "variable_declaration" => declarators(statement, &mut read.names),
            "function_declaration" | "generator_function_declaration" | "class_declaration" => {
                statement.child_by_field_name("name").into_iter().for_each(|n| pattern(n, code, &mut read.names))
            }
            _ => {}
        }
    }
    // In document order: a `var` in a block at the top is the script's too, but not one inside a function; the first
    // node that does not parse; and where the script calls a bundled library.
    const FUNCTIONS: &[&str] = &[
        "function_declaration", "function_expression", "function", "arrow_function", "generator_function",
        "generator_function_declaration", "method_definition", "class_body",
    ];
    let (mut used, mut checked): (Vec<(String, CustomLibrary)>, Vec<String>) = (Vec::new(), Vec::new());
    let text = |node: tree_sitter::Node| node.utf8_text(code.as_bytes()).unwrap_or_default().to_owned();
    let mut stack = vec![(root, false)];
    while let Some((node, inside)) = stack.pop() {
        let invalid = node.is_error()
            || node.is_missing()
            || node.kind().starts_with("jsx_")
            || matches!(node.kind(), "import_statement" | "export_statement");
        if invalid && read.broken.is_none() {
            // An error that holds whole statements first (an unclosed brace makes the whole script one) starts where
            // they end.
            let mut cursor = node.walk();
            let whole = |n: &tree_sitter::Node| (n.kind().ends_with("statement") || n.kind().ends_with("declaration")) && !n.has_error();
            let at = node.named_children(&mut cursor).find(|n| !whole(n)).filter(|_| node.is_error()).unwrap_or(node).start_position();
            read.broken = Some((at.row + 1, at.column + 1));
        }
        match node.kind() {
            "variable_declaration" if inside && node.parent().is_some_and(|p| p.kind() != "program") => {}
            "variable_declaration" if node.parent().is_some_and(|p| p.kind() != "program") => {
                declarators(node, &mut read.names)
            }
            "member_expression" | "new_expression" | "call_expression" => {
                let field = if node.kind() == "member_expression" { "object" } else if node.kind() == "new_expression" { "constructor" } else { "function" };
                if let Some(name) = node.child_by_field_name(field).filter(|n| n.kind() == "identifier").map(text) {
                    let library = match name.as_str() {
                        "d3" => Some(CustomLibrary::D3),
                        "Chart" => Some(CustomLibrary::Chartjs),
                        "L" if node.kind() == "member_expression" => Some(CustomLibrary::Leaflet),
                        "mermaid" => Some(CustomLibrary::Mermaid),
                        _ => None,
                    };
                    if let Some(library) = library {
                        used.push((name, library));
                    }
                }
                // `window.d3` reads it without calling it.
                if node.kind() == "member_expression" && node.child_by_field_name("object").is_some_and(|o| text(o) == "window") {
                    node.child_by_field_name("property").into_iter().for_each(|p| checked.push(text(p)));
                }
            }
            "unary_expression" if node.child_by_field_name("operator").is_some_and(|o| text(o) == "typeof") => {
                node.child_by_field_name("argument").into_iter().for_each(|a| checked.push(text(a)));
            }
            _ => {}
        }
        let inside = inside || FUNCTIONS.contains(&node.kind());
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev().map(|child| (child, inside)));
    }
    for (name, library) in used {
        if !checked.contains(&name) && !read.names.contains(&name) && !read.calls.contains(&library) {
            read.calls.push(library);
        }
    }
    read
}

/// Whether a `<script>` tag's `type` runs as a classic script.
fn custom_classic(attributes: &str) -> bool {
    let attributes = custom_attributes(attributes);
    if attributes.iter().any(|(name, _)| name == "src") {
        return false;
    }
    static SCRIPT_TYPE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:text|application)/(?:x-)?(?:java|ecma)script(?:1\.[0-5])?$|^text/(?:jscript|livescript)$").unwrap()
    });
    attributes.iter().find(|(name, _)| name == "type").is_none_or(|(_, kind)| {
        let kind = kind.trim().to_ascii_lowercase();
        kind.is_empty() || SCRIPT_TYPE.is_match(&kind)
    })
}

/// A script with the names the page lends, as the comment the page reads at its start: `/*br-names:a,b*/`.
fn custom_named(code: &str) -> String {
    let mut names = custom_script(code).names;
    names.retain(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$'));
    match names.is_empty() {
        true => code.to_owned(),
        false => format!("/*br-names:{}*/{code}", names.join(",")),
    }
}

/// The markup with each classic script named the same way.
fn custom_html_named(html: &str) -> String {
    use regex::Regex;
    use std::sync::LazyLock;
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)(<script\b([^>]*)>)(.*?)(</script\s*>)").unwrap());
    SCRIPT
        .replace_all(html, |found: &regex::Captures| match custom_classic(&found[2]) {
            true => format!("{}{}{}", &found[1], custom_named(&found[3]), &found[4]),
            false => found[0].to_owned(),
        })
        .into_owned()
}

/// What the page cannot mend: a script that does not parse, or one that calls a library `libraries` does not name.
fn custom_failures(data: &CustomData, libraries: &[CustomLibrary]) -> Vec<String> {
    use regex::Regex;
    use std::sync::LazyLock;
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<script\b([^>]*)>(.*?)</script\s*>").unwrap());
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->").unwrap());
    let mut sentences = Vec::new();
    let mut calls: Vec<CustomLibrary> = Vec::new();
    // In the markup, where the script starts, so the line and column are the markup's own. A comment keeps its place.
    let html = COMMENT.replace_all(&data.html, |found: &regex::Captures| " ".repeat(found[0].len()));
    for found in SCRIPT.captures_iter(&html).filter(|found| custom_classic(&found[1])) {
        let body = found.get(2).unwrap();
        let read = custom_script(body.as_str());
        calls.extend(read.calls);
        if let Some((row, column)) = read.broken {
            let before = html.get(..body.start()).unwrap_or_default();
            let line = before.matches('\n').count() + row;
            let column = if row == 1 { before.rsplit('\n').next().map_or(0, |last| last.chars().count()) + column } else { column };
            sentences.push(format!(
                "A script in `html` does not parse near line {line}, column {column}, so it does not run; fix it and call again."
            ));
        }
    }
    if let Some(script) = &data.script {
        let read = custom_script(script);
        calls.extend(read.calls);
        if let Some((line, column)) = read.broken {
            sentences.push(format!(
                "`script` does not parse near line {line}, column {column}, so it does not run; fix it and call again."
            ));
        }
    }
    let mut missing: Vec<&str> = Vec::new();
    for library in calls {
        let name = match library {
            CustomLibrary::D3 => "d3",
            CustomLibrary::Chartjs => "chartjs",
            CustomLibrary::Leaflet => "leaflet",
            CustomLibrary::Mermaid => "mermaid",
        };
        if !libraries.contains(&library) && !missing.contains(&name) {
            missing.push(name);
        }
    }
    if !missing.is_empty() {
        let quoted: Vec<String> = missing.iter().map(|name| format!("\"{name}\"")).collect();
        sentences.push(format!(
            "The script calls {}, which `libraries` does not name, so it stops there; add {} to `libraries`.",
            missing.join(" and "),
            quoted.join(" and ")
        ));
    }
    sentences
}

/// A color as the page reads it, in OKLab lightness and chroma, and its hue; none for a name the page would read
/// some other way.
fn custom_lab(same: &str) -> Option<(f64, f64, f64)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(rgba?|hsla?)\(\s*([\d.]+)(%?)[\s,]+([\d.]+)(%?)[\s,]+([\d.]+)(%?)").unwrap()
    });
    let rgb: [f64; 3] = if let Some(hex) = same.strip_prefix('#') {
        let hex = hex.get(..6)?;
        let channel = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok().map(f64::from);
        [channel(0)?, channel(2)?, channel(4)?]
    } else if let Some(found) = FUNCTION.captures(same) {
        let number = |at: usize| found[at].parse::<f64>().ok();
        if found[1].to_ascii_lowercase().starts_with("rgb") {
            let channel = |at: usize, percent: usize| number(at).map(|v| if found[percent].is_empty() { v } else { v * 2.55 });
            [channel(2, 3)?, channel(4, 5)?, channel(6, 7)?]
        } else {
            let (h, s, l) = (number(2)? / 360.0, number(4)? / 100.0, number(6)? / 100.0);
            let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
            let p = 2.0 * l - q;
            let part = |t: f64| {
                let t = t.rem_euclid(1.0);
                255.0 * if t < 1.0 / 6.0 { p + (q - p) * 6.0 * t } else if t < 0.5 { q } else if t < 2.0 / 3.0 { p + (q - p) * (2.0 / 3.0 - t) * 6.0 } else { p }
            };
            [part(h + 1.0 / 3.0), part(h), part(h - 1.0 / 3.0)]
        }
    } else {
        // Names: the grays by name; any other one is a color of its own hue, which the page maps like any other.
        let gray = ["black", "white", "silver", "gainsboro", "whitesmoke", "snow", "ivory", "linen"].contains(&same) || same.contains("gray") || same.contains("grey");
        return Some(if gray { (0.5, 0.0, 0.0) } else { (0.6, 0.15, same.len() as f64) });
    };
    let linear = |v: f64| {
        let v = (v / 255.0).clamp(0.0, 1.0);
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b] = rgb.map(linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    Some((0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, a.hypot(bb), bb.atan2(a)))
}

/// The house's own colors, in every family and mode, as the page leaves them; white and black are anyone's.
fn custom_house(same: &str) -> bool {
    use std::sync::LazyLock;
    static HOUSE: LazyLock<Vec<String>> = LazyLock::new(|| {
        let mut found = Vec::new();
        let mut stack = vec![serde_json::from_str::<Value>(FIGURE_STYLE).expect("figure style")];
        while let Some(value) = stack.pop() {
            match value {
                Value::String(text) if text.starts_with('#') && text.len() == 7 => found.push(text.to_lowercase()),
                Value::Array(items) => stack.extend(items),
                Value::Object(map) => stack.extend(map.into_iter().map(|(_, v)| v)),
                _ => {}
            }
        }
        found.retain(|hex| hex != "#ffffff" && hex != "#000000");
        found
    });
    HOUSE.iter().any(|hex| hex == same)
}

/// What the page fits to the house style, in one sentence, after what it cannot mend and how the view meets the frame;
/// whole sentences only, at most `MAX_CUSTOM_FINDINGS` characters, and the fitted list cut short from its end to fit.
#[allow(clippy::too_many_lines)]
fn custom_sentences(seen: &CustomSeen, failures: Vec<String>) -> String {
    let list = |items: &[String]| match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let number = |px: f64| {
        let rounded = (px * 10.0).round() / 10.0;
        if rounded.fract() == 0.0 {
            format!("{rounded:.0}")
        } else {
            format!("{rounded}")
        }
    };
    let mut sentences = failures;
    let mut fitted: Vec<String> = Vec::new();
    // The colors as the page sorts them: grays take the house inks, the rest its series, and many, or a run of shades
    // turning one way in hue, are a scale the page keeps.
    let (mut grays, mut colors) = (0usize, Vec::new());
    for (_, same) in &seen.colors {
        if custom_house(same) {
            continue;
        }
        match custom_lab(same) {
            Some((l, c, _)) if c < 0.045 || (l < 0.3 && c < 0.06) || (l > 0.9 && c < 0.07) => grays += 1,
            Some(lab) => colors.push(lab),
            None => {}
        }
    }
    let ramp = colors.len() >= 5 && {
        let mut by_light = colors.clone();
        by_light.sort_by(|a, b| a.0.total_cmp(&b.0));
        let turns: Vec<f64> = by_light.windows(2).map(|w| (w[1].2 - w[0].2).sin().atan2((w[1].2 - w[0].2).cos())).collect();
        by_light.last().unwrap().0 - by_light[0].0 >= 0.3 && (turns.iter().all(|t| *t >= -0.05) || turns.iter().all(|t| *t <= 0.05))
    };
    let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match (colors.len(), grays) {
        (0, 0) => {}
        (0, g) => fitted.push(format!("{} mapped to the house inks", plural(g, "gray", "grays"))),
        (c, g) => {
            let colors = match c > 12 || ramp {
                true => format!("{} kept as a scale", plural(c, "color", "colors")),
                false => format!("{} mapped to the house series", plural(c, "color", "colors")),
            };
            fitted.push(if g == 0 { colors } else { format!("{colors} and {} to its inks", plural(g, "gray", "grays")) });
        }
    }
    let smallest = |svg_only: bool| {
        seen.sizes.iter().filter(|(_, svg)| *svg || !svg_only).map(|(px, _)| *px).reduce(f64::min)
    };
    // The frame's width, and how this view meets it: a part fixed wider than a phone's frame is cut there, and a
    // drawing wider than the frame, or whose words a phone would shrink past reading, is scaled down to a thumbnail.
    let (phone, widest) = (CUSTOM_FRAME_PHONE, CUSTOM_FRAME_WIDEST);
    let redraw = "draw at the width of #figure and redraw on resize, as V.figure does.";
    let width = seen.view_width;
    let shrunk = smallest(true).filter(|px| width > 0.0 && px * phone / width < 9.0);
    let fit = if seen.fixed_width > phone {
        let frame = match seen.fixed_width > widest {
            true => format!("the frame ({widest} px at most, {phone} on a phone)"),
            false => format!("a phone's frame (about {phone} px; {widest} at most)"),
        };
        Some(format!("Parts are fixed at {} px, wider than {frame}, so they are cut: {redraw}", number(seen.fixed_width)))
    } else {
        (width > widest || shrunk.is_some()).then(|| {
            let words = shrunk.map_or(String::new(), |px| {
                format!(" and its {}px text to {} px", number(px), (px * phone / width).round().max(1.0))
            });
            format!(
                "At {phone} px, a phone's frame ({widest} at most), this {}-wide viewBox shrinks to {}%{words}: {redraw}",
                number(width),
                (phone / width * 100.0).round(),
            )
        })
    };
    // Said once: where the frame sentence names the text, the list does not. It goes last, as the least of the list.
    let raised = match (smallest(true), smallest(false)) {
        (Some(_), _) if fit.is_some() && shrunk.is_some() => None,
        (Some(px), _) if width > 700.0 && px * 360.0 / width < 11.0 => {
            Some("text under 12 px on screen raised to 12 px where it has room")
        }
        (_, Some(px)) if px < 12.0 => Some("text under 12 px raised to 12 px where it has room"),
        _ => None,
    };
    if !seen.fonts.is_empty() {
        let fonts: Vec<String> = seen.fonts.iter().take(2).cloned().collect();
        let noun = if fonts.len() == 1 { "font" } else { "fonts" };
        fitted.push(format!("the {noun} {} replaced", list(&fonts)));
    }
    if !seen.replaced.is_empty() {
        let what: Vec<String> = seen.replaced.iter().map(|what| (*what).to_owned()).collect();
        let on: Vec<String> = seen.replaced_on.iter().take(2).cloned().collect();
        let done = if seen.replaced.contains(&"font") { "replaced by the page's" } else { "removed" };
        fitted.push(format!("the {} on {} {done}", list(&what), list(&on)));
    }
    // First, as the one the model must not draw again.
    if seen.repeats_title {
        fitted.insert(0, "the heading that repeats the title hidden".to_owned());
    }
    fitted.extend(raised.map(str::to_owned));
    // How the view meets the frame comes before what the page fitted: it is the one the model must act on.
    sentences.extend(fit);
    let mut said = String::new();
    let mut say = |sentence: &str| {
        let length = said.chars().count() + usize::from(!said.is_empty()) + sentence.chars().count();
        let fits = length <= MAX_CUSTOM_FINDINGS;
        if fits {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(sentence);
        }
        fits
    };
    for sentence in sentences {
        say(&sentence);
    }
    // What the page fitted, as much of it as there is room for, the first items first.
    for keep in (1..=fitted.len()).rev() {
        if say(&format!("Fitted to the house style: {}.", fitted[..keep].join("; "))) {
            break;
        }
    }
    said
}

/// A library bundled with the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, rmcp::schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CustomLibrary {
    D3,
    Chartjs,
    Leaflet,
    Mermaid,
}

impl CustomLibrary {
    /// Read a name however it was written: `d3`, `D3.js`, `chart.js`.
    fn from_name(raw: &str) -> Option<Self> {
        let name: String = raw
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        match name.as_str() {
            "d3" | "d3js" => Some(Self::D3),
            "chart" | "chartjs" => Some(Self::Chartjs),
            "leaflet" | "leafletjs" => Some(Self::Leaflet),
            "mermaid" | "mermaidjs" => Some(Self::Mermaid),
            _ => None,
        }
    }

    /// The library a pasted CDN address is for.
    fn from_address(address: &str) -> Option<Self> {
        static NAMED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)(?:^|[/@])(d3|chart(?:\.?js)?|leaflet|mermaid)(?:-sankey|[@/.]|$)")
                .expect("library address pattern")
        });
        Self::from_name(NAMED.captures(address)?.get(1)?.as_str())
    }

    fn assets(self) -> &'static [Asset] {
        match self {
            // `d3.sankey` is a plugin of its own and only adds to `d3`.
            Self::D3 => &[Asset::D3, Asset::D3Sankey],
            Self::Chartjs => &[Asset::ChartJs],
            Self::Leaflet => &[Asset::Leaflet],
            Self::Mermaid => &[Asset::Mermaid],
        }
    }
}

impl<'de> Deserialize<'de> for CustomLibrary {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as DeError;
        Self::from_name(&String::deserialize(d)?).ok_or_else(|| {
            DeError::custom("`libraries` takes d3, chartjs, leaflet and mermaid, and no others")
        })
    }
}

#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct CustomData {
    /// What the view shows, in 1 to 160 characters.
    pub title: String,
    /// The markup, at most 64 KiB.
    pub html: String,
    /// Source, sample size or uncertainty, at most 600 characters.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// How to read it or how it was made, at most 600 characters.
    #[serde(default)]
    pub caption: Option<String>,
    /// Styles, at most 32 KiB.
    #[serde(default)]
    pub css: Option<String>,
    /// The script and its data, at most 256 KiB.
    #[serde(default, alias = "js", alias = "javascript")]
    pub script: Option<String>,
    /// Bundled libraries the script uses.
    #[serde(default)]
    pub libraries: Vec<CustomLibrary>,
    /// Optional JSON your script reads as INPUT, or {"from": "<figure id>"} for that figure's data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Value")]
    pub input: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
pub struct RenderCustomParams {
    #[serde(deserialize_with = "common::de_flexible")]
    pub data: CustomData,
}

/// Refuse what an offline page cannot load, and return the libraries named by a
/// pasted `<script src>` or `<link>`: refusing those would cost a whole resend.
fn custom_references(data: &CustomData) -> Result<Vec<CustomLibrary>, ErrorData> {
    use regex::Regex;
    use std::sync::LazyLock;
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)(<script\b[^>]*>)(.*?)</script\s*>").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<(script|link|img|image|source|iframe|object|embed|video|audio)\b[^>]*")
            .unwrap()
    });
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)\s(?:src|href|srcset|data|poster|xlink:href)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#)
            .unwrap()
    });
    static REMOTE_STYLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)@import\b|\burl\(\s*["']?\s*(?:https?:|file:|//)"#).unwrap()
    });
    static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?m)\bfetch\(|\bnew\s+(?:window\.)?(?:XMLHttpRequest|WebSocket|EventSource)\b|\bimport\s*\(|^\s*import\s[^(;\n]*["']"#,
        )
        .unwrap()
    });
    let refused = |field: &str| Err(invalid(format!("`{field}` asks for something outside the page. {CUSTOM_IS_OFFLINE}")));

    let mut libraries = Vec::new();
    for tag in TAG.captures_iter(&SCRIPT.replace_all(&data.html, "$1")) {
        let takes_library = ["script", "link"].contains(&tag[1].to_lowercase().as_str());
        for address in ADDRESS.captures_iter(&tag[0]) {
            let address = address.iter().skip(1).flatten().next().map_or("", |m| m.as_str().trim());
            let local = address.is_empty()
                || address.starts_with('#')
                || address.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:"));
            match CustomLibrary::from_address(address).filter(|_| takes_library) {
                _ if local => {}
                Some(library) => libraries.push(library),
                None => return refused("html"),
            }
        }
    }
    for (field, text) in [("html", Some(&data.html)), ("css", data.css.as_ref()), ("script", data.script.as_ref())] {
        if text.is_some_and(|text| REMOTE_STYLE.is_match(text)) {
            return refused(field);
        }
    }
    // Only code is read for requests: "WebSocket" is a fair label in a diagram.
    if SCRIPT.captures_iter(&data.html).any(|script| REQUEST.is_match(&script[2])) {
        return refused("html");
    }
    if data.script.as_deref().is_some_and(|script| REQUEST.is_match(script)) {
        return refused("script");
    }
    Ok(libraries)
}

#[tool_router(router = custom_router)]
impl A2uiRouter {
    #[doc = include_str!("figure/custom-guide.md")]
    #[tool(name = "render_custom")]
    pub async fn render_custom(
        &self,
        params: Parameters<RenderCustomParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let data = &params.0.data;
        if data.title.trim().is_empty() {
            return Err(invalid("`title` is empty. Say what the view shows."));
        }
        if data.html.trim().is_empty() {
            return Err(invalid(
                "`html` is empty. Give the elements the script draws in, for example \
                 `<div id=\"plot\"></div>`.",
            ));
        }
        for (field, text, max) in [
            ("title", Some(&data.title), MAX_CUSTOM_TITLE),
            ("subtitle", data.subtitle.as_ref(), MAX_CUSTOM_CAPTION),
            ("caption", data.caption.as_ref(), MAX_CUSTOM_CAPTION),
        ] {
            let length = text.map_or(0, |text| text.chars().count());
            if length > max {
                return Err(invalid(format!(
                    "`{field}` has {length} characters; the limit is {max}. Shorten it."
                )));
            }
        }
        for (field, text, max) in [
            ("html", Some(&data.html), MAX_CUSTOM_HTML),
            ("css", data.css.as_ref(), MAX_CUSTOM_CSS),
            ("script", data.script.as_ref(), MAX_CUSTOM_SCRIPT),
        ] {
            let length = text.map_or(0, String::len);
            if length > max {
                return Err(invalid(format!(
                    "`{field}` is {} KiB; the limit is {} KiB. Summarize the data or drop what the \
                     view does not use.",
                    length.div_ceil(1024),
                    max / 1024
                )));
            }
        }

        // The agent puts a named figure's data here before the call; what is left names none of its own.
        let named = data.input.as_ref().and_then(Value::as_object).filter(|input| input.len() == 1);
        if let Some(Value::String(id)) = named.and_then(|input| input.get("from")) {
            return Err(invalid(format!(
                "No figure {} in this chat; send its data as `input`.",
                figure_id(Some(id))
            )));
        }
        let input = data.input.as_ref().map_or(0, |input| input.to_string().len());
        if input > MAX_CUSTOM_INPUT {
            return Err(invalid(format!(
                "`input` is {} KiB; the limit is {} KiB. Summarize the data.",
                input.div_ceil(1024),
                MAX_CUSTOM_INPUT / 1024
            )));
        }

        let mut assets: Vec<Asset> = Vec::new();
        let libraries: Vec<CustomLibrary> = data.libraries.iter().copied().chain(custom_references(data)?).collect();
        for library in &libraries {
            for asset in library.assets() {
                if !assets.contains(asset) {
                    assets.push(*asset);
                }
            }
        }
        // Each script carries the names it declares at its top level, which the page lends to the window.
        let mut parts = json!({
            "html": custom_html_named(&data.html),
            "css": data.css,
            "script": data.script.as_deref().map(custom_named),
        });
        if let Some(input) = &data.input {
            parts["input"] = input.clone();
        }
        let parts = js_data(&parts)?;
        // What does not fit the figure style goes after the first sentence, which `render_figure` drops: the model
        // reads the rest in the figure's receipt.
        let findings = custom_findings(data, &libraries);
        let said = match findings.is_empty() {
            true => "Custom view created.".to_owned(),
            false => format!("Custom view created. {findings}"),
        };
        render(
            "ui://custom/view",
            "custom",
            &said,
            include_str!("templates/custom_template.html"),
            &assets,
            // The frame first: the view's own parts, substituted next, must not read as a slot.
            &[("{{CUSTOM_FRAME}}", CUSTOM_FRAME), ("{{CUSTOM_DATA}}", &parts)],
        )
    }
}
