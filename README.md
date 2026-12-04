# Bond

Bond is the desktop app for [bond](https://github.com/bond-labs-hq/bond): spaces, tabs and terminals for your coding agents, with the window showing which agent needs you.
Terminals keep running when you close the window: they live in [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`).

Bond is a fork of [Herdr](https://github.com/herdrdev/herdr-app) (Apache-2.0). It keeps Herdr's window, mods and core, and changes its name, home, updates and feedback. [FORK.md](FORK.md) lists what changed and how the fork follows upstream.

> **Status:** in progress. There are no Bond releases yet; build it from source. Until then, bond keeps using Herdr.

## Build from source

Use Rust 1.95.0 and Zig 0.16.0, the versions used in [CI](.github/workflows/ci.yml). Linux needs the development packages listed in that workflow.

```sh
git clone --recurse-submodules https://github.com/bond-labs-hq/bond-app.git
cd bond-app
just build
just test
just install
```

Install [just](https://github.com/casey/just) to use these recipes. `just install` builds a release and adds Bond to your desktop; on Linux it links to this checkout, so keep the checkout in place.
Bond needs herdr-core; if it is missing, the app offers to install it.

## Where things are

- Home: `~/.config/bond-app` (`HERDR_APP_HOME` picks another). Layouts, mods, themes and `settings.json` live there.
- Command: `bond-app` (`bond-app --help`, `bond-app --skill` for agents).
- Bond and Herdr can be installed side by side: different command, home, app id and core document.

## Privacy and feedback

Bond sends no usage data. **Send feedback** opens a new GitHub issue with the message, the app and core versions and the layout, for you to review and submit.

## License

Apache-2.0, like Herdr. See [LICENSE](LICENSE) and [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).
