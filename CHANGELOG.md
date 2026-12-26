# Changelog

## [0.7.1](https://github.com/maoudia/litertlm-tools/compare/v0.7.0...v0.7.1) (2026-12-26)


### Bug Fixes

* **core:** give a failing server a second to exit before start reports success ([#36](https://github.com/maoudia/litertlm-tools/issues/36)) ([e72d9be](https://github.com/maoudia/litertlm-tools/commit/e72d9be8cfc7db6ab9f318289d06c4a236c67fb0))

## [0.7.0](https://github.com/maoudia/litertlm-tools/compare/v0.6.0...v0.7.0) (2026-12-25)


### Features

* **studio:** call a skill from the composer with /name ([#31](https://github.com/maoudia/litertlm-tools/issues/31)) ([ff212a9](https://github.com/maoudia/litertlm-tools/commit/ff212a9c52524c6bf9ac86796e872d6ad77f38aa))
* **studio:** get a model from any Hugging Face repo by name ([#29](https://github.com/maoudia/litertlm-tools/issues/29)) ([9e0efc1](https://github.com/maoudia/litertlm-tools/commit/9e0efc1a281e87a9305ee69b91b43d4342fec351))


### Bug Fixes

* open bare web addresses and show the model's reasoning ([#30](https://github.com/maoudia/litertlm-tools/issues/30)) ([562c8b2](https://github.com/maoudia/litertlm-tools/commit/562c8b2500693f340870ab858b4d30a80253eb05))

## [0.6.0](https://github.com/maoudia/litertlm-tools/compare/v0.5.0...v0.6.0) (2026-12-25)


### Features

* **studio:** explain a failed command and unfold long outputs ([#20](https://github.com/maoudia/litertlm-tools/issues/20)) ([0bd28e6](https://github.com/maoudia/litertlm-tools/commit/0bd28e693ba8fde147cdd56c4dc55d10393f487e))
* **studio:** follow a helper's steps, approve its calls and stop it on its card ([#23](https://github.com/maoudia/litertlm-tools/issues/23)) ([e4b7766](https://github.com/maoudia/litertlm-tools/commit/e4b7766c6000fa001babcd88e159fa07712b029d))
* **studio:** hand a big task to a helper with a window of its own ([#22](https://github.com/maoudia/litertlm-tools/issues/22)) ([26f1ec3](https://github.com/maoudia/litertlm-tools/commit/26f1ec3fff1757bb29deca6c76a1f8c465f27721))
* **studio:** pick the thinking level, unfold the reasoning, read aloud with your own voice ([#21](https://github.com/maoudia/litertlm-tools/issues/21)) ([7231879](https://github.com/maoudia/litertlm-tools/commit/7231879dc829dd97a92c66385f4533c2111d9717))

## [0.5.0](https://github.com/maoudia/litertlm-tools/compare/v0.4.1...v0.5.0) (2026-12-25)


### Features

* **studio:** tools, terminals and SSH, MCP, skills, projects and storage ([#18](https://github.com/maoudia/litertlm-tools/issues/18)) ([0ee823d](https://github.com/maoudia/litertlm-tools/commit/0ee823d3b877f90759a23ebabc38377ec246b50a))

## [0.4.1](https://github.com/maoudia/litertlm-tools/compare/v0.4.0...v0.4.1) (2026-12-23)


### Bug Fixes

* **release:** keep Cargo.lock in step with the version bump ([05c8879](https://github.com/maoudia/litertlm-tools/commit/05c8879ca7e2adab37c25c62efc9c432e562c54e))

## [0.4.0](https://github.com/maoudia/litertlm-tools/compare/v0.3.0...v0.4.0) (2026-12-23)


### Features

* **quality:** cross-platform mutation — windows job + merge + combined ratchet ([34e3c5e](https://github.com/maoudia/litertlm-tools/commit/34e3c5ed4c4e0eeeae4da1af174b6fe72bb830e5))
* **studio:** migrate desktop app from tauri to gpui ([7cb3a57](https://github.com/maoudia/litertlm-tools/commit/7cb3a576ead086b34d3828f288c03f12a3e9aa8c))
* **studio:** rebuild the desktop UI around chat, models and serving stats ([2e2c5e5](https://github.com/maoudia/litertlm-tools/commit/2e2c5e5617e7dd70a28721a1eedb3f2314b1ceae))


### Bug Fixes

* **quality:** merge precedence — Unviable outranks the inert Missed of the cfg-excluding platform ([5aba1f9](https://github.com/maoudia/litertlm-tools/commit/5aba1f9e005b39816221d4f5bea501f417b00c9a))
* **quality:** reach mutation score 1.0 — fold equivalent flag OR, add wait_dead boundary seam ([bffd9fd](https://github.com/maoudia/litertlm-tools/commit/bffd9fdbea8cd1a435659b93c2a2a3dc58e7c6ff))
* **studio:** compile cleanly outside macOS ([294159e](https://github.com/maoudia/litertlm-tools/commit/294159e23d590ceaf36b6a3513cf8fd8ad510b43))
* **studio:** gate the unix-only test accessor ([064e7f9](https://github.com/maoudia/litertlm-tools/commit/064e7f9e003ad008396adf5d835af4348af9138d))


### Refactoring

* **studio:** decouple command layer from tauri ([3e5e2df](https://github.com/maoudia/litertlm-tools/commit/3e5e2dfd8b71e7ba0491fd47b02953547fefee73))

## [0.3.0](https://github.com/maoudia/litertlm-tools/compare/v0.2.0...v0.3.0) (2026-12-21)


### Features

* **ci:** nightly cargo-fuzz for the SSE + config parsers ([ed409ae](https://github.com/maoudia/litertlm-tools/commit/ed409aef97438ee0868dcc654793a0a4e69cacb4))
* **ci:** quality scripts — junit/mutation to allure + floor ratchet (node:test) ([4a135e5](https://github.com/maoudia/litertlm-tools/commit/4a135e5cdd4a2a3a6e9cd8157a08f045034f0a9d))
* **ci:** RetroBoard estate — release automation, security, scorecard, agent review, release smoke, automerge, allure history, workflow linting ([4ed3856](https://github.com/maoudia/litertlm-tools/commit/4ed3856e9e4b6aac50d780954f634f0cb3d83e41))
* **core:** config save, captured passthrough, stream read timeout (studio M4) ([d3119b0](https://github.com/maoudia/litertlm-tools/commit/d3119b05c34c8e53098a697a9f26db7a8f1b2c53))
* **core:** detailed binary resolution chain with source (studio M2, spec ruling Q1) ([28e07a2](https://github.com/maoudia/litertlm-tools/commit/28e07a28264e70ee9eef76867727b7a6eff44d20))
* **core:** history-aware chat streaming (studio M3) ([96d0e6d](https://github.com/maoudia/litertlm-tools/commit/96d0e6dd2f33dcb9c07821a45c8ea54fd3dd24a2))
* litert-cli — start, stop, status and chat for the LiteRT-LM server ([e7b7ac0](https://github.com/maoudia/litertlm-tools/commit/e7b7ac026fa228ea8b1750f4bf377e95a397c254))
* **studio:** bundle config, hardened CSP, single-instance focus ([a934f6d](https://github.com/maoudia/litertlm-tools/commit/a934f6df81fa8d23354b6e2087c5e7e9b00b3d6e))
* **studio:** chat model picker + stop button; tablist a11y; svelte-check in CI ([6abb2c3](https://github.com/maoudia/litertlm-tools/commit/6abb2c3aa868682a690067ed8776e12ec306ff91))
* **studio:** Chat view with streaming events ([17b9db2](https://github.com/maoudia/litertlm-tools/commit/17b9db241de5dd20b6aaa0a2a45549e0c80a04c3))
* **studio:** command layer over lmkit-core (Server view logic, headless-tested) ([326ae5b](https://github.com/maoudia/litertlm-tools/commit/326ae5b57dabe973927ef5532c3a4038a56e4806))
* **studio:** Models and Settings views ([01b71da](https://github.com/maoudia/litertlm-tools/commit/01b71da76ebfefa61e95ae7160c9975bc705531b))
* **studio:** models/settings commands + chat cancellation (M4) ([80e2cfb](https://github.com/maoudia/litertlm-tools/commit/80e2cfbe18461335158d2969fb14e7bd554ddfe2))
* **studio:** real brand icons (SVG source + generated Tauri set) ([aebcf89](https://github.com/maoudia/litertlm-tools/commit/aebcf89f688d7cd1157cf6d54aa3ab653ddf7bf0))
* **studio:** Server view frontend, app wiring, studio CI job ([7e055fc](https://github.com/maoudia/litertlm-tools/commit/7e055fcc5463002743ed64dc622528057e73e48d))
* **studio:** streaming chat bridge (worker thread + mpsc -&gt; injectable emitter) ([3b3d50f](https://github.com/maoudia/litertlm-tools/commit/3b3d50fe00902a0b473d8fb42b5c68e16a19930a))
* Windows support, full feature set, 100%-function coverage ([26bce4d](https://github.com/maoudia/litertlm-tools/commit/26bce4d34fdf64fc356cd1f34bf96089e951c968))


### Bug Fixes

* **ci:** absolute junit path + tolerate mutant survivors in reports (first-run fixes) ([cad3911](https://github.com/maoudia/litertlm-tools/commit/cad3911226ea322d9fd05287a74f597078584b45))
* **ci:** automerge on pull_request — pull_request_target startup-fails in this repo (experiment-verified) ([ca0f4d7](https://github.com/maoudia/litertlm-tools/commit/ca0f4d7bafe4725070c650afaee33de8810f5306))
* **ci:** dependency-review needs pull-requests write (fails in seconds without) ([923c8d8](https://github.com/maoudia/litertlm-tools/commit/923c8d8884113e76fd75b8137eec150cf6a5cc10))
* **ci:** pin GNU target for cargo-fuzz (musl default breaks sanitizers) ([e797e8a](https://github.com/maoudia/litertlm-tools/commit/e797e8ab106e2a02b9797373de6cceb8eb57ee9c))
* **ci:** PR-execution guard on reports jobs; dependabot npm; test hygiene (review fix wave) ([45b78e8](https://github.com/maoudia/litertlm-tools/commit/45b78e8ac33d8c2300dbc0723e524b1727ec7fde))
* **ci:** release-please extra-file types are 'toml'/'json' per the config schema ([b6a143d](https://github.com/maoudia/litertlm-tools/commit/b6a143d8bc02645d2a53091b282b4d917bf891ec))
* **ci:** restore studio-bundle 120min timeout (M5 rpm mitigation) ([a92bfb1](https://github.com/maoudia/litertlm-tools/commit/a92bfb13089639e50fba9bf3af61eec273695425))
* **ci:** studio toolchain components; scope local coverage task to gated crates ([1d6df59](https://github.com/maoudia/litertlm-tools/commit/1d6df59d1c4812836df882fec771542a55b73108))
* compile the Windows path (found by the first CI run) ([c8ae850](https://github.com/maoudia/litertlm-tools/commit/c8ae850923a91e40db718808066c1db24e080e69))
* **core:** pin BinarySource wire contract ("config"); serde test ([cf419ab](https://github.com/maoudia/litertlm-tools/commit/cf419ab27ad6ff1363fa808d6e73dc676e41ad4b))
* **dev:** build studio frontend before cargo tasks; node tool; README ([bf37c46](https://github.com/maoudia/litertlm-tools/commit/bf37c46a302f7ed110c5a68b0ebbd0d021bb6b5c))
* name fake binaries via cfg-branched helper (no unused mut off-Windows) ([2790050](https://github.com/maoudia/litertlm-tools/commit/2790050c02f89a7c7ad930cbe3ce9ec34618fbbc))
* pid-reuse guard checks the command line, not the executable ([3b8d278](https://github.com/maoudia/litertlm-tools/commit/3b8d2780e4cdbbd86efa50d44d64452015fabc50))
* **release:** studio-bundle npm ci step; desktop Categories=Development ([2ec1d3d](https://github.com/maoudia/litertlm-tools/commit/2ec1d3dc22491f50a836afad86f2db7e66c730ea))
* request streaming explicitly; mise backend tasks depend on setup ([e664419](https://github.com/maoudia/litertlm-tools/commit/e6644193cfecb7ea200dd18e9cdf2b54f709bda7))
* **studio:** keep ChatView mounted across tab switches; auto-scroll; pin error-partial note ([cf75c13](https://github.com/maoudia/litertlm-tools/commit/cf75c13891b4fa4b1aeebabe5319439b3fd61f35))
* **studio:** M4 polish batch (picker guard, rename guard, stale output, test typing, newlines) ([a25af6c](https://github.com/maoudia/litertlm-tools/commit/a25af6cc228da7b16568810758b443f8895fecfb))
* **studio:** send guard against double-fire; README workspace list current ([83c5c6f](https://github.com/maoudia/litertlm-tools/commit/83c5c6f8131a74c2c2a5d8a0bf89710f754cd0ce))
* **test:** hard-link the echo fake instead of copying (Linux ETXTBSY) ([90d8d72](https://github.com/maoudia/litertlm-tools/commit/90d8d72c212553c07bf5e8593b11e5e5bfa96000))
* **win:** gate fake_ignore_term import cfg(unix); name rustc-built fakes .exe on Windows ([884de58](https://github.com/maoudia/litertlm-tools/commit/884de58516e117397377fd5e542ce8331ee6dafa))
* **win:** seed QueryFullProcessImageNameW buffer size; None on query failure ([fe8fc4d](https://github.com/maoudia/litertlm-tools/commit/fe8fc4db5d485d2e1fa43214ab46a11efb7d4435))


### Refactoring

* cli consumes litert-core directly; shim removed ([56a10f4](https://github.com/maoudia/litertlm-tools/commit/56a10f45355d754ea952f1720c1d84d73ba29535))
* extract model-resolution domain logic ([a94bb92](https://github.com/maoudia/litertlm-tools/commit/a94bb929dd5bf7bc3c241399e2ee097b005ba76a))
* rename crates to lmkit family (repo is litertlm-tools) ([1e0e8a2](https://github.com/maoudia/litertlm-tools/commit/1e0e8a2841dd400449458861382384ebc6266da1))
* **studio:** single effective-config helper; mirror core home resolution in live() ([4d7edfc](https://github.com/maoudia/litertlm-tools/commit/4d7edfca1c03b27ed7cf2888a6eadfaa2d796b30))
* workspace with litert-core; cli sources move to crates/cli (shim) ([f7c1c53](https://github.com/maoudia/litertlm-tools/commit/f7c1c5396fca19f8df6db4e2ae6731cc22e3bfe6))
