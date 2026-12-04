# Biorouter website

The static site served at <https://biorouter.ucsf.edu/>. It is published from this folder as it is, with no build step, by [`.github/workflows/deploy-landing.yml`](../.github/workflows/deploy-landing.yml) on every push to `main` that touches `landing/`, `docs/website/` or that workflow, and once a day. The daily run is there for the one file the deploy adds to this folder, `provider-catalogs/baseten.json` (see below).

## Pages

| File | Page |
| ---- | ---- |
| `index.html` | Introduction: the model routing hub, the three principles, a Slack band and nine capability tiles |
| `download.html` | Download: the detected installer, every platform, five ways to use Biorouter, first steps, the command line and servers |
| `docs.html` | Documentation assembled from the tracked shell and sixteen fragments in `docs/website/` |
| `baam.html` | BAAM, the Biorouter AI Agent Marketplace: extensions, skills and workflows |
| `about.html` | About: the team, collaborators, inspirations and updates |
| `faq.html` | FAQ: cost and license, systems, models and subscriptions, privacy tiers, extensions and BAAM, help and citation |
| `local-models.html` | Guide: running a model on your own computer with Llama Server or Ollama, memory, what stays local and switching models |
| `mcp-client.html` | Guide: Biorouter as an MCP client, its built-in extensions, BAAM, your own MCP server, skills, permission modes and privacy tiers |
| `browser-access.html` | Guide: `biorouter serve`, an SSH tunnel, an HTTPS reverse proxy, JupyterHub, what works in a browser, access and updates |
| `knowledge-bases.html` | Guide: knowledge bases, their formats, sources, credibility grades, the graph, lint, export and merge, and privacy |
| `r-and-python.html` | Guide: gptr in an open R session, scripts in a working folder, Jupyter AI and JupyterHub, skills, knowledge bases and workflows |
| `intro.html`, `skills.html` | Redirects kept for old links (to `index.html` and `baam.html`) |
| `404.html` | What GitHub Pages serves at any missing address; its links and assets are root-absolute because it can be served at any depth |

## Shared files

- `site.css`: every design token, light and dark (they mirror the desktop app's Parchment theme in both modes; the page follows the visitor's system setting with no toggle, owner ruling 2026-12-03), and the shared parts: header with the Slack invite, footer, buttons, text links, section rules, privacy pills, tables, artifact frames, and the grid of animation tiles with captions (`.features`, and `.features-5` for five).
- `site.js`: header state, mobile menu, reveal on scroll, copy buttons, the release version (`data-version` slots refreshed from the GitHub releases API), and the artifact registry.
- `home.css`, `download.css`, `about.css`, `docs.css`, `baam.css`: one stylesheet per page. `guides.css` is shared by the six guide pages (the FAQ and the five guides in the Pages table). Every page's footer lists the six in its Guides column, `404.html`'s with root-absolute links and `docs.html`'s from `docs/website/shell.html`, so a new guide goes in each footer as well as in `scripts/seo-pages.mjs` and `llms.txt`.
- `art/<name>.js` and `art/<name>.css`: the small animations. Each registers with `BR.art('<name>', mount)` and fills a `<div data-art="<name>">`, and the page that shows it loads both files (`check-consistency.mjs` checks the pairing). `site.js` starts it when it is on screen and stops it when it leaves, and each one draws a still frame when the visitor asks for reduced motion. The Download page's five `access-*` tiles show the ways to use Biorouter; `scripts/access-tiles.browser.test.mjs` holds them to one mount each, no leftover timers and a still final frame.
- `icon.svg`, `icon-transparent.svg`, `icon.png`: the BR mark. Do not edit them; `scripts/check-brand-consistency.sh` compares them with the app's copies. `icon-transparent-dark.svg` is the website's own dark copy of `icon-transparent.svg`, with the navy B swapped for the app's dark mark teal (`#18a3ac`); `site.css` shows it in place of every `icon-transparent.svg` image in a dark scheme. If the mark changes, copy `icon-transparent.svg` again and swap the same two fills.
- `registry.json`: the marketplace catalog, generated from `baam.html`'s static cards. The app compiles it in.
- `credits.json`: what every BAAM item borrowed and who made it, generated with `registry.json` from the catalogs in `catalog/`. The BAAM detail panels read it.
- `provider-catalogs/baseten.json`: Baseten's models and prices, which the app reads with no key. It is not in this folder in git. The deploy builds it from Baseten's model list with `scripts/build-provider-catalog.mjs` and publishes it with the site, or publishes the live copy again when that build fails. See [the Baseten provider reference](../docs/providers/baseten.md).
- `marketplace-search.js`: the BAAM search matcher, shared with a Rust test. Leave its formatting alone.
- `shared.css`, `theme.js`, `app-mockups.css`, `app-mockups.js`: the previous design's files. No page loads them now; `video/reel` still does, and `scripts/check-consistency.mjs` reads `app-mockups.js`.

## Rules the checks enforce

- **BAAM.** `baam.html`'s static cards and the catalogs in `catalog/` are the input of `scripts/build-registry.mjs`, which writes five files: `registry.json`, `credits.json`, their two copies in the desktop app and the Rust privacy list. After any card or catalog change run `node landing/scripts/write-credits.mjs`, which writes the credit line under every card, the curator lines and each skill card's version and licence, then `node landing/scripts/build-registry.mjs`; either one's `--check` fails when the committed files differ from what it writes. The browser tests in `scripts/baam-privacy-facet.test.mjs`, `scripts/baam-search.test.mjs` and `scripts/baam-credits.browser.test.mjs` hold the rendered page to the same contract, the last one its credit lines, curator lines and Provenance and credits rows. [Provenance and credits](../docs/extensions/provenance.md) describes the credit record.
- **Docs.** Edit the sources in [`docs/website/`](../docs/website/README.md), then run `node landing/scripts/assemble-docs.mjs` from the repository root. Do not hand edit `docs.html`. `scripts/check-docs-privacy.mjs` reads the "Extension agents in the marketplace" table, and `../scripts/check-crew-manual.mjs` reads the Crew page and the browser table. Both match markup byte for byte.
- **Local models.** `local-models.html` lists the Llama Server catalog "as of" a month and names the Ollama models to pull. `check-consistency.mjs` without `--check`, which the release's landing phase runs, compares both with `MODEL_CATALOG` and `OLLAMA_RECOMMENDED_MODELS`, so a catalog change stops that phase until the guide lists the same models; change its month then too. The Ollama minimum version on that page is not checked; update it with `docs/providers/ollama/`.
- **Versions.** `scripts/release.sh` rewrites the version in `index.html`, `download.html` and `docs.html` only, and expects `about.html`'s `news-list` to start with the new release. That list holds the newest five rows, so adding a row means moving the oldest one into `.news-list-earlier`; `check-consistency.mjs` counts the five. A row's date is the day GitHub shows for the release (UTC), the same day the Download page shows.

## Search and link previews

- **The SEO block.** Every page head carries a block between `<!-- SEO:BEGIN ... -->` and `<!-- SEO:END -->`, right after the viewport meta: the title, the meta description, the canonical URL, the Open Graph and Twitter card tags, and one JSON-LD script (the home page's WebSite, Organization and SoftwareApplication; a Home to page BreadcrumbList elsewhere). Redirect pages carry only a canonical to their target, and `404.html` says noindex. `scripts/build-seo.mjs` writes the blocks, and for `docs.html` it writes `docs/website/shell.html` and reassembles the page. Do not edit a block by hand.
- **The manifest.** `scripts/seo-pages.mjs` lists every page with its canonical URL, title, description, breadcrumb name and whether the sitemap lists it. Change a title or description there, then run `node landing/scripts/build-seo.mjs`; its `--check` fails when a block is missing or stale. A new page needs an entry, or the checker fails. Titles stay under about 60 characters and name Biorouter, descriptions run 110 to 160 characters, and neither carries a version number or a count, because no release step rewrites them.
- **The checker.** `node landing/scripts/check-seo.mjs` reads the published files the way crawlers do: one title, description and canonical per indexed page, a self-referencing canonical, unique titles and descriptions, `og:url` equal to the canonical, an `og:image` that exists at its stated size and under its byte budget, JSON-LD that parses and avoids retired or unsupported types (FAQPage, HowTo, SearchAction, ratings, reviews, `softwareVersion`), `@id` references that name a node in the same script, breadcrumbs that name real pages, redirect canonicals that match their targets, a `404.html` whose links and assets are all root-absolute, `robots.txt` with its Sitemap line, and `llms.txt` links that resolve. `scripts/check-seo.test.mjs` breaks each rule once to show the checker fails. The deploy runs all three.
- **The sitemap.** `sitemap.xml` is not committed. The deploy writes it with `node landing/scripts/build-seo.mjs --sitemap landing/sitemap.xml`, with each page's `<lastmod>` taken from the last commit of its source files, and `robots.txt` points to it. `llms.txt` is a plain list of the main pages for language models and agents.
- **The link preview image.** `assets/og/biorouter-card.png` (1200 by 630) is rendered from `assets/og/og-card.html` by `node landing/scripts/render-og-card.mjs`, which runs Google Chrome headless (set `OG_CARD_CHROME` to a Chrome or Chromium binary off macOS). CI does not render it; after editing the card, render it, look at it, and commit both files.

## Look rules

These keep the site on the desktop app's scale. `node --test landing/scripts/look-rules.test.mjs` reads the stylesheets and fails on a size, weight, tracking, control height, easing or `--faint` use that breaks them (the pre-redesign stylesheets show 307 violations). A new shared rule goes in `site.css` rather than in a page.

- **Sizes** come from the `--fs-*` tokens in `site.css`: 12, 13, 14, 16, 17 and 24, plus two clamps for titles. A page stylesheet never writes a pixel size. Code is `--fs-sm`, and `--fs-xs` inside a table.
- **Weights** are 400, and 700 only for `strong` in the docs. Arial draws nothing between, so never write 500 or 600. Inter 600 sets the wordmark and nothing else.
- **Controls** are `--h-control` (32px) for small actions and `--h-cta` (40px) for the one call to action of a view. The 44px menu button is a touch target.
- **Ink**: small text uses `--subtle`. `--faint` is for the quiet second line of a large headline and for disabled rows.
- **Fills before lines** (owner message 13): a card, field, button, chip, note or diagram box rests on the subtle fill, `--fill`, with a transparent 1px edge, and steps to `--fill-strong` under the pointer, as the app does. A chip or field inside a filled box rests on the page ground (`--paper`), because a fill never sits on a fill. The art frame is the app's window on the page with a soft shadow (white in light, the dark page ground with a faint light ring in dark), and what the animations draw inside it follows the app. Lines stay as section rules, table rules, the dividers between list rows, a band's edge, the coral rails and focus edges, and on floating surfaces (the menus, pickers and dialogs the animations draw keep a hairline and a shadow). Crew's own composer and fields keep the outline the Crew view still draws. The composer card the animations draw (hub, wall, skills) is the one box the fill rule does not reach (owner message 17, R-32): the page ground with the app's resting hairline (`--line-composer`, `--border-subtle` at 60%), its edge turning coral where the animation shows the box focused, and what sits in it, the idle Send, on `--fill`. A drawn border together with a radius fails the guard.
- **Nothing moves under the pointer.** A BAAM row's GitHub link, download button and chevron sit on the name's line, so an open row grows downward and the chevron just pressed stays where it was (below 861px the chevron is pinned there and the other two sit in the tag row). In the animations, a composer's model chip keeps its name and ellipsizes it, as the app's chip does, and drops the + before it drops the name, and a tool row is one line that ends in an ellipsis with its chevron after it, never a wrapped "Ran" over the extension's name. `node --test landing/scripts/layout-stability.browser.test.mjs` measures all three in Chromium.
- **Light and dark** (owner ruling, 2026-12-03, replacing the September 2026 rule that the site is light only): the page follows `prefers-color-scheme` and has no toggle. Every colour in a stylesheet or an animation is a token, so the dark block in `site.css` repaints the whole site; a value with no app counterpart keeps its role and passes the same contrast as in light. A stylesheet writes a colour only as a token's value: in `site.css`'s `:root` blocks, or as a token its own file restates in an `@media (prefers-color-scheme: dark)` block (the avatars in `about.css`, Crew's person chips, the knowledge graph's hues). Text on coral uses `--on-coral` and text on ink uses `--on-ink`, never `--paper`. `look-rules.test.mjs` holds every text token to WCAG AA on its grounds in both schemes (4.5:1 for text, 3:1 for large text, rails and status dots, and 4.5:1 for `--faint` in dark, where the animations set small words in it). It also fails on a colour written anywhere else (a rule, an inline style, an SVG fill, an animation's markup) and on a `theme-color` meta that is not the page ground. `fill-rules.browser.test.mjs` opens every page in dark, each docs page read from the docs nav, and fails on a light box. It reads background colours only; text and SVG colours are held by the literal colour check.
- **Motion** uses `--dur-*` with `--ease`. Reveals take 525ms and travel 8px.
- **Headlines**: one two-tone headline per page, the first. Slack stays in the header of every page and in one community band.

## Writing for the site

Spell the product Biorouter and the marketplace BAAM. Keep sentences short and plain, with no dashes as punctuation and no marketing words. Do not name model versions outside the docs.

## Local preview

```bash
python3 -m http.server 8080
```

Then open <http://localhost:8080/>.
