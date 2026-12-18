//! What the words about figures cost a model, measured on the files they are made from.
//!
//! `src/autovisualiser/figure/text/` holds the four texts a model reads about figures: the server
//! instructions and the descriptions of `render_figure` and `describe_figure`, read on every turn,
//! and the plot guide, which `describe_figure {"kind": "plot"}` answers with and which is read only
//! when a model asks. Counted with tiktoken o200k, as `tests_look.rs` counts the look.
//!
//! The caps are the owner's budget for the generic plot (generic-plot.md 4.5): 790 tokens read on
//! every turn, 1,000 for the guide, 1,024 bytes for each description. A change that needs more says
//! why in its pull request, and the owner raises the cap here.
//!
//! The tests also hold what the texts must say: free drawing with kind `plot` is the first route
//! for any figure the ready-made kinds do not cover, and no text names a tool a model cannot call.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::autovisualiser::FigureKind;
use biorouter_mcp::A2uiRouter;
use rmcp::ServerHandler;
use serde_json::Value;

const INSTRUCTIONS: &str = include_str!("../src/autovisualiser/figure/text/instructions.md");
const RENDER_FIGURE: &str = include_str!("../src/autovisualiser/figure/text/render-figure.md");
const DESCRIBE_FIGURE: &str = include_str!("../src/autovisualiser/figure/text/describe-figure.md");
const PLOT_GUIDE: &str = include_str!("../src/autovisualiser/figure/text/plot-guide.md");

const ALL: [(&str, &str); 4] = [
    ("instructions.md", INSTRUCTIONS),
    ("render-figure.md", RENDER_FIGURE),
    ("describe-figure.md", DESCRIBE_FIGURE),
    ("plot-guide.md", PLOT_GUIDE),
];

fn tokens(text: &str) -> usize {
    tiktoken_rs::o200k_base()
        .unwrap()
        .encode_ordinary(text)
        .len()
}

/// The server instructions as the router serves them: the file with its last newline trimmed,
/// as `mod.rs` trims the text it holds today.
fn instructions() -> &'static str {
    INSTRUCTIONS.trim_end()
}

#[test]
fn the_words_read_on_every_turn_fit_in_790_tokens() {
    let prompt = tokens(instructions());
    let render = tokens(RENDER_FIGURE);
    let describe = tokens(DESCRIBE_FIGURE);
    eprintln!("instructions {prompt}, render_figure {render}, describe_figure {describe}");
    assert!(
        prompt + render + describe <= 790,
        "{prompt} + {render} + {describe} tokens"
    );
    // The caps `tests_look.rs` holds the served text to, so the files fit them before they are wired.
    assert!(prompt <= 600, "the instructions are {prompt} tokens");
    let dashboard = A2uiRouter::render_dashboard_tool_attr()
        .description
        .unwrap();
    assert!(
        render + tokens(&dashboard) <= 420,
        "render_figure {render} and render_dashboard {} tokens",
        tokens(&dashboard)
    );
}

#[test]
fn the_plot_guide_fits_in_1000_tokens() {
    let guide = tokens(PLOT_GUIDE);
    eprintln!("plot guide {guide}");
    assert!(guide <= 1000, "the plot guide is {guide} tokens");
}

/// Azure and OpenAI refuse a tool description over 1,024 characters with a 400 that is not retried.
#[test]
fn each_description_fits_the_provider_cap() {
    for (name, text) in [
        ("render-figure.md", RENDER_FIGURE),
        ("describe-figure.md", DESCRIBE_FIGURE),
    ] {
        assert!(text.len() <= 1024, "{name} is {} bytes", text.len());
        // Code execution shows a tool by the first line of its description, so a description is one line.
        assert_eq!(text.trim_end().lines().count(), 1, "{name} is not one line");
    }
}

/// `per_kind_documentation_stays_out_of_the_declarations` holds the five advertised descriptions to
/// 4,096 bytes together. This sums them with these two texts in place of the ones served today.
#[test]
fn the_five_descriptions_with_these_texts_stay_under_4096_bytes() {
    let others = [
        A2uiRouter::describe_catalog_tool_attr(),
        A2uiRouter::present_surface_tool_attr(),
        A2uiRouter::render_dashboard_tool_attr(),
    ];
    let total: usize = others
        .iter()
        .map(|tool| tool.description.as_deref().unwrap_or_default().len())
        .sum::<usize>()
        + RENDER_FIGURE.len()
        + DESCRIBE_FIGURE.len();
    eprintln!("the five descriptions {total} bytes");
    assert!(total <= 4096, "{total} bytes");
}

/// `tests_look.rs`'s `little_is_read_before_a_look_is_changed` holds the instructions plus the
/// whole `render_figure` tool to 1,217 tokens. This counts that tool as it will be once these
/// files are its text and `plot` is one of its kinds, so the cap is known to hold before the texts
/// are wired in, and still holds after.
#[test]
fn the_render_figure_tool_with_these_texts_stays_under_what_a_look_change_reads() {
    let mut tool = A2uiRouter::render_figure_tool_attr();
    tool.description = Some(RENDER_FIGURE.into());
    let mut schema = Value::Object((*tool.input_schema).clone());
    let kinds = kind_enum(&mut schema).expect("render_figure lists its kinds");
    if !kinds.contains(&Value::from("plot")) {
        kinds.insert(0, Value::from("plot"));
    }
    let Value::Object(schema) = schema else {
        unreachable!()
    };
    tool.input_schema = schema.into();
    let offered = tokens(instructions()) + tokens(&serde_json::to_string(&tool).unwrap());
    let served = A2uiRouter::new()
        .get_info()
        .instructions
        .unwrap_or_default();
    let today = tokens(&served)
        + tokens(&serde_json::to_string(&A2uiRouter::render_figure_tool_attr()).unwrap());
    eprintln!("instructions and the render_figure tool {offered} (as served today {today})");
    assert!(offered <= 1217, "{offered} tokens");
}

/// The list in the schema that holds every kind's slug.
fn kind_enum(node: &mut Value) -> Option<&mut Vec<Value>> {
    let is_kinds = |list: &Vec<Value>| {
        list.contains(&Value::from("chart")) && list.contains(&Value::from("custom"))
    };
    if node.as_array().is_some_and(is_kinds) {
        return node.as_array_mut();
    }
    match node {
        Value::Array(list) => list.iter_mut().find_map(kind_enum),
        Value::Object(map) => map.values_mut().find_map(kind_enum),
        _ => None,
    }
}

/// The owner's first wish for these texts: a figure no ready-made kind covers is drawn with
/// `plot`, never refused and never forced into a fixed kind.
#[test]
fn free_drawing_with_plot_is_the_first_route_for_a_figure() {
    let text = instructions();
    // The route for every figure that is not a simple Express chart.
    assert!(
        text.contains("2. Any other figure: `render_figure` with kind `plot`"),
        "{text}"
    );
    // The fixed kinds are shortcuts. Anything else is a plot, and no figure is refused. A model
    // that found no kind for a forest plot with a column of numbers chose `custom` six times in
    // six until the line said "not `custom`" (lane 2 repair, Versa GPT-5.5 and GPT-5.6 Sol).
    let kinds = text
        .split("## Ready-made kinds\n")
        .nth(1)
        .expect("the instructions have a Ready-made kinds part");
    assert!(
        kinds.starts_with(
            "Shortcuts, not a limit: use one when it is exactly the figure wanted, otherwise draw \
             it with `plot`, not `custom`; never refuse a figure."
        ),
        "{kinds}"
    );
    // Custom is for what no plot can draw, not for a plot no kind covers. "For what is not a plot"
    // let a model judge a gene track, a ridgeline and an oncoprint not to be plots (round 1).
    assert!(
        kinds.contains("- custom: your own HTML, CSS and script, for what no plot can draw"),
        "{kinds}"
    );
    assert!(!kinds.contains("for what is not a plot"), "{kinds}");
    // The tool says the same: plot first, the other kinds are examples.
    assert!(
        RENDER_FIGURE.starts_with("Draw one figure in the answer. Most figures are kind `plot`"),
        "{RENDER_FIGURE}"
    );
    assert!(
        RENDER_FIGURE.contains("Other kinds are ready-made examples"),
        "{RENDER_FIGURE}"
    );
    // What sends a model to `custom` is a figure it thinks a plot cannot line up: a tree beside a
    // heatmap, a column of numbers beside a forest plot. The tool says a plot does both.
    assert!(
        RENDER_FIGURE.contains(".points().line(), with side plots, text columns and panels."),
        "{RENDER_FIGURE}"
    );
    assert!(
        DESCRIBE_FIGURE.starts_with("Get the words of kind `plot`"),
        "{DESCRIBE_FIGURE}"
    );
    // The guide's escape for anything its layers do not draw.
    assert!(
        PLOT_GUIDE.contains(".draw((pen) => ...) draws anything else"),
        "{PLOT_GUIDE}"
    );
}

/// Round 1 of the figure checks (20 requests to Versa GPT-5.5) read three phrases the wrong way.
/// Route 2 named sliders and nothing that moves, so an animated figure went to CSS keyframes in a
/// file. Route 4 offered "a page the person wants as a file", read as "a figure is a file". And
/// "never invent them" read as a ban on example data, so a plate map asked for data instead of
/// drawing one.
#[test]
fn the_routes_name_frames_files_asked_for_and_example_data() {
    let text = instructions();
    // Route 2 names what a plot does that a model would otherwise send elsewhere.
    assert!(
        text.contains(
            "2. Any other figure: `render_figure` with kind `plot`, your table and a short script \
             of layers, panels, sliders and frames that play."
        ),
        "{text}"
    );
    // Route 4 is for a file the person asked for, of any type, not for a figure.
    assert!(
        text.contains(
            "4. A file the person asked for (a page, an image, a script): write it with the file \
             tools."
        ),
        "{text}"
    );
    assert!(
        !text.contains("A page the person wants as a file"),
        "{text}"
    );
    // With no data given, a figure is still drawn, and its example data is labeled as such.
    assert!(
        text.contains(
            "and never invent them. With no data given, draw plausible example data and say so \
             in the subtitle."
        ),
        "{text}"
    );
}

/// Every ready-made kind is still named, so a model can pick it when it is exactly the figure wanted.
#[test]
fn the_instructions_name_every_ready_made_kind() {
    let kinds = instructions()
        .split("## Ready-made kinds\n")
        .nth(1)
        .unwrap();
    for kind in FigureKind::ALL {
        let named = kinds.lines().any(|line| {
            line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .any(|word| word == kind.slug())
        });
        assert!(named, "the instructions do not name `{}`", kind.slug());
    }
}

/// The phrases other tests read from the served instructions, kept so the texts can be wired in
/// with those tests unchanged (`tests.rs`, `tests_dashboard.rs`).
#[test]
fn the_instructions_keep_what_other_tests_read() {
    for phrase in [
        "The defaults are right for scientific work",
        "A number axis carries a title with its unit",
        "never the data again",
        "Start bars at zero",
        "never red with green",
        "never invent them",
        "do not claim you looked at it unless you did",
        "call `render_dashboard` once",
    ] {
        assert!(instructions().contains(phrase), "{phrase}");
    }
}

/// A model copies the names it is handed. A kind's underlying tool is not in a chat agent's
/// roster, and `render_plot` will not be either.
#[test]
fn the_texts_name_no_tool_a_model_cannot_call() {
    let retired: Vec<&str> = FigureKind::ALL
        .iter()
        .map(|kind| kind.tool_name())
        .chain(["render_plot"])
        .collect();
    for (file, text) in ALL {
        for name in &retired {
            assert!(!text.contains(name), "{file} names `{name}`");
        }
    }
}
