import asyncio
import logging
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, patch

from jupyter_ai_acp_client.base_acp_persona import BaseAcpPersona
from jupyter_ai_persona_manager import PersonaRequirementsUnmet

from jupyter_ai_biorouter.persona import (
    BIOROUTER_EXECUTABLE,
    BioRouterAcpPersona,
    resolve_biorouter_executable,
)


class BioRouterPersonaTest(unittest.TestCase):
    def test_defaults(self):
        persona = object.__new__(BioRouterAcpPersona)
        defaults = persona.defaults

        self.assertEqual(defaults.name, "Biorouter")
        self.assertTrue(Path(defaults.avatar_path).is_file())

    def test_explicit_executable(self):
        with patch.dict(
            os.environ, {"BIOROUTER_EXECUTABLE": sys.executable}, clear=False
        ):
            self.assertEqual(
                resolve_biorouter_executable(), str(Path(sys.executable).resolve())
            )

    def test_invalid_explicit_executable(self):
        with patch.dict(
            os.environ,
            {"BIOROUTER_EXECUTABLE": "/missing/biorouter"},
            clear=False,
        ):
            with self.assertRaises(PersonaRequirementsUnmet):
                resolve_biorouter_executable()

    def test_launches_biorouter_acp(self):
        with patch.object(BaseAcpPersona, "__init__", return_value=None) as base_init:
            BioRouterAcpPersona(example="value")

        base_init.assert_called_once_with(
            executable=[BIOROUTER_EXECUTABLE, "acp"],
            example="value",
        )

    def test_child_identifies_jupyter_without_changing_parent_environment(self):
        with patch.dict(os.environ, {"BIOROUTER_TEST_PARENT": "kept"}, clear=False):
            parent_identity = os.environ.get("BIOROUTER_ACP_CLIENT")
            child_env = self.launch()
            self.assertEqual(child_env["BIOROUTER_TEST_PARENT"], "kept")
            self.assertEqual(child_env["BIOROUTER_ACP_CLIENT"], "jupyter-ai")
            self.assertEqual(os.environ.get("BIOROUTER_ACP_CLIENT"), parent_identity)

    def test_child_preserves_explicit_environment(self):
        child_env = self.launch(env={"MARKER": "kept"})
        self.assertEqual(
            child_env, {"MARKER": "kept", "BIOROUTER_ACP_CLIENT": "jupyter-ai"}
        )

    @staticmethod
    def launch(**kwargs) -> dict[str, str]:
        """The environment that the persona gives to the process it starts."""

        async def launch():
            persona = object.__new__(BioRouterAcpPersona)
            persona._executable = ["biorouter", "acp"]
            persona._before_subprocess_future = asyncio.sleep(0)
            await persona._init_agent_subprocess(**kwargs)

        started = AsyncMock(return_value=(None, None))
        with patch("jupyter_ai_biorouter.persona.start", started):
            asyncio.run(launch())
        return started.await_args.args[1]

    def test_the_process_starts_as_the_base_class_starts_it(self):
        # The persona starts Biorouter itself, to keep what a failed start says. A
        # new jupyter-ai-acp-client that starts an agent in another way fails here.
        class Persona:
            _executable = ["biorouter", "acp"]
            log = logging.getLogger("test")

        async def started_by(launch):
            persona = Persona()
            persona._before_subprocess_future = asyncio.sleep(0)
            with patch("asyncio.create_subprocess_exec", AsyncMock()) as spawn:
                await launch(persona, env={"BIOROUTER_ACP_CLIENT": "jupyter-ai"})
            options = dict(spawn.await_args.kwargs)
            del options["stderr"]
            return spawn.await_args.args, options

        with open(os.devnull, "w") as terminal, patch("sys.stderr", terminal):
            base = asyncio.run(started_by(BaseAcpPersona._init_agent_subprocess))
            own = asyncio.run(started_by(BioRouterAcpPersona._init_agent_subprocess))
        self.assertEqual(own, base)

    def test_manifest_registers_persona(self):
        manifest = Path(__file__).parents[1] / "pyproject.toml"
        self.assertRegex(
            manifest.read_text(),
            r'(?m)^\[project\.entry-points\."jupyter_ai\.personas"\]\n'
            r'biorouter-acp = "jupyter_ai_biorouter\.persona:BioRouterAcpPersona"$',
        )


if __name__ == "__main__":
    unittest.main()
