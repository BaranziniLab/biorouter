import asyncio
import os
import shutil
from pathlib import Path

from jupyter_ai_acp_client.base_acp_persona import BaseAcpPersona
from jupyter_ai_persona_manager import PersonaDefaults, PersonaRequirementsUnmet
from jupyterlab_chat.models import Message, NewMessage

from .client import AgentNotStarted, AgentStopped, BioRouterAcpClient, PromptExtras
from .context import jupyter_context, topic, without_mention
from .process import ErrorOutput, start
from .settings import BioRouterSettings

try:
    from jupyter_ai_acp_client.telemetry import auto_emit_event
except ImportError:  # Only Jupyter's own event log misses an entry.

    def auto_emit_event(operation):
        return lambda method: method


WAITING = (
    "Your message will wait until the current reply ends. "
    "If a card asks for approval, answer it, or press Stop."
)
STOPPED = (
    "Biorouter stopped before this reply was finished. Steps it had started may "
    "have run, and a command may still be running. Check before you repeat them. "
    "{next_step}"
)
NOT_STARTED = (
    "Biorouter could not start. The terminal that runs JupyterLab shows the reason. "
    "{next_step}"
)
NOT_STARTED_BECAUSE = "Biorouter could not start: `{reason}`\n\n{next_step}"
CORRECT_THE_NAME = (
    "Correct `only_extensions` in `jupyter_server_config.py`, then restart JupyterLab."
)
UPDATE_FIRST = "This version of Biorouter is too old for that setting. Update it. "
SEND_AGAIN = "Send a message to start it again."
RESTART_JUPYTERLAB = "Restart JupyterLab to start it again."
STARTED_AGAIN = "Biorouter had stopped, so it was started again."
SESSION_LOST = (
    "This chat's earlier Biorouter session could not be opened: `{reason}`. A new "
    "session was started. It has the recent chat text, but not the earlier tool "
    "results."
)

_SHARED = ("_before_subprocess_future", "_subprocess_future", "_client_future")
"""Where the base class keeps the one process and client that all chats share."""


def resolve_biorouter_executable() -> str:
    configured = os.environ.get("BIOROUTER_EXECUTABLE")
    if configured:
        candidate = Path(configured).expanduser()
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate.resolve())

        resolved = shutil.which(configured)
        if resolved:
            return resolved

        raise PersonaRequirementsUnmet(
            f"BIOROUTER_EXECUTABLE does not point to an executable: {configured}"
        )

    resolved = shutil.which("biorouter")
    if resolved:
        return resolved

    raise PersonaRequirementsUnmet(
        "This persona requires the `biorouter` CLI on PATH. Install Biorouter "
        "or set BIOROUTER_EXECUTABLE to its absolute path, then restart JupyterLab."
    )


BIOROUTER_EXECUTABLE = resolve_biorouter_executable()


def can_restart() -> bool:
    """Whether the base class still has the parts a restart is built from.

    Without them a chat still reports a stopped process, and JupyterLab has to
    be restarted.
    """
    methods = (
        "before_agent_subprocess",
        "_init_agent_subprocess",
        "_init_client",
        "_init_client_session",
    )
    return all(hasattr(BaseAcpPersona, name) for name in _SHARED) and all(
        callable(getattr(BaseAcpPersona, name, None)) for name in methods
    )


def _one_line(text: str, limit: int = 200) -> str:
    """Short plain text that fits inside a Markdown code span."""
    text = " ".join(text.split()).replace("`", "")
    return text if len(text) <= limit else text[: limit - 1] + "…"


def _error_line(error: Exception) -> str:
    data = getattr(error, "data", None)
    text = _one_line(data if isinstance(data, str) else str(error))
    return text or type(error).__name__


def _not_started(reason: str | None, start_again: str) -> str:
    """What the chat says when Biorouter ended before it answered at all."""
    if not reason:
        return NOT_STARTED.format(next_step=start_again)
    next_step = start_again
    if reason.startswith("--only-extensions:"):
        # The setting is read when JupyterLab starts, so another message changes nothing.
        next_step = CORRECT_THE_NAME
    elif reason.startswith("unexpected argument"):
        next_step = UPDATE_FIRST + start_again
    # Long enough for the names that Biorouter lists after a wrong one.
    shown = _one_line(reason, limit=400)
    return NOT_STARTED_BECAUSE.format(reason=shown, next_step=next_step)


class BioRouterAcpPersona(BaseAcpPersona):
    _errors: ErrorOutput | None = None
    """The error output of the one process that all chats share."""

    def __init__(self, *args, **kwargs):
        settings = BioRouterSettings(parent=kwargs.get("parent"))
        # One message at a time. The client cancels a running turn's cards and
        # hides its text as soon as a second prompt reaches it, so none does.
        self._turn = asyncio.Lock()
        self._said_waiting = False
        self._session_lost: str | None = None
        self._context_sent: str | None = None
        self._stop_reported = False
        if self._process_is_gone():
            for name in _SHARED:
                setattr(type(self), name, None)
        super().__init__(
            *args,
            executable=[BIOROUTER_EXECUTABLE, "acp", *settings.arguments()],
            **kwargs,
        )
        self._opened_with = self._shared("_client_future")

    async def _init_agent_subprocess(self, env=None):
        """Start Biorouter. The base class would not keep what a failed start says."""
        child_env = os.environ.copy() if env is None else dict(env)
        child_env["BIOROUTER_ACP_CLIENT"] = "jupyter-ai"
        await self._before_subprocess_future
        process, type(self)._errors = await start(self._executable, child_env)
        return process

    @auto_emit_event("acp_server_init")
    async def _init_client(self):
        process = await self.get_agent_subprocess()
        return BioRouterAcpClient(
            agent_subprocess=process, event_loop=self.event_loop, errors=self._errors
        )

    @property
    def defaults(self) -> PersonaDefaults:
        avatar_path = Path(__file__).parent / "static" / "biorouter.svg"
        return PersonaDefaults(
            name="Biorouter",
            description=(
                "Biorouter over ACP (Agent Client Protocol), with access to its "
                "configured extensions, skills, workflows, and biomedical agents."
            ),
            avatar_path=str(avatar_path.resolve()),
            system_prompt="unused",
        )

    # Messages

    async def process_message(self, message: Message) -> None:
        if self._turn.locked() and not self._said_waiting:
            self._said_waiting = True
            self._say(WAITING)
        async with self._turn:
            if self._is_closing():
                return
            self._said_waiting = False
            await self._reopen_if_stopped()
            await self._prepare_prompt(message)
            try:
                await super().process_message(message)
            finally:
                # The last words of a reply can turn this on after the turn ended.
                self.awareness.set_local_state_field("isWriting", False)

    async def handle_uncaught_exception(self, exc: Exception) -> None:
        if not isinstance(exc, AgentStopped):
            await super().handle_uncaught_exception(exc)
            return
        if self._is_closing():
            return
        self._stop_reported = True
        start_again = SEND_AGAIN if can_restart() else RESTART_JUPYTERLAB
        if isinstance(exc, AgentNotStarted):
            self._say(_not_started(exc.reason, start_again))
        else:
            self._say(STOPPED.format(next_step=start_again))

    async def _prepare_prompt(self, message: Message) -> None:
        """Say what the person should know first, and add what changed in JupyterLab."""
        session_id = await self.get_session_id()
        if self._session_lost:
            self._say(SESSION_LOST.format(reason=self._session_lost))
            self._session_lost = None

        client = await self.get_client()
        if not isinstance(client, BioRouterAcpClient):
            return
        # Biorouter reads a slash command only when nothing else is sent with it.
        if without_mention(message.body).startswith("/"):
            return
        try:
            context = jupyter_context(self.parent.root_dir, self.get_chat_dir())
        except Exception as error:
            # Its text can name the chat's file, so the log gets its kind.
            kind = type(error).__name__
            self.log.warning("Could not describe JupyterLab's folders: %s", kind)
            return
        if context != self._context_sent:
            self._context_sent = context
            extras = PromptExtras(context, topic(message.body))
            client.add_to_next_prompt(session_id, extras)

    def _say(self, text: str) -> None:
        # No actions: a persona's name in an error must not address that persona.
        self.ychat.add_message(
            NewMessage(body=text, sender=self.id), trigger_actions=[]
        )

    # The shared process

    @classmethod
    def _shared(cls, name: str) -> asyncio.Task | None:
        """A shared value of this class, never one inherited from another persona."""
        return cls.__dict__.get(name)

    @classmethod
    def _process_is_gone(cls) -> bool:
        """Whether the shared process ended, failed to start or was closed."""
        future = cls._shared("_subprocess_future")
        if future is None:
            return True
        if not future.done():
            return False
        if future.cancelled() or future.exception():
            return True
        return future.result().returncode is not None

    async def _reopen_if_stopped(self) -> None:
        """Start Biorouter again if it ended, and open this chat's session on it.

        The first chat to get here starts the process. The others find it running
        and only open their own session. An unfinished prompt is never sent again.
        """
        if not can_restart():
            return
        cls = type(self)
        if self._process_is_gone():
            loop = self.event_loop
            cls._before_subprocess_future = loop.create_task(
                self.before_agent_subprocess()
            )
            cls._subprocess_future = loop.create_task(self._init_agent_subprocess())
            cls._client_future = loop.create_task(self._init_client())
        if self._opened_with is self._shared("_client_future"):
            return
        self._opened_with = self._shared("_client_future")
        self._context_sent = None
        # Only a session that really was refused needs the chat's text again.
        self._pending_session_recovery_context = self._session_lost is not None
        self._client_session_future = self.event_loop.create_task(
            self._init_client_session()
        )
        await self.get_session_response()
        if not self._stop_reported:
            self._say(STARTED_AGAIN)
        self._stop_reported = False

    async def _load_session(self, client, existing_session_id):
        try:
            return await super()._load_session(client, existing_session_id)
        except AgentStopped:
            raise
        except Exception as error:
            self._session_lost = _error_line(error)
            raise

    def _is_closing(self) -> bool:
        return getattr(self, "_shutting_down", False)

    async def _shutdown(self) -> None:
        if not (can_restart() and self._process_is_gone()):
            await super()._shutdown()
            return
        # The base class signals the process by its number, which may belong to
        # another program by now.
        session = getattr(self, "_client_session_future", None)
        if session is not None and not session.done():
            session.cancel()
