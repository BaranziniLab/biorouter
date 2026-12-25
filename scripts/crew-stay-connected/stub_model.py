"""A model that answers at once, for the time to the first token of a turn: every wait that is left is
Biorouter's own. It speaks just enough of the OpenAI chat API, on 127.0.0.1 only."""

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODEL = "gpt-4o"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def _answer(self, body, kind="application/json"):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self._answer(json.dumps({"object": "list", "data": [{"id": MODEL, "object": "model"}]}).encode())

    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        usage = {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
        head = {"id": "chatcmpl-stub", "created": 1, "model": asked.get("model", MODEL)}
        if not asked.get("stream"):
            return self._answer(json.dumps(head | {"object": "chat.completion", "usage": usage, "choices": [
                {"index": 0, "message": {"role": "assistant", "content": "Fine."}, "finish_reason": "stop"}]}).encode())
        parts = [{"choices": [{"index": 0, "delta": {"role": "assistant", "content": "Fine."}, "finish_reason": None}]},
                 {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}, {"choices": [], "usage": usage}]
        lines = [f"data: {json.dumps(head | {'object': 'chat.completion.chunk'} | part)}\n\n" for part in parts]
        self._answer("".join([*lines, "data: [DONE]\n\n"]).encode(), "text/event-stream")


def start():
    """The server, running in a thread, and its address."""
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"
