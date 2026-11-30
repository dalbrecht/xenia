#!/usr/bin/env python3
"""Adapt Airframe's resolved JSON dimensions to WPF (not WinUI) resources."""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / 'apps/windows-worker/Generated/DesignTokens.xaml'


def render(contract):
    token = contract['tokens']['worker-padding']
    value = token['value']
    if token['type'] != 'dimension' or value['unit'] != 'px' or value['value'] < 0:
        raise ValueError('worker-padding must be a non-negative px dimension')
    return '''<!-- GENERATED from Airframe JSON by scripts/generate-wpf-tokens.py. -->
<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
  <Thickness x:Key="DesignWorkerPadding">%s</Thickness>
</ResourceDictionary>
''' % format(value['value'], 'g')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    expected = render(json.loads((ROOT / 'design-system/generated/tokens.json').read_text()))
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text() != expected:
            raise SystemExit('Stale WPF tokens: run npm run ui:generate')
    else:
        OUTPUT.parent.mkdir(parents=True, exist_ok=True)
        OUTPUT.write_text(expected)


if __name__ == '__main__':
    main()
