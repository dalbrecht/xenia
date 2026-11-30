---
id: worker-settings
noun: Worker settings
status: ruled
owner: split
cells:
  web: The controller displays local policy in Nodes; it cannot increase worker permissions.
  macos: Use a scrolling native form with local permissions and Keychain-backed credentials.
  windows: Use a scrolling WPF form with local permissions and Credential Manager-backed credentials.
assertions:
  - {kind: gate-check, ref: ui-contract#palette, platform: web}
  - {kind: gate-check, ref: ui-contract#worker-padding, platform: macos}
  - {kind: gate-check, ref: ui-contract#worker-padding, platform: windows}
---

@screen:worker.settings is authoritative for local policy. The content inset is @token:worker-padding. The controller counterpart is @screen:workspace.nodes.
