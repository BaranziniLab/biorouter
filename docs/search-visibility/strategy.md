# Search visibility strategy

> **What this is.** The decided plan for making biorouter.ucsf.edu, and Biorouter's presence beyond it, findable by search engines and AI answer engines, written as decisions with reasons, including what was deliberately left out and why.
> **Status:** Current. Decided on 2026-12-03. The on-site technical and content work was built and committed on 2026-12-03 (see [what shipped](#what-shipped)) and lands with [pull request #621](https://github.com/BaranziniLab/biorouter/pull/621); [measurement](measurement.md#after-live-pending) records when it reached the live site. A few items wait on the owner or on evidence (see [deferred, with reasons](#deferred-with-reasons)), and every off-site action waits for the owner's approval in the [owner checklist](owner-checklist.md).
> **Audience:** maintainers of the website (`landing/` and `docs/website/`) and anyone who writes about Biorouter in public.

The aim is simple to state. A researcher who searches for an open-source AI agent for biomedical work, a desktop app for local models, an MCP client, or a way to run an agent in a browser behind JupyterHub should find Biorouter, and an AI assistant asked the same question should be able to find and quote accurate pages about it. The research found that Google treats visibility in its AI answers as ordinary SEO (G1-05) and that the other answer engines rely on their own crawlers and on ordinary search indexes (G5-02 to G5-04, G5-18), so the plan is ordinary SEO done carefully, plus pages that answer real questions honestly. Claim identifiers such as G1-05 refer to the [research report](research-report.md), which gives each finding's verdict and source.

The site is a static GitHub Pages site. Its source is [`landing/`](../../landing/README.md), its documentation page is assembled from [`docs/website/`](../website/README.md) by `landing/scripts/assemble-docs.mjs`, and `.github/workflows/deploy-landing.yml` publishes it. GitHub Pages serves files as they are, which rules out server redirects and custom response headers (G4-15, partly supported), so every decision below works inside static HTML.

## Principles

1. **People first.** Every page exists because a person asked its question, and every fact on it traces to the repository's own documentation (G2-01, G2-03).
2. **One URL per page, one page per question.** Duplicate URLs get a canonical; adjacent sub-questions become sections of one page, not more pages (G4-02, G1-08).
3. **The same content for everyone.** Nothing is hidden from crawlers or shown only to them (G2-05).
4. **No hand-typed numbers.** A count or version on the site is computed from the catalog or the release at build or run time, or it is left out (M3-04).
5. **Measure before and after.** The baseline is in [measurement](measurement.md); a change that cannot be measured is not claimed as a gain.
6. **Off-site actions belong to the owner.** Anything posted under the lab's or a person's name, or done in an account, waits for an explicit approval.

## Technical decisions

### Let every crawler in, and point it at the sitemap

**Decision.** `landing/robots.txt` allows every user agent and declares `Sitemap: https://biorouter.ucsf.edu/sitemap.xml`. No crawler is disallowed, training-only ones included.

**Reason.** A missing robots.txt already means no restrictions (G4-05), but only a real file can carry the `Sitemap:` line. OpenAI and Perplexity document that their search crawlers must be allowed for a site to appear in their answers (G5-03, G5-04), and Anthropic says that blocking its search and user crawlers may reduce visibility in Claude (G5-02, M1-06). Blocking training-only tokens such as GPTBot or ClaudeBot would not change search visibility (G4-08); for an Apache 2.0 project whose documentation is public there is no reason to block them now, and the owner can revisit that as a policy choice.

### Generate the sitemap at deploy time, dated by git

**Decision.** The deploy writes `sitemap.xml` listing the canonical URL of every indexable page and nothing else. Each `lastmod` is the date of the last commit that touched the page's sources (for `docs.html`, its fragments in `docs/website/`). There is no `priority` or `changefreq`. Redirect stubs and the 404 page are left out.

**Reason.** Google and Bing read `lastmod` only when it is accurate and ignore the other two fields (G4-04), and Bing asks that `lastmod` be the real change date, not the time the sitemap was generated (M1-11, partly supported). A sitemap written by hand drifts; one computed from git does not. The deploy checkout needs the history for this, since a shallow clone would date every page to the latest commit.

### Give every page one canonical URL

**Decision.** Every indexable page carries a self-referential, absolute `rel=canonical`: `https://biorouter.ucsf.edu/` for the home page and `https://biorouter.ucsf.edu/<page>.html` for the others. `og:url`, the sitemap and the site's own links use the same form.

**Reason.** On 2026-12-03 both `/about` and `/about.html`, and both `/` and `/index.html`, returned 200 with no canonical (G4-01, G4-02). Google treats `rel=canonical` as a strong signal (G4-03), and on GitHub Pages, where one file answers both URLs and there are no server redirects, it is the one consolidation tool that applies. Links elsewhere, such as the README's extensionless `https://biorouter.ucsf.edu/download`, keep working and are consolidated by the canonical; new off-site text uses the canonical form.

### Keep the redirect stubs out of the index

**Decision.** `skills.html` (to `baam.html`) and `intro.html` (to the home page) keep their meta refresh with a delay of 0, gain a canonical pointing at their target, and stay out of the sitemap.

**Reason.** Google treats a 0-second meta refresh as a permanent redirect (G4-16), so old links keep working and pass their signals on. The canonical says the same thing as the redirect, and leaving the stubs out of the sitemap avoids listing URLs that are not meant to be indexed.

### Serve a custom 404 page that is never indexed

**Decision.** `landing/404.html` carries `<meta name="robots" content="noindex">` and links to the home, download, documentation and BAAM pages.

**Reason.** Unknown paths show GitHub's default page today (G4-01). GitHub Pages serves a `404.html` from the publishing root (G4-15), and since it cannot send an `X-Robots-Tag` header, the meta tag is the way to keep the page out of the index.

### One social card for every page

**Decision.** Every page carries `og:title`, `og:type`, `og:url` (equal to the canonical), `og:image`, `og:image:alt`, `og:description`, `og:site_name` ("Biorouter") and `twitter:card` set to `summary_large_image`. All pages share one 1200 by 630 card image addressed by an absolute https URL.

**Reason.** The site had no Open Graph or Twitter tags on 2026-12-03 (G4-01). The Open Graph protocol ([ogp.me](https://ogp.me/)) lists `og:title`, `og:type`, `og:image` and `og:url` as required, though that list was not re-verified in this research (G4-13); the card type and size are common platform guidance rather than verified specifications, which is why one plain card is enough. `og:site_name` also feeds Google's choice of site name (G3-05).

### Describe Biorouter in structured data, and claim nothing extra

**Decision.** The home page carries one JSON-LD `@graph` with three nodes:

- **WebSite**: `name` "Biorouter", `alternateName` "UCSF Biorouter", `url` `https://biorouter.ucsf.edu/`.
- **Organization**: the Baranzini Lab, with the lab's site as its `url`, `parentOrganization` the University of California, San Francisco, a logo of at least 112 by 112 pixels, and a `sameAs` link to the lab's GitHub organization.
- **SoftwareApplication**: name, description, category, operating systems (macOS, Windows, Linux), an offer at price 0, free access, the Apache 2.0 license, the download page and a `sameAs` link to the repository. No `aggregateRating`, no `review`, no `softwareVersion`.

Every other page carries a `BreadcrumbList` only. No page carries FAQPage, HowTo or SearchAction markup.

**Reason.** WebSite markup is the main signal for the site name, and without it a subdomain may be shown under the ucsf.edu name (G3-05); "UCSF Biorouter" is the README's own title, so it is the alternate name. Organization markup ties the lab to UCSF (G3-07). The SoftwareApplication rich result needs ratings or reviews (G3-01), which Biorouter does not collect, so the node is a description only and invents none (G3-02, M2-04). A version is left out because every structured data value must match the visible page (G3-02), while the visible version is filled in by a script that reads the GitHub releases API, and the major AI crawlers did not run JavaScript in the one study available (December 2024, G4-10). Breadcrumbs are cheap (G3-08). FAQ and HowTo rich results are retired (G3-03, G3-04), the sitelinks search box is gone (G3-06), and no markup is an AI lever on Google (G1-06).

### Generate each page's head block, and check the result offline

**Decision.** `landing/scripts/build-seo.mjs` writes a marked SEO block into each page's head (title, description, canonical, Open Graph, Twitter and JSON-LD) from one table of page data, and its `--check` mode fails CI when a page's block is out of date. `landing/scripts/check-seo.mjs` checks the built site offline: each indexable page has exactly one absolute, self-referential canonical; nothing but the 404 page says `noindex`; robots.txt and the sitemap agree; every sitemap URL is a file that exists; every JSON-LD block parses and has Google's required fields; structured data values appear in the visible text; and no forbidden type (FAQPage, HowTo, SearchAction, a rating or review) is present. Mutant tests (deliberately broken copies of the site) prove that each check can fail.

**Reason.** Coding agents and people both break canonicals and add `noindex` by accident (M2-13, anecdotal), and Google asks that AI-produced titles, descriptions and structured data be checked (G2-03, M2-01). No offline validator was found that reproduces Google's Rich Results Test (G3-13), so the project checks its own rules and runs Google's test and validator.schema.org by hand at milestones. Generating structured data from the same data as the visible text is the Google-backed part of the safe practices in M2-15. A check that has never been seen to fail proves nothing, hence the mutants.

### Write llms.txt last, and keep it small

**Decision.** A short hand-written `landing/llms.txt` lists the site's main pages with one line each. It is the lowest-priority item.

**Reason.** Google Search does not use llms.txt (G4-12), and no gain is documented for any engine (G5-05). The file costs minutes and helps an agent already on the site, so it ships, but it is never counted as a success.

### Remove the layout shifts; leave the console error for now

**Decision.** Stop the pages moving after their first paint. Every page's head sets the `js` class on the root element with one inline line before the stylesheets, instead of waiting for `site.js` at the end of the body; `docs.css` shows the first documentation page until the docs script marks one active; `home.css` keeps two lines of room for the home page's "New" line on narrow screens; and the reveal animations wait for a separate `reveals` class that `site.js` sets once it has marked what is already on screen. The same head line takes the `js` class back at the load event unless `site.js` has marked the page `site-ready`, so a `site.js` that fails to load leaves the no-script layout, with the menu written out, rather than a hidden menu behind a button that does nothing; `download.html` likewise shows its installer offer three seconds after the load event if `download.js` never ran. The console error that `index.html` and `download.html` log when the GitHub releases API refuses a request is deferred (see [deferred, with reasons](#deferred-with-reasons)).

**Reason.** In the baseline Lighthouse run (2026-12-04 UTC, see [measurement](measurement.md#lighthouse-scores)), cumulative layout shift was 0.424 on the about page (mobile) and 0.418 and 0.475 on the docs page (desktop and mobile), above the published 0.1 "good" threshold (G4-14, not re-verified). The baseline named the about page's `main` element and the docs page's community section, but the cause was one script: the `js` class arrived after the first paint, so a phone first painted the no-script layout, with the whole menu written out in a static header, and `main` then jumped up when the header became the compact bar. Lighthouse blamed a web font, which was wrong: the shift happened with fonts blocked and moved with `site.js`. The docs page had the same cause twice, since its no-script layout shows every page stacked. Best practices scored 96 on the home and download pages only because a request to `api.github.com/repos/BaranziniLab/biorouter/releases/latest` returned 403, which Lighthouse records as a console error. Google gives page experience no stated weight, so this is hygiene that every visitor sees, not a ranking lever. The results are in [measurement](measurement.md#layout-shift-before-and-after-the-fix).

## Content decisions

### Say what Biorouter is in the first lines

**Decision.** The home page's first lines say that Biorouter is free and open source, that anyone can use it, and that it works with local, institutional or commercial models.

**Reason.** Search summaries describe Biorouter as a UCSF project for institutional models and never say anyone can use it (M3-08). One study of 534 pages (Resoneo, published 2026-08; low confidence) found that ChatGPT's index keeps a title and about 200 characters of a page (M1-05), so the opening should carry the facts. Each fact is already in the README: the Apache 2.0 license, downloads for macOS, Windows and Linux, and the choice of local, institutional and commercial models.

### Write six guide pages, one per real question

**Decision.** Add six pages, each answering one question people search for and Biorouter does not yet rank for.

| Page | Question it answers | Grounded in | Query evidence |
|---|---|---|---|
| `faq.html` | What Biorouter is, what it costs, who can use it, which models and platforms it supports, and what its privacy settings do and do not do | [README](../../README.md), [privacy tiers](../security/privacy-tiers.md#what-shipped-and-what-did-not), [data privacy and PHI](../security/data-privacy-and-phi.md) | M3-08 |
| `local-models.html` | How to run a model on your own computer, with the bundled Llama Server (llama.cpp) or Ollama | [Llama Server](../providers/llama-server/README.md), [Ollama](../providers/ollama/README.md), [choosing a model provider](../getting-started/choosing-a-model-provider.md) | M3 queries 12 to 14 |
| `mcp-client.html` | Using Biorouter as an MCP client: extensions, the BAAM marketplace and skills | [extensions and skills guide](../extensions/extensions-and-skills-guide.md), [BAAM catalog](../extensions/baam-catalog.md) | M3 queries 17 to 20, 23, 24 |
| `browser-access.html` | Running Biorouter in a browser with `biorouter serve`, behind a reverse proxy or JupyterHub | [browser access](../deployment/browser-access.md) | M3-10, query 28 |
| `knowledge-bases.html` | Keeping an LLM-maintained knowledge base of papers and notes | [knowledge base](../knowledge-base/README.md), the README's "What you can do" table | M3-10, query 25 |
| `r-and-python.html` | Working in R and Python: the gptr extension for a live R session, the Jupyter AI persona, and R and Python skills | [Jupyter AI persona](../integrations/jupyter-ai-persona.md), [extension renames](../extensions/extension-renames.md) (gptr), the BAAM catalog | M3 query 9 |

Rules for every guide page: 700 to 1,500 words; the answer first, then detail; no version numbers; no count that is not computed from the catalog; statements about other tools only where they are plain facts (no rankings, no "better than"); every claim traced to the linked documentation; and a person reviews the page before it ships.

**Reason.** The query baseline found no Biorouter page for local models, JupyterHub, knowledge bases, MCP clients or R and Python agents (M3-03, M3-10). Google's fan-out guidance favours one complete page per topic over variants (G1-08), and doorway pages are spam (G2-05), so the answer is six pages, not sixty. The list of other tools that appear in those results was not verified (M3-07), which is why the pages make no comparisons.

### Later, if the owner chooses: one static page per documentation topic

**Decision.** Not built. A page per documentation topic, generated by `assemble-docs.mjs`, waits for the owner's choice of how it relates to `docs.html` (see [deferred, with reasons](#deferred-with-reasons)).

**Reason.** `docs.html` is one long page, so every topic shares one URL, one title and one description, and a page per topic would give each its own. The documentation and dark-mode work on `docs/website/` that this waited for was merged into this work's branch on 2026-12-03 (`eb798a670`), so what remains is the question of duplicates.

## Off-site decisions

Every off-site action needs the owner's approval, and each is spelled out with its steps and risks in the [owner checklist](owner-checklist.md), with ready text in [off-site drafts](offsite-drafts.md). In outline:

- **GitHub metadata.** Descriptions, topics, homepages and social previews for BaranziniLab/biorouter, biorouter-skills, biorouter-workflows, biorouter-models and the extension repositories, none of which has topics today (M4-01, M4-02).
- **README opening.** Two or three sentences that say what Biorouter is, that it is free and open source, and where it runs (M4-03).
- **A stale homepage.** Broccolito/biorouter-codegraph points at the old landing site, which returns 404 (M4-02, M4-09).
- **Lists and citation.** A pull request to awesome-mcp-clients (M4-04); a Zenodo DOI and `CITATION.cff` (M4-06).
- **University pages.** A lab news item and a request to the UCSF pages that already mention Biorouter (M4-08).
- **Webmaster accounts.** Google Search Console with HTML-file verification and the Search generative AI control left on include (G1-11, G4-07); Bing Webmaster Tools imported from Search Console, for its AI Performance report (M1-10); IndexNow (M1-11); a Brave Search check (M1-07).

## What shipped

Committed on the branch `claude/seo-geo-visibility-6fdde8` on 2026-12-03; [pull request #621](https://github.com/BaranziniLab/biorouter/pull/621) is the change that lands it on `main`. The live check is in [measurement](measurement.md#after-live-pending): until that section records a deploy date, read the live site as still showing the baseline.

| Change | Commit | What it does |
|---|---|---|
| SEO head layer | `a1d9e2e61` | `landing/scripts/seo-pages.mjs` holds each page's title, description, canonical, breadcrumb and social card; `build-seo.mjs` writes the marked head block into every page (and into `docs/website/shell.html`, reassembled into `docs.html`) and checks it with `--check`; `check-seo.mjs` and its mutant suite `check-seo.test.mjs` check what crawlers read. Adds `robots.txt`, `llms.txt`, the noindex `404.html`, the 1200 by 630 social card, canonicals on the two redirect stubs, and the deploy steps that run the checks and write `sitemap.xml` from git history. |
| Research and plan | `9cfeee4b9` | This folder: the research report, this strategy, the owner checklist, the off-site drafts and the baseline. |
| Guide pages and links | `c4c74e364` | The six guide pages in the table above, sharing `guides.css`; a Guides column in the footer of every page; links from the home, download and BAAM pages; a link to the gptr documentation site on gptr's BAAM entry; and a `check-consistency.mjs` rule that holds the local models guide to the model catalog. |
| Dark-mode head sync | `e98558553` | The guide pages and `404.html` carry the same two `theme-color` metas and dark icon link as the other pages, and the look rules and browser tests cover them in dark. It follows the merge of the documentation and dark-mode branch (`eb798a670`); the branch also merges the rule that a website only pull request runs no Rust (`a1866213c`). |
| Layout-shift fix | `c094291f9` | The early `js` class, the docs and home page rules and the `reveals` class described in [the layout shift decision](#remove-the-layout-shifts-leave-the-console-error-for-now), with new load-shift tests in `layout-stability.browser.test.mjs`. A later commit in the same pull request adds the load-event fallback that decision describes, for a `site.js` or `download.js` that never runs, with a browser test for each. |
| Home page opening | `c094291f9` | The hero now opens "Biorouter is free and open source, and anyone can use it. It works with local, institutional and commercial models in one place." A later commit in the same pull request links the acceptable use policy from the first sentence. |
| Checks on pull requests | The commit that records this table | `check-seo.test.mjs`, `build-seo.mjs --check` and `check-seo.mjs` run in the `Static checks` job of `.github/workflows/frontend.yml` on every pull request, not only in `deploy-landing.yml` after a merge, so a page that loses its canonical or a hand-edited block fails before it merges rather than stopping the deploy. |

## Deferred, with reasons

| Item | Why it waits |
|---|---|
| One static page per documentation topic | One URL per documentation section would let each rank on its own. But `docs.html` already holds every section on one URL, so the two would duplicate each other. The owner chooses between keeping `docs.html` as the single reader, making the per-topic pages canonical, or keeping both, with care that only one copy of each section is offered for indexing. |
| `llms-full.txt` | No engine's use of it was verified. Google Search does not use `llms.txt` either (G4-12), and no gain from it is documented for any engine (G5-05), so `llms-full.txt` would be one more generated file to keep current for no measured gain. |
| The console error on the home and download pages | `site.js` asks the GitHub releases API for the latest version, and when the API's rate limit is used up, as it is after repeated Lighthouse runs, the request gets 403 and the browser logs it. The page already falls back to the version written in its HTML, and script cannot stop the browser logging a refused request, so the fix is to stop calling the API from the page, which is a change to how the site learns the version. It was the same in the before and after trees of the local run. |
| 0.047 layout shift on `download.html` on a phone | `download.js` picks the offer for the visitor's platform (a second button, the "All platforms" link and an alternative line) after the first paint, and the release line moves down. It is under 0.1 and was there before; reserving room for it needs a design call for each platform. |
| Two low review notes | The home page says "free and open source" twice on its first screen, in the opening line and in the line under the buttons. On a phone, each guide page's lede and first paragraph say much the same thing one after the other. Both are low, so they wait for the owner's call on the copy. |

## Measurement

Success is measured, not assumed. The method and the baseline are in [measurement](measurement.md): Lighthouse before and after; `check-seo.mjs` on every pull request and deploy; a structured-data parse plus occasional manual runs of Google's Rich Results Test; the 33-query baseline re-run four to eight weeks after the deploy; and, once the property exists, Search Console's generative AI performance report and Insights card and Bing's AI Performance report. Progress means every indexable page reported as indexed, Biorouter appearing for some of the topics where it is absent today (local models, MCP clients, JupyterHub, knowledge bases), and first impressions and citations in the two webmaster reports.

## What was deliberately not done

| Not done | Why |
|---|---|
| FAQPage markup | FAQ rich results were retired for every site in May 2026 (G3-03), and Google needs no special markup for AI features (G1-06). The FAQ stays as visible text. |
| HowTo, SearchAction, ratings or reviews in markup | HowTo and the sitelinks search box are retired (G3-04, G3-06), and ratings would have to be invented (G3-01), which breaks Google's structured data rules (M2-04). |
| Doorway pages, bulk comparison pages, a page per query variant, templated pages per skill | Scaled content abuse and doorway abuse under Google's spam policies, however the pages are made (G1-08, G2-05, G5-12). Comparison pages would also need claims about other tools that were not verified (M3-07). |
| Seeding Reddit, forums or review sites; press releases with optimized links; paid links | Link spam and inauthentic mentions (G2-04, G5-11). The site is on a university domain, so it also hosts no third-party content placed for ranking (M2-05). |
| Version strings in metadata | Titles, descriptions and JSON-LD carry no version (as of 2026-12-03 the download and docs page descriptions both name one). Versions change every release, summaries already quote stale ones (M3-02), and the visible version is filled in by script that the major AI crawlers did not run in a December 2024 study (G4-10), so a static copy would contradict the page. |
| Counts not computed from the catalog | A search summary quoted a BAAM skill count that disagrees with the repository's own figures (M3-04). A count appears only if the build computes it from `landing/catalog/`. |
| Analytics such as Google Analytics 4 | The site has no analytics and none is proposed. Search Console and Bing's reports answer the visibility questions without tracking visitors (M1-14 is noted for completeness only). |
| Blocking AI training crawlers | Not needed for visibility either way (G4-08); left as a policy decision for the owner. |
| Chunking, rewriting for AI, hidden instructions for AI | Google says chunking and AI-specific rewriting are unnecessary (G1-07, the confirmed part), and Bing's rewritten guidelines treat prompt injection aimed at AI systems as abuse (G2-10, partly supported). |
| Different content for crawlers (cloaking) | Named spam (G2-05). Crawlers and people get the same static HTML. |
| Changing dates to look fresh | Google names it as a warning sign (G2-02). `lastmod` comes from git. |
| Restoring the old landing site to redirect | Its URLs return 404 as of 2026-12-03 (M4-09). Recreating a deleted repository only to host redirects adds a second site to maintain; the stale entries are left for search engines to recrawl. The one live pointer to it, a homepage field, is on the checklist. |
| A Wikipedia article | Biorouter does not meet the notability guideline, and lab members writing it would be a conflict of interest (M4-10). |
| Listings on Hugging Face, mcp.so, Glama, Smithery or the MCP Registry | Deferred. The MCP Registry lists servers, not clients (M4-05), and the others need accounts and maintenance; revisit after the first measurement. |

## Guardrails for changes made with coding agents

- `build-seo.mjs --check` and `check-seo.mjs` run on every pull request (`frontend.yml`) and again before each deploy (`deploy-landing.yml`), and their mutant tests keep them honest.
- A person reviews every change to page templates, titles, descriptions, canonicals, robots.txt, the sitemap and structured data before it merges (M2-15).
- Every factual statement on a page links to, or is traceable to, the repository's documentation; numbers and versions are computed or absent (G2-03).
- Changes ship in small batches so the measurements can be attributed.

## Related documentation

- [Research report](research-report.md): the findings and verdicts each decision cites
- [Owner checklist](owner-checklist.md): the off-site actions, with steps and approval lines
- [Off-site drafts](offsite-drafts.md): the text those actions need
- [Measurement](measurement.md): the baseline, the local after results and how to measure again
- [Website source](../../landing/README.md): the pages these decisions apply to
