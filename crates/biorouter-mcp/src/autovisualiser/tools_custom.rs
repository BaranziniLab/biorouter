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
/// what it replaces.
const CUSTOM_FRAME: &str = "html { background: var(--fig-ground) !important }
html:is(.fig-hosted, .fig-panel), body, main.fig, #figure, #figure > [data-fig-frame] { background: transparent !important; border: 0 !important; border-radius: 0 !important; box-shadow: none !important; filter: none !important }
html, body, main.fig, #figure, #figure > [data-fig-frame]:not(:focus-visible) { outline: 0 !important }
html, body, main.fig, main.fig > :is(h1, p), #figure { font-family: var(--fig-font) !important }";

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

/// What a view writes that the figure style does not, collected from all of its parts.
#[derive(Default)]
struct CustomSeen {
    /// Colors written as hex, `rgb()`, `hsl()` or a name: the first spelling of each, and how it compares.
    colors: Vec<(String, String)>,
    /// Font sizes in pixels, and whether each is SVG text.
    sizes: Vec<(f64, bool)>,
    /// The widest fixed `viewBox` the view gives an `svg`.
    view_width: f64,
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
fn custom_findings(data: &CustomData) -> String {
    use regex::Regex;
    use std::sync::LazyLock;
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<([a-z][\w-]*)\b([^>]*)>").unwrap());
    static SVG_SELECTOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|[\s>+~(])(?:svg|text|tspan|textpath)\b").unwrap());
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<h[1-3]\b[^>]*>(.*?)</h[1-3]\s*>").unwrap());
    static SVG_TEXT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<text\b[^>]*>(.*?)</text\s*>").unwrap());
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

    // Styles: what each rule sets, and on what.
    for style in &parts.styles {
        for (selector, declarations) in custom_rules(style) {
            let frame = custom_frame_of(&selector, wrapper.as_ref());
            let svg = SVG_SELECTOR.is_match(&selector);
            for (property, value) in &declarations {
                declaration(&mut seen, property, value, frame, &|| selector.clone(), svg);
            }
        }
    }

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
                    for (property, value) in custom_declarations(&value) {
                        declaration(&mut seen, &property, &value, frame, &|| format!("the outer {name}"), svg);
                    }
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
    }

    // A heading of the view's own that says the title again: an `h1` to `h3`, an element of class `title`, an SVG
    // text, or words a script prints.
    let title = custom_title_words(&data.title);
    if !title.is_empty() {
        let mut printed: Vec<String> = Vec::new();
        for text in std::iter::once(&parts.markup).chain(&parts.scripts) {
            printed.extend(HEADING.captures_iter(text).map(|found| found[1].to_owned()));
            printed.extend(SVG_TEXT.captures_iter(text).map(|found| found[1].to_owned()));
            for tag in TAG.captures_iter(text) {
                let class = custom_attributes(&tag[2]).into_iter().find(|(name, _)| name == "class");
                if class.is_some_and(|(_, class)| class.split_whitespace().any(|class| class == "title")) {
                    // ASCII case only, so a place in the folded text is the same place in the text.
                    let rest = text.get(tag.get(0).unwrap().end()..).unwrap_or_default();
                    let close = rest.to_ascii_lowercase().find(&format!("</{}", tag[1].to_ascii_lowercase()));
                    printed.push(rest.get(..close.unwrap_or(rest.len())).unwrap_or(rest).to_owned());
                }
            }
        }
        for script in &parts.scripts {
            printed.extend(
                PRINTED.captures_iter(script).filter_map(|found| found.iter().skip(1).flatten().next().map(|m| m.as_str().to_owned())),
            );
        }
        seen.repeats_title = printed.iter().any(|words| {
            let words = MARKUP.replace_all(words, " ").replace("&amp;", "&").replace("&nbsp;", " ");
            format!(" {} ", custom_title_words(&words)).contains(&format!(" {title} "))
        });
    }

    custom_sentences(&seen)
}

/// The findings in words, the ones the page cannot mend first, whole sentences only, at most
/// `MAX_CUSTOM_FINDINGS` characters.
fn custom_sentences(seen: &CustomSeen) -> String {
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
    let mut sentences = Vec::new();
    if !seen.colors.is_empty() {
        let shown: Vec<String> =
            seen.colors.iter().take(3).map(|(shown, _)| shown.chars().take(28).collect()).collect();
        let more = seen.colors.len().saturating_sub(3);
        let named = if more > 0 { format!("{} and {more} more", shown.join(", ")) } else { list(&shown) };
        let (noun, verb) = if seen.colors.len() == 1 { ("Color", "is") } else { ("Colors", "are") };
        sentences.push(format!(
            "{noun} {named} {verb} not the figure's; use var(--fig-ink), var(--fig-series-1) to -6 or V.colors(names)."
        ));
    }
    let smallest = |svg_only: bool| {
        seen.sizes.iter().filter(|(_, svg)| *svg || !svg_only).map(|(px, _)| *px).reduce(f64::min)
    };
    match (smallest(true), smallest(false)) {
        (Some(px), _) if seen.view_width > 700.0 && px * 360.0 / seen.view_width < 11.0 => sentences.push(format!(
            "Text at {}px in a viewBox {} wide reads about {} px at 360 px; size the drawing with V.figure or use \
             var(--fig-text).",
            number(px),
            number(seen.view_width),
            (px * 360.0 / seen.view_width).round().max(1.0),
        )),
        (_, Some(px)) if px < 12.0 => {
            sentences.push(format!("Text at {}px is under 12 px; use var(--fig-text).", number(px)))
        }
        _ => {}
    }
    // What the page has its own of, in one sentence: a font, the frame, the title.
    let mut own = Vec::new();
    if !seen.fonts.is_empty() {
        let fonts: Vec<String> = seen.fonts.iter().take(2).cloned().collect();
        let noun = if fonts.len() == 1 { "font" } else { "fonts" };
        own.push(format!("the {noun} {}", list(&fonts)));
    }
    if !seen.replaced.is_empty() {
        let what: Vec<String> = seen.replaced.iter().map(|what| (*what).to_owned()).collect();
        let on: Vec<String> = seen.replaced_on.iter().take(2).cloned().collect();
        own.push(format!("the {} on {}", list(&what), list(&on)));
    }
    if seen.repeats_title {
        own.push("the heading that repeats the title".to_owned());
    }
    if let [rest @ .., last] = &own[..] {
        // "the background and font on body, and the heading": a comma where an item has its own "and".
        let and = if own.len() > 2 || own.iter().any(|item| item.contains(" and ")) { ", and " } else { " and " };
        let items = if rest.is_empty() { last.clone() } else { format!("{}{and}{last}", rest.join(", ")) };
        sentences.push(format!("Leave out {items}; the page has its own."));
    }
    let mut said = String::new();
    for sentence in sentences {
        let length = said.chars().count() + usize::from(!said.is_empty()) + sentence.chars().count();
        if length <= MAX_CUSTOM_FINDINGS {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(&sentence);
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
        for library in data.libraries.iter().copied().chain(custom_references(data)?) {
            for asset in library.assets() {
                if !assets.contains(asset) {
                    assets.push(*asset);
                }
            }
        }
        let mut parts = json!({ "html": data.html, "css": data.css, "script": data.script });
        if let Some(input) = &data.input {
            parts["input"] = input.clone();
        }
        let parts = js_data(&parts)?;
        // What does not fit the figure style goes after the first sentence, which `render_figure` drops: the model
        // reads the rest in the figure's receipt.
        let findings = custom_findings(data);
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
