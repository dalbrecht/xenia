---
id: confirm-dialog
noun: Confirm dialog
status: proposed
owner: system
cells:
  web: "A destructive action opens a designed dialog that says what is lost and names the action on its button. Focus starts on Cancel. Every dialog has a real Cancel beside its primary button. The browser's own confirm and prompt boxes are never used."
  macos: "n/a: the controller runs in the browser; the macOS app only configures a worker"
  windows: "n/a: the controller runs in the browser; the Windows app only configures a worker"
assertions: []
refs: ['@screen:workspace.confirm', '@screen:workspace.capacity']
---
Don approved this direction on 2026-12-19, from the design pass of that day. Boards: `docs/design/comps/next/` ([canvas](https://claude.ai/artifact/PTWLZAVbaFjEq4Pf8fThKr)). Nothing is built yet, so it stays proposed until a screen ships with it and a capture shows it.
