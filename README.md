# Xenia

Xenia is a control plane for coordinating coding agents across machines and projects. It combines a mobile-friendly web app with a controller and lightweight services on worker nodes.

**Status: early prototype.** This is not yet the first release described in the [product brief](docs/product-brief.md). See the [architecture plan](docs/architecture.md) for the intended design and the [installation and usage guide](docs/installation.md) for current behavior. See the [desktop worker guide](docs/desktop-workers.md) for the macOS and Windows apps, the [headless worker guide](docs/headless-workers.md) to pair a server or unattended machine from a terminal, and the [resource-use baseline](docs/performance.md) for initial measurements.

## Getting started

See the [installation and usage guide](docs/installation.md) for build instructions, QR phone pairing, configuration, direct HTTPS worker connections, management-approved node pairing, and current limitations.

Xenia is licensed under the [GNU Affero General Public License, version 3](LICENSE).

See the [first release readiness assessment](docs/release-readiness.md) for acceptance evidence and remaining verification.

Choose [per-project environments and node permissions](docs/project-environments.md)
for automated checkouts and Native, Container or Hybrid setup.

Contributor checks, including the Chromium/WebKit mobile browser matrix, are in
the [development verification guide](docs/verification.md).

Standing agents wake for events and durable timers, preserve progress, request
input between runs and report through Attention. See [always-on agents](docs/always-on-agents.md)
for setup, task tools, policy, recovery and the optional credential broker.
Agents can also propose [learned skills](docs/learned-skills.md) from their runs;
once approved, every later run on the project gets them.

UI tokens, screens, flows and design decisions are maintained with the three
[UI-Jig tools](docs/ui-jig.md). Start with `npm run ui:install`, then
`npm run ui:check` before changing a UI.
