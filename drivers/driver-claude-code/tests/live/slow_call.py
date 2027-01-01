"""Measure how long real `claude` waits for one bridged tool call, against loopback mocks only.

Starts the scripted Anthropic endpoint (`mock.py`, passed with --mock), which calls `slow_tool`
once, and an MCP server whose `slow_tool` answers --answer-after seconds late. Runs `claude` with
the driver's bridged argv, the driver's MCP config with `"timeout": --timeout-ms`, and the
variables every plan sets. --timeout-ms 0 leaves `timeout` out. HOME and the working directory
are fresh folders in --out, and the API key is a dummy, so no login is used and nothing is spent.

Prints one JSON line: the `claude` version, the seconds from the call to its `tool_result`, whether
the late answer reached the model, the `tool_result`, and how many `tool_progress` lines came.
Writes stdout.jsonl, stderr.txt and the mock's request log into --out, which must not exist.
Exits 0 when the answer reached the model, else 1.

Usage: python3 -I slow_call.py --mock <mock.py> --answer-after <secs> --out <new dir>
                               [--claude claude] [--timeout-ms 660000] [--env NAME=VALUE]...
Standard library only.
"""
import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SERVER = "claude_bridge"
ANSWER = "SLOW-TOOL-ANSWER"
PLAN_ENV = {"CLAUDE_CODE_DISABLE_CRON": "1", "CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS": "0",
            "CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT": "0"}


def slow_bridge(answer_after, called):
    """A running MCP server on a free port; `called` gets the time each tools/call arrived."""
    class Bridge(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def reply(self, code, body=b""):
            self.send_response(code)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            self.reply(405)

        def do_DELETE(self):
            self.reply(200)

        def do_POST(self):
            msg = json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or b"{}")
            if "id" not in msg:
                return self.reply(202)
            result = {}
            if msg["method"] == "initialize":
                result = {"protocolVersion": msg["params"]["protocolVersion"],
                          "capabilities": {"tools": {}}, "serverInfo": {"name": "slow", "version": "0"}}
            elif msg["method"] == "tools/list":
                result = {"tools": [{"name": "slow_tool", "description": "Answers late.",
                                     "inputSchema": {"type": "object", "properties": {}}}]}
            elif msg["method"] == "tools/call":
                called.append(time.monotonic())
                time.sleep(answer_after)
                result = {"content": [{"type": "text", "text": ANSWER}], "isError": False}
            try:
                self.reply(200, json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}).encode())
            except OSError:
                pass  # `claude` gave up and closed the connection.

    server = ThreadingHTTPServer(("127.0.0.1", 0), Bridge)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--mock", required=True)
    parser.add_argument("--answer-after", type=float, required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--claude", default="claude")
    parser.add_argument("--timeout-ms", type=int, default=660000)
    parser.add_argument("--env", action="append", default=[])
    args = parser.parse_args()

    claude = shutil.which(args.claude) or sys.exit(f"no {args.claude}")
    version = subprocess.run([claude, "--version"], capture_output=True, text=True).stdout.strip()
    out = os.path.abspath(args.out)
    os.makedirs(out)
    home, work, mock_log = (os.path.join(out, name) for name in ("home", "work", "mocklog"))
    for folder in (home, work, mock_log):
        os.mkdir(folder)
    scenario, config = os.path.join(out, "scenario"), os.path.join(out, "mcp-config.json")
    with open(scenario, "w") as f:
        f.write('call:{"name":"slow_tool","args":{}}')

    called = []
    entry = {"type": "http", "url": f"http://127.0.0.1:{slow_bridge(args.answer_after, called)}/mcp",
             "headers": {"Authorization": "Bearer mock-bridge-token"}}
    if args.timeout_ms:
        entry["timeout"] = args.timeout_ms
    with open(config, "w") as f:
        json.dump({"mcpServers": {SERVER: entry}}, f)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    mock = subprocess.Popen([sys.executable, "-I", os.path.abspath(args.mock), str(port)],
                            env={"MOCK_LOG": mock_log, "MOCK_SCEN": scenario, "PATH": os.environ["PATH"]})
    try:
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", port), 0.1).close()
                break
            except OSError:
                time.sleep(0.05)
        else:
            sys.exit("mock.py never listened")
        argv = [claude, "--print", "--output-format", "stream-json", "--verbose",
                "--input-format", "stream-json", "--include-partial-messages", "--setting-sources", "",
                "--session-id", str(uuid.uuid4()), "--tools", f"mcp__{SERVER}__slow_tool",
                "--mcp-config", config, "--strict-mcp-config",
                "--permission-mode", "bypassPermissions", "--system-prompt", "You are a Murmur capsule."]
        env = {"HOME": home, "PATH": os.environ["PATH"], "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
               "ANTHROPIC_API_KEY": "sk-ant-mock-not-a-key", **PLAN_ENV,
               **dict(pair.split("=", 1) for pair in args.env)}
        task = {"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "Call slow_tool."}]}}
        seconds = block = None
        progress = 0
        with open(os.path.join(out, "stdout.jsonl"), "wb") as stdout, \
                open(os.path.join(out, "stderr.txt"), "wb") as stderr:
            proc = subprocess.Popen(argv, cwd=work, env=env, stdin=subprocess.PIPE,
                                    stdout=subprocess.PIPE, stderr=stderr)
            proc.stdin.write((json.dumps(task) + "\n").encode())
            proc.stdin.flush()
            for raw in proc.stdout:
                stdout.write(raw)
                line = json.loads(raw)
                progress += line.get("type") == "tool_progress"
                if line.get("type") == "user" and called and seconds is None:
                    seconds, block = round(time.monotonic() - called[0], 1), line["message"]["content"]
                if line.get("type") == "result" and not proc.stdin.closed:
                    proc.stdin.close()
            code = proc.wait()
    finally:
        mock.terminate()

    reached = ANSWER in json.dumps(block)
    print(json.dumps({"claude": version, "timeout_ms": args.timeout_ms, "answer_after": args.answer_after,
                      "exit": code, "result_after_secs": seconds, "reached_model": reached,
                      "tool_progress_lines": progress, "tool_result": block}))
    sys.exit(0 if reached else 1)


if __name__ == "__main__":
    main()
