#!/usr/bin/env python3
"""Adapt Airframe's resolved JSON to the native apps that read no asset catalog:
WPF (not WinUI) resources for the Windows tray, and SwiftUI colours for the Mac
menu bar app (Airframe's Swift colours need colorsets; this SwiftPM app has none)."""
import argparse
import json
import math
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / 'apps/windows-worker/Generated/DesignTokens.xaml'
SWIFT_OUTPUT = ROOT / 'apps/macos-worker/Sources/XeniaWorker/Generated/NativeColors.swift'
COLORS = {'terminal-ring': ('DesignTerminalRing', 'terminalRing')}


def srgb(token):
    """An oklch colour token as 0-255 sRGB channels."""
    value = token['value']
    if token['type'] != 'color' or value.get('colorSpace') != 'oklch':
        raise ValueError('native colours must be oklch colour tokens')
    lightness, chroma, hue = value['components']
    a = chroma * math.cos(math.radians(hue))
    b = chroma * math.sin(math.radians(hue))
    l_ = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m_ = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s_ = (lightness - 0.0894841775 * a - 1.2914855480 * b) ** 3
    linear = (
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    )

    def encode(channel):
        channel = min(max(channel, 0.0), 1.0)
        channel = 12.92 * channel if channel <= 0.0031308 else 1.055 * channel ** (1 / 2.4) - 0.055
        return round(channel * 255)

    return tuple(encode(c) for c in linear)


def render(contract):
    token = contract['tokens']['worker-padding']
    value = token['value']
    if token['type'] != 'dimension' or value['unit'] != 'px' or value['value'] < 0:
        raise ValueError('worker-padding must be a non-negative px dimension')
    colors = ''
    for name, (key, _) in COLORS.items():
        r, g, b = srgb(contract['tokens'][name])
        colors += '  <Color x:Key="%s">#FF%02X%02X%02X</Color>\n' % (key, r, g, b)
        colors += '  <SolidColorBrush x:Key="%sBrush" Color="{StaticResource %s}"/>\n' % (key, key)
    return '''<!-- GENERATED from Airframe JSON by scripts/generate-wpf-tokens.py. -->
<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
  <Thickness x:Key="DesignWorkerPadding">%s</Thickness>
%s</ResourceDictionary>
''' % (format(value['value'], 'g'), colors)


def render_swift(contract):
    lines = ''
    for name, (_, member) in COLORS.items():
        r, g, b = srgb(contract['tokens'][name])
        lines += '    /// Airframe `%s`.\n    static let %s = Color(.sRGB, red: %d / 255, green: %d / 255, blue: %d / 255)\n' % (
            name, member, r, g, b)
    return '''// GENERATED from Airframe JSON by scripts/generate-wpf-tokens.py — do not edit.

import SwiftUI

public extension DesignTokens {
%s}
''' % lines


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    contract = json.loads((ROOT / 'design-system/generated/tokens.json').read_text())
    for path, expected in ((OUTPUT, render(contract)), (SWIFT_OUTPUT, render_swift(contract))):
        if args.check:
            if not path.exists() or path.read_text() != expected:
                raise SystemExit('Stale native tokens (%s): run npm run ui:generate' % path.name)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(expected)


if __name__ == '__main__':
    main()
