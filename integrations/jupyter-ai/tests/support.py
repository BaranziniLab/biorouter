"""A chat, a persona manager and a fake `biorouter acp` for the persona tests.

The chat document, the ACP client and the ACP library are the real packages, so
these tests also notice when a new version of one of them behaves differently.
"""

import asyncio
import json
import logging
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from jupyter_ai_persona_manager.persona_manager import _safe_process
from jupyterlab_chat.models import NewMessage
from jupyterlab_chat.ychat import YChat
from traitlets.config import Config, LoggingConfigurable

from jupyter_ai_biorouter import persona as persona_module
from jupyter_ai_biorouter.persona import BioRouterAcpPersona

FAKE_AGENT = Path(__file__).with_name("fake_agent.py")
PERSON = "person"


class ChatRoom(LoggingConfigurable):
    """The parts of Jupyter AI's `PersonaManager` that a persona uses."""

    room_id = "text:chat:test"
    base_url = "/"

    def __init__(self, root_dir: Path, chat_dir: Path, **kwargs):
        super().__init__(**kwargs)
        self.root_dir = str(root_dir)
        self.chat_dir = str(chat_dir)
        self.event_loop = asyncio.get_running_loop()

    def get_chat_dir(self) -> str:
        return self.chat_dir

    def get_mcp_settings(self):
        return None


class PersonaTestCase(unittest.IsolatedAsyncioTestCase):
    """Runs personas against a copy of the fake agent in a temporary folder."""

    async def asyncSetUp(self):
        # The library logs a traceback for each broken pipe these tests cause.
        logging.disable(logging.CRITICAL)
        self.addCleanup(logging.disable, logging.NOTSET)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name).resolve()
        self.root = self.folder / "lab"
        self.chat_dir = self.root / "study"
        self.chat_dir.mkdir(parents=True)
        self.agent = self.folder / "biorouter"
        self.agent.write_text(f"#!{sys.executable}\n{FAKE_AGENT.read_text()}")
        self.agent.chmod(0o755)
        self.log_file = self.folder / "log.jsonl"
        self.config = Config()
        self.personas: list[BioRouterAcpPersona] = []
        executable = patch.object(
            persona_module, "BIOROUTER_EXECUTABLE", str(self.agent)
        )
        executable.start()
        self.addCleanup(executable.stop)
        self.forget_process()

    async def asyncTearDown(self):
        for persona in self.personas:
            persona.awareness.shutdown()
        started = BioRouterAcpPersona.__dict__.get("_subprocess_future")
        if started and started.done() and not started.cancelled():
            process = started.result()
            if process.returncode is None:
                process.kill()
                await process.wait()
        pending = [t for t in asyncio.all_tasks() if t is not asyncio.current_task()]
        for task in pending:
            task.cancel()
        await asyncio.wait(pending, timeout=2) if pending else None
        self.forget_process()

    @staticmethod
    def forget_process():
        """The process and client are class attributes, shared by every chat."""
        for name in ("_before_subprocess_future", "_subprocess_future", "_client_future"):
            setattr(BioRouterAcpPersona, name, None)

    def open_chat(self, saved_session: str | None = None, chat: YChat | None = None):
        """Open a chat, as JupyterLab does when a person opens its file."""
        chat = chat or YChat()
        if saved_session:
            persona_id = "jupyter-ai-personas::jupyter_ai_biorouter::BioRouterAcpPersona"
            chat.set_metadata("acp_session_ids", {persona_id: saved_session})
        room = ChatRoom(self.root, self.chat_dir, config=self.config)
        persona = BioRouterAcpPersona(parent=room, ychat=chat)
        self.personas.append(persona)
        return persona

    def say(self, persona, body: str) -> asyncio.Task:
        """Send a message from a person, the way Jupyter AI hands it over."""
        chat = persona.ychat
        message_id = chat.add_message(NewMessage(body=body, sender=PERSON))
        return asyncio.create_task(
            _safe_process(persona, chat.get_message(message_id))
        )

    async def finish(self, *turns: asyncio.Task, seconds: float = 20):
        done, waiting = await asyncio.wait(turns, timeout=seconds)
        self.assertFalse(waiting, f"{len(waiting)} of {len(turns)} turns never ended")
        for turn in done:
            turn.result()

    async def until(self, condition, what: str, seconds: float = 20):
        deadline = asyncio.get_running_loop().time() + seconds
        while not condition():
            if asyncio.get_running_loop().time() > deadline:
                self.fail(f"never happened: {what}")
            await asyncio.sleep(0.02)

    def log(self, event: str) -> list[dict]:
        if not self.log_file.exists():
            return []
        entries = [json.loads(line) for line in self.log_file.read_text().splitlines()]
        return [entry for entry in entries if entry["event"] == event]

    def prompts(self) -> list[str]:
        """The person's words in each prompt the agent received."""
        return [e["params"]["prompt"][0]["text"] for e in self.log("session/prompt")]

    @staticmethod
    def cards(persona) -> list[dict]:
        """The tool calls in the chat, as the page draws them."""
        messages = persona.ychat.get_messages()
        return [c for m in messages for c in (m.metadata or {}).get("tool_calls", [])]

    def has_open_card(self, persona) -> bool:
        return any(c.get("permission_status") == "pending" for c in self.cards(persona))

    @staticmethod
    def shown(persona) -> list[str]:
        """What the persona wrote into the chat, oldest first."""
        return [m.body for m in persona.ychat.get_messages() if m.sender == persona.id]

    @staticmethod
    def typing(persona) -> bool:
        return bool((persona.awareness.get_local_state() or {}).get("isWriting"))
