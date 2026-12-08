#!/usr/bin/env python3
"""Gantry gate: prevent palette bypasses, disconnected native token resources and
code-less worker approval."""
import importlib.util
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('wpf_tokens', ROOT / 'scripts/generate-wpf-tokens.py')
wpf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wpf)


def palette_errors(css):
    # Declarations only: a selector such as #notice is not a color literal.
    return [m.group() for block in re.findall(r'\{([^{}]*)\}', css)
            for declaration in block.split(';') if ':' in declaration
            for m in re.finditer(r'#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch)\(|(?<![-\w])(?:white|black)(?![-\w])', declaration.split(':', 1)[1])]


def worker_errors(files, contract):
    expected = {
        'apps/windows-worker/Generated/DesignTokens.xaml': wpf.render(contract),
    }
    errors = [path for path, content in expected.items() if files.get(path) != content]
    for path, marker in [
        ('apps/windows-worker/App.xaml', 'Source="Generated/DesignTokens.xaml"'),
        ('apps/windows-worker/MainWindow.xaml', 'Margin="{StaticResource DesignWorkerPadding}"'),
        ('apps/macos-worker/Sources/XeniaWorker/Views/ContentView.swift', '.padding(DesignTokens.workerPadding)'),
    ]:
        if marker not in files.get(path, ''):
            errors.append(path)
    return errors


def worker_code_errors(app):
    # Waiting workers are approved with one click (ruling worker-pairing-code):
    # each pending request offers Approve and shows its code so the operator
    # can compare it with the worker before approving.
    errors = []
    if 'data-decision="approved"' not in app:
        errors.append('Waiting workers must offer Approve')
    if 'enrollment-code' not in app:
        errors.append('Waiting workers must show their pairing code for comparison')
    return errors


css = (ROOT / 'web/style.css').read_text()
app = (ROOT / 'web/app.js').read_text()
paths = ['apps/windows-worker/Generated/DesignTokens.xaml', 'apps/windows-worker/App.xaml',
         'apps/windows-worker/MainWindow.xaml', 'apps/macos-worker/Sources/XeniaWorker/Views/ContentView.swift']
files = {p: (ROOT / p).read_text() if (ROOT / p).exists() else '' for p in paths}
contract = json.loads((ROOT / 'design-system/generated/tokens.json').read_text())
findings = [{'file': 'web/style.css', 'message': 'Use an Airframe token instead of ' + value}
            for value in palette_errors(css)]
findings += [{'file': path, 'message': 'Generated worker spacing is stale or disconnected'}
             for path in worker_errors(files, contract)]
findings += [{'file': 'web/app.js', 'message': message} for message in worker_code_errors(app)]
# Exercise the same detectors with a palette bypass and each native link broken.
flagged = len(palette_errors('button {color:#ffffff}'))
for path in paths:
    flagged += bool(worker_errors({**files, path: ''}, contract))
ignored = not palette_errors('#abc {color:var(--text-body)}')
flagged += bool(worker_code_errors(''))
flagged += bool(worker_code_errors(app.replace('enrollment-code', 'enrollment-id')))
selftest = flagged == 7 and ignored and not worker_errors(files, contract)
print(json.dumps({'gate': 'ui-contract', 'checks': [
    {'id': 'palette', 'scanned': css.count('var(--')},
    {'id': 'worker-padding', 'scanned': len(paths)},
    {'id': 'worker-code', 'scanned': 1}],
    'selftest': {'flagged': flagged, 'ignored': int(ignored), 'ok': selftest},
    'scanned': {'files': len(paths) + 2, 'items': css.count('var(--') + len(paths) + 1},
    'findings': findings}))
raise SystemExit(bool(findings) or not selftest)
