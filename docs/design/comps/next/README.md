# Next boards, 2026-12-19

The design pass across Monti and Xenia, drawn as one system. **Don approved the direction on 2026-12-19; nothing is built yet.** The fidelity gate keeps comparing with the current comps until each screen moves.

- Canvas: https://claude.ai/artifact/PTWLZAVbaFjEq4Pf8fThKr
- Findings: [evaluation](../../evaluation-2026-12-19.md)
- Decisions: the `proposed` rulings whose text names this folder
- Open a `.dc.html` file in a browser to see it; `kit.css` holds the shared look, from reef-ui's tokens. `scripts/comp-runtime.js` fills in each board's default theme. To see the other one, set `data-theme` on the `.kit` element to `light` or `dark`.

Each board replaces its screen's `comp` in `docs/flows/screens.yaml` in the PR that builds that screen, and its ruling moves to `ruled` with a capture.

| Screen | Boards |
| --- | --- |
| `access.compose` | [XNewRun](XNewRun.dc.html), [XNewRunNarrow](XNewRunNarrow.dc.html) |
| `access.connect` | [XSignIn](XSignIn.dc.html), [XSignInNarrow](XSignInNarrow.dc.html) |
| `access.pair` | [XPairPhone](XPairPhone.dc.html), [XPairPhoneNarrow](XPairPhoneNarrow.dc.html) |
| `access.worker` | [XConnectMachine](XConnectMachine.dc.html), [XConnectMachineNarrow](XConnectMachineNarrow.dc.html) |
| `workspace.confirm` | [XConfirm](XConfirm.dc.html), [XConfirmNarrow](XConfirmNarrow.dc.html) |
| `worker.panel` | [MacPanel](MacPanel.dc.html), [WinPanel](WinPanel.dc.html) |
| `worker.settings` | [MacSettings](MacSettings.dc.html), [WinSettings](WinSettings.dc.html) |
| `workspace.add-project` | [XAddProject](XAddProject.dc.html), [XAddProjectNarrow](XAddProjectNarrow.dc.html) |
| `workspace.agents` | [XAgents](XAgents.dc.html), [XAgentsNarrow](XAgentsNarrow.dc.html) |
| `workspace.assignment` | [XAssign](XAssign.dc.html), [XAssignNarrow](XAssignNarrow.dc.html) |
| `workspace.attention` | [XInbox](XInbox.dc.html), [XInboxNarrow](XInboxNarrow.dc.html) |
| `workspace.capacity` | [XCapacity](XCapacity.dc.html), [XCapacityNarrow](XCapacityNarrow.dc.html) |
| `workspace.conversations` | [XRuns](XRuns.dc.html), [XRunsNarrow](XRunsNarrow.dc.html) |
| `workspace.create-agent` | [XNewAgent](XNewAgent.dc.html), [XNewAgentNarrow](XNewAgentNarrow.dc.html) |
| `workspace.environment` | [XEnvironment](XEnvironment.dc.html), [XEnvironmentNarrow](XEnvironmentNarrow.dc.html) |
| `workspace.node-inventory` | [XInventory](XInventory.dc.html), [XInventoryNarrow](XInventoryNarrow.dc.html) |
| `workspace.node-queues` | [XQueues](XQueues.dc.html), [XQueuesNarrow](XQueuesNarrow.dc.html) |
| `workspace.node-terminal` | [XTerminal](XTerminal.dc.html), [XTerminalNarrow](XTerminalNarrow.dc.html) |
| `workspace.nodes` | [XMachines](XMachines.dc.html), [XMachinesNarrow](XMachinesNarrow.dc.html) |
| `workspace.projects` | [XProjects](XProjects.dc.html), [XProjectsNarrow](XProjectsNarrow.dc.html) |
| `workspace.queue` | [XQueue](XQueue.dc.html), [XQueueNarrow](XQueueNarrow.dc.html) |
| `workspace.run` | [XRun](XRun.dc.html), [XRunNarrow](XRunNarrow.dc.html) |

Shared: [Kit](Kit.dc.html), [XeniaStates](XeniaStates.dc.html).
