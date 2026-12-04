# Bond, a fork of Herdr

`bond-labs-hq/bond-app` is a fork of [`herdrdev/herdr-app`](https://github.com/herdrdev/herdr-app), licensed under Apache-2.0. Files in this repository may have been modified by the bond-labs-hq contributors; this file and the git history say what changed.

## Branches

- `master` is an exact copy of upstream's `master`. Never commit to it. Sync it with `gh repo sync bond-labs-hq/bond-app -b master` (or GitHub's "Sync fork").
- `main` is Bond, the default branch. Upstream changes reach it by merging `master` into `main`.

## What Bond changes

Names and addresses that differ from upstream live in [`src/brand.rs`](src/brand.rs). Internal names stay upstream's to keep merges small: crates (`herdr-shell`), the mod API (`herdr.d.ts`, `import … from "herdr"`) and `HERDR_*` environment variables.

- **Identity:** command, package and Linux/Windows app id `bond-app`; macOS bundle `Bond.app` (`io.github.bond-labs-hq.app`); home `~/.config/bond-app`; control socket `bond-app.sock`; icons from bond's brand; "Bond" in the interface.
- **Core document:** the window's structure is kept in the core as `bond-app` instead of `herdr-app`, so Bond and Herdr on the same core don't share spaces and tabs.
- **No usage data:** telemetry has no endpoint and Settings has no Privacy section.
- **Feedback:** opens a prefilled GitHub issue in this repo instead of sending to herdr.dev.
- **Updates:** the app updates from this repo's GitHub releases (`latest.json`, `v<version>/changelog.md`). herdr-core is pinned (`brand::CORE_VERSION`, 0.1.22): the app installs and offers exactly that version from `releases.herdr.dev` and never looks up upstream's latest. Raising it is a deliberate change, together with bond-orchestrator's `HC_VERSION` and its runner image.
- **Releases:** `.github/workflows/release.yml` builds four platforms and, on a `v*` tag, publishes a GitHub release with the archives, `latest.json`, `changelog.md` and the installers. Bond's versions start at 1.0.0.
- **Release notes:** from [`CHANGELOG.bond.md`](CHANGELOG.bond.md); upstream's `CHANGELOG.md` stays as is.
- **Layout:** Bond ships one layout, `bond`, with the `bond-*` mods (board, console tabs and pane headers, agents, title bar, status bar, settings) and the `bond-light`/`bond-dark` themes. It is the default and the fallback. Upstream's `main` and `terminals` aren't installed; their files are test fixtures in `tests/fixtures/layouts`. The `bond-*` mods call the orchestrator's CLI as `bond-orchestrator`.
- **Removed:** the Herdr 98 layout, its theme, mod and fonts.

## Tests

`tests/mods/` holds the `bond-*` mods' tests (`bun run test:mods`, part of `just test`), moved from bond-orchestrator's `tests/ui`. They load the mods' models and run `bond-app check` on them; set `BOND_APP_BIN` to test another build. Checks that read the orchestrator's code (`MAX_TICKET_REPOS`, the hc minimums, the run leader's name, `parseHubCreateInput`) stay in bond-orchestrator.

## Pending

- Builds aren't signed yet (macOS ad hoc, Windows unsigned).
- The orchestrator still installs its own copy of the `bond-*` mods into Herdr and its command is still `bond-app`; both change when it becomes `bond-orchestrator`.
