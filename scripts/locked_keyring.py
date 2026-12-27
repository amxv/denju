"""A real gnome-keyring that is locked, with nobody to unlock it, in a marked disposable home.

Needs Linux with dbus-daemon, gnome-keyring-daemon, secret-tool and gdbus.
"""

import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.dont_write_bytecode = True
from daemon_soak import Registry  # noqa: E402

INSTALL, SESSION = "i" * 32, "s" * 32
IDENTITY = "01890f47-6a1c-7cc2-98c1-5f6c1ed8a3a9"
OLD_AUTHOR = "01890f47-6a1c-7cc2-98c1-5f6c1ed8a3a8"
SECRETS = "/org/freedesktop/secrets"


def wait_for(what, check, seconds=10):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        value = check()
        if value:
            return value
        time.sleep(.02)
    raise AssertionError(f"timed out waiting for {what}")


class Keyring:
    def __init__(self, env):
        self.env, self.process = env, None

    def start(self, unlock):
        # --unlock takes the password from stdin; without it an existing keyring stays locked.
        flags = ["--unlock"] if unlock else []
        self.process = subprocess.Popen(
            ["gnome-keyring-daemon", "--foreground", "--components=secrets", *flags], env=self.env,
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.process.stdin.write(b"password" if unlock else b"")
        self.process.stdin.close()
        wait_for("the keyring", lambda: subprocess.run(
            ["gdbus", "call", "--session", "-d", "org.freedesktop.DBus", "-o", "/org/freedesktop/DBus",
             "-m", "org.freedesktop.DBus.GetNameOwner", "org.freedesktop.secrets"],
            env=self.env, capture_output=True).returncode == 0)

    def kill(self):
        self.process.kill()
        self.process.wait()

    def store(self, user, secret):
        subprocess.run(["secret-tool", "store", "--label=denju", "service", "denju", "username", user],
                       input=secret, text=True, env=self.env, check=True)

    def holds(self, user):
        return subprocess.run(["secret-tool", "lookup", "service", "denju", "username", user],
                              env=self.env, capture_output=True).returncode == 0

    def lock(self):
        subprocess.run(["gdbus", "call", "--session", "-d", "org.freedesktop.secrets", "-o", SECRETS,
                        "-m", "org.freedesktop.Secret.Service.Lock", f"['{SECRETS}/collection/login']"],
                       env=self.env, check=True, stdout=subprocess.DEVNULL)

    def open_files(self):
        return len(list(Path(f"/proc/{self.process.pid}/fd").iterdir()))


class Denju:
    def __init__(self, exe, home, env, origin):
        self.exe, self.root, self.env, self.origin = exe, home / ".denju", env, origin

    def run(self, *args):
        done = subprocess.run([self.exe, "--json", *args], env=self.env, capture_output=True, text=True,
                              timeout=30, stdin=subprocess.DEVNULL)
        return json.loads(done.stdout)

    def use_keyring(self, identity):
        """Test homes always start with file credentials, so point this one at the keyring."""
        shutil.rmtree(self.root, ignore_errors=True)
        assert self.run("setup", "--registry", self.origin)["ok"]
        (self.root / "credentials/install-token").unlink()
        with sqlite3.connect(self.root / "state.db") as db:
            db.execute("UPDATE installation SET credential_backend='os_native',author_principal_id=?",
                       (OLD_AUTHOR,))
            if identity:
                db.execute("INSERT INTO identity_state(singleton,user_id,namespace_id,username,session_id,"
                           "session_backend,updated_at_unix_ms,author_principal_id) "
                           "VALUES(1,?,?,'@soak',?,'os_native',1,?)", (IDENTITY,) * 4)

    def records(self):
        with sqlite3.connect(self.root / "state.db") as db:
            return (db.execute("SELECT credential_backend,author_principal_id FROM installation").fetchone(),
                    db.execute("SELECT session_id,session_backend FROM identity_state").fetchone())

    def token(self, name):
        path = self.root / "credentials" / name
        assert path.stat().st_mode & 0o777 == 0o600
        return bytes.fromhex(path.read_text()).decode("latin-1")

    def metrics(self):
        try:
            return json.loads((self.root / "run/daemon.metrics.json").read_text())
        except (FileNotFoundError, json.JSONDecodeError):
            return Counter()


def check_daemon(denju, keyring):
    """The daemon asks nothing of a locked keyring, and copes with one that hangs or dies."""
    denju.use_keyring(identity=True)
    keyring.lock()
    before = keyring.open_files()
    daemon = subprocess.Popen([denju.exe, "daemon"], env=denju.env)
    try:
        first = wait_for("a first refusal", lambda: (
            m := denju.metrics())["consecutive_remote_failures"] and m)
        assert first["retry_delay_ms"] < 1000, "a locked keyring must not wait the longest pause at once"
        locked = wait_for("retries on a locked keyring", lambda: (
            m := denju.metrics())["consecutive_remote_failures"] >= 8 and m, 20)
        assert locked["last_remote_error_category"] == "credential_unavailable"
        assert keyring.open_files() <= before + 1, (before, keyring.open_files())

        # A keyring that accepts requests but never answers them.
        os.kill(keyring.process.pid, signal.SIGSTOP)
        failures = denju.metrics()["remote_sync_errors_total"]
        wait_for("a report about the silent keyring", lambda: denju.metrics()[
            "remote_sync_errors_total"] >= failures + 2, 20)
        assert len(list(Path(f"/proc/{daemon.pid}/task").iterdir())) < 20
        # Replacing it, unlocked this time, is enough: no restart of the daemon.
        keyring.kill()
        keyring.start(unlock=True)
        wait_for("an authenticated request after the keyring returned", lambda: denju.metrics()[
            "last_remote_error_category"] == "registry_unavailable")

        # It must also stop promptly while a read is outstanding.
        daemon.terminate()
        assert daemon.wait(timeout=5) == 0
        os.kill(keyring.process.pid, signal.SIGSTOP)
        (denju.root / "run/daemon.metrics.json").unlink()
        daemon = subprocess.Popen([denju.exe, "daemon"], env=denju.env)
        wait_for("an outstanding read", lambda: denju.metrics()["remote_sync_errors_total"])
        daemon.terminate()
        assert daemon.wait(timeout=5) == 0
        os.kill(keyring.process.pid, signal.SIGCONT)
    finally:
        if daemon.poll() is None:
            daemon.kill()
            daemon.wait()


def check_setup(denju, keyring):
    # Readable: the same login moves over and leaves the keyring.
    denju.use_keyring(identity=True)
    result = denju.run("setup", "--file-credentials")
    assert result["ok"], result
    assert (denju.token("install-token"), denju.token("session-token")) == (INSTALL, SESSION)
    assert denju.records() == (("file", OLD_AUTHOR), (IDENTITY, "file"))
    assert not keyring.holds("installation") and not keyring.holds("session")
    keyring.store("installation", INSTALL)
    keyring.store("session", SESSION)
    keyring.lock()

    # Unreadable: say how to go on, and change nothing without a yes.
    denju.use_keyring(identity=True)
    unchanged = denju.records()
    doctor = denju.run("doctor")
    assert doctor["error"]["code"] == "credential_unavailable", doctor
    assert "denju setup --file-credentials" in json.dumps(doctor), doctor
    refused = denju.run("setup", "--file-credentials")
    assert refused["error"]["code"] == "confirmation_required", refused
    assert denju.records() == unchanged
    replaced = denju.run("setup", "--file-credentials", "--yes")
    assert replaced["ok"] and "@soak" in json.dumps(replaced), replaced
    assert denju.token("install-token") != INSTALL
    assert denju.records() == (("file", OLD_AUTHOR), (None, None))
    assert denju.run("setup", "--file-credentials")["ok"], "running it again must be harmless"

    # Anonymous: a new registration would lose the subscriptions, so only an empty one may.
    denju.use_keyring(identity=False)
    with sqlite3.connect(denju.root / "state.db") as db:
        db.execute("INSERT INTO owned_skills(resource_id,locator,owner,skill_name,resource_generation,"
                   "workspace_generation,desired_revision_id,materialized_revision_id,updated_at_unix_ms) "
                   "VALUES(?,'@a/b','a','b',1,1,?,?,1)", (IDENTITY, "11" * 32, "11" * 32))
    kept = denju.run("setup", "--file-credentials", "--yes")
    assert kept["error"]["code"] == "credential_unavailable", kept
    assert denju.records()[0] == ("os_native", OLD_AUTHOR)
    denju.use_keyring(identity=False)
    assert denju.run("setup", "--file-credentials")["ok"]
    assert denju.records()[0][0] == "file"


def main(exe, home):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Registry)
    # Setup works; sync requests get a 503, which the daemon only sees once it has read its login.
    server.fail, server.baseline, server.delay_next = True, True, False
    server.failure_status, server.failed, server.calls = 503, [], Counter()
    server.origin = f"http://127.0.0.1:{server.server_port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    (home / ".denju-test-home-v1").touch()
    runtime = home / "runtime"
    runtime.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    env |= {"HOME": str(home), "XDG_RUNTIME_DIR": str(runtime), "XDG_DATA_HOME": str(home / "data"),
            "DENJU_TEST_HOME": str(home), "DENJU_TEST_DAEMON_SECOND_MS": "10",
            "DENJU_DAEMON_MAX_BACKOFF_SECONDS": "120",
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={runtime}/bus"}
    bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", f"--address=unix:path={runtime}/bus"],
                           env=env, stderr=subprocess.DEVNULL)
    keyring = Keyring(env)
    try:
        wait_for("the session bus", (runtime / "bus").exists)
        keyring.start(unlock=True)
        keyring.store("installation", INSTALL)
        keyring.store("session", SESSION)
        denju = Denju(exe, home, env, server.origin)
        check_daemon(denju, keyring)
        print("daemon: a locked, silent or replaced keyring leaks nothing and recovers")
        check_setup(denju, keyring)
        print("setup --file-credentials: moves a readable login, replaces an unreadable one")
    finally:
        if keyring.process:
            keyring.kill()
        bus.terminate()
        bus.wait()
        server.shutdown()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="denju-locked-keyring-") as temp:
        main(str(Path(sys.argv[1]).resolve()), Path(temp).resolve())
