#!/usr/bin/env python3
"""Install the Xenia engine from GitHub releases and keep this host's controller and worker updated.

A host runs the controller, a headless worker, or both, as per-user launchd agents started from a
versioned install (`current`), plus an agent that runs `update` every hour. An update downloads
the release tarball for this host, checks it against the release's SHA256SUMS and then, role by
role (controller first):

- controller: stops it, copies its database, switches `current`, starts it and waits until
  `/health` reports the new version. Running jobs survive a controller restart.
- worker: waits until the worker has no child processes (no job is running), asks it to stop
  through XENIA_STOP_FILE so a job claimed at that moment still finishes, then switches and
  checks it stays up. A busy worker is left alone until the next hourly run.

If a role does not come back, the old version (and the controller's database copy) is put back
and that release is skipped until a newer one appears. See docs/host-updates.md.

Standard library only, so it runs on the python3 that ships with macOS (3.9).
"""
from __future__ import annotations

import argparse
import contextlib
import datetime
import fcntl
import hashlib
import json
import os
import pathlib
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request

REPOSITORY = "dalbrecht/xenia"
LABELS = {"controller": "org.xenia.host.controller", "worker": "org.xenia.host.worker"}
UPDATER_LABEL = "org.xenia.host.updater"
LEGACY_CONTROLLER_LABEL = "org.xenia.controller"
DEFAULT_LISTEN = "127.0.0.1:8080"
UPDATE_INTERVAL_SECONDS = 3600
HEALTH_TIMEOUT_SECONDS = 60
WORKER_SETTLE_SECONDS = 15
DRAIN_TIMEOUT_SECONDS = 300
SNAPSHOTS_KEPT = 3
RELEASES_KEPT = 3
VERSION_PATTERN = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")
# Settings the agents carry from the installing shell. Secrets (tokens) never go into a plist.
CARRIED_SETTINGS = re.compile(r"^XENIA_(?!.*TOKEN)[A-Z_]+$")


class HostError(RuntimeError):
    """A step failed; the message says what happened and what to do next."""


def parse_version(text: str) -> tuple:
    match = VERSION_PATTERN.match(text.strip())
    if not match:
        raise HostError(f"Not a release version: {text!r}. Expected something like v1.2.3.")
    return tuple(int(part) for part in match.groups())


def host_target() -> str:
    machine = platform.machine().lower()
    if sys.platform == "darwin" and machine in ("arm64", "aarch64"):
        return "aarch64-apple-darwin"
    if sys.platform.startswith("linux") and machine in ("x86_64", "amd64"):
        return "x86_64-unknown-linux-gnu"
    raise HostError(f"No Xenia release is built for {sys.platform}/{machine}. Build from source instead.")


def asset_name(tag: str, target: str) -> str:
    return f"xenia-{tag}-{target}.tar.gz"


# ---- release source -------------------------------------------------------------------------


class GitHubReleases:
    """Public releases over the GitHub REST API; no credentials needed."""

    def __init__(self, repository: str = REPOSITORY):
        self.api = f"https://api.github.com/repos/{repository}/releases"

    @staticmethod
    def _get(url: str, accept: str) -> bytes:
        request = urllib.request.Request(url, headers={"Accept": accept, "User-Agent": "xenia-host"})
        try:
            with urllib.request.urlopen(request, timeout=120) as response:
                return response.read()
        except (urllib.error.URLError, OSError) as error:
            raise HostError(f"Could not reach GitHub ({url}): {error}. The next run retries.") from error

    def latest_tag(self) -> str:
        return json.loads(self._get(f"{self.api}/latest", "application/vnd.github+json"))["tag_name"]

    def download(self, tag: str, names: list, directory: pathlib.Path) -> None:
        release = json.loads(self._get(f"{self.api}/tags/{tag}", "application/vnd.github+json"))
        assets = {asset["name"]: asset["browser_download_url"] for asset in release.get("assets", [])}
        for name in names:
            if name in assets:
                (directory / name).write_bytes(self._get(assets[name], "application/octet-stream"))


# ---- service manager ------------------------------------------------------------------------


class Launchd:
    """Per-user launchd agents in the GUI session."""

    def __init__(self, agents_dir: pathlib.Path, launchctl: str = "/bin/launchctl"):
        self.agents_dir = agents_dir
        self.launchctl = launchctl
        self.domain = f"gui/{os.getuid()}"

    def plist_path(self, label: str) -> pathlib.Path:
        return self.agents_dir / f"{label}.plist"

    def write(self, label: str, config: dict) -> None:
        self.agents_dir.mkdir(parents=True, exist_ok=True)
        atomic_write(self.plist_path(label), plistlib.dumps(config), 0o644)

    def _print(self, label: str):
        return subprocess.run([self.launchctl, "print", f"{self.domain}/{label}"], capture_output=True, text=True)

    def is_loaded(self, label: str) -> bool:
        return self._print(label).returncode == 0

    def pid(self, label: str):
        result = self._print(label)
        match = re.search(r"^\s*pid = (\d+)$", result.stdout, re.MULTILINE) if result.returncode == 0 else None
        return int(match.group(1)) if match else None

    def has_children(self, pid: int) -> bool:
        return subprocess.run(["/usr/bin/pgrep", "-P", str(pid)], capture_output=True).returncode == 0

    def start(self, label: str) -> None:
        if not self.is_loaded(label):
            subprocess.run([self.launchctl, "bootstrap", self.domain, str(self.plist_path(label))], check=True)
        subprocess.run([self.launchctl, "kickstart", f"{self.domain}/{label}"], check=True)

    def stop(self, label: str) -> None:
        if self.is_loaded(label):
            subprocess.run([self.launchctl, "bootout", f"{self.domain}/{label}"], check=True)

    def remove(self, label: str) -> None:
        self.stop(label)
        with contextlib.suppress(FileNotFoundError):
            self.plist_path(label).unlink()


# ---- files ----------------------------------------------------------------------------------


def atomic_write(path: pathlib.Path, data: bytes, mode: int) -> None:
    descriptor, temporary = tempfile.mkstemp(prefix=".xenia-", dir=path.parent)
    try:
        with os.fdopen(descriptor, "wb") as file:
            file.write(data)
        os.chmod(temporary, mode)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def point_link(link: pathlib.Path, target: pathlib.Path) -> None:
    temporary = link.with_name(f".{link.name}.tmp")
    with contextlib.suppress(FileNotFoundError):
        temporary.unlink()
    temporary.symlink_to(target)
    os.replace(temporary, link)


def sha256_of(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def expected_checksum(sums: pathlib.Path, name: str) -> str:
    for line in sums.read_text().splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[1].lstrip("*") == name:
            return parts[0].lower()
    raise HostError(f"SHA256SUMS has no entry for {name}; the release is incomplete. The next run retries.")


def safe_extract(archive: pathlib.Path, destination: pathlib.Path) -> None:
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar.getmembers():
            target = (destination / member.name).resolve()
            if not (member.isfile() or member.isdir()) or not str(target).startswith(str(destination.resolve()) + os.sep):
                raise HostError(f"Refusing to unpack {archive.name}: unexpected entry {member.name!r}.")
        if hasattr(tarfile, "data_filter"):
            tar.extractall(destination, filter="data")
        else:  # Python 3.9 without the security backport; every member was checked above.
            tar.extractall(destination)  # noqa: S202


def controller_health(listen: str):
    """The version the controller reports at /health, or None when it does not answer."""
    try:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(f"http://{listen}/health", timeout=3) as response:
            return json.loads(response.read()).get("version")
    except (urllib.error.URLError, OSError, ValueError):
        return None


# ---- the host -------------------------------------------------------------------------------


class Host:
    """The engine install (`releases/`, `current`, `previous`), its state, and the roles it runs."""

    def __init__(self, home: pathlib.Path, services, releases, *, target=None, now=None, sleep=time.sleep,
                 clock=time.monotonic, health=controller_health, health_timeout=HEALTH_TIMEOUT_SECONDS,
                 settle=WORKER_SETTLE_SECONDS, drain_timeout=DRAIN_TIMEOUT_SECONDS):
        self.home = home
        self.services = services
        self.releases = releases
        self.state_path = home / "host.json"
        self.state = self._load_state()
        self.target = target
        self.now = now or (lambda: datetime.datetime.now(datetime.timezone.utc))
        self.sleep = sleep
        self.clock = clock
        self.health = health
        self.health_timeout = health_timeout
        self.settle = settle
        self.drain_timeout = drain_timeout

    current = property(lambda self: self.home / "current")
    previous = property(lambda self: self.home / "previous")
    releases_dir = property(lambda self: self.home / "releases")
    roles = property(lambda self: self.state.get("roles", []))
    settings = property(lambda self: self.state.setdefault("settings", {}))

    def _load_state(self) -> dict:
        try:
            return json.loads(self.state_path.read_text())
        except FileNotFoundError:
            return {}
        except ValueError as error:
            raise HostError(f"{self.state_path} is not valid JSON ({error}). Fix or delete it, then retry.") from error

    def save_state(self) -> None:
        self.home.mkdir(parents=True, exist_ok=True)
        atomic_write(self.state_path, (json.dumps(self.state, indent=2, sort_keys=True) + "\n").encode(), 0o600)

    def installed_version(self):
        version_file = self.current / "VERSION"
        return version_file.read_text().strip() if version_file.exists() else None

    @contextlib.contextmanager
    def lock(self):
        self.home.mkdir(parents=True, exist_ok=True)
        with open(self.home / "host.lock", "w") as handle:
            try:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise HostError("Another xenia-host run holds the lock; wait for it to finish.") from error
            yield

    def record(self, outcome: dict) -> dict:
        outcome = {"at": self.now().isoformat(timespec="seconds"), **outcome}
        self.state["last_run"] = outcome
        self.save_state()
        return outcome

    # download

    def unpack_local(self, archive: pathlib.Path) -> pathlib.Path:
        """Unpacks a tarball built on this machine with scripts/package-release.sh, for a first
        install before a release carries this host's tarball. Later updates come from GitHub."""
        name = archive.name
        if not name.endswith(".tar.gz") or not name.startswith("xenia-v"):
            raise HostError(f"{archive} is not a xenia-<tag>-<target>.tar.gz from scripts/package-release.sh.")
        self.releases_dir.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=self.releases_dir, prefix=".local-") as scratch:
            unpacked = pathlib.Path(scratch)
            safe_extract(archive, unpacked)
            root = unpacked / name[: -len(".tar.gz")]
            for required in ("xenia", "VERSION", "run-controller.sh"):
                if not (root / required).is_file():
                    raise HostError(f"{name} is missing {required}; not installing it.")
            version = (root / "VERSION").read_text().strip()
            parse_version(version)
            destination = self.releases_dir / version
            if destination.exists():
                shutil.rmtree(destination)
            os.replace(root, destination)
        return destination

    def fetch(self, tag: str) -> pathlib.Path:
        version = ".".join(str(part) for part in parse_version(tag))
        destination = self.releases_dir / version
        if (destination / "xenia").exists():
            return destination
        name = asset_name(tag, self.target or host_target())
        self.releases_dir.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=self.releases_dir, prefix=".download-") as scratch:
            scratch_path = pathlib.Path(scratch)
            self.releases.download(tag, [name, "SHA256SUMS"], scratch_path)
            archive = scratch_path / name
            if not archive.exists() or not (scratch_path / "SHA256SUMS").exists():
                raise HostError(f"Release {tag} has no {name} or SHA256SUMS yet. It may still be building; the next run retries.")
            if sha256_of(archive) != expected_checksum(scratch_path / "SHA256SUMS", name):
                raise HostError(f"{name} does not match SHA256SUMS; not installing it. Re-run to download it again.")
            unpacked = scratch_path / "unpacked"
            unpacked.mkdir()
            safe_extract(archive, unpacked)
            root = unpacked / name[: -len(".tar.gz")]
            for required in ("xenia", "VERSION", "run-controller.sh", "xenia-host.py"):
                if not (root / required).is_file():
                    raise HostError(f"{name} is missing {required}; not installing it.")
            os.replace(root, destination)
        return destination

    # controller

    @property
    def controller_db(self) -> pathlib.Path:
        return pathlib.Path(self.settings.get("controller_db", str(self.home.parent / "controller.db")))

    def snapshot_controller(self, version) -> pathlib.Path | None:
        if not self.controller_db.exists():
            return None
        stamp = self.now().strftime("%Y%m%dT%H%M%S%fZ")
        directory = self.home / "upgrade-snapshots" / f"{stamp}-{version or 'none'}"
        directory.mkdir(parents=True)
        os.chmod(directory, 0o700)
        for suffix in ("", "-wal", "-shm"):
            source = pathlib.Path(str(self.controller_db) + suffix)
            if source.exists():
                shutil.copy2(source, directory / source.name)
        prune(self.home / "upgrade-snapshots", SNAPSHOTS_KEPT)
        return directory

    def restore_controller(self, snapshot) -> None:
        if snapshot is None:
            return
        for suffix in ("", "-wal", "-shm"):
            live = pathlib.Path(str(self.controller_db) + suffix)
            saved = snapshot / live.name
            if saved.exists():
                shutil.copy2(saved, live)
            else:
                with contextlib.suppress(FileNotFoundError):
                    live.unlink()

    def controller_reports(self, version: str) -> bool:
        deadline = self.clock() + self.health_timeout
        while True:
            if self.health(self.settings.get("listen", DEFAULT_LISTEN)) == version:
                return True
            if self.clock() >= deadline:
                return False
            self.sleep(1)

    # worker

    @property
    def stop_file(self) -> pathlib.Path:
        return self.home / "worker.stop"

    def worker_is_busy(self) -> bool:
        pid = self.services.pid(LABELS["worker"])
        return pid is not None and self.services.has_children(pid)

    def drain_worker(self) -> bool:
        """Asks the worker to exit after its jobs; True once it has stopped."""
        self.stop_file.touch()
        deadline = self.clock() + self.drain_timeout
        while self.services.pid(LABELS["worker"]) is not None:
            if self.clock() >= deadline:
                return False
            self.sleep(2)
        self.services.stop(LABELS["worker"])
        return True

    def worker_stays_up(self) -> bool:
        first = self.services.pid(LABELS["worker"])
        self.sleep(self.settle)
        return first is not None and self.services.pid(LABELS["worker"]) == first

    # switching

    def switch_to(self, release: pathlib.Path, database=None, manual: bool = False) -> dict:
        """Drains and stops the roles, snapshots, switches `current` and starts them again.

        `database` is a controller snapshot to restore first (a manual rollback puts back the
        database the older release expects). Rolls everything back if a role does not come up.
        """
        old_version = self.installed_version()
        old_release = self.current.resolve() if self.current.exists() else None
        new_version = (release / "VERSION").read_text().strip()
        if "worker" in self.roles and self.worker_is_busy():
            return {"result": "deferred", "to": new_version, "reason": "the worker is running a job; the next run retries"}
        if "worker" in self.roles and not self.drain_worker():
            return {"result": "deferred", "to": new_version,
                    "reason": "the worker is finishing a job and takes no new work until it stops; the next run completes the update"}
        snapshot = None
        try:
            if "controller" in self.roles:
                self.services.stop(LABELS["controller"])
                snapshot = self.snapshot_controller(old_version)
                if database is not None:
                    self.restore_controller(database)
        except BaseException:
            # Why: a full disk must not leave the host stopped; the unchanged release still works.
            if old_release is not None:
                self._start_roles(old_version)
            raise
        if old_release is not None:
            point_link(self.previous, old_release)
        point_link(self.current, release)
        failed = self._start_roles(new_version)
        if not failed:
            prune(self.releases_dir, RELEASES_KEPT, protect=(self.current, self.previous))
            refresh_script(self.home, release)
            if not manual:
                self.state["last_update"] = {"from": old_version, "to": new_version,
                                             "snapshot": str(snapshot) if snapshot else None}
            return {"result": "updated", "from": old_version, "to": new_version, "roles": self.roles,
                    "snapshot": str(snapshot) if snapshot else None}
        for role in reversed(self.roles):
            self.services.stop(LABELS[role])
        if "controller" in self.roles:
            self.restore_controller(snapshot)
        restored = False
        if old_release is not None:
            point_link(self.current, old_release)
            restored = not self._start_roles(old_version)
        else:
            self.current.unlink()
        if not manual:
            skipped = self.state.setdefault("skipped_versions", [])
            if new_version not in skipped:
                skipped.append(new_version)
        return {"result": "rolled_back", "from": old_version, "to": new_version, "failed": failed, "restored": restored,
                "snapshot": str(snapshot) if snapshot else None}

    def _start_roles(self, version: str) -> list:
        """Starts each role from `current`; returns the roles that did not come up."""
        try:
            return self._start_roles_unguarded(version)
        except (OSError, subprocess.CalledProcessError):
            # Why: launchctl refusing a start is a failed start too, and must reach the rollback.
            return [role for role in self.roles]

    def _start_roles_unguarded(self, version: str) -> list:
        failed = []
        if "controller" in self.roles:
            self.services.start(LABELS["controller"])
            if not self.controller_reports(version):
                return ["controller"]
        if "worker" in self.roles:
            with contextlib.suppress(FileNotFoundError):
                self.stop_file.unlink()
            self.services.start(LABELS["worker"])
            if not self.worker_stays_up():
                failed.append("worker")
        return failed

    # commands

    def update(self, check_only: bool = False) -> dict:
        with self.lock():
            if not self.current.exists():
                raise HostError("Xenia is not installed by xenia-host here. Run `xenia-host.py install` first.")
            latest_tag = self.releases.latest_tag()
            latest = ".".join(str(part) for part in parse_version(latest_tag))
            installed = self.installed_version()
            if installed and parse_version(installed) >= parse_version(latest):
                return self.record({"result": "up_to_date", "version": installed})
            if latest in self.state.get("skipped_versions", []):
                return self.record({"result": "skipped", "version": latest,
                                    "reason": "this version failed to start here; run `update --retry` to try again"})
            if check_only:
                return {"result": "available", "from": installed, "to": latest}
            return self.record(self.switch_to(self.fetch(latest_tag)))

    def retry(self) -> dict:
        self.state["skipped_versions"] = []
        self.save_state()
        return self.update()

    def rollback(self) -> dict:
        with self.lock():
            if not self.previous.exists():
                raise HostError("There is no previous version to roll back to.")
            target = self.previous.resolve()
            target_version = (target / "VERSION").read_text().strip()
            last = self.state.get("last_update") or {}
            snapshot = pathlib.Path(last["snapshot"]) if last.get("snapshot") else None
            # The pre-upgrade controller database belongs with the release we upgraded from; the
            # current one is kept as a new snapshot by switch_to.
            database = snapshot if last.get("from") == target_version and snapshot and snapshot.exists() else None
            outcome = self.switch_to(target, database=database, manual=True)
            if outcome["result"] == "updated":
                self.state.pop("last_update", None)
            return self.record({**outcome, "manual": True, "database_restored_from": str(database) if database else None})

    def install(self, roles: list, tag, agents: "Agents", tarball=None) -> dict:
        with self.lock():
            if self.current.exists():
                raise HostError("Xenia is already installed here. Use `update`, or `uninstall` first.")
            if "controller" in roles and self.services.is_loaded(LEGACY_CONTROLLER_LABEL):
                raise HostError("The controller agent from macos-controller.py is running. Run "
                                "`python3 scripts/macos-controller.py stop` and `uninstall` first; its data is kept.")
            if "controller" in roles and controller_health(self.settings.get("listen", DEFAULT_LISTEN)) is not None:
                raise HostError("A controller already answers on that port. Stop it first.")
            self.state["roles"] = roles
            release = self.unpack_local(tarball) if tarball else self.fetch(tag or self.releases.latest_tag())
            if not (release / "xenia-host.py").is_file():
                raise HostError(f"{release} has no xenia-host.py; package it with this checkout's scripts/package-release.sh.")
            agents.write(self, release)
            outcome = self.switch_to(release)
            if outcome["result"] == "updated":
                self.services.start(UPDATER_LABEL)
            return self.record({**outcome, "installed": True})

    def uninstall(self) -> dict:
        """Removes the agents and the `current`/`previous` links, so `install` can run again;
        downloaded releases, snapshots and all controller and worker data stay."""
        with self.lock():
            for label in (UPDATER_LABEL, LABELS["worker"], LABELS["controller"]):
                self.services.remove(label)
            for link in (self.current, self.previous):
                with contextlib.suppress(FileNotFoundError):
                    link.unlink()
            self.state.pop("last_update", None)
            return self.record({"result": "uninstalled", "kept": str(self.home)})

    def status(self) -> dict:
        previous = self.previous / "VERSION"
        return {
            "installed": self.installed_version(),
            "previous": previous.read_text().strip() if previous.exists() else None,
            "roles": self.roles,
            "controller_version": controller_health(self.settings.get("listen", DEFAULT_LISTEN)) if "controller" in self.roles else None,
            "worker_pid": self.services.pid(LABELS["worker"]) if "worker" in self.roles else None,
            "skipped_versions": self.state.get("skipped_versions", []),
            "last_run": self.state.get("last_run"),
        }


def prune(directory: pathlib.Path, keep: int, protect=()) -> None:
    entries = sorted((entry for entry in directory.iterdir() if not entry.name.startswith(".")), key=lambda entry: entry.name)
    protected = {path.resolve() for path in protect if path.exists()}
    for entry in entries[:-keep] if len(entries) > keep else []:
        if entry.resolve() not in protected:
            shutil.rmtree(entry)


def refresh_script(home: pathlib.Path, release: pathlib.Path) -> None:
    """The hourly agent runs the copy in bin/, so a release can fix the updater itself."""
    script = home / "bin" / "xenia-host.py"
    script.parent.mkdir(parents=True, exist_ok=True)
    atomic_write(script, (release / "xenia-host.py").read_bytes(), 0o700)


class Agents:
    """Writes the launchd agents for the chosen roles and the hourly updater."""

    def __init__(self, logs: pathlib.Path, environment: dict, python: str = "/usr/bin/python3"):
        self.logs = logs
        self.python = python
        self.base_environment = {"HOME": str(pathlib.Path.home()), "PATH": environment.get("PATH", "/usr/bin:/bin")}
        self.carried = {key: value for key, value in environment.items() if CARRIED_SETTINGS.match(key)}

    def write(self, host: Host, release: pathlib.Path) -> None:
        self.logs.mkdir(parents=True, exist_ok=True)
        refresh_script(host.home, release)
        listen = host.settings.setdefault("listen", DEFAULT_LISTEN)
        environment = {**self.base_environment, **self.carried}
        if "controller" in host.roles:
            host.services.write(LABELS["controller"], {
                "Label": LABELS["controller"],
                "ProgramArguments": [str(host.current / "run-controller.sh")],
                "EnvironmentVariables": {**environment, "XENIA_ENGINE": str(host.current / "xenia"),
                                         "XENIA_DATA_DIR": str(host.controller_db.parent), "XENIA_DB": str(host.controller_db),
                                         "XENIA_LISTEN": listen},
                "WorkingDirectory": str(host.home), "RunAtLoad": True, "KeepAlive": True,
                "StandardOutPath": str(self.logs / "controller.log"), "StandardErrorPath": str(self.logs / "controller.log"),
            })
        if "worker" in host.roles:
            host.services.write(LABELS["worker"], {
                "Label": LABELS["worker"],
                "ProgramArguments": [str(host.current / "xenia"), "worker"],
                "EnvironmentVariables": {**environment, "XENIA_STOP_FILE": str(host.stop_file)},
                "WorkingDirectory": str(host.home), "RunAtLoad": True,
                # A drained worker exits 0 and must stay stopped until the updater starts it.
                "KeepAlive": {"SuccessfulExit": False},
                "StandardOutPath": str(self.logs / "worker.log"), "StandardErrorPath": str(self.logs / "worker.log"),
            })
        host.services.write(UPDATER_LABEL, {
            "Label": UPDATER_LABEL,
            "ProgramArguments": [self.python, str(host.home / "bin" / "xenia-host.py"), "--home", str(host.home), "update"],
            "EnvironmentVariables": self.base_environment,
            "StartInterval": UPDATE_INTERVAL_SECONDS, "RunAtLoad": False,
            "StandardOutPath": str(self.logs / "updater.log"), "StandardErrorPath": str(self.logs / "updater.log"),
        })


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--home", type=pathlib.Path, default=pathlib.Path.home() / ".local/share/xenia/engine",
                        help="where releases and updater state live")
    commands = parser.add_subparsers(dest="command", required=True)
    install = commands.add_parser("install", help="install the latest (or --version) release and the agents")
    install.add_argument("roles", nargs="+", choices=("controller", "worker"))
    install.add_argument("--version", help="release tag, for example v0.2.0")
    install.add_argument("--from-tarball", type=pathlib.Path,
                         help="install a tarball built here with scripts/package-release.sh instead of downloading")
    install.add_argument("--listen", default=DEFAULT_LISTEN, help=f"controller address (default {DEFAULT_LISTEN})")
    update = commands.add_parser("update", help="install the latest release if it is newer")
    update.add_argument("--check", action="store_true", help="only report whether an update is available")
    update.add_argument("--retry", action="store_true", help="also retry versions that failed to start here")
    commands.add_parser("rollback", help="go back to the previous version")
    commands.add_parser("status", help="show versions, roles and the last run")
    commands.add_parser("uninstall", help="remove the agents; releases and data stay")
    args = parser.parse_args(argv)

    if sys.platform != "darwin":
        raise HostError("xenia-host.py manages launchd agents and needs macOS. Linux support is planned; "
                        "see docs/headless-workers.md for a systemd unit meanwhile.")
    home = args.home.expanduser().resolve()
    services = Launchd(pathlib.Path.home() / "Library/LaunchAgents")
    host = Host(home, services, GitHubReleases())
    if args.command == "install":
        if not re.fullmatch(r"127\.0\.0\.1:\d{1,5}", args.listen):
            raise HostError("--listen must be 127.0.0.1:<port>; put Tailscale Serve or a proxy in front for other devices.")
        host.settings["listen"] = args.listen
        worker_home = pathlib.Path(os.environ.get("XENIA_WORKER_HOME") or pathlib.Path.home() / ".xenia-worker")
        # Why: tokens never go into a plist, so only a worker paired with `xenia pair` (saved to disk)
        # can run as an agent.
        if "worker" in args.roles and not (worker_home / "worker.json").exists():
            raise HostError(f"No paired worker in {worker_home}. Run `xenia pair <controller>` first (docs/headless-workers.md).")
        result = host.install(sorted(set(args.roles)), args.version,
                              Agents(pathlib.Path.home() / "Library/Logs/xenia", dict(os.environ)), args.from_tarball)
    elif args.command == "update":
        result = host.retry() if args.retry else host.update(check_only=args.check)
    elif args.command == "rollback":
        result = host.rollback()
    elif args.command == "status":
        result = host.status()
    else:
        result = host.uninstall()
    print(json.dumps(result, indent=2))
    return 1 if result.get("result") == "rolled_back" else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (HostError, OSError, subprocess.CalledProcessError) as error:
        print(json.dumps({"at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
                          "result": "error", "error": str(error)}), file=sys.stderr)
        sys.exit(1)
