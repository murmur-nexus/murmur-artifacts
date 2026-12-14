"""Turns one probe run into its capture: drivers/harness-settings/captures/<cli>-<version>/<case>.json.

Usage: python3 -I capture.py <out.json> <cli> <version> <case> <case dir> <exit code> <run root> <port>

<case dir> holds what probe.sh left there:
  argv     every argument after the binary, NUL-separated
  env      every NAME=value the case set beyond the fixed base, NUL-separated
  stderr   the CLI's stderr
  stdout   the CLI's stdout (read only for a `models` case)
  log/     the mock's NNNN.json request logs
  files    "path=content" items the case wrote under HOME, NUL-separated (optional)
  home_from  the earlier case whose HOME this case started from (optional)
  models   what the mock's GET /v1/models served (optional)

Three keys appear only on the cases that use them: "files", "home_from" and "mock_models", the
setup the case needed beyond argv and env; and "stdout", only on a `models` listing case.

A field a request body did not carry is written as the string "absent". The run root and the mock
port are replaced in argv, env and stderr by "<run>" and "<port>", so two runs of the same case
compare equal on everything but what the README names as volatile.

An inference request whose logged body is not a JSON object (a zstd body the mock could not
decompress, or any other undecodable body) is an error: capture.py exits 1 rather than write a
capture whose fields would all read "absent".
"""
import json
import os
import sys

ANTHROPIC_FIELDS = ["model", "max_tokens", "output_config", "thinking"]
RESPONSES_FIELDS = ["model", "max_output_tokens", "reasoning", "include"]
ABSENT = "absent"


def read_nul(path):
    if not os.path.exists(path):
        return []
    with open(path, "rb") as f:
        data = f.read()
    # Every item ends in a NUL, so an empty argument survives as an empty string.
    return [p.decode() for p in data.split(b"\0")[:-1]]


def normalise(text, run_root, port):
    return text.replace(run_root, "<run>").replace(f"127.0.0.1:{port}", "127.0.0.1:<port>")


class UnreadableBody(Exception):
    pass


def request_summary(entry):
    if entry.get("method") != "POST":
        return None
    path = entry.get("path", "").split("?")[0]
    if path.endswith("/messages"):
        fields = ANTHROPIC_FIELDS
    elif path.endswith("/responses"):
        fields = RESPONSES_FIELDS
    else:
        return None
    body = entry.get("body")
    if not isinstance(body, dict):
        raise UnreadableBody(f"{path}: body is not a JSON object: {str(body)[:80]!r}")
    out = {"path": path}
    for field in fields:
        out[field] = body[field] if field in body else ABSENT
    return out


def main():
    out_path, cli, version, case, case_dir, exit_code, run_root, port = sys.argv[1:9]
    argv = [normalise(a, run_root, port) for a in read_nul(os.path.join(case_dir, "argv"))]
    env = {}
    for pair in read_nul(os.path.join(case_dir, "env")):
        name, _, value = pair.partition("=")
        env[name] = normalise(value, run_root, port)
    stderr_first_line = None
    stderr_path = os.path.join(case_dir, "stderr")
    if os.path.exists(stderr_path):
        with open(stderr_path, errors="replace") as f:
            for line in f:
                if line.strip():
                    stderr_first_line = normalise(line.rstrip("\n"), run_root, port)
                    break
    requests = []
    log_dir = os.path.join(case_dir, "log")
    for name in sorted(os.listdir(log_dir)) if os.path.isdir(log_dir) else []:
        if not name.endswith(".json"):
            continue
        with open(os.path.join(log_dir, name)) as f:
            try:
                summary = request_summary(json.load(f))
            except UnreadableBody as err:
                sys.exit(f"capture.py: {case}: {name}: {err}")
        if summary is not None:
            requests.append(summary)
    capture = {
        "cli": cli,
        "version": version,
        "case": case,
        "argv": argv,
        "env": env,
        "exit": int(exit_code),
        "stderr_first_line": stderr_first_line,
        "requests": requests,
    }
    files = {}
    for item in read_nul(os.path.join(case_dir, "files")):
        path, _, content = item.partition("=")
        files["~/" + path] = content
    if files:
        capture["files"] = files
    for key, name in (("home_from", "home_from"), ("mock_models", "models")):
        path = os.path.join(case_dir, name)
        if os.path.exists(path):
            with open(path) as f:
                capture[key] = f.read()
    if argv[:1] == ["models"]:
        with open(os.path.join(case_dir, "stdout"), errors="replace") as f:
            capture["stdout"] = [line.rstrip("\n") for line in f if line.strip()]
    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    with open(out_path, "w") as f:
        json.dump(capture, f, indent=2, ensure_ascii=False)
        f.write("\n")


if __name__ == "__main__":
    main()
