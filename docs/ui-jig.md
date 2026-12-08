# UI development with UI-Jig

Xenia uses all three [UI-Jig](https://uijig.com/) tools as development tooling.
Generated assets are committed, so building or running Xenia does not require Go
or a UI-Jig service. This migration preserves the current UI; it adds a checked
reference for subsequent changes.

| Tool | Pinned release | Source of truth | Generated output |
| --- | --- | --- | --- |
| [Airframe](https://airframe.uijig.com/) | 0.17.0 | `airframe.yaml`, `design-system/tokens`, components and invariants | Embedded web CSS, resolved JSON, Swift spacing |
| [Starboard](https://starboard.uijig.com/) | 0.5.0 | `starboard.yaml`, `docs/flows/screens.yaml`, `docs/flows/flows` | Screen catalog, app map and wireframes |
| [Gantry](https://gantry.uijig.com/) | 0.11.0 | `gantry.yaml`, `docs/design/rulings`, defects, primers and passes | Decision ledger, defect index and platform pages |

## Setup and commands

With Go 1.27+, Python 3, Node and Bash installed, run from the repository root:

```sh
npm run ui:install
npm run ui:generate
npm run ui:check
npm run ui:fidelity   # needs target/debug/xenia (cargo build) and Playwright's Chromium
```

Installation puts the exact pinned versions in the ignored `.tools/ui-jig/bin`
directory. The wrapper validates Go build metadata before using them, including
Airframe, whose pinned release reports `dev` from `version` when installed with
`go install`. Changing versions requires updating `scripts/ui-jig.sh` and this
table together and reviewing regenerated output.

`ui:generate` formats sources, rebuilds Airframe outputs and the WPF adapter,
and regenerates Starboard and Gantry documentation. `ui:check` writes nothing:
it checks formatting, strict lint, generated output drift and Gantry gates.
The `ui-jig` CI job runs the same check. Existing engine, native-worker and
Chromium/WebKit jobs continue to validate implementation behavior.

`ui:fidelity` is the pixel check Starboard 0.5.0 and Gantry 0.11.0 added. Screens
that have a design board name it as `comp` in `screens.yaml` (today the node pages,
from `docs/design/comps/worker-presence`); `npm run ui:comps` renders each board to
the PNG beside it, which Gantry compares with. The check opens a scratch pass,
runs `starboard capture` (`scripts/capture.cjs` starts a throwaway controller with a
demo machine and screenshots each screen), runs `gantry fidelity`, then removes the
pass and its frames. A screen fails when its drift is over the score its ruling's
amendment `accepts`; those baselines were measured when the gate was adopted, since
demo data never matches a board's text. Lower a baseline with `gantry amend --accepts
<screen> --score <s>` as a screen moves to its comp. The Chromium `browser` CI job
runs it. Comps for the rest of the controller do not exist yet, so Starboard's
`comp-missing` is off; native screens are excused from `shipped-unseen` under
`evidence.uncaptured` until they have a capture harness.

For an individual tool, use `.tools/ui-jig/bin/airframe`, `starboard` or `gantry`.
Each supports `--help`, `schema`, `explain`/`rules` and a local stdio `mcp` server.
An editor can launch `<absolute-checkout>/.tools/ui-jig/bin/<tool> mcp --read-only`
with its working directory set to this checkout. No hosted account is required.

## Changing a UI

1. Read the [screen catalog](flows/generated/screens.md), relevant flow, and
   [decision ledger](design/generated/ledger.md). The web controller and native
   workers have different screens; do not claim controller features ship in the
   worker apps.
2. Update screen regions, states, platform adaptations and flows when behavior
   changes. Source-file registration checks coverage, not rendered equivalence.
   Generated wireframes describe the reference; they are not screenshots.
3. Search Airframe with `airframe find <role> --file web/style.css`. Change
   canonical DTCG tokens rather than generated files. Semantic tokens alias
   primitives; component tokens declare owners and a Gantry ruling. The current
   palette was imported from existing CSS with Airframe's equivalence check.
   Unnamed legacy colors keep imported identifiers until deliberately consolidated.
4. Record a changed UI decision in a ruling, or amend the existing ruling with
   `gantry amend`. File actual UI defects with `gantry new defect`; closing one
   must discharge its configured obligation with a gate, assertion, primer line
   or amendment. Do not invent defects or evidence to make a ledger look complete.
5. Run `ui:generate`, `ui:check`, and the affected implementation checks in
   [verification](verification.md). Capture real screenshots for visual changes;
   `gantry evidence add --platform web --appearance light <file>` registers them
   in the configured LFS evidence store. Keep captures free of credentials and
   private project content. No screenshot evidence is claimed by this scaffold.

## Platform boundaries

The web palette stays light, matching the current product. Airframe checks body text, primary actions and all seven status palettes at
4.5:1. Native apps retain system control styling,
semantic colors and OS appearance behavior; the web palette is not applied to
native controls. SwiftUI consumes generated `workerGap` and `workerPadding`.

Airframe's XAML emitter targets **WinUI 3**, while Xenia uses **WPF**. The small
`scripts/generate-wpf-tokens.py` adapter reads Airframe's resolved JSON contract
and emits a WPF `Thickness` resource. `App.xaml` merges it and `MainWindow.xaml`
uses it. Unsupported units or types fail the adapter. WPF compilation runs in
the Windows engine CI job; a local macOS check cannot replace it.

Gantry's `ui-contract` gate rejects color literals in stylesheet declarations
and verifies both native apps remain connected to generated worker padding.
Its selftest injects violations into each checked link and proves the palette
detector ignores an ID selector. These structural checks complement browser
interaction tests; they do not prove native visual accessibility or all WCAG
requirements.

Gantry 0.10.1 and later read Starboard's `region` field (0.9.2 read only the older
`name`), so Gantry records cite regions such as `@screen:access.pair#code`, and
lint checks that each region exists.

## Rulings and their tests

Every controller pattern has a ruling in `docs/design/rulings` (see the
[ledger](design/generated/ledger.md)). A web cell's `ui-test` assertions name
tests in `tests/browser.test.js`, which runs each browser script under
`node:test` with a descriptive name; Gantry indexes `.js` test declarations but
not the `.cjs` scripts themselves. Renaming a test there means updating the
rulings that cite it, or `ui:check` fails with `assertion-unresolved`. Native
cells are asserted by `ui-contract` gate checks, because Gantry does not index
Python or PowerShell tests and the Swift probes declare no test functions.
