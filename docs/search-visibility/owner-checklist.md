# Search visibility owner checklist

> **What this is.** Every search-visibility action that happens outside the website's source or inside an account the project owner controls, each with what it is, why, the exact steps, the risk and a line for the owner's approval.
> **Status:** Current. Written on 2026-12-03 and extended the same evening (US Pacific time) with the item for right after the deploy. The site changes deployed on 2026-12-04; on 2026-12-04 the owner approved, among other wording decisions, the README opening lines and Google Search Console, and a pull request followed for each ([#629](https://github.com/BaranziniLab/biorouter/pull/629) and [#625](https://github.com/BaranziniLab/biorouter/pull/625)). Tick an item and fill in its approval line when it is decided.
> **Audience:** the Biorouter project owner, and whoever carries out an item once it is approved.

None of these actions is taken without an explicit approval on its line, because each one publishes something under the lab's or a person's name, changes a public repository, or connects an account to a third-party service. The reasons behind each item are in the [strategy](strategy.md), the findings in the [research report](research-report.md) (cited by claim identifier, for example M4-02), and the text each item needs in [off-site drafts](offsite-drafts.md). Repository facts below were re-read with `gh` on 2026-12-03.

Two things are deliberately absent. **Google Analytics 4 is not used on the site and is not proposed**: Search Console and Bing's reports answer the visibility questions without tracking visitors. Nothing here **seeds Reddit, forums or review sites, or issues press releases for links** (see [what was deliberately not done](strategy.md#what-was-deliberately-not-done)).

## GitHub repositories

### Main repository: description, topics, homepage and social preview

- [ ] Done

**What.** Update BaranziniLab/biorouter's description, add topics, keep the homepage, and upload a social preview image.

**Why.** On 2026-12-03 the repository has no topics, GitHub's default social preview and a description that does not say "open source" or "MCP" (M4-01). Topics put it on GitHub's topic pages and in topic searches; the preview is what a shared link shows.

**Steps.**

1. Run, with the description and topics from [off-site drafts](offsite-drafts.md#baranzinilabbiorouter):

   ```bash
   gh repo edit BaranziniLab/biorouter \
     --description "<description from offsite-drafts.md>" \
     --homepage "https://biorouter.ucsf.edu/" \
     --add-topic "<comma-separated topics from offsite-drafts.md>"
   ```

2. Make a 1280 by 640 PNG from the site's social card (`landing/assets/og/`, once it is committed). `gh repo edit` has no option for the social preview (checked with gh 2.105.0 on 2026-12-03), so upload it in the web interface: Settings, General, Social preview, Edit, Upload an image.
3. Open the repository page and a link preview (for example in a chat app) to confirm both.

**Risk.** Low and reversible. The description is what GitHub search and many link previews show, so a wrong word is visible until fixed.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### Skills, workflows and models repositories

- [ ] Done

**What.** For BaranziniLab/biorouter-skills and BaranziniLab/biorouter-workflows: a new description, a homepage and topics. For BaranziniLab/biorouter-models: a homepage and topics, keeping its current description.

**Why.** None of the three has a homepage or topics, and the skills and workflows descriptions spell the name "BioRouter" with a capital R, against the brand spelling "Biorouter" (M4-02, re-checked 2026-12-03).

**Steps.** For each repository, run `gh repo edit BaranziniLab/<repo> --description "..." --homepage "..." --add-topic "..."` with the values in [off-site drafts](offsite-drafts.md#skills-workflows-and-models-repositories). Leave out `--description` for biorouter-models.

**Risk.** Low and reversible.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### Extension repositories

- [ ] Done

**What.** Add the BAAM page as the homepage and a set of topics to each of the 38 public extension repositories. Their descriptions already follow one pattern ("Biorouter extension for ...") and stay as they are.

**Why.** On 2026-12-03 none of them has a homepage or topics (M4-02). A homepage links each repository back to the marketplace, and topics make the extensions findable on GitHub's MCP and subject topic pages.

**The repositories (2026-12-03):** biorouter-adaptyv-bio-foundry, biorouter-benchling, biorouter-biomcp, biorouter-cellxgene-census, biorouter-chemoinformatics, biorouter-clinical-variant, biorouter-depmap, biorouter-dnanexus, biorouter-ginkgo-cloud-lab, biorouter-imaging-data-commons, biorouter-labarchives, biorouter-lamindb, biorouter-latch-bio, biorouter-literature, biorouter-markitdown, biorouter-modal, biorouter-ncbi, biorouter-office, biorouter-omero, biorouter-open-computer-use, biorouter-open-notebook, biorouter-opentrons, biorouter-playwright, biorouter-primekg, biorouter-protein-structure, biorouter-protocols-io, biorouter-public-bio-databases, biorouter-rowan-molecular-modeling, biorouter-scientific-web-research, biorouter-single-cell-omics, biorouter-spoke, biorouter-structured-paper-search, biorouter-tamarind-bio, biorouter-ucsf-cdw, biorouter-ucsf-hpc, biorouter-ucsf-omop, biorouter-workflow-runner and biorouter-zotero, all under BaranziniLab.

**Steps.**

1. Re-list the repositories first, since new ones are added often:

   ```bash
   gh repo list BaranziniLab --limit 200 --json name,description,visibility \
     --jq '.[] | select(.visibility=="PUBLIC") | select(.description|test("^Biorouter extension for")) | .name'
   ```

2. Edit one repository by hand with the shared topics plus its own subject topics from [off-site drafts](offsite-drafts.md#extension-repositories), and check the result on GitHub.
3. Do the rest with the loop in the drafts page, then re-run the listing with `homepageUrl` and `repositoryTopics` added to confirm every repository changed.

**Risk.** Low, but a bulk edit repeats any mistake 38 times, which is why one repository goes first. Repository names stay as they are (`biorouter-<name>`, owner ruling of 2026-12-02 in [the BAAM catalog](../extensions/baam-catalog.md)); this item never renames anything.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### Stale homepage on Broccolito/biorouter-codegraph

- [ ] Done

**What.** Point the homepage of Broccolito/biorouter-codegraph at `https://biorouter.ucsf.edu/baam.html`.

**Why.** Its homepage is `https://baranzinilab.github.io/biorouter-landing/baam.html`, a page of the old site that returns 404 as of 2026-12-03. It is the one live link to the retired site that was found (M4-02, M4-09).

**Steps.** From an account with admin rights on the Broccolito repository:

```bash
gh repo edit Broccolito/biorouter-codegraph --homepage "https://biorouter.ucsf.edu/baam.html"
```

**Risk.** None beyond a typo; the current link is already dead.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### README opening lines

- [ ] Done

**What.** Add a two- or three-sentence opening paragraph to this repository's `README.md`, directly under the centred header block, saying what Biorouter is, that it is open source under Apache 2.0, where it runs and which models it works with.

**Why.** The README's first lines do not say that Biorouter is open source, an MCP client, or a desktop, command line and browser app (M4-03), and a search snippet of the repository is built from those lines.

**Steps.**

1. Insert the paragraph from [off-site drafts](offsite-drafts.md#readme-opening-paragraph) before the paragraph that begins "Biomedical research asks two things of AI at once".
2. Do not touch the version badge line or its `alt` text: `scripts/release.sh bump` rewrites them and `scripts/check-version-consistency.sh` checks them.
3. Open a pull request; CI's guards (including `scripts/check-no-goose-block.sh`) run on it.

**Risk.** Low. The README is the first thing a visitor reads, so every claim in the paragraph was checked against the documentation (see the drafts page).

**Approval.** [x] approved [ ] declined. By: Wanjun Gu Date: 2026-12-04, with the tagline "An open-source AI research environment for biomedical science, built for protected health data" and the HIPAA sentence. Opened as [pull request #629](https://github.com/BaranziniLab/biorouter/pull/629), which changes the README when it merges.

## Lists and citation

### A pull request to awesome-mcp-clients

- [ ] Done

**What.** Add Biorouter to punkpeye/awesome-mcp-clients, a curated list of MCP clients.

**Why.** Biorouter is absent from every curated MCP and local-AI list checked (M4-04), and this list fits best because Biorouter is an MCP client. The page at modelcontextprotocol.io that used to list clients now redirects elsewhere and offers no way to be listed (M4-05).

**Steps.**

1. Fork punkpeye/awesome-mcp-clients and create a branch.
2. Add the entry from [off-site drafts](offsite-drafts.md#awesome-mcp-clients-entry) to `README.md`: a contents line under "Clients" and the entry itself among the client entries. The contributing guide asks for alphabetical order, but the list was not in alphabetical order on 2026-12-03; place it where the maintainers' current order suggests and say so in the pull request.
3. Open the pull request from the owner's account with a one-line note that the author maintains Biorouter.

**Risk.** Low. The list was last pushed on 2026-06-07 and had 213 open issues and pull requests on 2026-12-03, so the pull request may never be merged. It is public under the owner's account, which is why the affiliation is stated.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### A Zenodo DOI and CITATION.cff

- [ ] Done

**What.** Connect BaranziniLab/biorouter to Zenodo so a published release gets a DOI, and add a `CITATION.cff` file to the repository root.

**Why.** Biorouter has no DOI, no Zenodo record and no citable paper (M4-06). A DOI gives papers that use Biorouter something stable to cite, and GitHub shows a citation box for a repository with a `CITATION.cff`. The README already asks users to cite Biorouter, with a BibTeX entry.

**Steps.**

1. Sign in to Zenodo with a GitHub account that has admin rights on the organization, open Zenodo's GitHub settings, and switch on BaranziniLab/biorouter.
2. Add `CITATION.cff` from [off-site drafts](offsite-drafts.md#citationcff-draft) in a pull request, after the authors listed in the README have confirmed their names (and any affiliations or ORCID iDs they want added).
3. Publish the next release as usual (`scripts/release.sh publish`). Zenodo archives the release; check that a record appears and copy its DOI.
4. Add the DOI to `CITATION.cff` and to the README's citation section in a follow-up pull request.

**Risk.** Low, but lasting: a DOI and its record are permanent, and from then on every published release is archived. The Zenodo record's description is public, so use the text from the drafts page. How Zenodo snapshots each release was taken from its integration as commonly documented and was not re-checked in this research.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

## University pages

### A news item on the Baranzini Lab site

- [ ] Done

**What.** Post a short news item on baranzinilab.ucsf.edu that links to https://biorouter.ucsf.edu/ and the GitHub repository.

**Why.** The lab's news page has one Biorouter item, dated 2026-04-27, and the lab site is the most authoritative page that can link to the project (M4-08). A plain news item with an ordinary link is honest and useful; it is not a press release written for links.

**Steps.** Give the item from [off-site drafts](offsite-drafts.md#lab-news-item) to whoever maintains the lab site. Optionally, ask them to change the older item's title to the current spelling, "Biorouter".

**Risk.** Low. It is the lab's own page, so it adds no independent coverage (M4-10).

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### UCSF pages that mention Biorouter

- [ ] Done

**What.** Ask the maintainers of UCSF pages that already list Biorouter to link to https://biorouter.ucsf.edu/ with the name "Biorouter" and a one-line description.

**Why.** A UCSF Academic Research Services page listing Information Commons tools appeared in search (<https://ars.ucsf.edu/node/656>, M4-08). Links from ucsf.edu pages tie the subdomain to its university. No coverage on ucsf.edu/news was found.

**Steps.** Email the page's contact with the one-line description from the [README opening paragraph](offsite-drafts.md#readme-opening-paragraph) and the link. Approach UCSF News only when there is real news, such as a published paper.

**Risk.** None; the page owners decide.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

## Webmaster accounts

### Google Search Console

- [ ] Done

**What.** Create a URL-prefix property for `https://biorouter.ucsf.edu/`, verify it with an HTML file, confirm the Search generative AI control is on include, and submit the sitemap.

**Why.** Search Console's generative AI performance report and its Insights card are Google's own data on how Biorouter appears in AI Overviews and AI Mode (G1-01 to G1-03, G5-14). A Domain property would need a DNS record on ucsf.edu, which means UCSF IT, so a URL-prefix property with a file is the practical route (G4-18, not re-verified).

**Steps.**

1. Sign in with a Google account the lab will keep (a shared lab account outlives any one person).
2. Add property, URL prefix, `https://biorouter.ucsf.edu/`. Choose the HTML file method and download the file Google offers.
3. Change the SEO check first. As written on 2026-12-03, `landing/scripts/check-seo.mjs` fails on any `landing/*.html` that `seo-pages.mjs` does not list and has no exemption for a verification file, so committing the file alone would fail the deploy's SEO step. Add an exemption for that one file name (not a pattern), with a mutant test in `check-seo.test.mjs` showing that any other unlisted page still fails. This changes a CI check, so it gets an ordinary code review in the pull request, separate from this item's approval.
4. In the same small pull request, commit the verification file unchanged to `landing/`. Merge it, wait for the deploy, then press Verify. The file must stay on the site for as long as the property is used.
5. Open Settings, Search generative AI, and confirm it says include; leave it there (G1-11).
6. Open Sitemaps and submit `https://biorouter.ucsf.edu/sitemap.xml` once the sitemap is live.
7. Use URL Inspection on the home page and the six guide pages, and request indexing where Google does not have a page. This is not optional; it is the item [right after the deploy](#right-after-the-deploy-submit-the-sitemap-and-inspect-the-pages) below.
8. From then on, read Performance, Generative AI and the Insights card's "Generative AI features" section on the dates in [measurement](measurement.md#after-live-pending). Both may be missing at first: the report is absent while a property has too few AI impressions, and the December 2026 features roll out gradually (G1-01, G1-03).

**Risk.** Low. The verification file only proves control of the site and is safe to publish; it must not be listed in the sitemap or given an SEO block, which is why steps 3 and 4 exempt it rather than adding it to `seo-pages.mjs`. If the account belongs to one person and they leave, access is lost, hence step 1.

**Approval.** [x] approved [ ] declined. By: Wanjun Gu Date: 2026-12-04, the Google account the owner chose and the HTML file method. Steps 2 to 4 are done: the property exists, and [pull request #625](https://github.com/BaranziniLab/biorouter/pull/625) added the exemption, its mutant test and the file, live since 2026-12-05. Pressing Verify and the steps after it are next.

### Bing Webmaster Tools

- [ ] Done

**What.** Add the site to Bing Webmaster Tools by importing it from Search Console, confirm the sitemap, and use the AI Performance report.

**Why.** Bing's AI Performance report (public preview since February 2026) shows citations of the site in Copilot, Bing's AI summaries and some partner surfaces, with cited pages and grounding queries (M1-10, M2-11). The research found no comparable report from any other engine, though that search was not exhaustive.

**Steps.**

1. After the Search Console item is done, sign in to Bing Webmaster Tools and choose the import from Google Search Console (G4-18, not re-verified). If import is not offered, verify with Bing's XML file (`BingSiteAuth.xml`) in `landing/` instead.
2. Check that the sitemap was imported, or submit `https://biorouter.ucsf.edu/sitemap.xml`.
3. Read the AI Performance report monthly (see [measurement](measurement.md#after-live-pending)).

**Risk.** Low. The import shares the list of verified sites with Microsoft.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### Right after the deploy: submit the sitemap and inspect the pages

- [ ] Done

**What.** On the day the site changes deploy, submit `https://biorouter.ucsf.edu/sitemap.xml` in Google Search Console and in Bing Webmaster Tools, and run Search Console's URL Inspection on the home page and on each of the six guide pages, requesting indexing for any page Google does not have.

**Why.** Submitting the sitemap and inspecting the pages tells Google and Bing about the new pages at once, instead of waiting for them to be found. On 2026-12-04 (UTC), the same work for the gptr R package found through URL Inspection that its documentation home page was "unknown to Google", with no referring page or sitemap detected, until indexing was requested. Biorouter's six guide pages are new URLs, and the site had no sitemap before this work.

**Steps.**

1. This needs the [Google Search Console](#google-search-console) and [Bing Webmaster Tools](#bing-webmaster-tools) properties verified. If the deploy comes first, do these steps on the day both are verified.
2. Check that `https://biorouter.ucsf.edu/sitemap.xml` answers 200 and lists the home page and the guide pages.
3. In Search Console, open Sitemaps and submit `sitemap.xml`. In Bing Webmaster Tools, open Sitemaps and submit the same URL, or confirm that the import from Search Console brought it in.
4. In Search Console, run URL Inspection on `https://biorouter.ucsf.edu/` and on `faq.html`, `local-models.html`, `mcp-client.html`, `browser-access.html`, `knowledge-bases.html` and `r-and-python.html` under the same address. For a page that is not on Google, or that Google shows with its old title or description (the home page's title changed in this work), choose Request indexing.
5. Write what each inspection said in the live "after" table in [measurement](measurement.md#after-live-pending).

**Risk.** None: these steps only ask the two engines to read public pages.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### IndexNow

- [ ] Done

**What.** Host an IndexNow key file at the site root and add a deploy step that tells IndexNow which URLs changed.

**Why.** Microsoft recommends IndexNow, with an accurate sitemap `lastmod`, to keep Bing and Copilot fresh (M1-11, partly supported). The mechanics and limits come from indexnow.org and were not verified in this research (G4-17).

**Steps.**

1. Generate a key as indexnow.org describes and commit `landing/<key>.txt` containing it.
2. Add a step after the deploy in `.github/workflows/deploy-landing.yml` that posts the changed canonical URLs (only those) to `https://api.indexnow.org/indexnow`, and that never fails the deploy when the ping fails.
3. After the first deploy, check Bing Webmaster Tools for the submitted URLs.

**Risk.** Low. The key is public by design. The deploy would contact a third-party service on every run, which is why it needs approval.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

### A Brave Search check

- [ ] Done

**What.** Check that Brave Search indexes the site.

**Why.** Reports from March 2025 indicated Claude's web search used Brave Search (M1-07); that is old evidence, so this is a check, not a strategy.

**Steps.** Search `site:biorouter.ucsf.edu` at <https://search.brave.com/>. If the main pages are missing, look for a page-submission option on Brave's site (whether one exists was not verified in this research) and record what was found in [measurement](measurement.md).

**Risk.** None.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

## Re-measurement dates

- [ ] Done

**What.** Record the date the site changes deploy, and hold the follow-up measurements to it.

**Why.** Without fixed dates the "after" half of [measurement](measurement.md) never happens. Indexing takes time, so the query baseline is re-run four and eight weeks after the deploy rather than the next day.

**Steps.**

1. When the site changes from [pull request #621](https://github.com/BaranziniLab/biorouter/pull/621) merge and deploy, write the date in [measurement](measurement.md#after-live-pending). Done: they deployed on 2026-12-04.
2. The same day: the sitemap submissions and URL Inspection ([right after the deploy](#right-after-the-deploy-submit-the-sitemap-and-inspect-the-pages)), then live probes, Lighthouse, the head audit, Google's Rich Results Test and the schema.org validator.
3. Deploy date plus 4 weeks: re-run the 33 queries, and read Search Console and Bing for the first time if they are set up.
4. Deploy date plus 8 weeks: re-run the queries again and re-check the off-site items done by then.
5. Monthly after that: Search Console's generative AI report and Insights card, and Bing's AI Performance report.

**Risk.** None.

**Approval.** [ ] approved [ ] declined. By: __________ Date: __________

## Optional and deferred

- **Stale results for the old site.** Search results still list pages of baranzinilab.github.io/biorouter-landing, which return 404 (M4-09). The default is to leave them for search engines to recrawl. Google offers a tool for removing outdated content from results; whether it suits this case was not verified in this research.
- **Directories and registries.** Hugging Face, mcp.so, Glama, PulseMCP, Smithery and the official MCP Registry (which lists servers, so it would apply to the extensions, not the app) are deferred until after the first re-measurement (M4-05, M4-06).
- **Wikipedia.** Not proposed: Biorouter does not meet the notability guideline, and lab members should not write the article (M4-10).

## Related documentation

- [Off-site drafts](offsite-drafts.md): the text the items above need
- [Strategy](strategy.md): why each item is on this list, and what was left off
- [Measurement](measurement.md): where results are recorded
- [Research report](research-report.md): the findings cited by identifier
