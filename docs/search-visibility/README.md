# Search visibility

> **What this is.** The index for the search-visibility documentation: the research, the plan, the owner's actions and their ready-to-paste text, and the before and after measurements for how search engines and AI answer engines find Biorouter.
> **Status:** Current. The folder was started on 2026-12-03; each document's own header says what it covers and how current it is.
> **Audience:** maintainers of the Biorouter website, the project owner, and anyone who writes about Biorouter in public.

This folder covers how people and AI answer engines find Biorouter on the web: how the public site at <https://biorouter.ucsf.edu/> is made crawlable and understandable to Google, Bing, ChatGPT search, Claude, Perplexity and the others, what Biorouter's presence looks like off its own site (GitHub, lists, citations, university pages), and how both are measured. It holds the research the plan rests on, the plan itself, the actions that need the owner's accounts or approval, ready-to-paste text for those actions, and the before and after measurements.

Come here when you are changing the site's metadata, robots or sitemap rules, structured data or landing copy, when you are about to post about Biorouter somewhere off the site, or when you want to know whether a past change helped. The work started on 2026-12-03.

## Documents in this folder

| Document | What it covers |
|---|---|
| [Research report](research-report.md) | What was researched on 2026-12-03 and found, by question: Google's AI features and Search Console reporting, helpful content and E-E-A-T, the limits of structured data, technical basics, how AI answer engines find and cite pages, coding agents used for SEO and their risks, the queries real users type and where Biorouter ranks for them, and the off-site presence. Every finding carries its verification verdict and source. It ends by judging the techniques in six Xiaohongshu posts on GEO (keep, adapt or reject). |
| [Strategy](strategy.md) | The decided plan as decisions with reasons: the technical changes to the static site, the content changes (home page opening and six guide pages), the off-site actions in outline, how success is measured, what shipped (with commit ids) and what waits and why, and what was deliberately not done (FAQPage markup, doorway or bulk comparison pages, Reddit or press-release seeding, version strings in metadata, hand-typed counts) and why. |
| [Owner checklist](owner-checklist.md) | Every action that needs the owner's accounts or approval, each with what it is, why, exact steps, risk and an approval line: GitHub repository metadata and social previews, the README opening, a stale homepage on one extension repository, an awesome-mcp-clients pull request, a Zenodo DOI and `CITATION.cff`, a lab news item, UCSF pages, Google Search Console, Bing Webmaster Tools, the sitemap submissions and URL Inspection right after the deploy, IndexNow, a Brave Search check and the re-measurement dates. |
| [Off-site drafts](offsite-drafts.md) | Ready-to-paste text for the checklist items that need text: repository descriptions and topic lists, the README opening paragraph, the awesome-mcp-clients entry, a lab news item, a Zenodo description and a `CITATION.cff` draft. Every capability statement is checked against the repository's own documentation. |
| [Measurement](measurement.md) | The baseline taken before any change (live probes, Lighthouse scores, a 33-query web search baseline, off-site gaps), the method for measuring again, the "after" results measured locally (Lighthouse, the layout-shift fix, the head audit and the JSON-LD on each page), and the pending live "after" section with the dates to re-run. |

## Boundaries with neighbouring folders

- The site's source is [`landing/`](../../landing/README.md), and the documentation page it serves is assembled from [`docs/website/`](../website/README.md). This folder explains why the site's metadata and copy look the way they do; those folders hold the pages themselves.
- The BAAM catalog, whose data feeds the marketplace page and any count the site shows, is documented in [the BAAM catalog](../extensions/baam-catalog.md).
- Release engineering, including the release asset names, is in [`releases/`](../releases/README.md).
- Studies of other software that inform Biorouter's design go in [`research/`](../research/README.md). The research report here is about search engines and answer engines as they affect Biorouter's own site, so it lives with the plan it supports.

## Related documentation

- [How this documentation is organized](../organization.md): why this is a living subsystem folder and not a campaign under `history/`
- [Documentation style guide](../contributing/documentation-style.md): the header, heading and link rules every file here follows
