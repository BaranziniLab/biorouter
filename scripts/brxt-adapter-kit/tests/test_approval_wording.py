"""No kit text claims Biorouter asks before every write (OP-P0-10).

Until Biorouter's every-mode list lands (OP-P0-01), a write tool marked
destructive asks only as the person's permission mode decides: Manual and Smart
approval ask unless the person chose Always allow for the tool, and Completely
Autonomous, the default mode, runs it without asking. Every text the kit writes
(tool descriptions, server instructions, the rendered README and skill, the kit
document) has to say that, and none may promise more.
"""

import re
import unittest
from pathlib import Path

from support import KIT_ROOT, adapter_data, load_source
import new_adapter
from brxt_kit import spec as spec_module
from brxt_kit import tools

REPO_ROOT = KIT_ROOT.parents[1]
KIT_DOC = REPO_ROOT / "docs" / "extensions" / "brxt-adapter-kit.md"

# Phrases that promise an approval on every write, whatever the mode.
OVERCLAIMS = re.compile(
    r"asks? (?:you|the person|them)? ?(?:to approve )?(?:before )?every (?:call|write|time)"
    r"|approve every (?:call|write|time)"
    r"|asks before every"
    r"|always asks"
    r"|which asks the person first",
    re.I,
)


def kit_texts():
    """Every text the kit itself writes, as (label, text)."""

    texts = []
    for path in sorted((KIT_ROOT / "brxt_kit").glob("*.py")) + sorted((KIT_ROOT / "bin").glob("*.py")):
        texts.append((path.relative_to(KIT_ROOT).as_posix(), path.read_text(encoding="utf-8")))
    for path in sorted((KIT_ROOT / "templates").rglob("*")):
        if path.is_file():
            texts.append((path.relative_to(KIT_ROOT).as_posix(), path.read_text(encoding="utf-8")))
    texts.append(("docs/extensions/brxt-adapter-kit.md", KIT_DOC.read_text(encoding="utf-8")))
    return texts


class ApprovalWording(unittest.TestCase):
    def test_no_kit_text_promises_an_approval_on_every_write(self):
        found = []
        for label, text in kit_texts():
            for match in OVERCLAIMS.finditer(text):
                line = text.count("\n", 0, match.start()) + 1
                found.append(f"{label}:{line}: {match.group(0)}")
        self.assertEqual(found, [])

    def test_the_rendered_adapter_says_the_permission_mode_decides(self):
        _, files = new_adapter.plan(load_source("sample-adapter.json"))
        for relative in ("README.md", "skills/sample-tools/SKILL.md"):
            text = files[relative]
            self.assertIsNone(OVERCLAIMS.search(text), relative)
            self.assertIn("permission mode", text, relative)

    def test_the_write_tool_and_instructions_say_the_permission_mode_decides(self):
        spec = spec_module.load_adapter_spec(adapter_data("sample-adapter.json"))
        instructions = tools.server_instructions(spec)
        self.assertIn("permission mode", instructions)
        self.assertIsNone(OVERCLAIMS.search(instructions))

    def test_the_kit_document_says_completely_autonomous_runs_writes_without_asking(self):
        text = KIT_DOC.read_text(encoding="utf-8")
        self.assertIn("Completely Autonomous", text)
        self.assertIn("permission mode", text)


if __name__ == "__main__":
    unittest.main()
