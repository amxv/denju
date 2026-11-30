"""Daemon outage, scheduling, and memory regression test in a marked disposable home."""

import argparse
import hashlib
import json
import os
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class Registry(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def handle_request(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        status = 200
        self.server.calls[self.path] += 1
        if self.server.fail and self.path in ("/v1/sync/public-generation", "/v1/sync/account-generation",
                                               "/v1/events", "/v1/sync/reconcile"):
            self.server.failed.append(time.monotonic())
            if self.server.delay_next and self.server.slow_path in (None, self.path):
                self.server.delay_next = False
                self.server.slow.set()
                time.sleep(2)
            status = self.server.failure_status
            body = {"code": "unauthorized" if status == 401 else "unavailable", "message": "private-failure-text"}
        elif self.path in ("/v1/sync/public-generation", "/v1/sync/account-generation"):
            body = "0" * 64
        elif self.path == "/v1/capabilities":
            body = {"api_version": "v1", "registry_origin": self.server.origin,
                    "object_store_required": True,
                    "limits": dict.fromkeys(("max_object_bytes", "max_release_bytes",
                                             "namespace_storage_bytes", "max_transfer_bytes"), 5242880)}
        elif self.path == "/v1/installations":
            body = {"installation_id": "01890f47-6a1c-7cc2-98c1-5f6c1ed8a3a1",
                    "author_principal_id": "01890f47-6a1c-7cc2-98c1-5f6c1ed8a3a2"}
        elif self.path == "/v1/pack-subscriptions":
            body = {"packs": []}
        elif self.path == "/v1/sync/reconcile":
            body = {"skills": [], "quarantined": [], "removed_resource_ids": []}
        elif self.path == "/health/ready":
            body = {}
        else:
            raise AssertionError(self.path)
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if (not self.server.baseline and status == 503 and len(self.server.failed) % 17 == 0):
            # A registry can disappear after headers are sent. Exercise an ordinary
            # transport EOF as well as complete 503 responses.
            self.close_connection = True
            return
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass

    do_GET = do_POST = handle_request


def sample(pid):
    if sys.platform == "darwin":
        def ps(*args):
            return subprocess.check_output(["/bin/ps", *args], text=True, timeout=3)
        rss, virtual = map(int, ps("-p", str(pid), "-o", "rss=,vsz=").split())
        threads = len(ps("-M", "-p", str(pid), "-o", "state=").split())
        fds = subprocess.check_output(
            ["/usr/sbin/lsof", "-n", "-P", "-p", str(pid), "-Ff"], text=True, timeout=5)
        return {"rss_kib": rss, "virtual_kib": virtual, "threads": threads,
                "fds": sum(line[1:].isdigit() for line in fds.splitlines() if line.startswith("f"))}
    root = Path("/proc") / str(pid)
    status = dict(row.split(":", 1) for row in (root / "status").read_text().splitlines())
    sums = (root / "smaps_rollup").read_text().splitlines()
    private = sum(int(line.split()[1]) for line in sums if line.startswith(("Private_Dirty:", "Private_Clean:")))
    maps = (root / "maps").read_text().splitlines()
    heap = sum(int(end, 16) - int(start, 16) for row in maps if row.endswith("[heap]")
               for start, end in [row.split()[0].split("-")])
    return {"rss_kib": int(status["VmRSS"].split()[0]), "private_kib": private,
            "heap_kib": heap // 1024, "regions": len(maps),
            "threads": int(status["Threads"]), "fds": len(list((root / "fd").iterdir()))}


def assert_offline_capture(home, server):
    root = home / ".denju"
    rid = "01890f47-6a1c-7cc2-98c1-5f6c1ed8a3a3"
    revision = "11" * 32
    generation = root / "generations" / rid / revision
    generation.mkdir(parents=True)
    document = generation / "SKILL.md"
    document.write_text("---\nname: review\ndescription: Soak fixture.\n---\n")
    owner = root / "skills/soak"
    owner.mkdir()
    (owner / "review").symlink_to(generation, target_is_directory=True)
    session = root / "credentials/session-token"
    session.write_text("4a" * 32)
    session.chmod(0o600)
    server.failure_status = 401
    server.slow.clear()
    server.slow_path = "/v1/sync/account-generation"
    server.delay_next = True
    server.fail = True
    with sqlite3.connect(root / "state.db") as db:
        db.execute("INSERT INTO identity_state(singleton,user_id,namespace_id,username,session_id,session_backend,updated_at_unix_ms,author_principal_id) VALUES(1,?,?,?,?,?,1,?)",
                   (rid, rid, "soak", rid, "file", rid))
        db.execute("INSERT INTO owned_skills(resource_id,locator,owner,skill_name,resource_generation,workspace_generation,desired_revision_id,materialized_revision_id,updated_at_unix_ms) VALUES(?,?,?,?,1,1,?,?,1)",
                   (rid, "@soak/review", "soak", "review", revision, revision))
    assert server.slow.wait(2), "new identity did not invalidate the anonymous client"
    document.write_text(document.read_text() + "An offline edit.\n")
    digest = hashlib.sha256(document.read_bytes()).hexdigest()
    with sqlite3.connect(root / "state.db") as db:
        until = time.monotonic() + 1.5
        while time.monotonic() < until:
            if db.execute("SELECT 1 FROM local_revisions WHERE resource_id=? AND manifest_json LIKE ?",
                          (rid, "%" + digest + "%")).fetchone():
                break
            time.sleep(.02)
        else:
            raise AssertionError("owned edit was not durably queued while the remote request was pending")
    assert server.calls["/v1/sync/account-generation"] > 0
    until = time.monotonic() + 3
    while time.monotonic() < until:
        metrics = json.loads((root / "run/daemon.metrics.json").read_text())
        if metrics["last_remote_error_category"] == "credential_unavailable":
            assert 100 <= metrics["retry_delay_ms"] <= 120
            return
        time.sleep(.02)
    raise AssertionError("401 was not classified as a credential error")


def mac_vm_summary(pid):
    if sys.platform != "darwin":
        return
    try:
        report = subprocess.run(["/usr/bin/vmmap", "-summary", str(pid)], text=True,
                                capture_output=True, timeout=8)
    except (OSError, subprocess.TimeoutExpired):
        print("vmmap unavailable")
        return
    rows = [s.strip() for s in report.stdout.splitlines()
            if s.strip().startswith(("Physical footprint", "MALLOC ", "MALLOC_TINY ", "MALLOC_SMALL "))]
    print("vmmap:", rows if rows else "unavailable to this runner", flush=True)


def run(exe, home, baseline, failures):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Registry)
    server.baseline = baseline
    server.fail = True
    server.delay_next = True
    server.failure_status = 503
    server.slow_path = None
    server.failed = []
    server.calls = Counter()
    server.slow = threading.Event()
    server.origin = f"http://127.0.0.1:{server.server_port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    (home / ".denju-test-home-v1").touch()
    env = {**os.environ, "DENJU_TEST_HOME": str(home), "DENJU_TEST_DAEMON_SECOND_MS": "1",
           "DENJU_DAEMON_MAX_BACKOFF_SECONDS": "120"}
    subprocess.run([exe, "setup", "--registry", server.origin], env=env, check=True, stdout=subprocess.DEVNULL)
    proc = subprocess.Popen([exe, "daemon"], env=env)
    samples, snapshots = [], []
    started = time.monotonic()
    path = home / ".denju/run/daemon.metrics.json"
    noise = home / ".denju/generations/outage-test-noise"
    try:
        assert server.slow.wait(10), "daemon did not reach the test registry"
        while time.monotonic() - started < (315 if baseline else max(30, failures * .25 + 10)):
            assert proc.poll() is None, "daemon exited during outage"
            noise.write_text(str(time.monotonic()))
            elapsed = time.monotonic() - started
            if not samples or elapsed - samples[-1][0] >= 1:
                samples.append((elapsed, sample(proc.pid)))
                if path.exists():
                    snapshots.append((elapsed, json.loads(path.read_text())))
            if not baseline and len(server.failed) >= failures:
                break
            time.sleep(0.002 if not baseline and elapsed < 4 else 0.04)
        values = [entry for _, entry in samples[len(samples)//4:]]
        mac_vm_summary(proc.pid)
        spans = {k: [min(v[k] for v in values), max(v[k] for v in values)] for k in values[0]}
        metrics = json.loads(path.read_text())
        print(json.dumps({"samples": len(samples), "steady_state": spans, "requests": dict(server.calls),
                          "failed_attempts": len(server.failed), "full_hash_scans": metrics["full_hash_scans_total"],
                          "metrics_during_slow_request": any(t < 1.9 for t, _ in snapshots)}, sort_keys=True), flush=True)
        if baseline:
            return
        assert len(server.failed) >= failures
        assert any(t < 1.9 and m["iterations"] > 0 and m["periodic_full_hash_scans_total"] >= 2
                   for t, m in snapshots)
        assert metrics["full_hash_scans_total"] >= 5
        assert metrics["last_full_hash_at_unix_ms"] is not None
        assert metrics["consecutive_remote_failures"] >= failures - 2
        assert metrics["last_remote_error_category"] == "registry_unavailable"
        assert 0 < metrics["retry_delay_ms"] <= 120
        assert "private-failure-text" not in path.read_text()
        assert server.calls["/v1/sync/reconcile"] == 0
        assert spans["threads"][1] - spans["threads"][0] <= 2
        assert spans["fds"][1] - spans["fds"][0] <= 4
        assert spans["rss_kib"][1] - spans["rss_kib"][0] <= 8192
        assert all(b - a >= .1 for a, b in zip(server.failed[3:], server.failed[4:]))
        server.fail = False
        until = time.monotonic() + 4
        while time.monotonic() < until:
            metrics = json.loads(path.read_text())
            if server.calls["/v1/sync/reconcile"] and metrics["consecutive_remote_failures"] == 0:
                break
            time.sleep(0.02)
        else:
            raise AssertionError(f"remote sync did not recover: metrics={metrics}, calls={dict(server.calls)}")
        print("recovered; retries reset and reconciliation completed")
        assert_offline_capture(home, server)
        print("account change detected; owned edit persisted during a slow 401; credential retry bounded")
    finally:
        proc.send_signal(signal.SIGINT)
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.terminate()
            proc.wait(timeout=5)
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--failures", type=int, default=500)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="denju-daemon-soak-") as temp:
        run(str(args.executable.resolve()), Path(temp), args.baseline, args.failures)
