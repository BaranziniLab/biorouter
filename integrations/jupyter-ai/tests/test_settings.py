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
