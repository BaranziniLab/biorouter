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
        render(
            "ui://custom/view",
            "custom",
            "Custom view created.",
            include_str!("templates/custom_template.html"),
            &assets,
            &[("{{CUSTOM_DATA}}", &parts)],
        )
    }
}
