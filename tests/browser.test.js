// Sequential, isolated browser regressions, one named test per script and width.
// Gantry rulings cite these names as ui-test assertions (docs/design/rulings).
// Run with `npm run test:browser`; XENIA_TEST_BROWSER picks chromium or webkit.
const {test}=require('node:test');
const {runCase}=require('../scripts/test-browser.cjs');

test('keeps delayed task selection and pages tasks across agents on a phone',()=>runCase('agent_selection_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('keeps delayed task selection and pages tasks across agents on a desktop',()=>runCase('agent_selection_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('manages standing agents, attention, schedules, memory and credentials on a phone',()=>runCase('agents_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('manages standing agents, attention, schedules, memory and credentials on a desktop',()=>runCase('agents_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('adds, pauses, edits and deletes Monti workers on a phone',()=>runCase('monti_workers_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('adds, pauses, edits and deletes Monti workers on a desktop',()=>runCase('monti_workers_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('reviews, edits, rejects, copies and retires learned skills on a phone',()=>runCase('skills_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('reviews, edits, rejects, copies and retires learned skills on a desktop',()=>runCase('skills_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('keeps the toolbar on one row of named icon controls and docks phone navigation at the bottom',()=>runCase('toolbar_ui.cjs'));
test('configures project environments and assignments with local permissions and setup states on a phone',()=>runCase('project_environments_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('configures project environments and assignments with local permissions and setup states on a desktop',()=>runCase('project_environments_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('opens a node and reads its machine inventory on a phone',()=>runCase('node_inventory_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('opens a node and reads its machine inventory on a desktop',()=>runCase('node_inventory_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('sets one queue, a project on every machine and every queue at once on a phone',()=>runCase('node_queues_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('sets one queue, a project on every machine and every queue at once on a desktop',()=>runCase('node_queues_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('opens a terminal on a node through Tailscale sign-in on a phone',()=>runCase('node_terminal_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('opens a terminal on a node through Tailscale sign-in on a desktop',()=>runCase('node_terminal_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('approves a waiting worker with one click and rejects another on a phone',()=>runCase('node_pairing_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('approves a waiting worker with one click and rejects another on a desktop',()=>runCase('node_pairing_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('shows operator approvals as text and records decisions at 390 pixels',()=>runCase('approval_ui.cjs',{XENIA_TEST_WIDTH:'390'}));
test('shows operator approvals as text and records decisions at 320 pixels',()=>runCase('approval_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('signs in with Tailscale without typing and explains a refusal on a phone',()=>runCase('tailscale_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('signs in with Tailscale without typing and explains a refusal on a desktop',()=>runCase('tailscale_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('signs out and clears workspace data on a phone',()=>runCase('signout_ui.cjs'));
test('signs out and clears workspace data on a desktop',()=>runCase('signout_ui.cjs',{XENIA_TEST_VIEWPORT:'desktop'}));
test('pairs a phone with a single-use QR code and revokes it on sign-out',()=>runCase('pairing_ui.cjs'));
test('signs in by scanning a pairing QR and releases the camera',()=>runCase('camera_pairing.cjs'));
test('opens the installed controller offline from its cache',()=>runCase('offline_pwa.cjs'));
test('pages execution history and sends follow-ups on a phone',()=>runCase('history_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('pages execution history and sends follow-ups on a desktop',()=>runCase('history_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
test('shows job outcome and worktree state independently on a phone',()=>runCase('worktree_status_ui.cjs',{XENIA_TEST_WIDTH:'320'}));
test('shows job outcome and worktree state independently on a desktop',()=>runCase('worktree_status_ui.cjs',{XENIA_TEST_WIDTH:'1440'}));
