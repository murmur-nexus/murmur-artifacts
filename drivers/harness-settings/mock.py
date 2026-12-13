"""Loopback inference mock for drivers/harness-settings/probe.sh. Standard library only.

Answers, on 127.0.0.1 only:
  POST /v1/messages[?...]          Anthropic Messages: an SSE stream with one text block, then
                                   message_delta and message_stop (JSON when "stream" is false)
  POST /v1/messages/count_tokens   {"input_tokens": 1}
  POST /v1/responses               OpenAI Responses: an SSE stream ending in response.completed.
                                   A request whose tool_choice names a function gets that call
                                   back, which is how grok's side request expects to be answered
  GET  /v1/models                  {"object": "list", "data": [...]} built from MOCK_MODELS
  anything else                    404

Every request is written to <log dir>/NNNN.json as {"method", "path", "body"}, where body is the
decoded JSON object, or a string when it is not JSON. A gzip body is decompressed; a zstd body is
decompressed when the `zstandard` module is present and logged as "<zstd body>" otherwise.

Usage:   python3 -I mock.py <log dir> <port file>
Binds a free loopback port and writes its number to <port file> once it is listening.

Environment:
  MOCK_MODELS   what GET /v1/models lists: comma-separated model ids, or a JSON array of whole
                model rows (objects) when it starts with "["; empty or unset lists none
"""
import gzip
import itertools
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG_DIR = sys.argv[1]
PORT_FILE = sys.argv[2]
os.makedirs(LOG_DIR, exist_ok=True)
COUNTER = itertools.count(1)
LOCK = threading.Lock()
REPLY = "MOCKREPLY"


def model_list():
    spec = os.environ.get("MOCK_MODELS", "").strip()
    if spec.startswith("["):
        return {"object": "list", "data": json.loads(spec)}
    ids = [m.strip() for m in spec.split(",") if m.strip()]
    return {
        "object": "list",
        "data": [{"id": m, "object": "model", "created": 0, "owned_by": "mock"} for m in ids],
    }


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _raw_body(self):
        length = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(length) if length else b""
        encoding = (self.headers.get("content-encoding") or "").lower()
        if encoding == "gzip":
            raw = gzip.decompress(raw)
        elif encoding == "zstd":
            try:
                import zstandard

                raw = zstandard.ZstdDecompressor().decompress(raw, max_output_size=50_000_000)
            except Exception:
                raw = b'"<zstd body>"'
        return raw

    def _log(self, raw):
        try:
            body = json.loads(raw) if raw else None
        except Exception:
            body = raw.decode("utf-8", "replace")
        with LOCK:
            n = next(COUNTER)
        with open(os.path.join(LOG_DIR, f"{n:04d}.json"), "w") as f:
            json.dump({"method": self.command, "path": self.path, "body": body}, f)
        return body if isinstance(body, dict) else {}

    def _json(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _sse_start(self):
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("cache-control", "no-cache")
        self.send_header("connection", "close")
        self.end_headers()
        self.close_connection = True

    def _sse(self, event, data):
        self.wfile.write(f"event: {event}\ndata: {json.dumps(data)}\n\n".encode())
        self.wfile.flush()

    def do_GET(self):
        self._log(b"")
        if self.path.split("?")[0].rstrip("/").endswith("/models"):
            return self._json(200, model_list())
        self._json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        body = self._log(self._raw_body())
        path = self.path.split("?")[0].rstrip("/")
        if path.endswith("/messages/count_tokens"):
            return self._json(200, {"input_tokens": 1})
        if path.endswith("/messages"):
            return self._anthropic(body)
        if path.endswith("/responses"):
            return self._responses(body)
        self._json(404, {"error": {"message": "unknown path " + self.path}})

    def _anthropic(self, body):
        model = body.get("model", "mock")
        usage = {"input_tokens": 1, "output_tokens": 1}
        if not body.get("stream"):
            return self._json(200, {
                "id": "msg_mock", "type": "message", "role": "assistant", "model": model,
                "content": [{"type": "text", "text": REPLY}],
                "stop_reason": "end_turn", "stop_sequence": None, "usage": usage,
            })
        self._sse_start()
        self._sse("message_start", {"type": "message_start", "message": {
            "id": "msg_mock", "type": "message", "role": "assistant", "model": model,
            "content": [], "stop_reason": None, "stop_sequence": None,
            "usage": {"input_tokens": 1, "output_tokens": 0}}})
        self._sse("content_block_start", {"type": "content_block_start", "index": 0,
                                          "content_block": {"type": "text", "text": ""}})
        self._sse("content_block_delta", {"type": "content_block_delta", "index": 0,
                                          "delta": {"type": "text_delta", "text": REPLY}})
        self._sse("content_block_stop", {"type": "content_block_stop", "index": 0})
        self._sse("message_delta", {"type": "message_delta",
                                    "delta": {"stop_reason": "end_turn", "stop_sequence": None},
                                    "usage": {"output_tokens": 1}})
        self._sse("message_stop", {"type": "message_stop"})

    def _responses(self, body):
        model = body.get("model", "mock")
        seq = itertools.count()
        base = {"id": "resp_mock", "object": "response", "created_at": 0, "model": model,
                "status": "in_progress", "output": [], "error": None, "incomplete_details": None,
                "instructions": None, "metadata": {}, "parallel_tool_calls": True,
                "tool_choice": "auto", "tools": [], "text": {"format": {"type": "text"}},
                "usage": None}

        def ev(obj):
            obj["sequence_number"] = next(seq)
            self._sse(obj["type"], obj)

        self._sse_start()
        ev({"type": "response.created", "response": base})
        ev({"type": "response.in_progress", "response": base})
        choice = body.get("tool_choice")
        if isinstance(choice, dict) and choice.get("name"):
            item = {"type": "function_call", "id": "fc_mock", "call_id": "call_mock",
                    "name": choice["name"], "status": "completed",
                    "arguments": json.dumps({"session_title": "Mock session"})}
            ev({"type": "response.output_item.added", "output_index": 0, "item": item})
            ev({"type": "response.output_item.done", "output_index": 0, "item": item})
        else:
            item = {"type": "message", "id": "msg_mock", "role": "assistant", "status": "in_progress",
                    "content": []}
            ev({"type": "response.output_item.added", "output_index": 0, "item": item})
            part = {"type": "output_text", "text": "", "annotations": []}
            ev({"type": "response.content_part.added", "item_id": "msg_mock", "output_index": 0,
                "content_index": 0, "part": part})
            ev({"type": "response.output_text.delta", "item_id": "msg_mock", "output_index": 0,
                "content_index": 0, "delta": REPLY})
            ev({"type": "response.output_text.done", "item_id": "msg_mock", "output_index": 0,
                "content_index": 0, "text": REPLY})
            part = {"type": "output_text", "text": REPLY, "annotations": []}
            ev({"type": "response.content_part.done", "item_id": "msg_mock", "output_index": 0,
                "content_index": 0, "part": part})
            item = dict(item, status="completed", content=[part])
            ev({"type": "response.output_item.done", "output_index": 0, "item": item})
        done = dict(base, status="completed", output=[item], usage={
            "input_tokens": 1, "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 2})
        ev({"type": "response.completed", "response": done})


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    tmp = PORT_FILE + ".tmp"
    with open(tmp, "w") as f:
        f.write(str(server.server_address[1]))
    os.replace(tmp, PORT_FILE)
    server.serve_forever()


if __name__ == "__main__":
    main()
