"""The ACP client that Biorouter chats use inside JupyterLab.

`JaiAcpClient`, from jupyter-ai-acp-client, does the work. This subclass covers
three faults of version 0.1.5, which `pyproject.toml` pins:

- Nothing notices when the agent process ends, so a turn waits forever.
- Text that Biorouter sent just before an answer arrives after it, so opening a
  saved chat writes the replayed conversation into it again.
- A prompt cannot carry anything besides the person's words and attachments.

Only two private names of that package are used. If a later version drops
`_init_connection`, the override is never called; if it drops
`_cancel_pending_work`, open cards stay as they are. Neither breaks a chat.
"""

import asyncio
from asyncio.subprocess import Process
from collections import Counter
from collections.abc import Awaitable
from dataclasses import dataclass
from typing import Any, TypeVar

from acp.schema import AvailableCommandsUpdate, TextContentBlock
from jupyter_ai_acp_client.default_acp_client import JaiAcpClient

from .process import ErrorOutput

TOPIC = "org.biorouter/topic"
"""The request field that names a new chat in Biorouter's history."""

EXIT_CHECK_SECONDS = 2.0
EXIT_GRACE_SECONDS = 1.0
UPDATES_LIMIT_SECONDS = 5.0

T = TypeVar("T")


class AgentStopped(RuntimeError):
    """The Biorouter process ended while something was waiting for it."""


class AgentNotStarted(AgentStopped):
    """The Biorouter process ended before it answered at all."""

    def __init__(self, message: str, reason: str | None = None):
        super().__init__(message)
        self.reason = reason
        """The error Biorouter gave, in its own words."""


@dataclass
class PromptExtras:
    """What travels with a prompt besides the person's words."""

    context: str
    topic: str | None = None


@dataclass
class _Replay:
    """A saved conversation that Biorouter is sending back during a load."""

    commands: AvailableCommandsUpdate | None = None


class _Connection:
    """The ACP connection, adding a prompt's extras as a block of their own.

    The person's words stay the first block, so Biorouter reads them first.
    """

    def __init__(self, connection: Any, extras: dict[str, PromptExtras]):
        self._connection = connection
        self._extras = extras

    def __getattr__(self, name: str) -> Any:
        return getattr(self._connection, name)

    async def prompt(self, prompt: list, session_id: str, **fields: Any) -> Any:
        extras = self._extras.pop(session_id, None)
        if extras:
            prompt = [*prompt, TextContentBlock(type="text", text=extras.context)]
            if extras.topic:
                fields.setdefault(TOPIC, extras.topic)
        return await self._connection.prompt(
            prompt=prompt, session_id=session_id, **fields
        )


async def _exit_of(process: Process) -> int:
    """Wait for the process to end. `wait()` alone can miss it on some Python
    versions while another program still holds the process's output open."""
    while process.returncode is None:
        try:
            await asyncio.wait_for(process.wait(), EXIT_CHECK_SECONDS)
        except asyncio.TimeoutError:
            pass
    return process.returncode


class BioRouterAcpClient(JaiAcpClient):
    def __init__(
        self,
        *args,
        agent_subprocess: Process,
        event_loop: asyncio.AbstractEventLoop,
        errors: ErrorOutput | None = None,
        **kwargs,
    ):
        super().__init__(
            *args, agent_subprocess=agent_subprocess, event_loop=event_loop, **kwargs
        )
        self._process = agent_subprocess
        self._errors = errors
        self._exit = event_loop.create_task(_exit_of(agent_subprocess))
        self._answered = False
        self._received: Counter[str] = Counter()
        self._replays: dict[str, _Replay] = {}
        self._extras: dict[str, PromptExtras] = {}

    @property
    def stopped(self) -> bool:
        return self._process.returncode is not None

    async def _or_stopped(self, work: Awaitable[T]) -> T:
        """Wait for `work`, or raise `AgentStopped` when the process ends first."""
        task = asyncio.ensure_future(work)
        try:
            await asyncio.wait({task, self._exit}, return_when=asyncio.FIRST_COMPLETED)
            if self._lost_connection(task):
                await asyncio.wait({self._exit}, timeout=EXIT_GRACE_SECONDS)
            elif not task.done():
                # The last answer may still be on its way through the pipe.
                await asyncio.wait({task}, timeout=EXIT_GRACE_SECONDS)
            if self._exit.done() and (not task.done() or self._lost_connection(task)):
                ended = f"the biorouter process ended ({self._exit.result()})"
                if self._answered:
                    raise AgentStopped(ended)
                reason = await self._errors.reason() if self._errors else None
                raise AgentNotStarted(ended, reason)
            return task.result()
        finally:
            if not task.done():
                task.cancel()
                await asyncio.wait({task}, timeout=EXIT_GRACE_SECONDS)

    @staticmethod
    def _lost_connection(task: asyncio.Task) -> bool:
        return (
            task.done()
            and not task.cancelled()
            and isinstance(task.exception(), ConnectionError)
        )

    async def _init_connection(self):
        connection = await self._or_stopped(super()._init_connection())
        self._answered = True
        return connection

    async def get_connection(self):
        return _Connection(await super().get_connection(), self._extras)

    async def create_session(self, persona):
        await self.get_connection()
        return await self._or_stopped(super().create_session(persona))

    async def load_session(self, persona, session_id):
        if self.includes_session(session_id):
            return await super().load_session(persona, session_id)
        await self.get_connection()
        replay = self._replays.setdefault(session_id, _Replay())
        try:
            response = await self._or_stopped(super().load_session(persona, session_id))
            await self._all_received(session_id)
        finally:
            self._replays.pop(session_id, None)
        if replay.commands is not None:
            await super().session_update(session_id, replay.commands)
        return response

    async def _all_received(self, session_id: str) -> None:
        """Wait for updates that were sent ahead of an answer but arrive after it.

        The ACP library passes on an answer at once and puts updates in a queue. All
        of them are in memory by then: a few turns of the event loop bring them in.
        """
        loop = asyncio.get_running_loop()
        deadline = loop.time() + UPDATES_LIMIT_SECONDS
        while loop.time() < deadline:
            received = self._received[session_id]
            for _ in range(20):
                await asyncio.sleep(0)
            if self._received[session_id] == received:
                return

    async def session_update(self, session_id, update, **kwargs) -> None:
        self._received[session_id] += 1
        replay = self._replays.get(session_id)
        if replay is None:
            await super().session_update(session_id, update, **kwargs)
            return
        # Jupyter AI keeps the chat's text itself, so only the commands are news.
        if isinstance(update, AvailableCommandsUpdate):
            replay.commands = update

    async def prompt_and_reply(
        self,
        session_id: str,
        prompt: str,
        attachments: list[dict] | None = None,
        root_dir: str | None = None,
    ):
        try:
            response = await self._or_stopped(
                super().prompt_and_reply(
                    session_id=session_id,
                    prompt=prompt,
                    attachments=attachments,
                    root_dir=root_dir,
                )
            )
            # The end of this reply must not land in the next one.
            await self._all_received(session_id)
            return response
        except AgentStopped:
            self._close_cards(session_id)
            raise
        finally:
            self._extras.pop(session_id, None)

    def add_to_next_prompt(self, session_id: str, extras: PromptExtras) -> None:
        self._extras[session_id] = extras

    async def stop_streaming(self, session_id: str) -> None:
        try:
            if not self.stopped:
                await self._or_stopped(super().stop_streaming(session_id))
                return
        except AgentStopped:
            pass
        self._close_cards(session_id)

    def _close_cards(self, session_id: str) -> None:
        """Nobody can act on an approval card or a running step any more."""
        close = getattr(self, "_cancel_pending_work", None)
        if close:
            close(session_id)
