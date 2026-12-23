"""A stand-in for `biorouter acp`, for the persona tests.

It speaks just enough of the Agent Client Protocol over stdio, with invented
text only. The tests copy it into their own folder under the name the persona
starts, and talk to it through files in that folder:

- `log.jsonl` (written here): one line per start and per message received
- `exit-at-start` (written by a test): write this file's text to the error output
  and leave before answering anything
- `refuse-load` (written by a test): answer `session/load` with an error
- `say-after-load` (written by a test): send a line of its own after a load
- `go-on` (written by a test): finish the replies to `hold`

What a prompt does depends on its first text block. The last word decides, so a
test can write other text ahead of it.
"""

import json
import os
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPLAYED = 300

write_lock = threading.Lock()
running: dict[str, threading.Event] = {}
answers: dict[int, dict] = {}
answered = threading.Condition()


def log(**entry) -> None:
    with open(HERE / "log.jsonl", "a", encoding="utf-8") as stream:
        stream.write(json.dumps({"pid": os.getpid(), **entry}) + "\n")


def send(*messages: dict) -> None:
    text = "".join(
        json.dumps({"jsonrpc": "2.0", **message}) + "\n" for message in messages
    )
    with write_lock:
        sys.stdout.write(text)
        sys.stdout.flush()


def update(session: str, **fields) -> dict:
    return {
        "method": "session/update",
        "params": {"sessionId": session, "update": fields},
    }


def text(session: str, words: str) -> dict:
    return update(
        session,
        sessionUpdate="agent_message_chunk",
        content={"type": "text", "text": words},
    )


def commands(session: str) -> dict:
    return update(
        session,
        sessionUpdate="available_commands_update",
        availableCommands=[{"name": "compact", "description": "Shorten the chat"}],
    )


def ask(session: str) -> str:
    call = {"toolCallId": "call-1", "title": "write a file", "kind": "edit"}
    send(update(session, sessionUpdate="tool_call", status="pending", **call))
    request_id = 9000
    send(
        {
            "id": request_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": session,
                "toolCall": call,
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "no", "name": "Decline", "kind": "reject_once"},
                ],
            },
        }
    )
    with answered:
        answered.wait_for(lambda: request_id in answers, timeout=60)
        outcome = answers.pop(request_id, {}).get("outcome", {})
    return outcome.get("optionId") or outcome.get("outcome") or "no answer"


def run_prompt(request_id: int, params: dict, stop: threading.Event) -> None:
    session = params["sessionId"]
    first = params["prompt"][0]["text"]
    word = first.split()[-1]
    if word == "die":
        send(text(session, "working on it. "))
        time.sleep(0.2)
        log(event="exit")
        os._exit(3)
    if word == "hold":
        send(text(session, "first part, "))
        while not (stop.wait(0.05) or (HERE / "go-on").exists()):
            pass
        if not stop.is_set():
            send(text(session, "second part. "))
    elif word == "ask":
        send(text(session, "asking. "))
        send(text(session, f"answer: {ask(session)}. "))
    else:
        if word == "complain":
            print("a tool complained", file=sys.stderr, flush=True)
        send(text(session, f"reply to {word}. "))
    running.pop(session, None)
    reason = "cancelled" if stop.is_set() else "end_turn"
    send({"id": request_id, "result": {"stopReason": reason}})


def main() -> None:
    log(event="start", args=sys.argv[1:], client=os.environ.get("BIOROUTER_ACP_CLIENT"))
    if (HERE / "exit-at-start").exists():
        sys.stderr.write((HERE / "exit-at-start").read_text(encoding="utf-8"))
        sys.exit(2)
    created = 0
    for line in sys.stdin:
        message = json.loads(line)
        method, request_id = message.get("method"), message.get("id")
        params = message.get("params") or {}
        if method is None:
            with answered:
                answers[request_id] = message.get("result") or {}
                answered.notify_all()
            continue
        log(event=method, params=params)
        session = params.get("sessionId", "")
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}
            send({"id": request_id, "result": result})
        elif method == "session/new":
            created += 1
            session = f"session-{os.getpid()}-{created}"
            send({"id": request_id, "result": {"sessionId": session}}, commands(session))
        elif method == "session/load":
            if (HERE / "refuse-load").exists():
                error = {
                    "code": -32603,
                    "message": "Internal error",
                    "data": "Failed to load session: the `notes` tool did not start",
                }
                send({"id": request_id, "error": error})
                continue
            # The protocol asks for the whole conversation first, then the answer.
            send(
                *(text(session, f"old reply {n}. ") for n in range(REPLAYED)),
                commands(session),
                {"id": request_id, "result": {}},
            )
            if (HERE / "say-after-load").exists():
                time.sleep(0.3)
                send(text(session, "one tool did not start. "))
        elif method == "session/prompt":
            if session in running:
                error = {"code": -32600, "message": "Session busy"}
                send({"id": request_id, "error": error})
                continue
            running[session] = stop = threading.Event()
            threading.Thread(
                target=run_prompt, args=(request_id, params, stop), daemon=True
            ).start()
        elif method == "session/cancel":
            if session in running:
                running[session].set()


if __name__ == "__main__":
    main()
