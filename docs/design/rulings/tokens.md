---
id: tokens
noun: Design tokens
status: ruled
owner: split
cells:
  web: Use Airframe semantic colors; retain the existing light appearance.
  macos: Use generated worker spacing and native semantic colors.
  windows: Use WPF spacing resources adapted from the Airframe JSON contract; keep native control themes.
assertions:
  - {kind: gate-check, ref: ui-contract#palette, platform: web}
  - {kind: gate-check, ref: ui-contract#worker-padding, platform: macos}
  - {kind: gate-check, ref: ui-contract#worker-padding, platform: windows}
---

The canvas is @token:surface-canvas and body text is @token:text-body. Worker content uses @token:worker-padding. Native colors follow OS appearance and accessibility settings; web palette tokens are not native theme colors.

The web primary action is @component:primary-button. Other palette entries retain imported identifiers until a deliberate semantic consolidation.
