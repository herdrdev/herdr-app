# Security and privacy

## Mods have your access

A mod is trusted JavaScript running inside Herdr. It can run programs with your environment, fetch URLs and read files.
The built-in file API limits writes to the app home, but a mod can run a program to write elsewhere. That is not a security boundary.
Mods can also run programs on connected machines.

There is no permission prompt for each program or network request. Read a mod before installing it, and treat it like a shell script you would run yourself.
Layouts can load mods. Check those references too.

## Project mods

A local Git repository can offer views from `.herdr/mods/<name>/` in the main checkout, including when you work in a linked worktree. Review all of them before accepting. These mods have the same privileges as personal mods. Switching projects hides their palette entries and floating views. Hidden views keep their state and can still run code. Remote and WSL terminals don't offer project mods.

Herdr reads up to 1,024 entries, 16 levels and 16 MiB, rejects links, and hashes the captured files with SHA-256. Approval installs that snapshot under `mods/.projects/` in the app home. Only installed views run. Project link handlers are disabled. Herdr records the checkout path, approval, installed names and hashes, and last declined version in `project-mods.json`. “Not now” leaves the installed version working. Changes, including removals, require approval. Edited copies stay on disk when replaced.

## What stays on disk

The default app home is `~/.config/herdr-app`, including on macOS and Windows (under your user home).
`XDG_CONFIG_HOME` changes the config root. `HERDR_APP_HOME` selects an app home directly and takes precedence.

This folder holds your settings, keys, layouts, mods, generated agent guide and API types.
It also holds mod data, shared state, window positions, this screen's focus and zoom, update notes and cached media, and telemetry while enabled.
Mods may store sensitive data here. Herdr does not encrypt this folder.
The [installed guide's file map](../defaults/AGENTS.md#the-files) explains the files.

Spaces, tabs and splits are stored in each machine's core document, not in the app home.
Terminals and their output belong to [herdr-core](https://github.com/herdrdev/herdr-core).
Removing the app home does not stop the core or erase its data.

The app exposes a local control socket in its home so agents can inspect and drive the window.
Treat access to that home as access to the window and its commands.
Remote connections use SSH through the core.

## Updates and signing

Installed releases check the Herdr release service, download an update, and check its SHA-256 checksum against the release manifest before unpacking it.
In Automatic mode, the app switches to the downloaded version on quit. Notify only fetches release metadata hourly and downloads on request. Off checks only on request. In Notify only and Off, a staged update applies when you choose Restart to update. Set `HERDR_APP_NO_UPDATE=1` to disable in-app checks and updates.
On macOS, Finder and Dock launches don’t inherit shell environment variables. Set `"updates": "off"` in `settings.json` to turn off automatic updates for GUI installs, including Homebrew casks.
Source builds do not update themselves. Core updates run through the core's updater. The app only starts a core update automatically in Automatic mode, after an app update.

A checksum from the same service detects a damaged download; it is not an independent signature on the manifest.
The app does not verify a separate cryptographic signature on update manifests.

The release pipeline supports Apple Developer ID signing on macOS and Azure artifact signing on Windows when their credentials are configured.
Without them, packages can be unsigned or ad hoc signed.
On macOS the installer and updater verify certificate-signed bundles and preserve their signatures.
Apple notarization is tested separately; it is not required for publishing a release.
Do not assume every download is notarized or signed.

## Telemetry

Usage telemetry is **on by default**. Release builds send a small daily report to `https://telemetry.herdr.dev/v1/report` with a random install ID.
Reports include app and core versions, OS and architecture, bucketed usage time and counts, known agent names, built-in layout names, mod counts, app command names, and fixed event counters.
Custom layout names become `custom`; custom mod names are not sent.
Terminal text, prompts, file contents, folder paths and free-text names are not included.

Turn it off in **Settings → Privacy**. That page also lets you inspect the report.
Or set this field in your existing `settings.json`:

```json
{
  "telemetry": false
}
```

Turning it off deletes the local install ID and unsent reports. It cannot recall reports already sent.
For one run, set `DO_NOT_TRACK=1` or `HERDR_TELEMETRY=0`. CI environments disable collection too.
Ordinary source builds collect locally while enabled but do not send, unless pointed at a test endpoint with `HERDR_TELEMETRY_URL`.

Telemetry being off does not stop update checks, mod network requests or feedback you choose to send.
Feedback is drafted for you to review and send, not sent silently.

[Back to Herdr](../README.md)
