# Skills capability

> **What this is.** User guide to the built-in Skills capability: where skills are discovered from on disk, how to get more of them, and a worked GWAS-pipeline example showing a skill steering the agent.
> **Status:** Current. Discovery from `.agents/skills/` and `~/.config/agents/skills/` is the shipped behaviour, and the capability is enabled by default.
> **Audience:** end users.

The Skills capability loads *skills* — reusable sets of instructions that teach BioRouter how to perform a specific task or follow a particular workflow. BioRouter discovers skills at startup and applies them when they are relevant to your request, without you having to name them.

Skills are read from `.agents/skills/` in your project directory and `~/.config/agents/skills/` globally. That layout is shared with other AI coding agents, so a skill you write is portable rather than BioRouter-specific.

> **Note.** This capability is **enabled by default**. Its internal registration still uses the legacy `PlatformExtensionDef` type; that storage name does not make it an installed extension. The configuration walkthrough below is only needed if you previously disabled it, or want to confirm its state.

## Built-in office contexts

Settings → Chat → Contexts includes Word documents (`office-word`), PowerPoint
(`office-powerpoint`), Excel spreadsheets (`office-excel`), and PDF documents
(`office-pdf`). They ship in the binary and are restored at startup. They do not
require installing a vendor skill package or the BiorOffice extension. Those
switches set the default; one chat can differ from it, through **Built-in
contexts** in the composer's Skills list, in either direction.

The session prompt contains a short format-to-context routing hint, not the four
instruction bodies. For a relevant request the agent calls `skills__loadSkill`
for the matching context. This is model-directed selection, not a deterministic
keyword classifier. Unrelated tasks should not load any office context. Settings
switches remove routing hints; existing explicit-load semantics remain unchanged.
Per-session skill revocation still refuses loads.

Workflows can explicitly load just the methods they need:

```yaml
skills:
  - office-word
  - office-pdf
```

Contexts provide methods, not executables. Authoring needs the Developer capability
and a Python environment with the task's libraries: `python-docx`, `python-pptx`,
`openpyxl`, or `pypdf`/`reportlab`/`pdfplumber`. Isolated dependency setup is described
in each context. LibreOffice provides Office rendering and spreadsheet recalculation;
Poppler provides PDF page images. Missing tools are reported rather than silently
counted as verified. Native Office features require verification in the intended app.

See [office context compatibility](../../design/office-context-compatibility.md) for
scope, portability decisions, and verification commands.

## Configuration

1. Run the `configure` command:

   ```bash
   biorouter configure
   ```

2. Choose `Toggle Extensions`, then confirm `skills` is enabled:

   ```text
   ┌   biorouter-configure
   │
   ◇  What would you like to configure?
   │  Toggle Extensions
   │
   ◆  Enable capabilities and extensions: (use "space" to toggle and "enter" to submit)
   │  ● skills
   └  Extension settings updated successfully
   ```

## Where skills come from

You can write skills yourself, or install ready-made ones. Most users do the latter: BioRouter's marketplace, **BAAM**, publishes a catalogue of installable extensions and skills that the app can install in one click, and the skills themselves live in the `BaranziniLab/biorouter-skills` repository — 132 of them, grouped into core, developer and biomedical categories (the 63 biomedical ones are packages of 570 skills) (single-cell, variant calling, differential expression, pathway analysis, clinical biostatistics, and so on). Browse them on the [BAAM skills gallery](http://biorouter.ucsf.edu/skills.html).

> **Note.** A skill's identity comes from the `name` in its frontmatter, not from its directory name. BioRouter parses each `SKILL.md` and keys the skill by `metadata.name`, so a skill stored in `run-gwas/` but declaring `name: gwas-pipeline` is known to BioRouter as `gwas-pipeline`. Keeping the two the same avoids confusion, but the frontmatter is what wins.

## Files that come with a built-in skill

Some skills that ship with BioRouter come with extra files, such as the checklists of `develop-biorouter-skill`. BioRouter gives these files to the agent as text every time the skill loads. On macOS and Linux it also keeps a read-only copy in `~/.config/biorouter/skills/.biorouter-assets/`. Each copy is checked against the version BioRouter ships, and a copy that was changed is not used. You do not need to touch that folder. If you remove it, BioRouter writes it again at the next start. The agent's text editor refuses to change anything in `~/.config/biorouter/skills/`, including skills you installed there, so the agent cannot edit an installed skill in place: it writes the skill in the working folder, and you install it from there. The agent's shell is kept out of that folder only when the shell sandbox (`BIOROUTER_SHELL_SANDBOX`) is on, and it is **off by default**. With it off, the agent's shell can change files there: a changed supporting file is then refused when the skill loads, and a changed built-in `SKILL.md` is used as changed until BioRouter puts it back at the next start. The Word, Excel and PDF tools of Web & Documents do not check this folder either, but they ask you before every file they write. To add or replace a skill, use **Add Skill** on the Skills page, or run `biorouter skill install` in your own terminal (`--force` replaces an installed copy). The details are in [The skill catalog](../skill-catalog.md#files-a-built-in-skill-ships-and-the-read-only-skills-folder-j-p01).

## Example usage

Suppose BioRouter discovers this skill on startup at `~/.config/agents/skills/run-gwas/SKILL.md`:

```markdown
---
name: gwas-pipeline
description: Safe procedure for running a genome-wide association analysis
---

# GWAS Analysis

## Pre-analysis Checklist
1. Ensure genotype QC has passed
2. Check that the phenotype file is finalized
3. Confirm covariates (age, sex, ancestry PCs) are defined

## Analysis Steps
1. Create an analysis branch from main
2. Run sample- and variant-level QC filters
3. Run the association tests, then apply genomic control
4. Generate a Manhattan plot and review for genomic inflation
```

Because of the rule above, BioRouter registers this skill as `gwas-pipeline`.

### BioRouter prompt

```text
Run the GWAS on the current dataset
```

### BioRouter output

I'll help you run the GWAS on the current dataset. Let me first load the GWAS pipeline skill to follow the safe analysis procedure.

I can see you're working in the **`new-cohort`** dataset with some unprocessed files. Before proceeding with the association analysis, I need to follow the safe analysis procedure.

#### ⚠️ Pre-analysis confirmation required

According to the GWAS pipeline skill, I need to complete the following checklist:

**Pre-analysis Checklist**

1. **Ensure genotype QC has passed** - Has QC been run?
2. **Check that the phenotype file is finalized** - Is the phenotype definition locked?
3. **Confirm covariates are defined** - Are age, sex, and ancestry PCs available?

**Analysis Steps (once confirmed)**

1. Create an analysis branch from main
2. Run sample- and variant-level QC filters
3. Run the association tests, then apply genomic control
4. Generate a Manhattan plot and review for genomic inflation

**Before I proceed, please confirm:**

1. ✅ Has genotype QC passed for the `new-cohort` dataset?
2. ✅ Is the phenotype file finalized?
3. ✅ Are the covariates (age, sex, ancestry PCs) defined?
4. ✅ Are you sure you want to run the GWAS on the `new-cohort` dataset?

Please confirm these items and I'll proceed with the analysis.

The transcript ends there: the skill's whole purpose in this example is to stop BioRouter before an expensive, hard-to-undo analysis and make it ask for confirmation first.

## Related documentation

- [Extensions and skills guide](../extensions-and-skills-guide.md) — the same ground from the configuration side: installing skills, and where they are stored.
- [Context engineering](../../agent-loop/context-engineering.md) — how skills are selected and injected into the model's context.
- [Installation](../../getting-started/installation.md) — the list of capabilities enabled out of the box.
