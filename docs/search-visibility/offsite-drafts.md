# Search visibility off-site drafts

> **What this is.** Ready-to-paste text for the [owner checklist](owner-checklist.md) items that need text: GitHub repository descriptions and topics, the README opening paragraph, an awesome-mcp-clients entry, a lab news item, a Zenodo description and a `CITATION.cff` draft.
> **Status:** Current. Drafted on 2026-12-03; nothing here has been posted or applied. Each block is used only after its checklist item is approved.
> **Audience:** the Biorouter project owner, and whoever carries out an approved checklist item.

Every capability statement below was checked against the repository's own documentation on 2026-12-03: the [README](../../README.md), [privacy tiers](../security/privacy-tiers.md), the [provider documentation](../providers/README.md) and [browser access](../deployment/browser-access.md). The drafts follow four rules from the [strategy](strategy.md): the name is spelled "Biorouter" and "BAAM"; no version numbers and no counts of skills, extensions or users, because both go stale; no compliance claims (the privacy controls prevent accidents, they are not a certification); and no wording that a page of the lab's own could not say plainly.

On 2026-12-04 the owner settled the shared wording these drafts use: the one-line description is "Biorouter is an open-source AI research environment for biomedical science, built at UCSF." ("free" is dropped, because open source already implies it; short descriptions name UCSF rather than the lab; any mention of the Baranzini Lab also names Wanjun Gu), and privacy is described with one agreed sentence. The README section below has been updated; the other drafts are updated to that wording when their checklist item comes up, so read them with it applied.

Repository facts quoted here were read with `gh` 2.105.0 on 2026-12-03. GitHub topics must be lowercase letters, digits and hyphens, and a repository may have at most 20.

## Repository descriptions and topics

### BaranziniLab/biorouter

Current description (2026-12-03): "A secure AI-native biomedical research environment". Current homepage: `https://biorouter.ucsf.edu`. No topics.

Description (279 characters):

```text
Free, open source AI research environment for biomedical work, from the Baranzini Lab at UCSF. Desktop app (macOS, Windows, Linux), command line and browser, with local, institutional or commercial models, MCP extensions and skills, and private chats that stay on private models.
```

Topics (20):

```text
ai-agent,mcp-client,model-context-protocol,llm,local-llm,llama-cpp,ollama,biomedical,bioinformatics,computational-biology,research-software,agent-skills,knowledge-base,jupyter,jupyterhub,desktop-app,cli,rust,ucsf,open-source
```

Each topic matches something the documentation states: the MCP client and the extensions ([extensions and skills](../extensions/extensions-and-skills-guide.md)), local models through the bundled llama.cpp server or Ollama ([Llama Server](../providers/llama-server/README.md), [Ollama](../providers/ollama/README.md)), knowledge bases ([knowledge bases](../knowledge-base/README.md)), JupyterLab through the Jupyter AI persona and JupyterHub through `biorouter serve` ([Jupyter AI persona](../integrations/jupyter-ai-persona.md), [browser access](../deployment/browser-access.md)), and the Rust backend.

### Skills, workflows and models repositories

**BaranziniLab/biorouter-skills.** Current description: "BioRouter skills collection" (capital R). No homepage, no topics.

Description (195 characters):

```text
Skills for Biorouter, the open source AI research environment from the Baranzini Lab at UCSF. Skills are published as release assets and installed from the BAAM marketplace at biorouter.ucsf.edu.
```

Homepage: `https://biorouter.ucsf.edu/baam.html`. Topics:

```text
biorouter,agent-skills,ai-agent,llm,bioinformatics,biomedical,computational-biology,research-software,ucsf
```

**BaranziniLab/biorouter-workflows.** Current description: "Community workflows for BioRouter - AI-powered biomedical research environment". No homepage, no topics.

Description (206 characters; the second sentence is the README's own description of a workflow):

```text
Shareable workflows for Biorouter, the open source AI research environment from the Baranzini Lab at UCSF. A workflow records the models, extensions, prompts and skills behind an analysis, but not its data.
```

Homepage: `https://biorouter.ucsf.edu/baam.html`. Topics:

```text
biorouter,workflows,ai-agent,llm,bioinformatics,biomedical,reproducible-research
```

**BaranziniLab/biorouter-models.** Keep the current description, which is accurate. Homepage: `https://biorouter.ucsf.edu/docs.html`. Topics:

```text
biorouter,speech-to-text,dictation,whisper-cpp
```

The commands, one per repository:

```bash
gh repo edit BaranziniLab/biorouter-skills \
  --description "Skills for Biorouter, the open source AI research environment from the Baranzini Lab at UCSF. Skills are published as release assets and installed from the BAAM marketplace at biorouter.ucsf.edu." \
  --homepage "https://biorouter.ucsf.edu/baam.html" \
  --add-topic "biorouter,agent-skills,ai-agent,llm,bioinformatics,biomedical,computational-biology,research-software,ucsf"

gh repo edit BaranziniLab/biorouter-workflows \
  --description "Shareable workflows for Biorouter, the open source AI research environment from the Baranzini Lab at UCSF. A workflow records the models, extensions, prompts and skills behind an analysis, but not its data." \
  --homepage "https://biorouter.ucsf.edu/baam.html" \
  --add-topic "biorouter,workflows,ai-agent,llm,bioinformatics,biomedical,reproducible-research"

gh repo edit BaranziniLab/biorouter-models \
  --homepage "https://biorouter.ucsf.edu/docs.html" \
  --add-topic "biorouter,speech-to-text,dictation,whisper-cpp"
```

### Extension repositories

The 38 public extension repositories keep their descriptions, which already share one accurate pattern ("Biorouter extension for ..."). Each gets the BAAM page as its homepage, five shared topics and a few subject topics taken from its own description.

Shared topics: `biorouter`, `biorouter-extension`, `mcp`, `mcp-server`, `model-context-protocol`.

| Repository | Subject topics |
|---|---|
| biorouter-adaptyv-bio-foundry | adaptyv-bio, protein-engineering |
| biorouter-benchling | benchling, electronic-lab-notebook |
| biorouter-biomcp | biomcp, genomics, clinical-trials |
| biorouter-cellxgene-census | cellxgene, single-cell |
| biorouter-chemoinformatics | cheminformatics, rdkit, pubchem, chembl |
| biorouter-clinical-variant | clinvar, gnomad, variant-annotation |
| biorouter-depmap | depmap, cancer-research |
| biorouter-dnanexus | dnanexus, genomics |
| biorouter-ginkgo-cloud-lab | cloud-lab, lab-automation |
| biorouter-imaging-data-commons | imaging-data-commons, medical-imaging |
| biorouter-labarchives | labarchives, electronic-lab-notebook |
| biorouter-lamindb | lamindb, data-lineage |
| biorouter-latch-bio | latch-bio, bioinformatics-workflows |
| biorouter-literature | literature-search, pubmed, openalex |
| biorouter-markitdown | markitdown, markdown, document-conversion |
| biorouter-modal | modal, cloud-computing |
| biorouter-ncbi | ncbi, entrez, pubmed |
| biorouter-office | docx, xlsx, pptx |
| biorouter-omero | omero, microscopy |
| biorouter-open-computer-use | computer-use, desktop-automation |
| biorouter-open-notebook | electronic-lab-notebook, provenance |
| biorouter-opentrons | opentrons, lab-automation |
| biorouter-playwright | playwright, browser-automation |
| biorouter-primekg | primekg, knowledge-graph, precision-medicine |
| biorouter-protein-structure | protein-structure, alphafold, uniprot |
| biorouter-protocols-io | protocols-io, lab-protocols |
| biorouter-public-bio-databases | ensembl, uniprot, ncbi |
| biorouter-rowan-molecular-modeling | molecular-modeling, computational-chemistry |
| biorouter-scientific-web-research | web-search, exa, tavily |
| biorouter-single-cell-omics | scanpy, anndata, single-cell |
| biorouter-spoke | knowledge-graph, biomedical-knowledge-graph |
| biorouter-structured-paper-search | literature-search, scholarly-literature |
| biorouter-tamarind-bio | tamarind-bio, computational-biology |
| biorouter-ucsf-cdw | ucsf, clinical-data, ehr |
| biorouter-ucsf-hpc | ucsf, hpc, slurm |
| biorouter-ucsf-omop | ucsf, omop, text-to-sql, clinical-data |
| biorouter-workflow-runner | nextflow, snakemake, cwl, cromwell |
| biorouter-zotero | zotero, reference-management |

Edit one repository by hand first (for example `biorouter-spoke`) and look at it on GitHub. Then save the script below to a file and run it with `bash` (it uses a here-document, so do not paste it into an interactive zsh). `--add-topic` adds to whatever topics a repository already has; it never removes one. A repository that fails (for example a renamed one) is reported and skipped, the rest still run, and the script exits non-zero at the end listing what was not updated.

```bash
#!/bin/bash
# Sets the homepage and topics of every Biorouter extension repository.
# Each line below: a repository name, a space, then its subject topics.
set -uo pipefail
shared="biorouter,biorouter-extension,mcp,mcp-server,model-context-protocol"
failed=""
while read -r repo subject; do
  [ -z "$repo" ] && continue
  echo "== $repo"
  # </dev/null keeps gh from reading the rest of the list as its input.
  if ! gh repo edit "BaranziniLab/$repo" \
      --homepage "https://biorouter.ucsf.edu/baam.html" \
      --add-topic "$shared,$subject" </dev/null; then
    echo "FAILED $repo" >&2
    failed="$failed $repo"
  fi
done <<'EOF'
biorouter-adaptyv-bio-foundry adaptyv-bio,protein-engineering
biorouter-benchling benchling,electronic-lab-notebook
biorouter-biomcp biomcp,genomics,clinical-trials
biorouter-cellxgene-census cellxgene,single-cell
biorouter-chemoinformatics cheminformatics,rdkit,pubchem,chembl
biorouter-clinical-variant clinvar,gnomad,variant-annotation
biorouter-depmap depmap,cancer-research
biorouter-dnanexus dnanexus,genomics
biorouter-ginkgo-cloud-lab cloud-lab,lab-automation
biorouter-imaging-data-commons imaging-data-commons,medical-imaging
biorouter-labarchives labarchives,electronic-lab-notebook
biorouter-lamindb lamindb,data-lineage
biorouter-latch-bio latch-bio,bioinformatics-workflows
biorouter-literature literature-search,pubmed,openalex
biorouter-markitdown markitdown,markdown,document-conversion
biorouter-modal modal,cloud-computing
biorouter-ncbi ncbi,entrez,pubmed
biorouter-office docx,xlsx,pptx
biorouter-omero omero,microscopy
biorouter-open-computer-use computer-use,desktop-automation
biorouter-open-notebook electronic-lab-notebook,provenance
biorouter-opentrons opentrons,lab-automation
biorouter-playwright playwright,browser-automation
biorouter-primekg primekg,knowledge-graph,precision-medicine
biorouter-protein-structure protein-structure,alphafold,uniprot
biorouter-protocols-io protocols-io,lab-protocols
biorouter-public-bio-databases ensembl,uniprot,ncbi
biorouter-rowan-molecular-modeling molecular-modeling,computational-chemistry
biorouter-scientific-web-research web-search,exa,tavily
biorouter-single-cell-omics scanpy,anndata,single-cell
biorouter-spoke knowledge-graph,biomedical-knowledge-graph
biorouter-structured-paper-search literature-search,scholarly-literature
biorouter-tamarind-bio tamarind-bio,computational-biology
biorouter-ucsf-cdw ucsf,clinical-data,ehr
biorouter-ucsf-hpc ucsf,hpc,slurm
biorouter-ucsf-omop ucsf,omop,text-to-sql,clinical-data
biorouter-workflow-runner nextflow,snakemake,cwl,cromwell
biorouter-zotero zotero,reference-management
EOF
if [ -n "$failed" ]; then
  echo "Not updated:$failed" >&2
  exit 1
fi
```

Check the result afterwards:

```bash
gh repo list BaranziniLab --limit 200 --json name,homepageUrl,repositoryTopics,visibility \
  --jq '.[] | select(.visibility=="PUBLIC") | select(.name|startswith("biorouter-")) | "\(.name)\t\(.homepageUrl)\t\([.repositoryTopics[]?.name]|join(","))"'
```

A repository added after 2026-12-03 is not in the table; give it the shared topics and two or three subject topics from its description.

### Broccolito/biorouter-codegraph

Only the homepage changes, from the dead `https://baranzinilab.github.io/biorouter-landing/baam.html` to `https://biorouter.ucsf.edu/baam.html`. The command is in the [owner checklist](owner-checklist.md#stale-homepage-on-broccolitobiorouter-codegraph).

## README opening paragraph

Goes directly under the centred header block of the repository's `README.md`, before the paragraph that begins "Biomedical research asks two things of AI at once". The version badge above it is left alone. The bold tagline under the title becomes "An open-source AI research environment for biomedical science, built for protected health data", the wording the owner chose on 2026-12-04 in place of "A secure AI-native biomedical research environment". The owner approved the paragraph and the tagline on 2026-12-04, and [pull request #629](https://github.com/BaranziniLab/biorouter/pull/629) makes the change when it merges. The same pull request changes the README's later line "It is built at the Baranzini Lab at UCSF" to "It is built by Wanjun Gu in the Baranzini Lab at UCSF", because any mention of the lab also names Wanjun Gu.

```markdown
Biorouter is an open-source (Apache 2.0) AI research environment for biomedical science, available as a desktop app for macOS, Windows and Linux, a command line tool, and a browser interface (`biorouter serve`). It works with local models (the bundled Llama Server or Ollama), institutional models and commercial APIs, and connects tools through Model Context Protocol (MCP) extensions and skills from the BAAM marketplace. Once a chat has used a private model or private data, Biorouter keeps it off public models while privacy protection is on; this helps prevent accidental disclosure and is not a compliance certification. Used with local models or models your institution hosts and has approved, Biorouter can be part of a HIPAA-compliant workflow; compliance depends on your institution's setup and agreements, and Biorouter itself is not certified. It is built at UCSF, and anyone can download and use it.
```

Where each statement comes from: the license, the three desktop platforms and the model table are in the current README; `biorouter serve` is in [browser access](../deployment/browser-access.md); the privacy sentence, which the owner chose on 2026-12-04, is stated in [privacy tiers](../security/privacy-tiers.md), whose "What shipped, and what did not" section lists the gaps, and it keeps the condition "while privacy protection is on" because the protection can be turned off. The HIPAA sentence, also the owner's choice that day, follows [handling patient and sensitive data](../security/data-privacy-and-phi.md): compliance is established per data flow, and Claude Code and Codex are public providers with no business associate agreement, which is why it names only local and institution-hosted models. Both sentences must stay whole if the paragraph is shortened, because the opening lines are the part most likely to be quoted on their own. The paragraph never says Biorouter is compliant or certified, and must not be edited to.

## awesome-mcp-clients entry

The format below copies the entries in punkpeye/awesome-mcp-clients as read through the GitHub API on 2026-12-03: an `###` heading, a two-column HTML table with the same row labels, then a description. "MacOS" follows the list's own spelling. Two parts are unverified and must be checked against the list on the day the pull request is opened: whether the row labels have changed since 2026-12-03, and where the entry goes (the list's contributing guide asks for alphabetical order, but the entries were not in alphabetical order on 2026-12-03).

Contents line, under "Clients":

```markdown
    - [Biorouter](#biorouter)
```

The entry:

```markdown
### Biorouter

<table>
<tr><th align="left">GitHub</th><td>https://github.com/BaranziniLab/biorouter</td></tr>
<tr><th align="left">Website</th><td>https://biorouter.ucsf.edu</td></tr>
<tr><th align="left">License</th><td>Apache 2.0</td></tr>
<tr><th align="left">Type</th><td>Desktop app, CLI, web interface</td></tr>
<tr><th align="left">Platforms</th><td>Linux, Windows, MacOS</td></tr>
<tr><th align="left">Pricing</th><td>Free</td></tr>
<tr><th align="left">Programming Languages</th><td>Rust, TypeScript</td></tr>
</table>

**Biorouter** is an open source AI research environment for biomedical work from the Baranzini Lab at UCSF. It is an MCP client that runs as a desktop app, a command line tool or a browser interface, with local models (a bundled llama.cpp server or Ollama), institutional endpoints or commercial APIs. Extensions are MCP servers, installed from the BAAM marketplace or added by hand, and skills add reusable procedures for tasks such as literature review and single-cell analysis.
```

Pull request title: `Add Biorouter`. Pull request body:

```text
Adds Biorouter, an open source MCP client for biomedical research (desktop app, CLI and browser interface). Disclosure: I maintain Biorouter at the Baranzini Lab, UCSF. I placed the entry <where, and why>.
```

## Lab news item

About 150 words, for baranzinilab.ucsf.edu. The title and text avoid version numbers and counts so the item stays true.

```text
Biorouter: a free, open source AI research environment for biomedical work

Biorouter, built in our lab, is free and open source under the Apache 2.0 license, and anyone can download it from biorouter.ucsf.edu. It runs as a desktop app on macOS, Windows and Linux, as a command line tool, and in a browser through biorouter serve, including behind a reverse proxy or on JupyterHub.

Researchers choose their models: a local model on their own computer (the bundled Llama Server or Ollama), an institutional model such as UCSF Versa, or a commercial API. Extensions and skills from the BAAM marketplace connect Biorouter to the literature, the SPOKE knowledge graph, omics tools and lab systems, and knowledge bases turn papers into linked notes.

Chats that have used a private model or private data are kept away from public models. This prevents accidental disclosure; it is not a compliance certification.

Source code: https://github.com/BaranziniLab/biorouter
```

## Zenodo description

For the Zenodo record's description field, once the integration is on:

```text
Biorouter is a free, open source (Apache 2.0) AI research environment for biomedical work, developed at the Baranzini Lab, University of California, San Francisco. It runs as a desktop app for macOS, Windows and Linux, a command line tool and a browser interface, and works with local, institutional and commercial language models, Model Context Protocol (MCP) extensions and skills. This record archives the source code of each release.
```

## CITATION.cff draft

For the repository root. The title and authors are the README's own BibTeX entry. Affiliations and ORCID iDs are left out until each author confirms them, and there is no `version` or `date-released`, because Zenodo's record carries those per release; add the DOI once Zenodo has minted it.

```yaml
cff-version: 1.2.0
message: "If you use Biorouter in your research, please cite it as below."
type: software
title: "UCSF Biorouter: An AI-Powered Integrated Research Environment"
authors:
  - family-names: Gu
    given-names: Wanjun
  - family-names: Bellucci
    given-names: Gianmarco
  - family-names: Baranzini
    given-names: Sergio E.
repository-code: "https://github.com/BaranziniLab/biorouter"
url: "https://biorouter.ucsf.edu/"
license: Apache-2.0
abstract: >-
  Biorouter is a free, open source AI research environment for biomedical
  work. It runs as a desktop app for macOS, Windows and Linux, a command line
  tool and a browser interface, and works with local, institutional and
  commercial language models, Model Context Protocol (MCP) extensions and
  skills.
keywords:
  - ai-agent
  - model-context-protocol
  - biomedical
  - bioinformatics
  - research-software
```

## Related documentation

- [Owner checklist](owner-checklist.md): the approval, steps and risk for each block above
- [Strategy](strategy.md): why the drafts say what they say, and what they leave out
- [Research report](research-report.md): the off-site findings (M4) behind these items
- [The BAAM catalog](../extensions/baam-catalog.md): the source of truth for extensions and skills, including the repository naming rule
