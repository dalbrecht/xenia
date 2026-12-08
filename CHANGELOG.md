# Changelog

## [0.5.0](https://github.com/dalbrecht/xenia/compare/v0.4.0...v0.5.0) (2026-12-08)


### Features

* **nodes:** report and show each worker's machine inventory ([#53](https://github.com/dalbrecht/xenia/issues/53)) ([a4d7c2d](https://github.com/dalbrecht/xenia/commit/a4d7c2d9c42d0619ff9368d9eac712cd7fc0e3f2))
* **nodes:** set each queue Off, On or Auto per machine from the controller ([#55](https://github.com/dalbrecht/xenia/issues/55)) ([cab07cd](https://github.com/dalbrecht/xenia/commit/cab07cd286071ab49bdb8cec62089bcb27557df2))
* **worker-agents:** match Monti owner/repo names to name/repository ([#57](https://github.com/dalbrecht/xenia/issues/57)) ([717c740](https://github.com/dalbrecht/xenia/commit/717c74089329f4932675f7be33a03632653ee5ee))
* **worker:** control a worker from its machine with xenia worker status|pause|resume|allow ([#56](https://github.com/dalbrecht/xenia/issues/56)) ([a635acb](https://github.com/dalbrecht/xenia/commit/a635acb540132a6582a2ca8fc0bd113ecc230f1a))

## [0.4.0](https://github.com/dalbrecht/xenia/compare/v0.3.1...v0.4.0) (2026-12-08)


### Features

* **skills:** let agents learn skills that a person approves ([#51](https://github.com/dalbrecht/xenia/issues/51)) ([78ff42b](https://github.com/dalbrecht/xenia/commit/78ff42b937a7ec8a7fb36bfbcb6a2ee8f60991ad))
* **worker-agents:** opt-in projects, person-approved plans, daily limit ([#48](https://github.com/dalbrecht/xenia/issues/48)) ([a5dcc13](https://github.com/dalbrecht/xenia/commit/a5dcc13f4d9cb674f7ee6ba39a36da27bb2c80b9))


### Bug Fixes

* **worker-agents:** recheck a project's opt-in before claiming ([#50](https://github.com/dalbrecht/xenia/issues/50)) ([5983d47](https://github.com/dalbrecht/xenia/commit/5983d476aa06f7b580d1d4598acb424178e7fddf))

## [0.3.1](https://github.com/dalbrecht/xenia/compare/v0.3.0...v0.3.1) (2026-12-08)


### Bug Fixes

* **agent-prs:** conventional titles, ticket links and done on merge ([#47](https://github.com/dalbrecht/xenia/issues/47)) ([4dd7ae6](https://github.com/dalbrecht/xenia/commit/4dd7ae6a3b73bc8e7f97eb2b87f64d7ace120054))
* **codex:** let runs commit without an approval ([#45](https://github.com/dalbrecht/xenia/issues/45)) ([e12e98c](https://github.com/dalbrecht/xenia/commit/e12e98c66427b0de9f13f9255ddee841795fd5f3))

## [0.3.0](https://github.com/dalbrecht/xenia/compare/v0.2.0...v0.3.0) (2026-12-08)


### Features

* **auth:** sign browsers in from their Tailscale login ([#41](https://github.com/dalbrecht/xenia/issues/41)) ([481b3f7](https://github.com/dalbrecht/xenia/commit/481b3f7eb440b9eee94a1459c0d0365f60664dc9))
* **nodes:** approve a waiting worker with one click ([#39](https://github.com/dalbrecht/xenia/issues/39)) ([0e81622](https://github.com/dalbrecht/xenia/commit/0e816222a4951a5069813d1d1f1827060c9254a7))

## [0.2.0](https://github.com/dalbrecht/xenia/compare/v0.1.0...v0.2.0) (2026-12-08)


### Features

* **agents:** return a task's messages in its detail ([#32](https://github.com/dalbrecht/xenia/issues/32)) ([760d846](https://github.com/dalbrecht/xenia/commit/760d84692c9f061bbb75a89ebab0fb107de218d9))
* **controller:** one live feed for every running job ([#31](https://github.com/dalbrecht/xenia/issues/31)) ([2d76267](https://github.com/dalbrecht/xenia/commit/2d7626797570b5af3d33e37404a85ce3653c680c))
* **controller:** open a draft PR when an agent run succeeds ([#35](https://github.com/dalbrecht/xenia/issues/35)) ([9fb95d8](https://github.com/dalbrecht/xenia/commit/9fb95d81624f9a7f481f9d41dc51a3949391cbeb))
* **controller:** record each finished run's diff for review ([#30](https://github.com/dalbrecht/xenia/issues/30)) ([56d276d](https://github.com/dalbrecht/xenia/commit/56d276d5a436db331b2b9bb2a6ec6a8cc21f5957))
* **controller:** run usage, model-spend share and fork ([#36](https://github.com/dalbrecht/xenia/issues/36)) ([a3374c9](https://github.com/dalbrecht/xenia/commit/a3374c926c481b7f4488ae8e03cfc01879c7be60))
* **controller:** share compute fairly between projects ([#34](https://github.com/dalbrecht/xenia/issues/34)) ([88fb3c8](https://github.com/dalbrecht/xenia/commit/88fb3c83a1a13434d783ea3f982010cd0d64d64a))
* **controller:** steer, queue and interrupt running jobs ([#29](https://github.com/dalbrecht/xenia/issues/29)) ([fd33f6d](https://github.com/dalbrecht/xenia/commit/fd33f6d5fcb0dfaef0013bd9edf6c30d990ee97c))
* **controller:** watch GitHub for what needs you ([#33](https://github.com/dalbrecht/xenia/issues/33)) ([7bc2de1](https://github.com/dalbrecht/xenia/commit/7bc2de17d8b2468a4b08719767b9aefccf701789))
* **host:** install and update the controller and workers from releases ([#27](https://github.com/dalbrecht/xenia/issues/27)) ([0a5718c](https://github.com/dalbrecht/xenia/commit/0a5718c5fdeacb742acfe69093edba934d75c571))
* **release:** publish versioned engine releases ([#26](https://github.com/dalbrecht/xenia/issues/26)) ([f068072](https://github.com/dalbrecht/xenia/commit/f0680723db164f6796e55a54e5f584a836f9c096))


### Bug Fixes

* **host:** read Monti's worker token from a file ([#28](https://github.com/dalbrecht/xenia/issues/28)) ([72d4031](https://github.com/dalbrecht/xenia/commit/72d403132a14ef64df5268d064e7d6948db0dd61))
* **host:** read the GitHub token from a file ([#38](https://github.com/dalbrecht/xenia/issues/38)) ([1641fdb](https://github.com/dalbrecht/xenia/commit/1641fdb0f926e7bd40ad6ae2c8409020c7da24a6))
