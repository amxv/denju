"""The background service upgrading itself from a loopback release, in a marked disposable home.

Needs Linux or macOS. The new versions are small stand-ins that record how they were started.
"""

import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.dont_write_bytecode = True
from daemon_soak import Registry  # noqa: E402

ASSETS = ("denju_darwin_amd64", "denju_darwin_arm64", "denju_linux_amd64", "denju_linux_arm64",
          "denju_windows_amd64.exe", "denju_windows_arm64.exe")


class Releases(Registry):
    def handle_request(self):
        name = self.path.rsplit("/", 1)[-1]
        if not self.path.startswith("/release/"):
            return super().handle_request()
        self.server.calls[name] += 1
        data = self.server.release.get(name, b"")
        self.send_response(200 if data else 404)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = handle_request


def stand_in(version, home, healthy=True):
    return f"""#!/bin/sh
case "$1" in
  --version) echo 'denju {version}' ;;
  upgrade-health) exit {0 if healthy else 1} ;;
  --json) echo '{{"result":{{"state":"up_to_date","version":"{version}"}}}}' ;;
  daemon) echo "$$ {version}" > '{home}/started'; exec sleep 60 ;;
esac
""".encode()


def release(server, version, binary):
    digest = hashlib.sha256(binary).hexdigest()
    lines = ["format denju-release-manifest-v1", f"version {version}",
             *(f"asset {name} {digest} {len(binary)}" for name in ASSETS),
             f"server_image ghcr.io/amxv/denju-server:v{version}"]
    server.release = {"release-manifest.txt": "\n".join(lines).encode() + b"\n",
                      **dict.fromkeys(ASSETS, binary)}


def wait_for(what, check, seconds=15):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        value = check()
        if value:
            return value
        time.sleep(.02)
    raise AssertionError(f"timed out waiting for {what}")


def scenario(exe, server, home, npm):
    (home / ".denju-test-home-v1").touch()
    target = home / "bin/denju"
    target.parent.mkdir()
    shutil.copy2(exe, target)
    original = target.read_bytes()
    env = {k: v for k, v in os.environ.items() if not k.startswith("DENJU_")}
    env |= {"DENJU_TEST_HOME": str(home), "DENJU_TEST_DAEMON_SECOND_MS": "1",
            "DENJU_RELEASE_BASE_URL": server.origin + "/release"}
    launcher = dict(env)
    package = home / "package"
    if npm:
        # Installs whatever is in `package`, or the original when asked for that exact version.
        shutil.copy2(exe, home / "original")
        fake = home / "npm"
        fake.write_text(f"""#!/bin/sh
echo "$*" >> '{home}/npm.log'
case "$4" in *@latest) from='{package}' ;; *) from='{home}/original' ;; esac
cp "$from" '{target}.new' && chmod 755 '{target}.new' && mv '{target}.new' '{target}'
""")
        fake.chmod(0o755)
        # The service gets the launcher's part of this only through the recorded setting.
        env["DENJU_NPM_COMMAND"] = str(fake)
        launcher = env | {"DENJU_INSTALL_SOURCE": "npm", "DENJU_INSTALL_PACKAGE": "denju-cli",
                          "DENJU_INSTALL_TARGET": str(target), "DENJU_INSTALL_MANAGER": "npm"}
    else:
        (home / ".denju").mkdir()
        (home / ".denju/install-source.json").write_text('{"version":1,"source":"standalone"}')

    def denju(*args):
        done = subprocess.run([exe, "--json", *args], env=launcher, capture_output=True, timeout=30)
        return json.loads(done.stdout)

    def put(binary):
        # Never write into the old file: macOS refuses to run a signed binary changed in place.
        staged = target.with_name("staged")
        staged.write_bytes(binary)
        staged.chmod(0o755)
        staged.rename(target)

    def auto(setting):
        reply = denju("upgrade", "--auto", setting)
        assert reply["ok"], reply
        return reply["result"]

    current = denju("--version")["result"]["version"]
    assert denju("setup", "--registry", server.origin)["ok"]
    assert auto("status")["enabled"] is False, "automatic upgrades must be off until asked for"
    last = home / ".denju/run/auto-upgrade.last.json"

    def next_check(state):
        auto("off")
        time.sleep(1)
        last.unlink(missing_ok=True)
        auto("on")
        return wait_for(f"a check that ends {state}", lambda: last.exists() and (
            result := json.loads(last.read_text()))["state"] == state and result)

    def publish(version, healthy=True):
        binary = stand_in(version, home, healthy)
        package.write_bytes(binary)
        release(server, version, binary)

    publish("99.0.0", healthy=False)
    server.calls.clear()
    daemon = subprocess.Popen([target, "daemon"], env=env)
    try:
        time.sleep(1.5)
        assert not server.calls["release-manifest.txt"], "the service looked although it is off"
        # Turning it on needs no restart. An unhealthy release is undone, and the service stays.
        next_check("failed")
        assert target.read_bytes() == original and daemon.poll() is None
        assert auto("status")["last_check"]["error"]

        # An older release is never installed.
        publish("0.0.1")
        found = next_check("up_to_date")
        assert found["version"] == current and target.read_bytes() == original
        if npm:
            assert len((home / "npm.log").read_text().splitlines()) == 2, "npm ran without a newer version"

        # Off stops it, and on again finishes the job inside the same process.
        assert auto("off")["enabled"] is False
        publish("99.0.1")
        daemon.terminate()
        assert daemon.wait(timeout=5) == 0
        daemon = subprocess.Popen([target, "daemon"], env=env)
        time.sleep(1.5)
        assert target.read_bytes() == original
        auto("on")
        pid, version = wait_for("the new version", lambda: (home / "started").exists() and (
            home / "started").read_text().split())
        assert (int(pid), version) == (daemon.pid, "99.0.1")
        assert json.loads(last.read_text())["state"] == "upgraded"
        assert not (home / ".denju/run/daemon.pid").exists()

        # A version that somebody installed by hand is taken over, too.
        daemon.kill()
        daemon.wait()
        (home / "started").unlink()
        put(original)
        publish("0.0.1")
        daemon = subprocess.Popen([target, "daemon"], env=env)
        next_check("up_to_date")
        auto("off")
        time.sleep(1)
        put(stand_in("99.0.2", home))
        auto("on")
        assert wait_for("the version installed by hand", lambda: (home / "started").exists() and (
            home / "started").read_text().split()) == [str(daemon.pid), "99.0.2"]
    finally:
        daemon.kill()
        daemon.wait()


def main(exe):
    assert platform.system() in ("Linux", "Darwin")

    def check(npm):
        server = ThreadingHTTPServer(("127.0.0.1", 0), Releases)
        server.fail, server.baseline, server.calls = False, False, Counter()
        server.origin = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory(prefix="denju-auto-upgrade-") as temp:
            scenario(exe, server, Path(temp).resolve(), npm)
        server.shutdown()
        print(f"{'npm' if npm else 'standalone'}: off by default, undoes a bad release, "
              "ignores an older one, and becomes the new one", flush=True)

    with ThreadPoolExecutor() as pool:
        list(pool.map(check, (False, True)))


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
