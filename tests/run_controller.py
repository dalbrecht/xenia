#!/usr/bin/env python3
"""run-controller.sh reads Monti's worker token from a file in the data directory.

Launch agents never carry tokens, so a controller started by xenia-host.py gets
XENIA_MONTI_TOKEN only from `$XENIA_DATA_DIR/monti-token`. An explicit
XENIA_MONTI_TOKEN still wins, and without the file nothing is set.
"""
import os
import pathlib
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts" / "run-controller.sh"


def run_controller(data_dir: pathlib.Path, extra_env: dict, variable: str = "XENIA_MONTI_TOKEN") -> str:
    engine = data_dir / "fake-engine"
    report = data_dir / "seen"
    engine.write_text(f'#!/bin/sh\nprintf "%s" "${{{variable}-<unset>}}" > "{report}"\n')
    engine.chmod(0o700)
    env = {"PATH": os.environ["PATH"], "HOME": str(data_dir), "XENIA_DATA_DIR": str(data_dir),
           "XENIA_ENGINE": str(engine), **extra_env}
    subprocess.run(["sh", str(SCRIPT)], env=env, check=True, capture_output=True)
    return report.read_text()


def test_should_export_monti_token_from_file_when_present():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "monti-token").write_text("file-secret\n")
        assert run_controller(data_dir, {}) == "file-secret"


def test_should_prefer_explicit_environment_token_over_file():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "monti-token").write_text("file-secret\n")
        assert run_controller(data_dir, {"XENIA_MONTI_TOKEN": "env-secret"}) == "env-secret"


def test_should_leave_monti_token_unset_without_file():
    with tempfile.TemporaryDirectory() as directory:
        assert run_controller(pathlib.Path(directory), {}) == "<unset>"


def test_should_export_github_token_from_file_when_present():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "github-token").write_text("gh-secret\n")
        assert run_controller(data_dir, {}, "XENIA_GITHUB_TOKEN") == "gh-secret"


def test_should_prefer_explicit_github_token_over_file():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "github-token").write_text("gh-secret\n")
        assert run_controller(data_dir, {"XENIA_GITHUB_TOKEN": "env-gh"}, "XENIA_GITHUB_TOKEN") == "env-gh"


def test_should_leave_github_token_unset_without_file():
    with tempfile.TemporaryDirectory() as directory:
        assert run_controller(pathlib.Path(directory), {}, "XENIA_GITHUB_TOKEN") == "<unset>"


def test_should_export_tailscale_logins_from_file_when_present():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "tailscale-logins").write_text("don@example.com\nother@example.com\n")
        exported = run_controller(data_dir, {}, "XENIA_TAILSCALE_LOGINS")
        assert exported.strip(",") == "don@example.com,other@example.com"


def test_should_prefer_explicit_tailscale_logins_over_file():
    with tempfile.TemporaryDirectory() as directory:
        data_dir = pathlib.Path(directory)
        (data_dir / "tailscale-logins").write_text("don@example.com\n")
        assert run_controller(data_dir, {"XENIA_TAILSCALE_LOGINS": "env@x"}, "XENIA_TAILSCALE_LOGINS") == "env@x"


if __name__ == "__main__":
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            test()
            print(f"ok {name}")
