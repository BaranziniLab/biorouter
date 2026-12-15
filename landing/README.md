# Biorouter website

The static site served at <https://biorouter.ucsf.edu/>. It is published from this folder, with no build step for the pages, by [`.github/workflows/deploy-landing.yml`](../.github/workflows/deploy-landing.yml) on every push to `main` that touches `landing/`, `docs/website/` or that workflow, and once a day. The daily run is there for the one file the deploy adds to this folder, `provider-catalogs/baseten.json` (see below). Only the files on an explicit list are published, not the whole folder (see "What is published" below).

GitHub Pages sometimes refuses a deploy with "Deployment failed, try again later." even though nothing is wrong. The workflow then starts a fresh run of itself ten minutes later, at most twice, and that run deploys the newest `main`. Do not use "Re-run failed jobs" on a failed deploy: the rerun uploads a second site artifact into the same run and always fails. To deploy by hand, use Actions, Deploy landing site, Run workflow, and leave `retry_attempt` at 0.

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

- `site.css` sets the shared type, colour, spacing, shapes and motion. It styles the header, Slack invite, footer, buttons, links, section rules, privacy pills, figure frames and caption grids. Put shared rules here. Use `home.css`, `download.css`, `about.css`, `docs.css` or `baam.css` for a single page and `guides.css` for the FAQ and five guides.
- `site.js` handles the mobile menu, header state, reveals, `data-copy` buttons and figure registration. It refreshes only `data-version=""` and `data-version="v"` from GitHub Releases. BAAM cards carry their own versions. `BR.setNumber` keeps digits tabular and punctuation proportional.
- Load `site-tables.css` after `site.css` and `site-tables.js` after `site.js`, before the page scripts. `BR.tables` gives pages file actions, link arrows, accessible Details buttons and command blocks with Copy. Overflowing commands become keyboard scroll regions. Remeasure after content changes and font loading.
- The header and footer link home with `aria-label="Biorouter home"`. Their marks are `brand-header.svg` (24 by 30) and `brand-footer.svg` (23 by 26). Both follow the colour scheme. Keep the Slack invite in every header and one community band on Home.
- The Guides column in every footer lists the FAQ and the five guides. Add a guide to each footer, `scripts/seo-pages.mjs` and `llms.txt`. Use root-absolute links in `404.html` and edit the docs footer in `docs/website/shell.html`.
- The app shares `icon.svg`, `icon-transparent.svg` and `icon.png` with the site. `../scripts/check-brand-consistency.sh` compares the copies. `site.css` swaps `icon-transparent.svg` for `icon-transparent-dark.svg` in dark mode. When the shared mark changes, refresh that dark copy too, replacing the two navy fills with teal (`#18a3ac`).
- `registry.json`: the marketplace catalog, generated from `baam.html`'s static cards. The app compiles it in.
- `credits.json`: what every BAAM item borrowed and who made it, generated with `registry.json` from the catalogs in `catalog/`. The BAAM detail panels read it.
- `declarations.json`: item data a released app acts on and `registry.json` cannot hold, generated with `registry.json` from the catalogs in `catalog/`. The app fetches it; no page reads it. See [Declarations](../docs/extensions/baam-catalog.md#declarations).
- `provider-catalogs/baseten.json`: Baseten's models and prices, which the app reads with no key. It is not in this folder in git. The deploy builds it from Baseten's model list with `scripts/build-provider-catalog.mjs` and publishes it with the site, or publishes the live copy again when that build fails. See [the Baseten provider reference](../docs/providers/baseten.md).
- `marketplace-search.js`: the BAAM search matcher, shared with a Rust test. Leave its formatting alone.
- `video/reel` still loads `shared.css`, `theme.js`, `app-mockups.css` and `app-mockups.js`. They stay out of the published site. `scripts/check-consistency.mjs` compares the reel's navigation with the desktop sidebar, including access to session history.

## Tables and file actions

- **Download.** Keep the eight platform rows in `download.html` usable without JavaScript. Each `tr[data-row]` names the platform, download and installation steps. On `br:version`, `download.js` uses the release assets to update the recommendation, file links, sizes, labels and copied commands. Hide an optional file only after the release confirms it is absent.
- **Docs.** The getting started page links to `download.html#platforms` for the files. The shell builds its search index before `docs.js` adds table labels and Copy buttons. Preserve row headers and cell associations. At 640px and below, tables with three or more columns stack with labels and two-column tables keep their pairs.
- **BAAM.** Keep each static card's links, versions and credits intact for the catalog generator. `baam.js` enhances the actions in place. Expanding a row must leave its Details control under the pointer. At 860px and below, keep Details beside the name and move file and repository actions beside the tags. At 640px and below, let those actions sit below the tags.

## Figures

Home loads thirteen figures and Download loads five `access-*` figures. Each `data-art` name needs an `art/<name>.css` and `art/<name>.js` pair on that page. The script registers `BR.art('<name>', mount)`. `site.js` calls `mount` once per frame and calls its `start` and `stop` methods as visibility crosses 20%. Clear timers on stop. With `api.reduced`, render a finished frame without scheduling motion. Remeasure text and routes on resize and when fonts settle.

- `art/federate.js` shows a method travelling to each site while records stay in place. A copy fades in at its destination. The cycle lasts 13.5 seconds and the reduced motion frame shows the completed workflow.
- `art/wall.js` keeps its privacy control usable with the keyboard, mouse and touch even with reduced motion. Model names and tool rows stay on one line. Drop secondary controls before shortening a name, then use an ellipsis and keep the chevron visible.
- `art/biomed.js` reads extension and skill counts from `registry.json`. When the catalog changes, update its offline `FALLBACK` counts too.
- The hub, browser and Jupyter figures draw their own small marks inline. The federated workflow uses the shared transparent icon. Illustrated controls and commands show app behaviour without running commands.

## Rules the checks enforce

- **BAAM.** `baam.html`'s static cards and the catalogs in `catalog/` are the input of `scripts/build-registry.mjs`, which writes six files: `registry.json`, `credits.json`, `declarations.json`, the desktop app's copies of the first two and the Rust privacy list. After any card or catalog change run `node landing/scripts/write-credits.mjs`, which writes the credit line under every card, the curator lines and each skill card's version and licence, then `node landing/scripts/build-registry.mjs`; either one's `--check` fails when the committed files differ from what it writes. The browser tests in `scripts/baam-privacy-facet.test.mjs`, `scripts/baam-search.test.mjs` and `scripts/baam-credits.browser.test.mjs` hold the rendered page to the same contract, the last one its credit lines, curator lines and Provenance and credits rows. [Provenance and credits](../docs/extensions/provenance.md) describes the credit record.
- **Docs.** Edit the sources in [`docs/website/`](../docs/website/README.md), then run `node landing/scripts/assemble-docs.mjs` from the repository root. Do not hand edit `docs.html`. `scripts/check-docs-privacy.mjs` reads the "Extension agents in the marketplace" table, and `../scripts/check-crew-manual.mjs` reads the Crew page and the browser table. Both match markup byte for byte.
- **Local models.** `local-models.html` lists the Llama Server catalog "as of" a month and names the Ollama models to pull. `check-consistency.mjs` without `--check`, which the release's landing phase runs, compares both with `MODEL_CATALOG` and `OLLAMA_RECOMMENDED_MODELS`, so a catalog change stops that phase until the guide lists the same models; change its month then too. The Ollama minimum version on that page is not checked; update it with `docs/providers/ollama/`.
- **Versions.** Before running `scripts/release.sh landing <version>`, add the release to `about.html` and `assets/landing-site-content.md`. Run this step only for a published release. Use the UTC date GitHub shows for the release. Keep the newest five entries in `.news-list` and move older entries to `.news-list-earlier`. The release step updates the Home and Download versions and the content reference, assembles Docs and runs the full consistency check.

## Search and link previews

- **The SEO block.** Every page head carries a block between `<!-- SEO:BEGIN ... -->` and `<!-- SEO:END -->`, right after the viewport meta: the title, the meta description, the canonical URL, the Open Graph and Twitter card tags, and one JSON-LD script (the home page's WebSite, Organization and SoftwareApplication; a Home to page BreadcrumbList elsewhere). Redirect pages carry only a canonical to their target, and `404.html` says noindex. `scripts/build-seo.mjs` writes the blocks, and for `docs.html` it writes `docs/website/shell.html` and reassembles the page. Do not edit a block by hand.
- **The manifest.** `scripts/seo-pages.mjs` lists every page with its canonical URL, title, description, breadcrumb name and whether the sitemap lists it. Change a title or description there, then run `node landing/scripts/build-seo.mjs`; its `--check` fails when a block is missing or stale. A new page needs an entry, or the checker fails. Titles stay under about 60 characters and name Biorouter, descriptions run 110 to 160 characters, and neither carries a version number or a count, because no release step rewrites them.
- **The checker.** `node landing/scripts/check-seo.mjs` reads the published files the way crawlers do: one title, description and canonical per indexed page, a self-referencing canonical, unique titles and descriptions, `og:url` equal to the canonical, an `og:image` that exists at its stated size and under its byte budget, JSON-LD that parses and avoids retired or unsupported types (FAQPage, HowTo, SearchAction, ratings, reviews, `softwareVersion`), `@id` references that name a node in the same script, breadcrumbs that name real pages, redirect canonicals that match their targets, a `404.html` whose links and assets are all root-absolute, `robots.txt` with its Sitemap line, and `llms.txt` links that resolve. `scripts/check-seo.test.mjs` breaks each rule once to show the checker fails. The deploy runs all three.
- **The sitemap.** `sitemap.xml` is not committed. The deploy writes it with `node landing/scripts/build-seo.mjs --sitemap landing/sitemap.xml`, with each page's `<lastmod>` taken from the last commit of its source files, and `robots.txt` points to it. `llms.txt` is a plain list of the main pages for language models and agents.
- **What is published.** The deploy writes `sitemap.xml` and the Baseten feed into this folder, then `node landing/scripts/build-pages-artifact.mjs <folder>` copies only the files on its list into a staging folder, prints them, and fails if the staging folder holds an excluded name or folder or lacks a listed file; GitHub Pages publishes that folder. The list is every page in `scripts/seo-pages.mjs`, the stylesheets, scripts, `art/` pairs, icons and `assets/` files the site uses, `robots.txt`, `llms.txt`, `sitemap.xml`, `registry.json`, `credits.json`, `declarations.json`, `provider-catalogs/baseten.json` when the deploy produced it, and `CNAME`. Never published: any `.md` file (this README, `MIGRATION.md`, `AGENTS.md`, `CLAUDE.md`, working notes), `.mjs` and `.sh` files, `scripts/`, `catalog/`, `docs/`, `video/`, `withdrawn-cards/`, `assets/og/og-card.html`, `.gitignore` and `.DS_Store`. A new file the site needs goes on the list (`KEEP`) in the pull request that adds it; `--check`, which runs on every pull request, fails on a tracked file that is neither on the list, excluded nor listed as not published with a reason, and on any file a published page, stylesheet, script or `llms.txt` loads or links that is not on the list. `scripts/build-pages-artifact.test.mjs` breaks each rule once to show the script fails. The upload drops names that start with a dot, so a file under `.well-known/` would also need the upload's `include-hidden-files` input.
- **The link preview image.** `assets/og/biorouter-card.png` (1200 by 630) is rendered from `assets/og/og-card.html` by `node landing/scripts/render-og-card.mjs`, which runs Google Chrome headless (set `OG_CARD_CHROME` to a Chrome or Chromium binary off macOS). CI does not render it; after editing the card, render it, look at it, and commit both files.

## Look rules

- **Fonts.** `site.css` imports `assets/fonts/Field.css`. Schibsted Grotesk sets body text and controls, Source Serif 4 sets titles and JetBrains Mono sets code and terminal text. The variable WOFF2 subsets live in `assets/fonts/files/` with licences in `assets/fonts/licenses/`. Preload the two regular Latin text and title fonts with `crossorigin`. Keep `FIELD_FONTS` in `scripts/build-pages-artifact.mjs` in sync with these files.
- **Type.** Use the `--fs-*` tokens for 12, 13, 14, 15, 16, 17, 18 and 26px. Titles scale from 28 to 40px and display text from 40 to 64px. Keep two-tone text to the first headline. Use 400 for regular text and 700 for strong emphasis. `FIELD_WEIGHTS` in `scripts/look-rules.test.mjs` lists the specific selectors that use 500 or 600, including table labels, file actions and terminal accents. The shared card heading in `site.css` uses 500.
- **Shapes.** Use 2px corners for inner details, 4px for controls, 6px for cards and menus, and 10px for frames. Rails are square. Window controls, graph nodes and status dots can be round. Small actions use `--h-control` (32px), primary actions `--h-cta` (40px). Keep the designated touch targets at 44px.
- **Light and dark.** Follow `prefers-color-scheme`. Define colours as tokens in `site.css` or as local tokens with matching dark values. Use tokens in SVGs and figure scripts too. Each page's theme colours match its backgrounds. Small secondary text uses `--subtle`. Reserve `--faint` for the soft line of large headings and disabled states. Use `--on-coral` on coral and `--on-ink` on ink. Check both schemes for WCAG AA contrast. The tests require 4.5 to 1 for regular text and 3 to 1 for large text, rails and status dots.
- **Surfaces.** Rest cards and fields on `--fill`, increase to `--fill-strong` on hover, and use `--paper` inside a filled surface. Reserve visible edges for rules, focus, rails, file actions and floating surfaces. Figure frames use a shadow. Preserve visible boundaries in forced colours.
- **Link arrows.** Draw the arrow after a link with an empty `<span class="tl-arrow" aria-hidden="true"></span>`. It points right, `tl-arrow--out` points up and right for another site and `tl-arrow--up` points up the page. Never type it, or any other character that phones draw as an emoji. `scripts/no-emoji.test.mjs` fails when one comes back.
- **Composers.** Use `--paper` with a one-pixel `--line-composer` edge that turns coral on focus without moving the contents. The idle Send arrow is muted on a transparent background and the active button uses `--on-coral` on coral. Crew retains its outlined fields and filled idle button. Jupyter's idle arrow sits on paper.
- **Motion.** Use `--ease` with `--dur-fast`, `--dur-menu`, `--dur-med` or `--dur-slow` (125, 175, 300 or 525ms). Only content below the first screen reveals over 525ms and 8px. Honour reduced motion in scripts and styles.
- **First paint.** Copy the head script that sets `js` before the stylesheets and clears it on load if `site.js` failed. The menu and docs remain available without scripts. Reserve space for Home's news line and show the first docs section while the requested section loads.

## Checking changes

Run these from the repository root. The browser suites use Playwright from `ui/desktop` and need Chromium installed.

```bash
node landing/scripts/check-consistency.mjs
node landing/scripts/assemble-docs.mjs --check
node landing/scripts/build-pages-artifact.mjs --check
node --test --test-concurrency=1 landing/scripts/look-rules.test.mjs \
  landing/scripts/no-emoji.test.mjs \
  landing/scripts/fill-rules.browser.test.mjs \
  landing/scripts/layout-stability.browser.test.mjs \
  landing/scripts/access-tiles.browser.test.mjs
```

The full consistency check covers art pairs, app labels, commands and catalog references. Adding `--check` to `check-consistency.mjs` runs only the privacy checks. The look and fill suites check tokens, contrast, outlines and both colour schemes. Layout tests cover delayed scripts, small screens, file actions and keyboard access. The access tests check timer cleanup, still frames, workflow timing, the privacy control and registry counts.

## Writing for the site

Spell the product Biorouter and the marketplace BAAM. Keep sentences short and plain, with no dashes as punctuation and no marketing words. Do not name model versions outside the docs.

## Local preview

From the repository root, run

```bash
python3 -m http.server --directory landing 8080
```

Then open <http://localhost:8080/>.
