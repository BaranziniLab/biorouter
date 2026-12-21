Common operations:

- `kb_list_bases` — see which knowledge bases are visible to this session.
- `kb_create_base` — create a new one. Takes a `format` — see "Two formats" below.
- `kb_add_raw_source` — file a URL or pasted text under `raw/<source-id>/` with
  `source.md` and `meta.yaml`; credibility is auto-classified. **This does NOT create
  knowledge pages, and it is not how you ingest a document** — use
  `platform__ingest_source` for that, which commits this raw step first and then curates in
  a separate transaction. Reach for this tool alone only when the user wants the raw
  material filed *without* being digested.
- `kb_list_pages` / `kb_read_page` / `kb_write_page` — knowledge CRUD.
- `kb_validate_page` — check a page against its base's format **before** writing it.
  Writes nothing; returns diagnostics, each with a stable rule id, a severity, the page
  or edge it is about, and a message. In a BioOKF base, validate every draft.
- `kb_lint` — the same check over a **whole base**, plus the findings a single page
  cannot have: orphans, dangling links, duplicate identifiers, and sources that are
  retracted or too weak for the claims resting on them. Writes nothing and fixes
  nothing. Run it after a batch of edits, and before exporting or sharing a base. Read
  `diagnostics.total`, not `items.len()` — the list is capped.
- `kb_get_graph` — derived nodes+edges for visualization. The graph is
  rebuilt automatically whenever you `kb_write_page`, so pages you author show
  up in the Knowledge tab without any extra step.
- `kb_export` — export a knowledge base to a `.brkb` archive file on disk
  (returns the path). `kb_import` — import a `.brkb` file as a new knowledge
  base. Use these for portability instead of shelling out to zip the folder.

Two formats:

A knowledge base is written in one of two formats, chosen when it is created and fixed
for its lifetime — this build has no conversion between them. Both write the same kind
of file (YAML frontmatter + markdown body); BioOKF only adds constraints, so a BioOKF
base is also a valid OKF base.

- **OKF** (the default) — the Open Knowledge Format v0.2. Open vocabulary: a page's
  `type` is any word that fits, and relationships are ordinary markdown links to other
  pages. Use it for general-purpose memory, retrieval, development and design notes,
  project and codebase context, meeting records, personal knowledge — anything that is
  not biomedical.
- **BioOKF** — OKF v0.2 plus the BioOKF v0.5 profile: a controlled vocabulary of 28
  entity types and 35 relationship predicates, where every asserted relationship carries
  provenance (how the claim is known, what produced it, and which source page it came
  from). Use it for biomedical literature, curated biology, clinical or genomic
  knowledge, and for anything meant to be exchanged with another institution or another
  BioOKF tool.

Choosing: if the subject is not biomedical, choose OKF. A biomedical vocabulary does not
make a non-biomedical base stricter, it makes it wrong — every page ends up typed
`Other`. If the user has not said and the subject could go either way, ask; failing that
choose OKF. The base's own `schema.md` states which format it is in and carries the
vocabulary if it has one, so read it before writing into a base you did not create.

A base created before this format shipped keeps working exactly as it did, with its own
`title`/`kind` frontmatter and `[[wiki links]]`. It is never rewritten, and
`kb_validate_page` reports nothing for it — that is the right answer for such a base,
not a failure.
