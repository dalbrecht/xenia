# Changelog

## [0.6.1](https://github.com/dalbrecht/xenia/compare/v0.6.0...v0.6.1) (2026-12-19)


### Bug Fixes

* **ci:** reduce Actions artifact storage ([#72](https://github.com/dalbrecht/xenia/issues/72)) ([bd0351c](https://github.com/dalbrecht/xenia/commit/bd0351cf74646224f778e0f7bdf98e77b1125c7d))

## [0.6.0](https://github.com/dalbrecht/xenia/compare/v0.5.0...v0.6.0) (2026-12-10)


### Features

* **macos:** install and update the background worker from the app ([#63](https://github.com/dalbrecht/xenia/issues/63)) ([aadbbd9](https://github.com/dalbrecht/xenia/commit/aadbbd9acebcf93cfa48f60b21d9e2c4a24c0577))
* **macos:** menu bar panel over the worker control channel ([#58](https://github.com/dalbrecht/xenia/issues/58)) ([000cd96](https://github.com/dalbrecht/xenia/commit/000cd96e2dffe78296ad303d03594ecaaf4646d4))
* **macos:** set each project's queue from the menu bar panel ([#62](https://github.com/dalbrecht/xenia/issues/62)) ([a9cd31e](https://github.com/dalbrecht/xenia/commit/a9cd31ed91ea6dcd8c62c70213c61ce2bf9e63c6))
* **terminal:** controller Terminal tab, app setting, icon ring and End ([#69](https://github.com/dalbrecht/xenia/issues/69)) ([3b85ef6](https://github.com/dalbrecht/xenia/commit/3b85ef653c5403ef0b81695eb4860d30065b98f7))
* **terminal:** relay a remote shell through the controller ([#68](https://github.com/dalbrecht/xenia/issues/68)) ([9a61237](https://github.com/dalbrecht/xenia/commit/9a612372cfb673dcb6917b6244c4829271396a10))
* **windows-worker:** install background worker from tray ([#66](https://github.com/dalbrecht/xenia/issues/66)) ([1dea8bf](https://github.com/dalbrecht/xenia/commit/1dea8bf04c5d474b5cff1a43fe2c73f5543d11ee))
* **windows:** notification-area tray for the worker ([#64](https://github.com/dalbrecht/xenia/issues/64)) ([f2ba08a](https://github.com/dalbrecht/xenia/commit/f2ba08a26192449c10e76fe5110839aa699f34b9))
* **worker-agents:** resuming a paused agent clears its cooldowns ([#71](https://github.com/dalbrecht/xenia/issues/71)) ([545ec71](https://github.com/dalbrecht/xenia/commit/545ec71c34c14d977f3b39ff5ff1978c769087d3))
* **worker:** set a machine's queues from the machine ([#60](https://github.com/dalbrecht/xenia/issues/60)) ([e971b46](https://github.com/dalbrecht/xenia/commit/e971b46f11af8594bb61fee832fe30a1ad89473d))
* **worker:** Windows background service and self-update ([#65](https://github.com/dalbrecht/xenia/issues/65)) ([59ff6a3](https://github.com/dalbrecht/xenia/commit/59ff6a3111a47af63958219465ac9a1e10a1b92d))


### Bug Fixes

* **macos:** fit the panel and Settings text, and don't offer a second worker ([#67](https://github.com/dalbrecht/xenia/issues/67)) ([17040e5](https://github.com/dalbrecht/xenia/commit/17040e502876013ba416422d18de738d58cc4312))
* **terminal:** harden remote terminal access ([#70](https://github.com/dalbrecht/xenia/issues/70)) ([2b66334](https://github.com/dalbrecht/xenia/commit/2b663343396b5737eb6cb8358248cbc3c1ab675f))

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
