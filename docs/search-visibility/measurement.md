# Search visibility measurement

> **What this is.** The baseline of how biorouter.ucsf.edu and Biorouter's off-site presence looked to search engines before the search-visibility work, the method for measuring again, the "after" results measured locally, and the live "after" results.
> **Status:** Current. The baseline was taken on 2026-12-03 (US Pacific time; the Lighthouse runs are dated 2026-12-04 UTC). The changes were measured locally on 2026-12-03, against copies of the site served from localhost. The changes from [pull request #621](https://github.com/BaranziniLab/biorouter/pull/621) deployed on 2026-12-04, and the deploy-day checks of the live site are recorded below; the re-measures four and eight weeks later, and every row that waits on the owner's accounts, are still pending.
> **Audience:** whoever deploys the site changes or carries out an [owner checklist](owner-checklist.md) item, and anyone asking whether the work helped.

The point of this page is a fair comparison. Each "after" measurement repeats a "before" measurement with the same tool, the same pages and the same queries, so record any change of method beside the result. The decisions being measured are in the [strategy](strategy.md); the findings cited by identifier (for example M3-02) are in the [research report](research-report.md).

## Before

### Live probes

Fetched with `curl` on 2026-12-03 (last probe at 2026-12-04 02:00 UTC). The site's source state was read from commit `d8f7372c8`, the tip of `main` that day.

| Probe | Result on 2026-12-03 |
|---|---|
| `https://biorouter.ucsf.edu/robots.txt` | 404 |
| `https://biorouter.ucsf.edu/sitemap.xml` | 404 |
| `https://biorouter.ucsf.edu/llms.txt` | 404 |
| A path that does not exist | 404 with GitHub's default page ("Page not found · GitHub Pages"), not the site's own |
| Home page `<head>` | A title ("Biorouter · UCSF") and a meta description; no canonical link, no Open Graph or Twitter tags, no JSON-LD, no robots meta |
| `/` and `/index.html` | Both 200, with no canonical to say which is the page |
| `/about` and `/about.html` | Both 200, with no canonical |
| `http://biorouter.ucsf.edu/` | 301 to `https://biorouter.ucsf.edu/` |
| Response headers | `strict-transport-security: max-age=31556952`, `cache-control: max-age=600`, `content-encoding: gzip` (also when Brotli was offered), `server: GitHub.com` |
| The retired mirror, `baranzinilab.github.io/biorouter-landing/` and its `about.html` | 404, although its pages were still listed in search results (M3-02, M4-09) |
| Source at `d8f7372c8` | No page had JSON-LD, Open Graph tags or a canonical. The download page's and the documentation page's meta descriptions named a release version. No search engine verification file in `landing/`. |

### Lighthouse scores

Lighthouse 12.8.2, run on 2026-12-04 between 01:30 and 01:34 UTC against the live site, one run per page and form factor, with Lighthouse's default simulated throttling. The documentation page was requested as `docs.html` and ended at `docs.html#getstarted`. LCP is largest contentful paint, CLS cumulative layout shift and TBT total blocking time; all are lab values from one run, not field data.

| Page | Form factor | Performance | Accessibility | Best practices | SEO | LCP | CLS | TBT | Failing audits |
|---|---|---|---|---|---|---|---|---|---|
| Home | Mobile | 92 | 100 | 96 | 100 | 2.9 s | 0 | 0 ms | errors-in-console |
| Home | Desktop | 97 | 100 | 96 | 100 | 0.7 s | 0.002 | 0 ms | errors-in-console |
| About | Mobile | 75 | 100 | 100 | 100 | 2.4 s | 0.424 | 0 ms | none |
| About | Desktop | 99 | 100 | 100 | 100 | 0.7 s | 0 | 0 ms | none |
| Download | Mobile | 94 | 100 | 96 | 100 | 2.5 s | 0 | 0 ms | errors-in-console |
| Download | Desktop | 99 | 100 | 96 | 100 | 0.7 s | 0.011 | 0 ms | errors-in-console |
| BAAM | Mobile | 91 | 100 | 100 | 100 | 2.8 s | 0 | 0 ms | none |
| BAAM | Desktop | 99 | 100 | 100 | 100 | 0.8 s | 0 | 0 ms | none |
| Docs | Mobile | 70 | 100 | 100 | 100 | 2.8 s | 0.475 | 0 ms | none |
| Docs | Desktop | 80 | 100 | 100 | 100 | 0.8 s | 0.418 | 0 ms | none |

What the table shows:

- **The layout shifts** come from one element each: `body > main#main` on the about page (mobile, 0.424) and `section.community` inside the documentation page's main column (both form factors). The download page's 0.011 on desktop is `section#platforms`. The other pages shift by 0.002 or less. The research put the threshold for a good CLS at 0.1 (G4-14), but the verification could not confirm that claim, so treat the number as a guide.
- **The console error** on the home and download pages is a failed request: `https://api.github.com/repos/BaranziniLab/biorouter/releases/latest` answered 403, which costs the best-practices score its 4 points.
- **The SEO score was 100 on every page** although the site had no robots.txt, sitemap, canonical links or structured data. Lighthouse's SEO category checks basics (a title, a description, crawlable links, a valid status), so it cannot show whether this work helped; use the other measurements for that.

### Query baseline

Thirty-three queries a researcher might type, each searched once on 2026-12-03 with the research agent's web search tool (M3). That tool is US-only, its engine is not disclosed, it is not personalised, and it returns a list of links with a summary, so positions are approximate and a single run says nothing about how much results vary. "Biorouter" in the third column means any Biorouter page, including pages of the retired mirror and third-party copies of the repository. The fourth column abbreviates what that run returned at the top; the research agent's wider summary of which products dominate each theme (M3-07) could not be verified.

| # | Query | Biorouter in the results | Top results in that run (abbreviated) |
|---|---|---|---|
| 1 | Biorouter | Positions 1 to 4: BAAM page, two retired-mirror pages, `registry.json` | Network routers, a routing algorithm called BioRoute, BRouter |
| 2 | Biorouter UCSF | Positions 1 and 2: BAAM page, retired-mirror about page | UC technology transfer and other university pages |
| 3 | BioRouter AI | Positions 1 to 5: home, docs, two retired-mirror pages, a third-party copy of the repository | DocRouter.AI, BioAI Health, healthcare "AI router" posts |
| 4 | Baranzini lab AI agent | Positions 1 to 4, all retired-mirror pages or a third-party copy of the repository | An arXiv paper on AI agents for biomedical discovery, a Stanford agentic AI page |
| 5 | AI agent for biomedical research | None | Biomni, STELLA, papers |
| 6 | AI research assistant for biologists desktop app | None | Claude Science, OpenAI Rosalind Workbench, Wisp Science, K-Dense BYOK |
| 7 | LLM agent for bioinformatics | None | Review papers, BioAgents, AutoBA, BioMANIA |
| 8 | AI tool for single-cell RNA-seq analysis | None | SCassist, SCAPE, scSelector, CellWhisperer |
| 9 | AI agent that runs R and Python for data analysis | None | Posit Databot and Posit Assistant, Data Analysis Crow, a survey paper |
| 10 | private AI assistant for clinical research data | None | University in-house tools, vendors |
| 11 | HIPAA compliant AI for researchers | None | University guidance pages |
| 12 | run local LLM with MCP tools desktop | None | Unsloth, LM Studio, Continue, tutorials |
| 13 | Ollama desktop app with MCP | None | ollmcp, ollama-mcp, Open WebUI, mcp.so |
| 14 | llama.cpp desktop agent app | None | Hugging Face agent docs, ggml-org's Llama app, llama-agent |
| 15 | use university Azure OpenAI with an AI agent | None | Microsoft customer stories |
| 16 | institutional LLM access for researchers | None | University AI gateway pages |
| 17 | open source MCP client | None | Directories, awesome-mcp-clients, 5ire, Dive, DeepChat |
| 18 | best MCP client desktop 2026 | None | Listicles naming Claude Desktop, Cursor, Cline, Windsurf |
| 19 | open source alternative to Claude Desktop | None | OpenYak, Jan, Open WebUI, AnythingLLM, LibreChat |
| 20 | MCP servers for bioinformatics | None | BioinfoMCP (arXiv), mcp.so's bioinformatics tag |
| 21 | SPOKE knowledge graph MCP | Third-party directory listings of the SPOKE extension (glama.ai and another), not biorouter.ucsf.edu | mcp-proto-okn above them |
| 22 | OMOP MCP server | None (the UCSF OMOP extension needs UCSF credentials) | OMOPHub, fastomop, OHNLP |
| 23 | agent skills marketplace biomedical | Position 3: `biorouter.ucsf.edu/baam.html` | OpenClaw Medical Skills, a PyPI package |
| 24 | Claude skills for bioinformatics | None | bioSkills (GPTomics), claudskills.com |
| 25 | LLM maintained personal knowledge base for research papers | None | Posts and gists on the Karpathy LLM-wiki pattern |
| 26 | natural language to SQL OMOP | None | Papers |
| 27 | AI for clinical data warehouse queries | None | Papers, a University of Michigan tool |
| 28 | self-hosted AI agent web UI JupyterHub | None | Open WebUI, Hermes Web UI, AI-Agent-Host |
| 29 | multi-user AI agent workspace for a research lab | None | Elicit, Agentlas, vendor pages |
| 30 | free AI tool for bioinformatics students | None | Galaxy, topai.tools, Colab notebooks |
| 31 | open source alternative to ChatGPT for scientists | None | OpenScholar, Jan, LibreChat |
| 32 | open source alternative to Elicit | None | Alternative-software directories |
| 33 | open source AI coding agent for data science | None | Posit, Data Analysis Crow, Open Interpreter |

Notes on the baseline:

- **Brand queries work; category queries do not** (M3-01, M3-03). Biorouter appeared for one non-brand query, number 23. When the verifier re-ran a few queries with other wording, "AI agent for biomedical research desktop app" returned the about page 2nd and the home page 4th, so longer, more specific queries can already reach the site (M3-03, partly supported). The verifier did not re-run queries 8, 9, 13, 14 or 20.
- **Pages of the retired mirror still appear**, and for query 4 they were the only Biorouter results, but they return 404 (M3-02, M4-09).
- **Search summaries framed Biorouter as a UCSF project** for UCSF researchers and did not say that anyone can use it for free with any model (M3-08, partly supported).
- **No other product called Biorouter** turned up in two name-collision probes (M3-09).

### Off-site gaps

As read with `gh` and direct fetches on 2026-12-03 (M4).

| Where | State on 2026-12-03 |
|---|---|
| BaranziniLab/biorouter | No topics, GitHub's default social preview, a description that does not say open source or MCP; homepage set to biorouter.ucsf.edu (M4-01) |
| biorouter-skills, biorouter-workflows | No homepage, no topics, "BioRouter" spelled with a capital R (M4-02) |
| biorouter-models | No homepage, no topics |
| The 38 public extension repositories | No homepage and no topics on any of them (the research run's earlier sample had found 24 of 25; the full count was re-read on 2026-12-03) |
| Broccolito/biorouter-codegraph | Homepage points at a retired-mirror page that returns 404 |
| README opening lines | Do not say open source, MCP client, or desktop, command line and browser (M4-03) |
| Curated lists | Absent from awesome-mcp-clients, both awesome-mcp-servers lists, the MCP servers repository README, awesome-llm-apps, awesome-local-ai and Awesome-Bioinformatics (M4-04) |
| Registries and citations | Nothing on mcp.so, Hugging Face, Zenodo or Crossref; no DOI or preprint (M4-06) |
| University pages | One item on the lab's news page (2026-04-27); a UCSF Academic Research Services tools page; no UCSF News coverage (M4-08) |
| Wikipedia | No article, and notability is not met (M4-10) |
| Not checked | Reddit, npm, AlternativeTo, Product Hunt, YouTube, LinkedIn, X, Bluesky and Biostars could not be read; Glama, PulseMCP and Smithery only weakly (M4-07) |

## Method

### Lighthouse

Install the same version so scores compare, then run the five original pages plus the six guide pages, mobile and desktop, against the live site:

```bash
TOOLS=$(mktemp -d)
npm install --prefix "$TOOLS" lighthouse@12.8.2
OUT=<a new, empty folder>
for p in "" about.html download.html baam.html docs.html \
         faq.html local-models.html mcp-client.html browser-access.html \
         knowledge-bases.html r-and-python.html; do
  name=${p%.html}; [ -z "$name" ] && name=index
  for ff in mobile desktop; do
    extra=""; [ "$ff" = desktop ] && extra="--preset=desktop"
    "$TOOLS/node_modules/.bin/lighthouse" "https://biorouter.ucsf.edu/$p" $extra --quiet \
      --chrome-flags="--headless=new --no-first-run" --output=json \
      --output-path="$OUT/$name-$ff.json" \
      --only-categories=performance,accessibility,best-practices,seo
  done
done
```

Summarise each report into the columns of the table above:

```bash
for f in "$OUT"/*.json; do
  jq -r --arg f "$(basename "$f" .json)" '[$f,
    (.categories.performance.score*100), (.categories.accessibility.score*100),
    (.categories["best-practices"].score*100), (.categories.seo.score*100),
    .audits["largest-contentful-paint"].displayValue,
    .audits["cumulative-layout-shift"].displayValue,
    .audits["total-blocking-time"].displayValue] | @tsv' "$f"
done
```

For a page with a layout shift, `jq -r '.audits["layout-shifts"].details.items[] | "\(.score) \(.node.selector)"' <report>` names the element.

### Repeating the probes

```bash
for u in / /index.html /about /about.html /robots.txt /sitemap.xml /llms.txt /no-such-page; do
  printf '%s ' "$u"
  curl -s -o /dev/null -w '%{http_code}\n' "https://biorouter.ucsf.edu$u"
done
curl -s https://biorouter.ucsf.edu/ | grep -o -E 'rel="canonical"[^>]*|og:[a-z:]+|twitter:[a-z]+|application/ld\+json' | sort | uniq -c
curl -s https://biorouter.ucsf.edu/no-such-page | grep -o '<title>[^<]*</title>'
```

After the deploy, `robots.txt`, `sitemap.xml` and `llms.txt` should answer 200, an unknown path should show the site's own 404 page, and the home page should carry a canonical link, Open Graph and Twitter tags and one JSON-LD script.

### Structured data and the site check

- From the repository root, `node landing/scripts/build-seo.mjs --check` and `node landing/scripts/check-seo.mjs` must pass. Both run, after the mutant suite `check-seo.test.mjs`, on every pull request in `.github/workflows/frontend.yml` and before each deploy in `.github/workflows/deploy-landing.yml`.
- Paste the home page and one guide page into Google's Rich Results Test (<https://search.google.com/test/rich-results>) and the Schema.org validator (<https://validator.schema.org/>). Expect the JSON-LD to parse with no errors. Expect no rich result for the software application, because that rich result needs a rating or review and the site deliberately has none (G3-01; see the [strategy](strategy.md#describe-biorouter-in-structured-data-and-claim-nothing-extra)).
- Paste a page URL into a link-preview checker or a chat app and confirm the card image and title.

### Head audit

The head audit reads each page's title, description, canonical, robots meta, Open Graph and Twitter tags and JSON-LD, and counts errors (for example a missing canonical or missing Open Graph tags) and warnings (for example no `twitter:card`). It is `check-head.mjs` from the seo-geo agent skill used for this work; it lives with that skill, not in this repository, and fetches nothing itself. To audit the live site, save the pages first:

```bash
SITE=$(mktemp -d)
for p in index about download baam docs faq local-models mcp-client browser-access \
         knowledge-bases r-and-python skills intro 404; do
  curl -s -o "$SITE/$p.html" "https://biorouter.ucsf.edu/$p.html"
done
node <path to check-head.mjs> "$SITE" --origin https://biorouter.ucsf.edu
```

On the branch's tree the local run below found 0 errors and 0 warnings, with the expected `noindex` on the 404 page; the live site should give the same.

### Repeating the query baseline

Run the same 33 queries, worded exactly as in the table, with the same kind of tool, and record the same two columns. Add the verifier's query, "AI agent for biomedical research desktop app". Note the tool and date used, because a different engine makes the comparison weaker. A real keyword tool or Search Console's query data, once available, is better evidence of what people type than this list.

### Search Console and Bing

Once the [owner checklist](owner-checklist.md) items are done:

- **Google Search Console:** the Performance report (clicks, impressions, average position, the queries and pages), the Generative AI performance report, and the Insights card's "Generative AI features" section. Expect the AI report and card to be absent while the site has few AI impressions (G1-01, G1-03).
- **Bing Webmaster Tools:** the AI Performance report (citations in Copilot and Bing's AI summaries, cited pages and grounding queries), plus indexed pages and sitemap status.

### Off-site re-checks

Re-run the `gh` listings in [off-site drafts](offsite-drafts.md#extension-repositories) for homepages and topics, and check the awesome-mcp-clients pull request, the Zenodo record and the lab news page by hand.

## After, measured locally

Two sets of measurements on 2026-12-03 (US Pacific time), both on one computer against copies of `landing/` served from localhost by a small Node static server, not against the live site: the first compares `main` with the branch, the second measures the layout-shift fix. Lighthouse 12.8.2 ran in headless Chrome with its default simulated throttling and the mobile and desktop presets. Localhost timings are not the live site's, so compare the scores and the audits, not the times: performance and LCP moved between runs of the same unchanged page.

### Lighthouse, main against the branch

Before is `main` at `d8f7372c8`; after is the branch at `c4c74e364`, with the head layer and the guide pages but before the dark-mode head sync and the layout-shift fix. Both trees were exported with `git archive`, and the after server answered a missing path with `404.html` and status 404. One run per page and form factor, all four categories. The before tree has seven pages, two of them redirect stubs, so the guide pages show "not run" there.

Mobile (performance, accessibility, best practices and SEO, then LCP, CLS and TBT):

| Page | Before | After |
|---|---|---|
| index.html | 69/100/96/100 LCP 3.1 s CLS 0.475 TBT 0 ms | 76/100/96/100 LCP 5.3 s CLS 0 TBT 0 ms |
| about.html | 95/100/100/100 LCP 2.4 s CLS 0 TBT 0 ms | 75/100/100/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| download.html | 75/100/96/100 LCP 2.4 s CLS 0.472 TBT 0 ms | 75/100/96/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| baam.html | 64/100/100/100 LCP 10.3 s CLS 0 TBT 10 ms | 64/100/100/100 LCP 10.2 s CLS 0 TBT 20 ms |
| docs.html | 56/100/100/100 LCP 3.7 s CLS 1.396 TBT 0 ms | 56/100/100/100 LCP 3.7 s CLS 1.396 TBT 0 ms |
| browser-access.html | not run | 76/100/100/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| faq.html | not run | 75/100/100/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| knowledge-bases.html | not run | 76/100/100/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| local-models.html | not run | 99/100/100/100 LCP 1.6 s CLS 0 TBT 0 ms |
| mcp-client.html | not run | 76/100/100/100 LCP 2.4 s CLS 0.424 TBT 0 ms |
| r-and-python.html | not run | 95/100/100/100 LCP 2.4 s CLS 0 TBT 0 ms |

Desktop (the same columns):

| Page | Before | After |
|---|---|---|
| index.html | 98/100/96/100 LCP 1.1 s CLS 0 TBT 0 ms | 99/100/96/100 LCP 0.7 s CLS 0.002 TBT 0 ms |
| about.html | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| download.html | 99/100/96/100 LCP 0.7 s CLS 0.011 TBT 0 ms | 99/100/96/100 LCP 0.7 s CLS 0.011 TBT 0 ms |
| baam.html | 91/100/100/100 LCP 1.8 s CLS 0 TBT 0 ms | 91/100/100/100 LCP 1.8 s CLS 0 TBT 0 ms |
| docs.html | 91/100/100/100 LCP 1.0 s CLS 0.156 TBT 0 ms | 91/100/100/100 LCP 1.0 s CLS 0.156 TBT 0 ms |
| browser-access.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| faq.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| knowledge-bases.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| local-models.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| mcp-client.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |
| r-and-python.html | not run | 99/100/100/100 LCP 0.7 s CLS 0 TBT 0 ms |

What the run shows:

- **SEO and accessibility scored 100 on every page in both trees**, the six guide pages included, with no failing audit. Lighthouse's SEO category does not look closely at canonicals or Open Graph tags, which is why the head audit below is the measure of the head work.
- **Best practices scored 96 on the home and download pages in both trees**, failing only errors-in-console: the same 403 from the GitHub releases API, so the branch did not cause it (see the [strategy](strategy.md#deferred-with-reasons)).
- **The 404 page cannot be scored**: Lighthouse refuses a page answered with status 404. The head audit checked it instead.
- **Mobile layout shift came and went between runs** on the same page: about scored CLS 0 before and 0.424 after in this pass, and 0.424 in both trees when each was run twice more, while the home page flipped the other way. That was the late `js` class, whose shift depended on whether the script ran before the first paint. The next run measured the fix.
- **Times moved without a page change**: the home page's mobile LCP was 3.1 s before and 5.3 s after with a higher performance score. The poor mobile scores for `docs.html` (56) and `baam.html` (64, LCP about 10 s) are the same in both trees.

### Layout shift, before and after the fix

Before is the branch at `e98558553`; after is the same tree with the fix, committed as `c094291f9`. Both were served by a small local Node server of the same kind, and Lighthouse 12.8.2 ran its performance category only, twice per page and form factor (the two values in each cell).

| Page | Form factor | CLS before | CLS after | LCP before | LCP after | Perf before | Perf after |
|---|---|---|---|---|---|---|---|
| index.html | mobile | 0.475, 0.475 | 0.006, 0.006 | 4.3, 4.5 s | 4.6, 4.5 s | 61, 58 | 78, 79 |
| index.html | desktop | 0.002, 0.002 | 0.002, 0.002 | 0.7, 0.9 s | 0.9, 0.9 s | 99, 99 | 99, 99 |
| about.html | mobile | 0.424, 0.424 | 0.000, 0.000 | 2.4, 2.4 s | 2.4, 2.0 s | 76, 76 | 95, 99 |
| about.html | desktop | 0.000, 0.000 | 0.000, 0.000 | 0.7, 0.7 s | 0.7, 0.7 s | 99, 99 | 99, 99 |
| docs.html | mobile | 1.396, 0.475 | 0.000, 0.000 | 4.3, 4.3 s | 4.3, 4.3 s | 50, 54 | 74, 74 |
| docs.html | desktop | 0.307, 0.095 | 0.000, 0.000 | 1.0, 1.0 s | 1.0, 1.0 s | 81, 94 | 97, 97 |
| faq.html | mobile | 0.000, 0.424 | 0.000, 0.000 | 2.4, 2.4 s | 2.4, 2.4 s | 95, 76 | 95, 95 |
| faq.html | desktop | 0.000, 0.000 | 0.000, 0.000 | 0.7, 0.7 s | 0.7, 0.7 s | 99, 99 | 99, 99 |
| download.html | mobile | 0.044, 0.472 | 0.047, 0.047 | 3.2, 2.6 s | 2.9, 2.9 s | 90, 73 | 92, 92 |
| download.html | desktop | 0.011, 0.011 | 0.011, 0.011 | 0.7, 0.7 s | 0.7, 0.7 s | 99, 99 | 99, 99 |

A before value of 0.000 on faq or download on a phone is a load in which the script ran before the first paint; the shift depended on timing, so it came and went between runs. Forcing the worst case in Playwright, with the scripts held back 400 ms so that the first paint always came first, the about, faq and docs pages (docs deep links included) went from between 0.42 and 1.40 to 0, at 412 and 1350 pixels wide. Two small shifts remain: 0.047 on the download page on a phone (deferred, see the [strategy](strategy.md#deferred-with-reasons)) and 0.006 on the home page on a phone, where the arrow at the end of the "New" line wraps when `home.js` writes the headline.

### Head audit, before and after

The [head audit](#head-audit) on the same two trees as the first run, with `--origin https://biorouter.ucsf.edu`:

| Tree | Pages | Errors | Warnings | Info |
|---|---|---|---|---|
| Before (`d8f7372c8`) | 7, two of them redirect stubs | 10 | 5 | 2 |
| After (`c4c74e364`) | 14, two of them redirect stubs | 0 | 0 | 2 |

Before, each of the five main pages lacked a canonical and the four required Open Graph tags (two errors each) and a `twitter:card` (one warning each). After, every indexable page has a self-referential canonical, Open Graph and Twitter tags and JSON-LD, and the 404 page carries the expected `noindex`. The two info lines in both trees are the redirect stubs.

### JSON-LD on each page

In the after tree every JSON-LD block parses. The before tree has none on any page.

| Page | JSON-LD types |
|---|---|
| `index.html` | WebSite, Organization, SoftwareApplication |
| `about.html`, `baam.html`, `docs.html`, `download.html` | BreadcrumbList |
| `faq.html`, `local-models.html`, `mcp-client.html`, `browser-access.html`, `knowledge-bases.html`, `r-and-python.html` | BreadcrumbList |
| `404.html`, `skills.html`, `intro.html` | None (the 404 page and the two redirect stubs) |

## After, live (pending)

The site changes from [pull request #621](https://github.com/BaranziniLab/biorouter/pull/621) are live. Each row is filled in on its date. The live Lighthouse and the head audit compare with the local results above; the query baseline is repeated four and eight weeks after the deploy, since indexing takes time. The raw output of every check is kept outside the repository, in the campaign's working folder.

Deploy date: 2026-12-04. Deploy run [47293430954](https://github.com/BaranziniLab/biorouter/actions/runs/47293430954) published merge commit `15ceacd24` and finished at 08:03 UTC. A scheduled run republished the same commit at 18:06 UTC (finished 18:12), before the checks below.

| Measurement | When | Result |
|---|---|---|
| Live probes | 2026-12-04, 19:10 UTC, curl | 200 for `/`, `robots.txt`, `sitemap.xml`, `llms.txt`, the preview card and all 14 pages; a missing path answers 404 with the site's own 404 page, which carries `noindex`. `robots.txt`, `llms.txt` and all 14 pages are byte for byte the merged tree. The sitemap lists the 11 indexed pages, each 200. |
| Sitemap submitted to Search Console and Bing, URL Inspection on the home page and each guide page ([owner checklist](owner-checklist.md#right-after-the-deploy-submit-the-sitemap-and-inspect-the-pages)) | After the owner verifies the site | Pending. The Search Console property exists, and its HTML verification file (added in [pull request #625](https://github.com/BaranziniLab/biorouter/pull/625)) answered 200, byte for byte the repository's file, on 2026-12-05 at 00:58 UTC. The owner presses Verify, then submits the sitemap. Bing is not set up yet. |
| Lighthouse, eleven pages, mobile and desktop, against the live site | Deploy week | Pending: not run on the deploy day, because the machine was reserved for a release build, and still not run on 2026-12-05, because the machine's load stayed too high for timings to mean anything |
| Head audit on pages saved from the live site | 2026-12-04, `check-head.mjs` | 14 pages, 2 of them redirect stubs: 0 errors, 0 warnings, 2 info lines (the stubs). JSON-LD on each page as in [JSON-LD on each page](#json-ld-on-each-page). |
| Rich Results Test, Schema.org validator | 2026-12-04 | Schema.org validator: 0 errors and 0 warnings on the home page (SoftwareApplication, WebSite) and the FAQ (BreadcrumbList). Rich Results Test: the home page has "1 valid item detected" (Software Apps), with `aggregateRating` listed as a missing optional field; the FAQ has one valid breadcrumb. See the note on ratings below. |
| Key facts in the static HTML | 2026-12-04, saved pages read without JavaScript | As deployed, before the owner dropped the word from the short descriptions, every indexed page states free, open source, Apache 2.0, macOS, Windows and Linux and carries a download link, except the about page, which never says "free". No page has a robots meta tag or an `X-Robots-Tag` header. |
| Link check | 2026-12-04 | 422 unique links from the 14 pages, `llms.txt`, the README and the documentation under `docs/`: 81 to the site, 341 elsewhere. Every link to the site answers 200 and every fragment exists, except `http://biorouter.ucsf.edu/workflow-generator` in [Creating and sharing workflows](../workflows/creating-and-sharing-workflows.md), which is 404, and this page's own deliberate `no-such-page` check. Two outside links cannot be judged by a script: the Slack invite (Slack answers "browser not supported") and a UCSF video on the about page that needs a UCSF sign-in. |
| Consistency of the short descriptions | 2026-12-04 and 2026-12-05 | On 2026-12-05 one of seven surfaces passes (`llms.txt`); see the table below. |
| Files served that are not the website | 2026-12-04 | 127 files in `landing/` that are not part of the site answer 200, among them agent instruction files, an internal design spec, build scripts, tests and the marketplace's source catalogues. The owner approved a change that publishes only the site's own files from an explicit list, [pull request #624](https://github.com/BaranziniLab/biorouter/pull/624); these paths stop answering once it deploys. |
| `check-seo.test.mjs`, `build-seo.mjs --check`, `check-seo.mjs` | Every pull request and every deploy | Run by CI; all three passed on the branch on 2026-12-03 and in the 2026-12-04 deploy run |
| Query baseline (33 queries plus the verifier's) | 2027-01-01, deploy day plus 4 weeks | Pending |
| Query baseline, second run | 2027-01-29, deploy day plus 8 weeks | Pending |
| Search Console: Performance, Generative AI report, Insights card | Weekly from verification | Pending |
| Bing Webmaster Tools: AI Performance | Monthly from verification | Pending |
| Off-site re-checks | 2027-01-29, deploy day plus 8 weeks | Pending |

### Ratings and the Software Apps rich result

Google's [Software App structured data guide](https://developers.google.com/search/docs/appearance/structured-data/software-app) (last updated 2026-09-08 when read on 2026-12-04) lists a rating or a review as required. The Rich Results Test called the home page's item valid without one. The tool and the guide disagree, and the site keeps no rating: it has no real ratings to show. Whether Google shows the rich result can only be read in Search Console once the site is verified.

### Consistency of the short descriptions

Each short description of Biorouter, tested with fixed case-insensitive patterns, so the result needs no judgement. It must contain all of `open source` (or `open-source`), `biomedical` and `UCSF`; it must contain none of `secure`, `security`, `HIPAA`, `certified`, `compliant`, or `complian` outside the phrase "not a compliance certification", except inside the approved HIPAA sentence word for word on the README and `llms.txt`; and a description that mentions privacy must carry the agreed privacy sentence word for word.

On 2026-12-04 the owner chose the wording these patterns test. The one-line description is "Biorouter is an open-source AI research environment for biomedical science, built at UCSF.", so the lab's name is no longer one of the required words. The owner also dropped "free", because open source already implies it, so it is not required either. The privacy sentence is "Once a chat has used a private model or private data, Biorouter keeps it off public models while privacy protection is on; this helps prevent accidental disclosure and is not a compliance certification." Later the same day the owner chose the README tagline "An open-source AI research environment for biomedical science, built for protected health data" in place of "A secure AI-native biomedical research environment", and a HIPAA sentence for the README, the FAQ and the site, so HIPAA is stated with its limit rather than left out: "Used with local models or models your institution hosts and has approved, Biorouter can be part of a HIPAA-compliant workflow; compliance depends on your institution's setup and agreements, and Biorouter itself is not certified." The patterns allow HIPAA, compliant, compliance and certified inside that sentence, word for word, on the README and `llms.txt` only, and nowhere else. The owner cleared it for the README on 2026-12-04, so it goes live there when [pull request #629](https://github.com/BaranziniLab/biorouter/pull/629) merges. On the website, its FAQ and `llms.txt` it waits until UCSF's privacy office has read the exact wording or the owner decides that check is not needed. Other parts of the wording still wait on the owner ([owner checklist](owner-checklist.md)).

Read on 2026-12-05 at 01:46 UTC: the live site, the repository files at `origin/main` `f7e0fe3f2`, and the GitHub About and release pages:

| Surface | Missing | Forbidden word | Privacy sentence | Result |
|---|---|---|---|---|
| Home page meta description | open-source | none | not mentioned | Fail |
| Home page JSON-LD `SoftwareApplication.description` | UCSF | none | not mentioned | Fail |
| `llms.txt` summary | none | none | word for word | Pass |
| README tagline and opening paragraph | open-source, UCSF | secure | mentions privacy without the sentence | Fail |
| GitHub About | open-source, UCSF | secure | not mentioned | Fail |
| Newest release notes (v1.94.9), first paragraph | all three | none | not mentioned | Fail |
| GitHub release v1.94.9, first paragraph | all three | none | not mentioned | Fail |

The `llms.txt` row passes since [pull request #630](https://github.com/BaranziniLab/biorouter/pull/630) deployed on 2026-12-05. The README row passes on the text of [pull request #629](https://github.com/BaranziniLab/biorouter/pull/629), which the owner approved and which changes it on `main` when it merges. The home page rows change only in the January batch, because the page text stays as it is until the four-week reading. The GitHub About changes when the owner approves its text, and the release rows from the next release on, whose notes open with the approved one-line description.

## Related documentation

- [Strategy](strategy.md): what is being measured and why
- [Owner checklist](owner-checklist.md): the accounts and actions the Search Console, Bing and off-site rows depend on
- [Research report](research-report.md): the findings cited by identifier
- [Off-site drafts](offsite-drafts.md): the `gh` listings used for the off-site re-checks
