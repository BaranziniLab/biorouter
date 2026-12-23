"""The `biorouter acp` process and what it writes to its error output."""

import asyncio
import os
import re
import sys
import threading
from asyncio.subprocess import PIPE, Process

KEPT_BYTES = 16 * 1024
READ_LIMIT_SECONDS = 1.0
MESSAGE_LIMIT_BYTES = 50 * 1024 * 1024
"""The longest message Biorouter may send, as in jupyter-ai-acp-client."""


class ErrorOutput:
    """Passes the error output on to JupyterLab's own, and keeps the end of it.

    It is read in a thread, so Biorouter never waits for a busy JupyterLab, and not
    by asyncio, whose `Process.wait()` can then wait for every program that Biorouter
    started and that shares this output.
    """

    def __init__(self) -> None:
        self._end = b""
        terminal = sys.stderr.fileno()
        self._from_biorouter, self.to_biorouter = os.pipe()
        self._thread = threading.Thread(
            target=self._pass_on,
            args=(terminal,),
            name="biorouter-error-output",
            daemon=True,
        )

    def start(self) -> None:
        """Read until Biorouter, and whatever it started, has closed the output."""
        os.close(self.to_biorouter)
        self._thread.start()

    def _pass_on(self, terminal: int) -> None:
        with open(self._from_biorouter, "rb", buffering=0) as output:
            while chunk := output.read(65536):
                self._end = (self._end + chunk)[-KEPT_BYTES:]
                try:
                    while chunk:
                        chunk = chunk[os.write(terminal, chunk) :]
                except OSError:  # Nobody can read it there, but Biorouter goes on.
                    pass

    async def reason(self) -> str | None:
        """The last error that Biorouter reported, for a process that has ended."""
        await asyncio.to_thread(self._thread.join, READ_LIMIT_SECONDS)
        text = self._end.decode("utf-8", "replace")
        errors = re.findall(r"^error: *(\S.*)$", text, re.IGNORECASE | re.MULTILINE)
        return errors[-1] if errors else None


async def start(command: list[str], env: dict[str, str]) -> tuple[Process, ErrorOutput]:
    """Start Biorouter as jupyter-ai-acp-client starts an agent, in a session of its own."""
    errors = ErrorOutput()
    try:
        process = await asyncio.create_subprocess_exec(
            *command,
            stdin=PIPE,
            stdout=PIPE,
            stderr=errors.to_biorouter,
            limit=MESSAGE_LIMIT_BYTES,
            start_new_session=True,
            env=env,
        )
    finally:
        errors.start()
    return process, errors
