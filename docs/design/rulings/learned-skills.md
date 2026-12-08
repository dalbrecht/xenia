---
id: learned-skills
noun: Learned skills
status: ruled
owner: split
cells:
  web: Proposed skills lead the Attention screen as cards with the skill name, whether it is new or changes a version, the project, the reason, and the run it came from, with Approve and Reject. Review and edit opens the description and skill text for editing before approval. Approved skills are listed on the Agents screen with version, project and use count, with Copy to repo and Retire skill.
  macos: 'n/a: the desktop worker apps do not show controller agents'
  windows: 'n/a: the desktop worker apps do not show controller agents'
assertions:
  - kind: ui-test
    ref: "reviews, edits, rejects, copies and retires learned skills on a phone"
    platform: web
  - kind: ui-test
    ref: "reviews, edits, rejects, copies and retires learned skills on a desktop"
    platform: web
---

A learned skill is a procedure an agent proposed after a successful run. Nothing an agent proposes reaches a run until the operator approves it, so proposals sit at the top of @screen:workspace.attention, above outcomes, where the operator already looks for things waiting on them. Each card says whether it is a new skill or an edit of a version, and why the run proposed it, so it can be judged without opening the run. An edit of a version that has since changed shows an error line and cannot be approved, because approving it would silently drop the newer version. Approved skills live in the Learned skills section of @screen:workspace.agents. Copy to repo opens New work with a prepared prompt rather than writing to the repository directly, so the copy is reviewed as an ordinary pull request. Retire asks for confirmation because later runs stop getting the skill.
