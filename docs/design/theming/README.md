# Theming

Biorouter ships Parchment, Alma Mater and Roche Limit. The family choice is
independent of light and dark mode. Parchment and Roche Limit share the same
neutral colors. Alma Mater uses a cool gray frame in light mode and navy panels
in dark mode. The [design system](../../../design.md) covers shared layout and
interaction rules.

## Documents

| Document | What it covers |
|---|---|
| [Theme system architecture](theme-system-architecture.md) | Definition files, generated outputs and contrast checks |
| [Alma Mater theme tokens](alma-mater-theme-tokens.md) | UCSF colors, type, rail variants and accessibility adjustments |
| [Roche Limit theme tokens](roche-limit-theme.md) | Orange accent and the warm neutrals shared with Parchment |

## Interactive studios

These historical studies predate the December 2026 redesign. They are self-contained HTML pages that render themes on real BioRouter chrome. **They need a
browser to be useful** — open them locally; they are not readable as source.

| File | What it is |
|---|---|
| `theme-system-explorer.html` | "One interface. Four colour environments." — how the token layers and theme axes fit together across both shipped families, showing Parchment and Alma Mater in light and dark modes. |
| `alma-mater-theme-studio.html` | The Alma Mater studio: renders the token set on real BioRouter chrome in light and dark, and carries the accent picker used to compare options while the accent was being chosen. |
| `alma-mater-light-theme-studio.html` | A deeper exploration of Alma Mater's light variant (UCSF Teal). |
| `roche-limit-theme-studio.html` | The **Roche Limit** studio — a white page, recessed grey panels, and one bright orange doing all the signalling. Family id `roche-limit`, light + dark, 59 × 2 tokens, 164/164 contrast pairs at AA. The page still carries the *awaiting approval* framing it was written with; the family was approved and shipped on 2026-07-18, and [its token reference](roche-limit-theme.md) is the current authority. |

## Related documentation

- [Biorouter Design System](../../../design.md) — the parent design system that these themes
  re-colour, and the register of the numbered `D-NN` decisions the token reference cites.
- [UI overhaul execution status](../ui-overhaul/execution-status.md) — records the sweep that
  verified light + dark × Parchment + Alma Mater through the real persistence path.
- [BioRouter logo and wordmark specification](../branding/logo-and-wordmark-spec.md) — the brand
  assets that sit alongside these palettes, including their own colour tokens.
- [UI cohesion redesign](../ui-overhaul/ui-cohesion-redesign.md) — the structural counterpart:
  the markdown layer, preview panel, terminal and floating surfaces these tokens are applied to.
- [Design](../README.md) — the parent folder index, and the boot-splash studio that paints the
  brand mark before any of these tokens exist as runtime custom properties.
