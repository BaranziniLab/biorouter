# How A2UI figures work offline

> **What this is.** How Biorouter packages figure libraries, displays saved artifacts and keeps desktop and terminal previews sandboxed.
> **Status:** Current.
> **Audience:** Contributors maintaining the figure renderer or diagnosing a blank preview.

## Two kinds of content

An [A2UI Express answer](../extensions/built-in/auto-visualiser.md) uses the local compiler, catalog and native chat components. Neither the author nor the catalog can supply a script, custom frame or remote library. The `present_surface` tool returns an A2UI resource and a text summary.

When a full standalone figure or report is needed, `render_figure` and `render_dashboard` return a separate HTML artifact alongside an A2UI description and summary. The built-in renderer produces that artifact. Its scripts, styles and data are packaged locally. Only the sandboxed artifact viewer runs the document.

## Library loading

New HTML figures use [vendored assets](../../crates/biorouter-mcp/src/autovisualiser/common.rs), even if an older environment sets `BIOROUTER_AUTOVIS_CDN=1`. Reports include what each embedded panel needs. Keep libraries and their license information together when changing a renderer. Test without a network connection or warmed browser cache.

Older chats may still contain pinned CDN script or stylesheet tags. The [artifact asset handler](../../ui/desktop/src/utils/artifactCdnAssets.ts) recognizes supported historical references for replacement from local assets. Treat those addresses as identifiers. Never fetch a missing library or allow arbitrary remote URLs in the frame policy. If a historical asset cannot be resolved locally, keep the summary available.

## Diagnosing a blank preview

1. Check whether the missing content is the inline view or the HTML artifact. For the inline view, confirm the assistant sent a complete Express block with a valid `root` or a supported tool result. A catalog error cannot be fixed by changing the frame policy.
2. For HTML, check library packaging and, for an older chat, the exact reference used in the original artifact. Exercise the artifact panel and standalone window independently. Test reports as well as individual figures.
3. Check both content security policies in [artifactSecurity.ts](../../ui/desktop/src/utils/artifactSecurity.ts). The frame uses `ARTIFACT_BROWSER_CSP`. Standalone viewers add `ARTIFACT_WRAPPER_CSP` on the parent. A `srcdoc` document inherits its parent’s policies, so a stricter parent can suppress a script or data image allowed by the frame. Keep the sandbox restrictions on origin access and top navigation.
4. In the terminal, the saved wrapper follows the same rule. Inspect `artifact_wrapper_csp` in [output.rs](../../crates/biorouter-cli/src/session/output.rs) and verify that the policy attribute still has balanced quotes.

Maps use a local coordinate grid and scale. Use supplied markers and vector layers to convey the finding without remote map tiles.

## Related documentation

- [Launching the dev GUI from a shell without a TTY](launching-the-dev-gui.md) — how to get the real app in front of you to check a figure.
- [Debugging the dev GUI with agent-browser](agent-browser-debugging.md) — driving it over CDP once it is running.
- [Environment variables](../configuration/environment-variables.md) — `BIOROUTER_AUTOVIS_CDN` and `BIOROUTER_AUTOVIS_DEBUG`.
