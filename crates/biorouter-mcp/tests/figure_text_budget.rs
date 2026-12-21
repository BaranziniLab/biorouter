//! Figure instructions and declarations are sent before a model asks for any figure guidance.
//! Measure the served text and schemas, and keep the legacy catalog, examples and guide on demand.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::autovisualiser::FigureKind;
use biorouter_mcp::A2uiRouter;
use rmcp::ServerHandler;

const INSTRUCTIONS: &str = include_str!("../src/autovisualiser/figure/text/instructions.md");
const RENDER_FIGURE: &str = include_str!("../src/autovisualiser/figure/text/render-figure.md");
const DESCRIBE_FIGURE: &str = include_str!("../src/autovisualiser/figure/text/describe-figure.md");
const PLOT_GUIDE: &str = include_str!("../src/autovisualiser/figure/text/plot-guide.md");

fn tokens(text: &str) -> usize {
    tiktoken_rs::o200k_base()
        .unwrap()
        .encode_ordinary(text)
        .len()
}

#[test]
fn default_figure_guidance_stays_within_its_token_budget() {
    let served = A2uiRouter::new()
        .get_info()
        .instructions
        .unwrap_or_default();
    assert_eq!(served, INSTRUCTIONS.trim_end());
    let prompt = tokens(&served);
    let render = A2uiRouter::render_figure_tool_attr();
    let describe = A2uiRouter::describe_figure_tool_attr();
    let dashboard = A2uiRouter::render_dashboard_tool_attr();
    let render_text = render.description.as_deref().unwrap();
    let describe_text = describe.description.as_deref().unwrap();
    assert_eq!(render_text.trim_end(), RENDER_FIGURE.trim_end());
    assert_eq!(describe_text.trim_end(), DESCRIBE_FIGURE.trim_end());
    let prose = prompt + tokens(render_text) + tokens(describe_text);
    assert!(prompt <= 450, "server instructions cost {prompt} tokens");
    assert!(
        prose <= 600,
        "figure instructions and descriptions cost {prose} tokens"
    );
    let dashboard_text = dashboard.description.as_deref().unwrap();
    assert!(tokens(render_text) + tokens(dashboard_text) <= 420);

    let render_declaration = tokens(&serde_json::to_string(&render).unwrap());
    let describe_declaration = tokens(&serde_json::to_string(&describe).unwrap());
    assert!(
        prompt + render_declaration <= 1217,
        "instructions plus render_figure exceed the look budget"
    );
    let total = prompt + render_declaration + describe_declaration;
    assert!(
        total <= 1500,
        "instructions and both complete figure declarations cost {total} tokens"
    );
}

#[test]
fn the_on_demand_plot_guide_fits_in_1000_tokens() {
    let guide = tokens(PLOT_GUIDE);
    assert!(guide <= 1000, "the plot guide is {guide} tokens");
}

#[test]
fn each_description_and_their_sum_fit_the_provider_caps() {
    let tools = [
        A2uiRouter::describe_catalog_tool_attr(),
        A2uiRouter::present_surface_tool_attr(),
        A2uiRouter::render_dashboard_tool_attr(),
        A2uiRouter::render_figure_tool_attr(),
        A2uiRouter::describe_figure_tool_attr(),
    ];
    let total = tools
        .iter()
        .map(|tool| {
            let text = tool.description.as_deref().unwrap_or_default();
            assert!(text.len() <= 1024, "{} is {} bytes", tool.name, text.len());
            text.len()
        })
        .sum::<usize>();
    assert!(total <= 4096, "the five descriptions total {total} bytes");
    for text in [RENDER_FIGURE, DESCRIBE_FIGURE] {
        assert_eq!(text.trim_end().lines().count(), 1);
    }
}

#[test]
fn the_default_surface_leaves_legacy_kind_lists_and_examples_on_demand() {
    let instructions = A2uiRouter::new()
        .get_info()
        .instructions
        .unwrap_or_default();
    let tools = [
        A2uiRouter::render_figure_tool_attr(),
        A2uiRouter::describe_figure_tool_attr(),
        A2uiRouter::render_dashboard_tool_attr(),
        A2uiRouter::describe_catalog_tool_attr(),
        A2uiRouter::present_surface_tool_attr(),
    ];
    let declarations = tools.map(|tool| {
        let schema = serde_json::to_string(&*tool.input_schema).unwrap();
        (tool, schema)
    });
    for kind in FigureKind::ALL {
        let slug = kind.slug();
        if matches!(slug, "vega-lite" | "plot" | "custom") {
            continue;
        }
        assert!(
            !instructions.contains(&format!("`{slug}`")),
            "instructions name {slug}"
        );
        assert!(
            !instructions.lines().any(|line| {
                line.trim_start()
                    .strip_prefix("- ")
                    .is_some_and(|line| line.starts_with(&format!("{slug}:")))
            }),
            "instructions list {slug}"
        );
        for (tool, schema) in &declarations {
            assert!(
                !schema.contains(&format!("\"{slug}\""))
                    && !schema.contains(&format!("\\\"{slug}\\\"")),
                "{} schema lists {slug}",
                tool.name
            );
            assert!(
                !tool
                    .description
                    .as_deref()
                    .unwrap_or_default()
                    .contains(&format!("`{slug}`")),
                "{} description advertises {slug}",
                tool.name
            );
        }
    }
    for text in [instructions.as_ref(), RENDER_FIGURE, DESCRIBE_FIGURE] {
        assert!(!text.contains(PLOT_GUIDE.trim()) && !text.contains(".draw((pen)"));
        assert!(
            !text.contains("```"),
            "worked examples belong in describe_figure"
        );
    }
}

#[test]
fn static_charts_use_vega_lite_and_interactive_plots_can_use_plot() {
    let static_route = INSTRUCTIONS
        .lines()
        .find(|line| line.starts_with("- Static charts"))
        .unwrap();
    for part in ["render_figure", "vega-lite", "inline data"] {
        assert!(static_route.contains(part), "{static_route}");
    }
    let interactive = INSTRUCTIONS
        .lines()
        .find(|line| line.contains("Interactive plots"))
        .unwrap();
    for part in ["`plot`", "sliders", "frames"] {
        assert!(interactive.contains(part), "{interactive}");
    }
    assert!(RENDER_FIGURE.contains("`vega-lite`") && RENDER_FIGURE.contains("`data`"));
    assert!(
        DESCRIBE_FIGURE.contains("on demand") && DESCRIBE_FIGURE.contains("list available kinds")
    );
    assert!(INSTRUCTIONS.contains("complete revised spec") && INSTRUCTIONS.contains("same `id`"));
    assert!(INSTRUCTIONS.contains("at most two revisions"));
    assert!(INSTRUCTIONS.contains("file the person asked for"));
    assert!(
        INSTRUCTIONS.contains("example data") && INSTRUCTIONS.contains("say so in the subtitle")
    );
}

#[test]
fn figure_guidance_names_no_retired_figure_tool() {
    for text in [INSTRUCTIONS, RENDER_FIGURE, DESCRIBE_FIGURE, PLOT_GUIDE] {
        let unadvertised = FigureKind::ALL
            .iter()
            .map(|kind| kind.tool_name())
            .chain(["render_vega_lite"]);
        for tool in unadvertised {
            assert!(
                !text.contains(tool),
                "figure guidance names the unadvertised tool {tool}"
            );
        }
    }
}
