# A2UI: interactive answers

This folder holds how A2UI works for the person reading an answer. A2UI is Biorouter's built-in
extension for answers you can use, not only read: a table to sort, a chart to explore, a question
with answers to press, a form to fill, and controls that move a chart. The agent writes a view in
its answer, and Biorouter draws it locally from the embedded
[catalog](../../crates/biorouter-mcp/src/a2ui/catalog.json), with no remote service. The same
extension draws full figures and reports. Writing views and the figure kinds are covered in
[interactive answers with A2UI](../extensions/built-in/auto-visualiser.md), and kind `plot` in
[plot figures](../extensions/built-in/plot-figures.md).

## Documents

| Document | What it covers |
| --- | --- |
| [Asking with questions, forms and controls](asking.md) | `Question`, `Form` and `Controls` and their limits, how you answer in the desktop app, answers above the message box, a question the agent waits for, Skip and canceled questions, who can answer on each surface, questions from other extensions, and the terminal and ACP prompts. |

## Where neighboring topics live

| Page | What it holds instead |
| --- | --- |
| [Interactive answers with A2UI](../extensions/built-in/auto-visualiser.md) | The extension's reference: Express, the component catalog, the figure tools and kinds, and changing how a figure looks. |
| [Plot figures](../extensions/built-in/plot-figures.md) | The reference for kind `plot`, the kind most figures use. |
| [ACP integration](../integrations/acp.md) | How an ACP client receives A2UI views. |

## Related documentation

- [Interactive answers with A2UI](../extensions/built-in/auto-visualiser.md): writing views and drawing figures.
- [Command reference](../cli/command-reference.md): the terminal's questions in `biorouter session`.
- [Documentation index](../README.md): the rest of Biorouter's documentation by topic.
