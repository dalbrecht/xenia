# Flows

This directory is the app's screen and flow reference, kept by
[Starboard](https://starboard.uijig.com).

- `screens.yaml` registers every screen: its area, purpose, presentation,
  status, source files and a wireframe layout of named regions.
- `flows/` holds one Markdown file per user flow: front matter, a goal, a
  Mermaid diagram and numbered steps. Screens and regions are written as
  `@screen.id` and `@screen.id#region`.
- `generated/` is written by `starboard generate`. Never edit it by hand.

`starboard init` added lines to the repository's `.gitattributes` that keep
these files' line endings LF on every OS, and the generated files exactly as
written. Keep them.

## Changing the reference

1. Edit `screens.yaml` or a flow.
2. Run `starboard fmt` to put the files in canonical form.
3. Run `starboard generate` to rewrite `generated/`.
4. Run `starboard lint` and fix what it reports; `starboard lint --fix`
   does steps 2 and 3 for you.

To check that every screen file is registered, list each platform's source
directories under `roots` in `starboard.yaml`; its `screenFiles` patterns are
matched inside them.
