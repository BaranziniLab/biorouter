"""The provenance record of kit 1.1.0: the credit line, the README section and NOTICE.

The credit line is the one credits.json publishes, so the README section an
adapter carries reads exactly as its BAAM card. The parity tests compare the
kit's port of creditLine and originSentence (landing/scripts/lib/catalog-rules.mjs)
with landing/credits.json for every extension row of landing/catalog/extensions.json,
and are skipped outside a Biorouter checkout.

The PV16 fixtures under landing/scripts/fixtures/pv16/ are what this kit's renderer
writes for three synthetic rows, so the remote repository check is tested against
real renderer output. Two of them list sources the kit refuses (KitRecord), and
stand for hand-made repositories. Rewrite them after a deliberate format change with:

    BRXT_KIT_WRITE_PV16_FIXTURES=1 uv run --frozen python -m unittest discover -s tests -p test_provenance.py
"""

import copy
import json
import os
import re
import sys
import unittest
from pathlib import Path
from unittest import mock

from support import KIT_ROOT, load_source
from brxt_kit import KIT_VERSION, provenance

REPO = KIT_ROOT.parents[1]
LANDING = REPO / "landing"
CATALOG = LANDING / "catalog" / "extensions.json"
CREDITS = LANDING / "credits.json"
PV16 = LANDING / "scripts" / "fixtures" / "pv16"
KIT_DOC = REPO / "docs" / "extensions" / "brxt-adapter-kit.md"
#: What the adapter template's pyproject.toml declares.
KIT_REQUIREMENTS = ["fastmcp>=4.0,<5", "httpx>=0.28.1,<1", "pydantic>=2.11.7,<3"]


def kit_import_problems(kit_imports):
    """How `kit_imports` differs from what the kit's runtime modules (brxt_kit/) import.

    The kit's own files are read with provenance.imported_modules, the reader the
    build uses, so a module the kit starts importing without listing it in
    KIT_IMPORTS fails here, and so does a list that names a module none imports.
    """

    problems = []
    found = {}
    for path in sorted((KIT_ROOT / "brxt_kit").glob("*.py")):
        for module in provenance.imported_modules(path.read_text(encoding="utf-8")):
            if module not in sys.stdlib_module_names and module not in ("__future__", "brxt_kit"):
                found.setdefault(module, path.name)
    for module, where in sorted(found.items()):
        if module not in kit_imports:
            problems.append(f"brxt_kit/{where} imports {module}, which KIT_IMPORTS leaves out")
        if module not in provenance.IMPORT_DISTRIBUTIONS:
            problems.append(f"brxt_kit/{where} imports {module}, which IMPORT_DISTRIBUTIONS does not map")
    for module in kit_imports:
        if module not in found:
            problems.append(f"KIT_IMPORTS lists {module}, which no runtime module of the kit imports")
    return problems


def record(**source):
    base = {
        "origin": "in-house",
        "upstreams": [],
        "ideas_from": [],
        "data_and_services": [],
        "references": [],
        "refused_sources": [],
        "changes": None,
    }
    base.update(source)
    return {"source": base, "contributors": [{"name": "Wanjun Gu", "affiliation": "Baranzini Lab, UCSF", "role": "author"}]}


def upstream(**fields):
    base = {
        "kind": "package",
        "repo": "example/tool",
        "display": "Tool",
        "url": "https://github.com/example/tool",
        "version": "1.2.3",
        "licence": "MIT",
        "copyright": "Copyright (c) 2026 Example Authors",
        "credit": "Example Authors",
        "people": [],
        "use": ["dependency"],
        "what": "Python dependency",
        "owner": "external",
    }
    base.update(fields)
    return base


@unittest.skipUnless(CATALOG.is_file() and CREDITS.is_file(), "needs a Biorouter checkout with landing/")
class CreditsParity(unittest.TestCase):
    """The kit words every extension's line and record as credits.json does."""

    @classmethod
    def setUpClass(cls):
        cls.rows = json.loads(CATALOG.read_text(encoding="utf-8"))["items"]
        cls.credits = json.loads(CREDITS.read_text(encoding="utf-8"))
        cls.records = {r["id"]: {"source": r["source"], "contributors": r["contributors"]} for r in cls.rows}

    def test_the_curator_and_lab_lines_are_the_published_ones(self):
        self.assertEqual(provenance.CURATED_BY, self.credits["curated_by"])
        self.assertEqual(provenance.MADE_BY_LAB, self.credits["made_by_lab"])

    def test_every_extension_line_and_summary_match_credits_json(self):
        self.assertGreater(len(self.rows), 30)
        for row in self.rows:
            with self.subTest(row=row["id"]):
                entry = self.credits["extensions"][row["id"]]
                rec = self.records[row["id"]]
                self.assertEqual(provenance.credit_line(rec), entry["line"])
                self.assertEqual(provenance.origin_sentence(rec), entry["summary"])

    def test_every_source_is_named_pinned_and_linked_as_credits_json_does(self):
        for row in self.rows:
            entry = self.credits["extensions"][row["id"]]
            for u, published in zip(row["source"]["upstreams"], entry["sources"]):
                with self.subTest(row=row["id"], source=published["name"]):
                    self.assertEqual(provenance.source_name(u), published["name"])
                    self.assertEqual(provenance.pin_text(u), published["pin"])
                    self.assertEqual(provenance.http_url(provenance.source_url(u)), published["url"])

    def test_every_active_kit_row_is_a_record_the_kit_carries_with_the_kit_dependencies(self):
        import new_adapter

        _, files = new_adapter.plan(load_source("sample-adapter.json"))
        import tomllib

        kit_requirements = tomllib.loads(files["pyproject.toml"])["project"]["dependencies"]
        self.assertEqual(provenance.requirement_names(kit_requirements), ["fastmcp", "httpx", "pydantic"])
        self.assertEqual(kit_requirements, KIT_REQUIREMENTS)
        kit_rows = [r for r in self.rows if r["status"] == "active" and str(r["source"].get("built_with") or "").startswith("brxt-adapter-kit")]
        self.assertGreaterEqual(len(kit_rows), 16)
        for row in kit_rows:
            with self.subTest(row=row["id"]):
                rec = provenance.load_provenance(copy.deepcopy(self.records[row["id"]]))
                self.assertEqual(provenance.kit_record_problems(rec), [])
                # The declared three and every distribution the vendored kit imports, mcp included.
                self.assertEqual(provenance.missing_dependencies(rec, kit_requirements), [])
                mcp = [u for u in rec["source"]["upstreams"] if u.get("name") == "mcp"]
                self.assertEqual(len(mcp), 1)
                self.assertEqual(mcp[0]["use"], ["dependency"])
                self.assertEqual(mcp[0]["licence"], "MIT")
                self.assertEqual(mcp[0]["copyright"], "Copyright (c) 2024 Anthropic, PBC")

    def test_every_catalog_row_is_a_valid_kit_record_and_renders(self):
        for row in self.rows:
            with self.subTest(row=row["id"]):
                rec = provenance.load_provenance(copy.deepcopy(self.records[row["id"]]))
                section = provenance.render_readme_section(rec)
                lines = section.splitlines()
                self.assertEqual(lines[0], provenance.SECTION_HEADING)
                self.assertIn(provenance.markdown_text(provenance.credit_line(rec)), lines)
                self.assertIn(provenance.CURATED_BY, lines)
                notice = provenance.render_notice(
                    rec,
                    display_name=row["display_name"],
                    copyright_line=provenance.lab_copyright_line(2026),
                    kit_version=KIT_VERSION,
                    package=row["id"].replace("-", "_"),
                )
                for u in provenance.notice_components(rec):
                    self.assertIn(provenance.source_name(u), notice)
                    for token in provenance.licence_tokens(u.get("licence")):
                        self.assertIn(token, notice)
                    if u.get("copyright"):
                        self.assertIn(u["copyright"], notice)


class CreditLine(unittest.TestCase):
    def test_each_origin(self):
        self.assertEqual(provenance.credit_line(record()), "Made by the Baranzini Lab (Wanjun Gu, UCSF).")
        runs = record(origin="third-party", upstreams=[upstream(use=["dependency", "launched"])], changes="Packaging only.")
        self.assertEqual(provenance.credit_line(runs), "Runs Tool 1.2.3 by Example Authors (MIT); extension by the Baranzini Lab.")
        hosted = record(origin="third-party", upstreams=[upstream(use=["hosted"], version=None)], changes="Packaging only.")
        self.assertEqual(provenance.credit_line(hosted), "Bridges to Tool by Example Authors; extension by the Baranzini Lab.")
        adapted = record(origin="adapted", upstreams=[upstream(use=["code"]), upstream(repo="example/other", display="Other", use=["text"])], changes="Changed.")
        self.assertEqual(provenance.credit_line(adapted), "Adapted from Tool by Example Authors (MIT) and 1 more.")
        idea = {"kind": "repository", "name": "Idea Repo", "url": "https://github.com/example/idea", "credit": "Idea People",
                "what": "the layout", "evidence": "no shared runs", "applies_to": "current"}
        ideas = record(origin="ideas-derived", ideas_from=[idea])
        self.assertEqual(provenance.credit_line(ideas), "Made by the Baranzini Lab (Wanjun Gu, UCSF), with ideas from Idea Repo (Idea People).")

    def test_the_and_more_tail_goes_first_when_the_line_is_too_long(self):
        long_name = "A" * 80
        many = record(origin="adapted", changes="Changed.", upstreams=[
            upstream(display=long_name, use=["code"]),
            upstream(repo="example/b", display="B", use=["code"]),
        ])
        line = provenance.credit_line(many)
        self.assertLessEqual(len(line), provenance.CREDIT_LINE_MAX)
        self.assertNotIn("more", line)

    def test_a_line_that_cannot_fit_is_refused(self):
        too_long = record(origin="adapted", changes="Changed.", upstreams=[upstream(display="A" * 130, use=["code"])])
        with self.assertRaises(provenance.ProvenanceError) as caught:
            provenance.load_provenance(too_long)
        self.assertIn("120", str(caught.exception))


class Validation(unittest.TestCase):
    def refused(self, data, fragment):
        with self.assertRaises(provenance.ProvenanceError) as caught:
            provenance.load_provenance(data)
        self.assertIn(fragment, str(caught.exception))

    def test_a_good_record_loads(self):
        provenance.load_provenance(record(upstreams=[upstream()]))

    def test_unknown_keys_are_refused_at_every_level(self):
        data = record()
        data["extra"] = 1
        self.refused(data, "extra")
        data = record()
        data["source"]["inspired_by"] = []
        self.refused(data, "inspired_by")
        self.refused(record(upstreams=[upstream(licence_txt="MIT")]), "licence_txt")
        data = record()
        data["contributors"][0]["email"] = "x@example.org"
        self.refused(data, "email")

    def test_an_origin_outside_the_four_is_refused(self):
        self.refused(record(origin="native"), "origin")

    def test_contributors_are_required_with_a_role(self):
        data = record()
        data["contributors"] = []
        self.refused(data, "contributor")
        data = record()
        del data["contributors"][0]["role"]
        self.refused(data, "role")

    def test_a_use_outside_the_vocabulary_is_refused(self):
        self.refused(record(upstreams=[upstream(use=["vendored"])]), "vendored")

    def test_a_component_needs_a_licence_and_a_credit(self):
        self.refused(record(upstreams=[upstream(licence=None)]), "licence")
        self.refused(record(upstreams=[upstream(credit="")]), "credit")

    def test_a_service_needs_an_https_address_and_terms(self):
        service = {"kind": "service", "name": "API", "url": "https://api.example", "terms": "open", "credit": "Example", "cite": None, "how": "read at run time"}
        provenance.load_provenance(record(data_and_services=[service]))
        self.refused(record(data_and_services=[dict(service, terms="")]), "terms")
        self.refused(record(data_and_services=[dict(service, url="javascript:alert(1)")]), "url")

    def test_the_origin_must_agree_with_the_sources(self):
        self.refused(record(upstreams=[upstream(use=["code"])]), "in-house")
        self.refused(record(origin="adapted", changes="Changed."), "adapted")
        self.refused(record(origin="adapted", upstreams=[upstream(use=["code"])]), "changes")
        self.refused(record(origin="third-party", changes="Packaging only."), "third-party")
        self.refused(record(origin="ideas-derived"), "ideas-derived")


class KitRecord(unittest.TestCase):
    """What the kit refuses to carry, because it ships no licence text and bundles only the adapter's own files."""

    def test_bundled_or_modified_components_are_refused(self):
        for use in (["bundled"], ["bundled-modified"], ["dependency", "bundled"]):
            with self.subTest(use=use):
                rec = provenance.load_provenance(record(origin="third-party", changes="Packaging only.", upstreams=[upstream(use=use)]))
                problems = provenance.kit_record_problems(rec)
                self.assertEqual(len(problems), 1)
                self.assertIn("bundles no other component", problems[0])
                with self.assertRaises(provenance.ProvenanceError):
                    provenance.check_kit_record(rec)

    def test_copied_material_whose_licence_text_must_ship_is_refused(self):
        for use, licence in ((["code"], "MIT"), (["text"], "Apache-2.0"), (["data"], "BSD-3-Clause"), (["text", "hosted"], "CC-BY-4.0")):
            with self.subTest(use=use, licence=licence):
                rec = provenance.load_provenance(record(origin="adapted", changes="Changed.", upstreams=[upstream(use=use, licence=licence)]))
                problems = provenance.kit_record_problems(rec)
                self.assertEqual(len(problems), 1, problems)
                self.assertIn(licence, problems[0])
                self.assertIn("licenses/", problems[0])

    def test_upstream_notice_on_copied_material_is_refused_but_not_on_a_dependency(self):
        lab_text = upstream(use=["text"], licence="Apache-2.0", owner="lab", credit="Baranzini Lab")
        rec = provenance.load_provenance(record(upstreams=[lab_text]))
        self.assertEqual(provenance.kit_record_problems(rec), [])
        rec = provenance.load_provenance(record(upstreams=[dict(lab_text, upstream_notice=True)]))
        self.assertIn("upstream_notice", provenance.kit_record_problems(rec)[0])
        # A dependency ships nothing, so its upstream_notice is only a record (opentronsagent's opentrons).
        rec = provenance.load_provenance(record(upstreams=[upstream(licence="Apache-2.0", upstream_notice=True)]))
        self.assertEqual(provenance.kit_record_problems(rec), [])

    def test_what_ships_nothing_or_owes_nothing_is_accepted(self):
        cc0 = upstream(use=["data"], licence="CC0-1.0")
        rec = provenance.load_provenance(record(origin="adapted", changes="Changed.", upstreams=[cc0, upstream(repo="example/run", display="Run", use=["launched"]),
                                                                                                    upstream(repo="example/api", display="API", use=["hosted"], version=None)]))
        self.assertEqual(provenance.kit_record_problems(rec), [])


class Dependencies(unittest.TestCase):
    def test_requirement_names_read_pep_508(self):
        self.assertEqual(provenance.requirement_names([
            "fastmcp>=4.0,<5",
            "rdkit==2026.9.2; sys_platform != 'darwin' or platform_machine != 'x86_64'",
            "rdkit==2025.9.3; sys_platform == 'darwin' and platform_machine == 'x86_64'",
            "markitdown[docx,pdf]==0.1.9",
            "Cellxgene_Census==1.18.0",
        ]), ["fastmcp", "rdkit", "markitdown", "Cellxgene_Census"])

    def test_a_dependency_is_named_by_display_name_repository_or_pypi_address(self):
        rec = record(upstreams=[
            upstream(repo="PrefectHQ/fastmcp", display="FastMCP"),
            upstream(repo="chanzuckerberg/cellxgene-census", display="Census"),
            upstream(repo="example/x", display="Something", url="https://pypi.org/project/rowan_python/"),
            upstream(repo="encode/httpx", display="HTTPX", use=["launched"]),
            upstream(repo="modelcontextprotocol/python-sdk", display="MCP Python SDK", name="mcp"),
        ])
        missing = provenance.missing_dependencies(rec, ["fastmcp>=4", "cellxgene.census==1.18.0", "rowan-python==3.3.4", "httpx>=0.28", "pydantic>=2"])
        self.assertEqual(missing, ["httpx", "pydantic"])

    def test_what_the_vendored_kit_imports_needs_an_upstream_though_pyproject_does_not_declare_it(self):
        kit_three = [
            upstream(repo="PrefectHQ/fastmcp", display="FastMCP"),
            upstream(repo="encode/httpx", display="HTTPX"),
            upstream(repo="pydantic/pydantic", display="Pydantic"),
        ]
        self.assertEqual(provenance.missing_dependencies(record(upstreams=kit_three), KIT_REQUIREMENTS), ["mcp"])
        # Even with nothing declared: every kit adapter imports what the kit imports.
        self.assertEqual(provenance.missing_dependencies(record(), []), ["fastmcp", "httpx", "mcp", "pydantic"])
        sdk = upstream(repo="modelcontextprotocol/python-sdk", display="MCP Python SDK", name="mcp")
        self.assertEqual(provenance.missing_dependencies(record(upstreams=kit_three + [sdk]), KIT_REQUIREMENTS), [])
        # A repository named python-sdk is not the mcp package without its name.
        self.assertEqual(provenance.missing_dependencies(record(upstreams=kit_three + [dict(sdk, name=None)]), KIT_REQUIREMENTS), ["mcp"])

    def test_a_module_the_adapter_imports_needs_an_upstream_by_its_distribution_name(self):
        imports = {"lamindb_setup": "src/x/lamindb_tools.py", "rowan": "src/x/rowan_tools.py", "os": "src/x/server.py",
                   "some_unmapped_module": "src/x/server.py"}
        needed = provenance.required_dependencies(KIT_REQUIREMENTS, imports)
        self.assertEqual(list(needed), ["fastmcp", "httpx", "pydantic", "mcp", "lamindb-setup", "rowan-python"])
        self.assertEqual(needed["fastmcp"], "pyproject.toml declares it")
        self.assertEqual(needed["mcp"], "the vendored kit imports mcp")
        self.assertEqual(needed["lamindb-setup"], "src/x/lamindb_tools.py imports lamindb_setup")
        rec = record(upstreams=[upstream(repo="PrefectHQ/fastmcp", display="FastMCP"), upstream(repo="encode/httpx", display="HTTPX"),
                                upstream(repo="pydantic/pydantic", display="Pydantic"), upstream(repo="modelcontextprotocol/python-sdk", name="mcp"),
                                upstream(repo="rowansci/rowan-python", display="rowan-python")])
        self.assertEqual(provenance.missing_dependencies(rec, KIT_REQUIREMENTS, imports), ["lamindb-setup"])

    def test_imported_modules_reads_absolute_import_statements_only(self):
        text = (
            "import os, rowan.core as r\n"
            "from mcp.types import TextContent\n"
            "from . import sibling\n"
            "from .tools import x\n"
            "def connect():\n"
            "    import lamindb_setup\n"
            "    return lamindb_setup\n"
            "name = 'import requests'  # a string is not an import\n"
            "import mcp.server\n"
        )
        self.assertEqual(provenance.imported_modules(text), ["os", "rowan", "mcp", "lamindb_setup"])
        with self.assertRaises(provenance.ProvenanceError):
            provenance.imported_modules("def broken(:\n")


class KitImports(unittest.TestCase):
    """The vendored kit imports mcp (the MCP Python SDK), which pyproject.toml does not declare."""

    def test_kit_imports_is_what_the_kits_runtime_modules_import(self):
        self.assertEqual(kit_import_problems(provenance.KIT_IMPORTS), [])

    def test_the_kit_imports_the_mcp_python_sdk(self):
        self.assertIn("mcp", provenance.KIT_IMPORTS)
        self.assertEqual(provenance.IMPORT_DISTRIBUTIONS["mcp"], "mcp")

    def test_a_mutant_without_mcp_is_caught_and_would_let_a_record_through(self):
        mutant = tuple(m for m in provenance.KIT_IMPORTS if m != "mcp")
        self.assertIn("brxt_kit/tools.py imports mcp, which KIT_IMPORTS leaves out", kit_import_problems(mutant))
        kit_three = record(upstreams=[upstream(repo="PrefectHQ/fastmcp", display="FastMCP"), upstream(repo="encode/httpx", display="HTTPX"),
                                      upstream(repo="pydantic/pydantic", display="Pydantic")])
        with mock.patch.object(provenance, "KIT_IMPORTS", mutant):
            self.assertEqual(provenance.missing_dependencies(kit_three, KIT_REQUIREMENTS), [])
        self.assertEqual(provenance.missing_dependencies(kit_three, KIT_REQUIREMENTS), ["mcp"])

    def test_the_map_is_small_explicit_and_gives_distribution_names(self):
        for module, distribution in provenance.IMPORT_DISTRIBUTIONS.items():
            with self.subTest(module=module):
                self.assertRegex(module, r"^[a-z][a-z0-9_]*$")
                self.assertEqual(distribution, provenance.package_key(distribution))
        self.assertLessEqual(len(provenance.IMPORT_DISTRIBUTIONS), 30)
        self.assertEqual(provenance.IMPORT_DISTRIBUTIONS["rowan"], "rowan-python")
        self.assertEqual(provenance.IMPORT_DISTRIBUTIONS["lamindb_setup"], "lamindb-setup")
        self.assertEqual(provenance.IMPORT_DISTRIBUTIONS["httpx2"], "httpx2")

    @unittest.skipUnless(KIT_DOC.is_file(), "needs a Biorouter checkout with docs/")
    def test_the_map_is_documented_entry_for_entry(self):
        text = KIT_DOC.read_text(encoding="utf-8")
        documented = dict(re.findall(r"^\| `([a-z][a-z0-9_]*)` \| `([a-z0-9-]+)` \|", text, re.M))
        self.assertEqual(documented, provenance.IMPORT_DISTRIBUTIONS)
        for module in provenance.KIT_IMPORTS:
            self.assertIn(f"`{module}`", text)


class LabCopyright(unittest.TestCase):
    def test_the_record_file_carries_the_labs_line(self):
        rec = provenance.load_provenance(record())
        text = provenance.make_record_file(rec, provenance.lab_copyright_line(2026))
        self.assertEqual(provenance.load_record_file(text)[1], "Copyright 2026 Baranzini Lab, University of California, San Francisco")
        for line in ("Copyright 2026 The Regents of the University of California", "Copyright 26 Baranzini Lab, University of California, San Francisco",
                     "Copyright 2026 Baranzini Lab, University of California, San Francisco, and others", "Copyright 2026 Baranzini Lab"):
            with self.subTest(line=line):
                with self.assertRaises(provenance.ProvenanceError) as caught:
                    provenance.load_record_file(provenance.make_record_file(rec, line))
                self.assertIn("Baranzini Lab, University of California, San Francisco", str(caught.exception))

    def test_a_record_file_the_kit_cannot_carry_is_refused(self):
        rec = provenance.load_provenance(record(origin="adapted", changes="Changed.", upstreams=[upstream(use=["code"])]))
        with self.assertRaises(provenance.ProvenanceError) as caught:
            provenance.load_record_file(provenance.make_record_file(rec, provenance.lab_copyright_line(2026)))
        self.assertIn("the kit cannot carry this record", str(caught.exception))


class Rendering(unittest.TestCase):
    def test_the_section_holds_the_line_sources_services_people_and_curator(self):
        service = {"kind": "service", "name": "Alpha API", "url": "https://api.alpha.example", "terms": "Open terms",
                   "credit": "Alpha Org", "cite": "Alpha Org. The Alpha API. 2026.", "how": "read at run time"}
        rec = provenance.load_provenance(record(upstreams=[upstream()], data_and_services=[service]))
        section = provenance.render_readme_section(rec)
        lines = section.splitlines()
        self.assertEqual(lines[0], "## Provenance and credits")
        self.assertIn("Made by the Baranzini Lab (Wanjun Gu, UCSF).", lines)
        self.assertIn("Original work of the Baranzini Lab.", lines)
        self.assertIn("### Sources", lines)
        self.assertIn("| [Tool](https://github.com/example/tool) | version 1.2.3 | MIT | Example Authors | installed as a dependency: Python dependency |", lines)
        self.assertIn("### Data and services", lines)
        self.assertIn("| [Alpha API](https://api.alpha.example) | service | Alpha Org | Open terms | read at run time | Alpha Org. The Alpha API. 2026. |", lines)
        self.assertIn("### Contributors", lines)
        self.assertIn("- Wanjun Gu, Baranzini Lab, UCSF: author", lines)
        self.assertEqual(lines[-1], "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.")
        self.assertFalse(section.endswith("\n"))

    def test_values_stay_text(self):
        rec = provenance.load_provenance(record(upstreams=[upstream(
            display="Tool [x](https://evil.example)", what="a | b\n## Injected <script>", credit="A*B")]))
        section = provenance.render_readme_section(rec)
        self.assertNotIn("\n## Injected", section)
        self.assertNotIn("<script>", section)
        self.assertIn("Tool \\[x\\](https://evil.example)", section)
        row = next(line for line in section.splitlines() if line.startswith("| [Tool"))
        self.assertEqual(len(re.findall(r"(?<!\\)\|", row)), 6, row)
        self.assertIn("A\\*B", row)

    def test_a_link_is_made_only_from_an_http_address(self):
        rec = provenance.load_provenance(record(upstreams=[upstream(url="ftp://example.org/tool", repo=None)]))
        self.assertIn("| Tool |", provenance.render_readme_section(rec))

    def test_the_notice_names_every_component_with_copyright_and_licence(self):
        rec = provenance.load_provenance(record(upstreams=[
            upstream(),
            upstream(repo="example/lab", display="LabTool", use=["dependency"], owner="lab", copyright=None, licence="Apache-2.0", credit="Baranzini Lab"),
        ]))
        notice = provenance.render_notice(rec, display_name="SampleAgent", copyright_line=provenance.lab_copyright_line(2026),
                                          kit_version="1.1.0", package="sampleagent")
        self.assertTrue(notice.startswith("SampleAgent\nCopyright 2026 Baranzini Lab, University of California, San Francisco\n"))
        self.assertIn("Built with the Biorouter BRXT adapter kit 1.1.0 (Apache-2.0)", notice)
        self.assertIn("Tool, version 1.2.3, installed as a dependency", notice)
        self.assertIn("  Copyright (c) 2026 Example Authors\n  Licence: MIT\n", notice)
        self.assertIn("LabTool", notice)
        self.assertIn("  Copyright: no copyright line recorded\n", notice)
        self.assertTrue(notice.endswith("Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.\n"))

    def test_the_notice_names_copied_code_text_and_data_but_not_a_hosted_service(self):
        rec = provenance.load_provenance(record(origin="adapted", changes="Changed.", upstreams=[
            upstream(repo="example/code", display="CodeSource", use=["code"], copyright="Copyright (c) 2025 Code Authors"),
            upstream(repo="example/text", display="TextSource", use=["text"], licence="Apache-2.0", copyright="Copyright 2024 Text Authors"),
            upstream(repo="example/data", display="DataSource", use=["data"], licence="CC0-1.0", copyright=None),
            upstream(repo="example/hosted", display="HostedOnly", use=["hosted"], version=None),
        ]))
        self.assertEqual([provenance.source_name(u) for u in provenance.notice_components(rec)], ["CodeSource", "TextSource", "DataSource"])
        notice = provenance.render_notice(rec, display_name="SampleAgent", copyright_line=provenance.lab_copyright_line(2026),
                                          kit_version="1.1.0", package="sampleagent")
        self.assertIn("* CodeSource, version 1.2.3, code copied\n", notice)
        self.assertIn("  Copyright (c) 2025 Code Authors\n  Licence: MIT\n", notice)
        self.assertIn("* TextSource, version 1.2.3, text copied\n", notice)
        self.assertIn("  Copyright 2024 Text Authors\n  Licence: Apache-2.0\n", notice)
        self.assertIn("* DataSource, version 1.2.3, data copied\n", notice)
        self.assertNotIn("HostedOnly", notice)
        self.assertNotIn("lists no component", notice)
        section = provenance.render_readme_section(rec)
        self.assertIn("The copyright lines and licences of the components above are in `NOTICE`.", section)
        # Only a hosted source: NOTICE lists no component, and the README points at LICENSE and NOTICE.
        hosted = provenance.load_provenance(record(origin="third-party", changes="Packaging only.", upstreams=[upstream(use=["hosted"], version=None)]))
        self.assertEqual(provenance.notice_components(hosted), [])
        self.assertIn("lists no component", provenance.render_notice(hosted, display_name="A", copyright_line=provenance.lab_copyright_line(2026),
                                                                     kit_version="1.1.0", package="a"))
        self.assertIn("This extension's copyright line and licence are in `LICENSE` and `NOTICE`.", provenance.render_readme_section(hosted))

    def test_without_a_record_the_notice_is_the_kit_10_text(self):
        notice = provenance.render_notice(None, display_name="SingleAgent", copyright_line="Copyright 2026 Baranzini Lab, University of California, San Francisco",
                                          kit_version="1.1.0", package="singleagent")
        self.assertEqual(notice, (
            "SingleAgent\nCopyright 2026 Baranzini Lab, University of California, San Francisco\n\n"
            "Licensed under the Apache License, Version 2.0.\n\n"
            "Built with the Biorouter BRXT adapter kit 1.1.0 (Apache-2.0), whose\n"
            "files are vendored under src/singleagent/_kit/ and tests/kit_testing/.\n"
        ))

    def test_manifest_credits(self):
        rec = provenance.load_provenance(record())
        self.assertEqual(provenance.manifest_credits(rec), {
            "origin": "in-house",
            "line": "Made by the Baranzini Lab (Wanjun Gu, UCSF).",
            "curated_by": "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.",
        })


class SectionReading(unittest.TestCase):
    def test_the_section_runs_to_the_next_second_level_heading(self):
        text = "# A\n\nintro\n\n## Provenance and credits\n\nline\n\n### Sources\n\nx\n\n## License\n\nApache-2.0.\n"
        self.assertEqual(provenance.readme_section(text), "## Provenance and credits\n\nline\n\n### Sources\n\nx")
        self.assertIsNone(provenance.readme_section("# A\n\n## License\n"))

    def test_two_sections_are_refused(self):
        with self.assertRaises(provenance.ProvenanceError):
            provenance.readme_section("## Provenance and credits\n\na\n\n## Provenance and credits\n\nb\n")

    def test_first_difference_names_the_line(self):
        self.assertIsNone(provenance.first_difference("a\nb", "a\nb"))
        message = provenance.first_difference("a\nb\nc", "a\nB\nc")
        self.assertIn("line 2", message)
        self.assertIn("'b'", message)
        self.assertIn("'B'", message)
        self.assertIn("line 3", provenance.first_difference("a\nb\nc", "a\nb"))
        self.assertIn("line 2", provenance.first_difference("a", "a\nextra"))


class SpecFixtures(unittest.TestCase):
    def test_the_sample_and_tombstone_fixtures_carry_a_record_and_the_others_do_not(self):
        self.assertIn("provenance", load_source("sample-adapter.json"))
        self.assertIn("provenance", load_source("tombstone-adapter.json"))
        self.assertNotIn("provenance", load_source("single-adapter.json"))
        self.assertNotIn("provenance", load_source("sunset-adapter.json"))

    def test_the_kit_version_is_one_value(self):
        import tomllib

        project = tomllib.loads((KIT_ROOT / "pyproject.toml").read_text(encoding="utf-8"))["project"]
        self.assertEqual(KIT_VERSION, "1.2.1")
        self.assertEqual(project["version"], KIT_VERSION)


def pv16_files(row, meta):
    rec = provenance.load_provenance({"source": row["source"], "contributors": row["contributors"]})
    readme = (
        f"# {row['display_name']}\n\nA test fixture for PV16. It is never published.\n\n"
        + provenance.render_readme_section(rec)
        + "\n\n## License\n\nApache-2.0. See `LICENSE` and `NOTICE`.\n"
    )
    notice = provenance.render_notice(rec, display_name=row["display_name"], copyright_line=meta["copyright"],
                                      kit_version=meta["kit_version"], package=row["id"].replace("-", "_"))
    manifest = json.dumps({"name": row["id"], "version": "1.0.0", "credits": provenance.manifest_credits(rec)}, indent=2) + "\n"
    return {"README.md": readme, "NOTICE": notice, "manifest.json": manifest}


@unittest.skipUnless((PV16 / "rows.json").is_file(), "needs a Biorouter checkout with landing/")
class Pv16Fixtures(unittest.TestCase):
    """The remote repository check's fixtures are what this kit's renderer writes."""

    def test_the_fixtures_are_kit_output(self):
        data = json.loads((PV16 / "rows.json").read_text(encoding="utf-8"))
        write = os.environ.get("BRXT_KIT_WRITE_PV16_FIXTURES") == "1"
        self.assertTrue(data["rows"])
        for row in data["rows"]:
            for name, text in pv16_files(row, data["meta"]).items():
                path = PV16 / row["id"] / name
                if write:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text(text, encoding="utf-8")
                with self.subTest(row=row["id"], file=name):
                    self.assertEqual(path.read_text(encoding="utf-8"), text)


if __name__ == "__main__":
    unittest.main()
