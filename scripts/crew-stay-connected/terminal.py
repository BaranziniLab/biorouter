"""A terminal of our own for the service and for `crew auth`.

    terminal.py hold TRANSCRIPT CODE_FILE COMMAND...     run COMMAND, then keep its terminal open
    terminal.py signin TRANSCRIPT PASSWORD_FILE COMMAND... run COMMAND and type the password when asked

`hold` starts the service inside a terminal that stays open. An ssh that wants to ask something opens
/dev/tty and writes its question there, so a prompt from background work shows up in TRANSCRIPT, which
must stay empty. It runs in its own process because forking a terminal is only safe without threads.
"""

import os
import pty
import select
import signal
import sys
import time


def main():
    mode, transcript, second, command = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
    if mode == "hold":
        command = ["/bin/sh", "-c", 'code="$1"; shift; "$@" >"$code.out" 2>"$code.err"; '
                   'echo $? >"$code.tmp"; mv "$code.tmp" "$code"; exec sleep 8640000', "sh", second, *command]
    child, terminal = pty.fork()
    if child == 0:
        os.execvp(command[0], command)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    typed = 0
    asked = b""
    with open(transcript, "ab", buffering=0) as out:
        while True:
            ready, _, _ = select.select([terminal], [], [], 1.0)
            if ready:
                try:
                    said = os.read(terminal, 4096)
                except OSError:
                    break
                if not said:
                    break
                out.write(said)
                asked += said
                if mode == "signin" and typed < 3 and b"assword:" in asked:
                    # At a person's pace. `crew auth` sends each character on its own and the service
                    # keeps at most 16 waiting (1.96.0), so a long password in one burst ends the sign-in.
                    with open(second, "rb") as secret:
                        for character in secret.read().strip() + b"\r":
                            time.sleep(0.03)
                            os.write(terminal, bytes([character]))
                    typed, asked = typed + 1, b""
    _, status = os.waitpid(child, 0)
    sys.exit(os.waitstatus_to_exitcode(status) if status else 0)


if __name__ == "__main__":
    main()
