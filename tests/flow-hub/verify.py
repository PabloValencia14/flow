#!/usr/bin/env python3
"""Exercise the v1 protocol against both servers on an isolated database."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

TOKEN = "ci-only-flowhub-token"

def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

def request(base, path, method="GET", data=None, *, auth=True, headers=None, raw=False):
    hdrs = dict(headers or {})
    if auth:
        hdrs["Authorization"] = "Bearer " + TOKEN
    if isinstance(data, dict):
        data = json.dumps(data).encode()
        hdrs["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, method=method, headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=10) as response:
            result = response.read()
            return response.status, result if raw else json.loads(result), response.headers
    except urllib.error.HTTPError as error:
        return error.code, error.read(), error.headers

@contextlib.contextmanager
def server(command, root, label):
    base = f"http://127.0.0.1:{port()}"
    env = os.environ.copy()
    env.update(FLOW_HUB_URLS=base, FLOW_HUB_DATA_ROOT=str(root),
               FLOW_HUB_DATABASE=str(root / "flow.db"),
               FLOW_HUB_KNOWLEDGE_ROOT=str(root / "knowledge"),
               FLOW_HUB_APP_TOKEN=TOKEN)
    with (root / f"{label}.log").open("w+b") as log:
        proc = subprocess.Popen(command, env=env, cwd=root, stdout=log, stderr=subprocess.STDOUT)
        try:
            for _ in range(120):
                if proc.poll() is not None:
                    raise RuntimeError(f"{label} exited with {proc.returncode}")
                try:
                    if request(base, "/healthz", auth=False)[0] == 200:
                        break
                except (OSError, ValueError):
                    pass
                time.sleep(.25)
            else:
                raise RuntimeError(f"{label} health check failed")
            yield base
        except BaseException:
            log.seek(0)
            print(log.read().decode(errors="replace"))
            raise
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()

def event(eid, text):
    return {"deviceId":"ci-device", "operations":[{"eventId":eid, "entity":"dictations",
        "entityId":eid, "operation":"create", "payload":{"dictationId":eid,"text":text}}]}

def body(response, code=200):
    assert response[0] == code, response
    return response[1]

def run(dotnet, rust):
    audio = b"CI binary fixture: not a real recording"
    sha = hashlib.sha256(audio).hexdigest()
    with tempfile.TemporaryDirectory(prefix="flowhub-compat-") as directory:
        root = Path(directory)
        with server(["dotnet", str(dotnet)], root, "dotnet-before") as base:
            assert request(base, "/v1/devices", auth=False)[0] == 401
            body(request(base, "/v1/devices", "POST", {"deviceId":"ci-device","name":"CI","platform":"windows"}))
            assert body(request(base, "/v1/sync/push", "POST", event("old","texto .NET")))["accepted"] == 1
            body(request(base, "/v1/meetings", "POST", {"meetingId":"old-meeting","title":"Legacy meeting","transcript":"Hola", "exportToKnowledge":False}),201)
            body(request(base, "/v1/meetings/old-meeting/audio?filename=old.wav", "POST", audio, headers={"Content-Type":"application/octet-stream","X-Flow-SHA256":sha}))
            old = body(request(base,"/v1/sync/pull?after=0"))
            last = old[-1]["serverSeq"]
        with server([str(rust)], root, "rust") as base:
            assert request(base, "/v1/devices", auth=False)[0] == 401
            assert len(body(request(base,"/v1/devices"))) == 1
            retry = body(request(base,"/v1/sync/push","POST",event("old","texto .NET")))
            assert retry["accepted"] == 0 and retry["acknowledgedEventIds"] == ["old"]
            assert body(request(base,"/v1/sync/pull?after=0"))[-1]["serverSeq"] == last
            assert body(request(base,"/v1/meetings/old-meeting/audio",raw=True)) == audio
            result = body(request(base,"/v1/sync/push","POST",event("new","texto Rust")))
            assert result["accepted"] == 1 and result["serverSeq"] > last
            body(request(base,"/v1/meetings","POST",{"meetingId":"new-meeting","title":"Rust meeting","transcript":"Hola"}),201)
            body(request(base,"/v1/meetings/new-meeting/audio?filename=new.wav","POST",audio,
                         headers={"Content-Type":"application/octet-stream","X-Flow-SHA256":sha}))
            response = request(base,"/v1/meetings/new-meeting/audio",headers={"Range":"bytes=1-3"},raw=True)
            assert body(response,206) == audio[1:4]
        with server(["dotnet", str(dotnet)], root, "dotnet-after") as base:
            events = body(request(base,f"/v1/sync/pull?after={last}"))
            assert any(item["eventId"] == "new" for item in events)
            assert {item["meetingId"] for item in body(request(base,"/v1/meetings"))} == {"old-meeting","new-meeting"}
            assert body(request(base,"/v1/meetings/new-meeting/audio",raw=True)) == audio
        print("FlowHub v1: .NET -> Rust -> .NET database, idempotency, auth and audio checks passed")

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--dotnet", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    args = parser.parse_args()
    run(args.dotnet.resolve(), args.rust.resolve())
