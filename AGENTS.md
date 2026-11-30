# Working on Xenia

Read `README.md` and the relevant guide under `docs/` before changing behavior.
Current verification commands and platform limits are in `docs/verification.md`.

For UI work, read `docs/ui-jig.md`, `docs/flows/screens.yaml`, the relevant flow,
and `docs/design/generated/ledger.md`. Airframe owns tokens, Starboard owns the
screen/flow reference, and Gantry owns UI rulings and defect follow-up. Keep those
sources aligned with implementation changes. Generated files must be regenerated,
never hand-edited. Run `npm run ui:generate` then `npm run ui:check`; run affected
browser/native checks as well. Install pinned local tools with `npm run ui:install`.

Preserve the distinction between the web controller and native worker settings.
Native controls keep OS styling; WPF resources come from the JSON adapter, not
Airframe's WinUI emitter. Cross-tool Gantry references currently target screens,
not regions; see the documented version compatibility limit.
