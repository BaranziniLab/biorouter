"""Settings from JupyterLab's configuration, and the versions this package needs."""

import re
import unittest
from importlib.metadata import version
from pathlib import Path
from unittest.mock import patch

from support import PersonaTestCase
from traitlets import TraitError
from traitlets.config import Config

from jupyter_ai_acp_client.base_acp_persona import BaseAcpPersona
from jupyter_ai_biorouter.persona import can_restart
from jupyter_ai_biorouter.settings import BioRouterSettings

PACKAGE = Path(__file__).parents[1]


def settings(**values) -> BioRouterSettings:
    return BioRouterSettings(config=Config(BioRouterSettings=values))


class OnlyExtensions(PersonaTestCase):
    def test_every_extension_is_allowed_by_default(self):
        self.assertEqual(settings().arguments(), [])

    def test_a_list_becomes_one_argument(self):
        names = ["developer", " spoke "]
        self.assertEqual(
            settings(only_extensions=names).arguments(),
            ["--only-extensions", "developer,spoke"],
        )

    def test_an_empty_list_allows_none(self):
        self.assertEqual(
            settings(only_extensions=[]).arguments(), ["--extensions", "client-only"]
        )

    def test_an_entry_that_is_not_one_name_is_refused(self):
        for name in ("", "  ", "a,b", "--with-builtin"):
            with self.assertRaises(TraitError):
                settings(only_extensions=["developer", name])

    async def test_the_list_reaches_biorouter(self):
        self.config = Config(BioRouterSettings={"only_extensions": ["developer"]})
        persona = self.open_chat()
        await self.finish(self.say(persona, "hello"))
        self.assertEqual(
            self.log("start")[0]["args"], ["acp", "--only-extensions", "developer"]
        )
        self.assertEqual(self.log("start")[0]["client"], "jupyter-ai")

    async def test_the_list_is_kept_when_biorouter_starts_again(self):
        self.config = Config(BioRouterSettings={"only_extensions": ["developer"]})
        persona = self.open_chat()
        await self.finish(self.say(persona, "die"))
        await self.finish(self.say(persona, "hello"))
        starts = [entry["args"] for entry in self.log("start")]
        self.assertEqual(starts, [["acp", "--only-extensions", "developer"]] * 2)

    async def test_a_list_that_cannot_be_used_opens_no_chat(self):
        self.config = Config(BioRouterSettings={"only_extensions": ["a,b"]})
        with self.assertRaises(TraitError):
            self.open_chat()
        self.assertEqual(self.log("start"), [])


class RefusedAtTheStart(PersonaTestCase):
    """Biorouter refuses its arguments before it can answer over the protocol."""

    async def refused(self, words: str) -> str:
        """What the chat says when Biorouter writes `words` and ends."""
        (self.folder / "exit-at-start").write_text(words, encoding="utf-8")
        self.config = Config(BioRouterSettings={"only_extensions": ["nosuchext"]})
        self.terminal = self.folder / "terminal"
        with open(self.terminal, "w") as terminal, patch("sys.stderr", terminal):
            persona = self.open_chat()
            await self.finish(self.say(persona, "hello"))
        self.assertFalse(self.typing(persona))
        return self.shown(persona)[-1]

    async def test_a_name_biorouter_does_not_have_is_explained(self):
        words = (
            "Warning: something else\n"
            "Error: --only-extensions: Biorouter has no extension named 'nosuchext'. "
            "It has: a2ui, developer, todo\n"
        )
        said = await self.refused(words)
        self.assertIn("Biorouter has no extension named 'nosuchext'", said)
        self.assertIn("It has: a2ui, developer, todo", said)
        self.assertNotIn("something else", said)
        self.assertIn("Correct `only_extensions` in `jupyter_server_config.py`", said)
        self.assertIn("restart JupyterLab", said)
        # JupyterLab reads the setting when it starts, so a message would not help.
        self.assertNotIn("Send a message", said)
        # The terminal still gets every word.
        self.assertEqual(self.terminal.read_text(encoding="utf-8"), words)

    async def test_a_biorouter_without_the_option_has_to_be_updated(self):
        said = await self.refused(
            "error: unexpected argument '--only-extensions' found\n\n"
            "Usage: biorouter acp [OPTIONS]\n\n"
            "For more information, try '--help'.\n"
        )
        self.assertIn("unexpected argument '--only-extensions' found", said)
        self.assertIn("Update it. Send a message to start it again.", said)
        self.assertNotIn("Correct", said)

    async def test_any_other_error_is_shown_as_short_plain_text(self):
        said = await self.refused(f"Error: no `provider` {'x' * 1000}\n\nCaused by:\n    y\n")
        self.assertIn("could not start: `no provider xxx", said)
        self.assertLess(len(said), 500)
        self.assertIn("Send a message to start it again.", said)

    async def test_the_error_output_of_a_running_process_reaches_the_terminal(self):
        self.terminal = self.folder / "terminal"
        with open(self.terminal, "w") as terminal, patch("sys.stderr", terminal):
            persona = self.open_chat()
            await self.finish(self.say(persona, "complain"))
            await self.until(self.terminal.read_text, "a line in the terminal")
        self.assertEqual(self.terminal.read_text(), "a tool complained\n")


class AnotherClientVersion(PersonaTestCase):
    """The parts used here are private, so each has to be missed safely."""

    def test_the_pinned_version_has_every_part(self):
        self.assertTrue(can_restart())

    async def test_without_a_restart_the_chat_says_what_to_do(self):
        with patch("jupyter_ai_biorouter.persona.can_restart", return_value=False):
            persona = self.open_chat()
            await self.finish(self.say(persona, "hello"))
            await self.finish(self.say(persona, "die"))
            self.assertIn("Restart JupyterLab", self.shown(persona)[-1])
            self.assertFalse(self.typing(persona))
            await self.finish(self.say(persona, "again"))
        self.assertEqual(len(self.log("start")), 1)

    async def test_with_the_packages_own_client_a_chat_still_works(self):
        from jupyter_ai_biorouter.persona import BioRouterAcpPersona

        with patch.object(
            BioRouterAcpPersona, "_init_client", BaseAcpPersona._init_client
        ):
            persona = self.open_chat()
            await self.finish(self.say(persona, "hello"))
        self.assertIn("reply to hello. ", self.shown(persona))

    def test_a_missing_part_is_noticed(self):
        with patch("jupyter_ai_biorouter.persona._SHARED", ("_renamed_future",)):
            self.assertFalse(can_restart())


class Versions(unittest.TestCase):
    def test_the_pin_names_the_version_these_tests_ran_with(self):
        project = (PACKAGE / "pyproject.toml").read_text()
        pins = re.findall(r'"jupyter-ai-acp-client([^"]*)"', project)
        self.assertEqual(pins, [f"=={version('jupyter-ai-acp-client')}"])

    def test_the_readme_installs_the_pinned_version(self):
        readme = (PACKAGE / "README.md").read_text()
        named = re.findall(r"jupyter-ai-acp-client([<>=!~][^\"\s`]*)", readme)
        installed = version("jupyter-ai-acp-client")
        self.assertEqual(set(named), {f"=={installed}"})


if __name__ == "__main__":
    unittest.main()
