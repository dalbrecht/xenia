"""Tests for scripts/xenia-host.py with fake releases and a fake launchd; run with python3."""
from __future__ import annotations

import hashlib
import importlib.util
import io
import pathlib
import tarfile
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent.parent / "scripts" / "xenia-host.py"
spec = importlib.util.spec_from_file_location("xenia_host", SCRIPT)
xenia_host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(xenia_host)

TARGET = "aarch64-apple-darwin"
CONTROLLER = xenia_host.LABELS["controller"]
WORKER = xenia_host.LABELS["worker"]


class FakeReleases:
    def __init__(self, store: pathlib.Path):
        self.store = store
        self.latest = None

    def publish(self, tag: str, *, missing: str | None = None, bad_checksum: bool = False):
        name = xenia_host.asset_name(tag, TARGET)
        root = name[: -len(".tar.gz")]
        archive = self.store / name
        files = {"xenia": b"engine", "VERSION": tag[1:].encode() + b"\n", "run-controller.sh": b"#!/bin/sh\n",
                 "xenia-host.py": f"# updater {tag}\n".encode()}
        files.pop(missing, None)
        with tarfile.open(archive, "w:gz") as tar:
            for file_name, data in files.items():
                info = tarfile.TarInfo(f"{root}/{file_name}")
                info.size = len(data)
                info.mode = 0o755
                tar.addfile(info, io.BytesIO(data))
        digest = "0" * 64 if bad_checksum else hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.store / f"SHA256SUMS-{tag}").write_text(f"{digest}  {name}\n")
        self.latest = tag

    def latest_tag(self):
        return self.latest

    def download(self, tag, names, directory):
        for name in names:
            source = self.store / (f"SHA256SUMS-{tag}" if name == "SHA256SUMS" else name)
            if source.exists():
                (directory / name).write_bytes(source.read_bytes())


class FakeLaunchd:
    """Tracks running agents; a started controller reports the version `current` points at."""

    def __init__(self, host_home: pathlib.Path):
        self.home = host_home
        self.plists = {}
        self.pids = {}
        self.events = []
        self.busy = False
        self.broken = set()  # versions whose roles do not come up
        self.next_pid = 100
        self.legacy_loaded = False
        self.worker_exits_on_drain = True

    def version(self):
        return (self.home / "current" / "VERSION").read_text().strip()

    def write(self, label, config):
        self.plists[label] = config

    def is_loaded(self, label):
        return label == xenia_host.LEGACY_CONTROLLER_LABEL and self.legacy_loaded

    def pid(self, label):
        if label == WORKER and self.worker_exits_on_drain and (self.home / "worker.stop").exists():
            self.pids.pop(label, None)
        return self.pids.get(label)

    def has_children(self, pid):
        return self.busy

    def start(self, label):
        self.events.append(("start", label))
        if label == WORKER and self.version() in self.broken:
            return
        self.next_pid += 1
        self.pids[label] = self.next_pid

    def stop(self, label):
        self.events.append(("stop", label))
        self.pids.pop(label, None)

    def remove(self, label):
        self.stop(label)
        self.plists.pop(label, None)

    def health(self, listen):
        if CONTROLLER in self.pids and self.version() not in self.broken:
            return self.version()
        return None


class HostCase(unittest.TestCase):
    roles = ["controller", "worker"]

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        base = pathlib.Path(self.temporary.name)
        self.data = base / "xenia"
        self.home = self.data / "engine"
        self.home.mkdir(parents=True)
        (base / "store").mkdir()
        self.releases = FakeReleases(base / "store")
        self.launchd = FakeLaunchd(self.home)
        self.host = xenia_host.Host(self.home, self.launchd, self.releases, target=TARGET, sleep=lambda _: None,
                                    clock=iter(range(10**6)).__next__, health=self.launchd.health,
                                    health_timeout=5, settle=0, drain_timeout=5)
        self.agents = xenia_host.Agents(base / "logs", {"PATH": "/custom/bin:/usr/bin", "XENIA_CAPACITY": "2",
                                                        "XENIA_TOKEN": "secret", "XENIA_MONTI_TOKEN": "secret",
                                                        "UNRELATED": "x"})
        xenia_host.controller_health = lambda listen: None  # nothing else listens in tests

    def tearDown(self):
        self.temporary.cleanup()

    def install(self, tag="v0.2.0"):
        self.releases.publish(tag)
        return self.host.install(self.roles, None, self.agents)

    def version(self):
        return self.launchd.version()


class InstallTests(HostCase):
    def test_should_install_both_roles_and_the_updater(self):
        outcome = self.install()
        self.assertEqual(outcome["result"], "updated")
        self.assertEqual(self.version(), "0.2.0")
        controller = self.launchd.plists[CONTROLLER]
        self.assertEqual(controller["ProgramArguments"], [str(self.home / "current" / "run-controller.sh")])
        self.assertEqual(controller["EnvironmentVariables"]["XENIA_ENGINE"], str(self.home / "current" / "xenia"))
        self.assertEqual(controller["EnvironmentVariables"]["XENIA_DB"], str(self.data / "controller.db"))
        worker = self.launchd.plists[WORKER]
        self.assertEqual(worker["ProgramArguments"], [str(self.home / "current" / "xenia"), "worker"])
        self.assertEqual(worker["KeepAlive"], {"SuccessfulExit": False})
        environment = worker["EnvironmentVariables"]
        self.assertEqual(environment["PATH"], "/custom/bin:/usr/bin")
        self.assertEqual(environment["XENIA_CAPACITY"], "2")
        self.assertNotIn("XENIA_TOKEN", environment)
        self.assertNotIn("XENIA_MONTI_TOKEN", environment)
        self.assertNotIn("UNRELATED", environment)
        self.assertIn(xenia_host.UPDATER_LABEL, self.launchd.pids)
        self.assertEqual((self.home / "bin" / "xenia-host.py").read_text(), "# updater v0.2.0\n")

    def test_should_install_from_a_local_tarball(self):
        self.releases.publish("v0.2.1")
        archive = self.releases.store / xenia_host.asset_name("v0.2.1", TARGET)
        self.releases.latest = None  # nothing is downloaded
        outcome = self.host.install(self.roles, None, self.agents, archive)
        self.assertEqual(outcome["result"], "updated")
        self.assertEqual(self.version(), "0.2.1")

    def test_should_install_again_after_uninstall(self):
        self.install()
        self.assertEqual(self.host.uninstall()["result"], "uninstalled")
        self.assertEqual(self.launchd.plists, {})
        self.assertFalse((self.home / "current").exists())
        self.assertEqual(self.host.install(self.roles, None, self.agents)["result"], "updated")
        self.assertEqual(self.version(), "0.2.0")

    def test_should_refuse_while_the_old_controller_agent_runs(self):
        self.launchd.legacy_loaded = True
        with self.assertRaisesRegex(xenia_host.HostError, "macos-controller.py"):
            self.install()

    def test_should_leave_nothing_installed_when_the_first_start_fails(self):
        self.releases.publish("v0.2.0")
        self.launchd.broken.add("0.2.0")
        outcome = self.host.install(self.roles, None, self.agents)
        self.assertEqual(outcome["result"], "rolled_back")
        self.assertFalse((self.home / "current").exists())
        self.assertNotIn(xenia_host.UPDATER_LABEL, self.launchd.pids)

    def test_should_refuse_a_release_without_the_launcher(self):
        self.releases.publish("v0.2.0", missing="run-controller.sh")
        with self.assertRaisesRegex(xenia_host.HostError, "run-controller.sh"):
            self.host.install(self.roles, None, self.agents)


class UpdateTests(HostCase):
    def setUp(self):
        super().setUp()
        self.install()
        (self.data / "controller.db").write_bytes(b"old")
        self.launchd.events.clear()

    def test_should_report_up_to_date(self):
        self.assertEqual(self.host.update()["result"], "up_to_date")

    def test_should_update_controller_then_worker_and_refresh_the_updater(self):
        self.releases.publish("v0.3.0")
        outcome = self.host.update()
        self.assertEqual(outcome["result"], "updated")
        self.assertEqual(self.version(), "0.3.0")
        self.assertEqual(self.launchd.events, [("stop", WORKER), ("stop", CONTROLLER), ("start", CONTROLLER), ("start", WORKER)])
        self.assertFalse((self.home / "worker.stop").exists())
        self.assertEqual((pathlib.Path(outcome["snapshot"]) / "controller.db").read_bytes(), b"old")
        self.assertEqual((self.home / "bin" / "xenia-host.py").read_text(), "# updater v0.3.0\n")

    def test_should_defer_while_the_worker_runs_a_job(self):
        self.releases.publish("v0.3.0")
        self.launchd.busy = True
        outcome = self.host.update()
        self.assertEqual(outcome["result"], "deferred")
        self.assertEqual(self.version(), "0.2.0")
        self.assertEqual(self.launchd.events, [])
        self.assertFalse((self.home / "worker.stop").exists())

    def test_should_defer_when_the_worker_is_still_draining(self):
        self.releases.publish("v0.3.0")
        self.launchd.worker_exits_on_drain = False
        outcome = self.host.update()
        self.assertEqual(outcome["result"], "deferred")
        self.assertIn("finishing a job", outcome["reason"])
        self.assertEqual(self.version(), "0.2.0")

    def test_should_roll_back_controller_and_database_when_health_never_reports(self):
        self.releases.publish("v0.3.0")
        self.launchd.broken.add("0.3.0")
        real_start = self.launchd.start

        def migrate(label):
            if label == CONTROLLER and self.version() == "0.3.0":
                (self.data / "controller.db").write_bytes(b"migrated")
            real_start(label)
        self.launchd.start = migrate
        outcome = self.host.update()
        self.assertEqual(outcome["result"], "rolled_back")
        self.assertEqual(outcome["failed"], ["controller"])
        self.assertTrue(outcome["restored"])
        self.assertEqual(self.version(), "0.2.0")
        self.assertEqual((self.data / "controller.db").read_bytes(), b"old")
        self.assertIn(CONTROLLER, self.launchd.pids)
        self.assertIn(WORKER, self.launchd.pids)
        self.assertEqual(self.host.update()["result"], "skipped")
        self.assertEqual(self.host.retry()["result"], "rolled_back")

    def test_should_roll_back_when_launchd_refuses_to_start_the_new_release(self):
        import subprocess
        self.releases.publish("v0.3.0")
        real_start = self.launchd.start

        def refuse(label):
            if self.version() == "0.3.0":
                raise subprocess.CalledProcessError(5, ["launchctl", "bootstrap"])
            real_start(label)
        self.launchd.start = refuse
        outcome = self.host.update()
        self.assertEqual(outcome["result"], "rolled_back")
        self.assertTrue(outcome["restored"])
        self.assertEqual(self.version(), "0.2.0")
        self.assertEqual((self.data / "controller.db").read_bytes(), b"old")

    def test_should_refuse_a_checksum_mismatch_before_touching_services(self):
        self.releases.publish("v0.3.0", bad_checksum=True)
        with self.assertRaisesRegex(xenia_host.HostError, "SHA256SUMS"):
            self.host.update()
        self.assertEqual(self.launchd.events, [])

    def test_should_roll_back_by_hand_with_the_pre_upgrade_database(self):
        self.releases.publish("v0.3.0")
        self.host.update()
        (self.data / "controller.db").write_bytes(b"migrated")
        outcome = self.host.rollback()
        self.assertEqual(outcome["result"], "updated")
        self.assertIsNotNone(outcome["database_restored_from"])
        self.assertEqual(self.version(), "0.2.0")
        self.assertEqual((self.data / "controller.db").read_bytes(), b"old")
        self.assertEqual((pathlib.Path(outcome["snapshot"]) / "controller.db").read_bytes(), b"migrated")
        self.assertEqual(self.host.state.get("skipped_versions", []), [])

    def test_should_restart_both_roles_when_the_snapshot_fails(self):
        self.releases.publish("v0.3.0")

        def full_disk(version):
            raise OSError(28, "No space left on device")
        self.host.snapshot_controller = full_disk
        with self.assertRaises(OSError):
            self.host.update()
        self.assertEqual(self.version(), "0.2.0")
        self.assertIn(CONTROLLER, self.launchd.pids)
        self.assertIn(WORKER, self.launchd.pids)


class WorkerOnlyTests(HostCase):
    roles = ["worker"]

    def test_should_roll_back_a_worker_that_does_not_stay_up(self):
        self.install()
        self.assertNotIn(CONTROLLER, self.launchd.plists)
        self.releases.publish("v0.3.0")
        self.launchd.broken.add("0.3.0")
        outcome = self.host.update()
        self.assertEqual((outcome["result"], outcome["failed"], outcome["snapshot"]), ("rolled_back", ["worker"], None))
        self.assertEqual(self.version(), "0.2.0")
        self.assertIn(WORKER, self.launchd.pids)


if __name__ == "__main__":
    unittest.main()
