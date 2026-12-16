# Megamind Desktop changelog

## [0.3.4] - 2026-12-16

### New
- The Duet (your Megamind connector) can now list, create, rename and delete the spaces on your computer, including Only me spaces, and switch a space between Only me and shared with a company. Requires mm 0.4.4 or later and the app open (#21).

## [0.3.3] - 2026-12-16

### New
- Closing a space you shared asks whether to keep it for your teammates or delete it from the server too (#14).
- Your shared spaces that aren’t open on this computer now show in **Spaces** under **Not open here**, with **Open** and **Delete**. **Shared** lists only what teammates share (#14).
- A shared space nobody has used for a few days suggests **Archive**: it stops sharing and stays on your computer as Only me. Needs an updated company hub (#14).
- **Agents** shows every session another session opened: right under the one that opened it, with its state (working, idle, done). Sessions with no tab go to a new **Background** group: click one to watch it and keep it as a tab, or close it with **x**. Sessions mm runs without a terminal open in a normal tab when clicked. Requires mm 0.4.1 or later (#16).
- A session Megamind opens with no parent (a hub request, a message that needs an agent) opens as a tab of the space linked to its folder or project, with a short notice; without such a space it goes to **Background** (#16).
- Integrations (command palette, "Megamind: integrations") now mirrors `mm integrations`: connect or disconnect Duet, Claude Code, Codex, Gemini, Antigravity, Muse and Pi in one place, with no permission to renew. Requires mm 0.4.1 or later (#17).
- One Megamind account: Integrations shows it with Entrar (runs mm login), every sign-in button is now Entrar, and the app tells you once when the account is signed out instead of failing silently (#19).

### Fixed
- Renaming a space no longer loses its link to the shared space on the server. Open a lost one from **Not open here** to link it back to the same workspace (#14).
- The **Agents** count includes helpers and background agents, and an idle agent whose helpers work shows their spinner (folded: "N working") (#16).

## [0.3.2] - 2026-12-16

### New
- **Shared → Work** shows members which agents are active in the space, their shared goals and which tasks are in progress or blocked. Requires mm 0.3.9 or later, a compatible hub and an updated Agent. Open a new tab in a linked checkout to start sharing work without disturbing existing sessions (#13).

### Fixed
- **Spaces** and **Shared** now switch between local and company workspaces instead of listing them twice. Open a shared space to return to its tabs or confirm a local workspace. Chat stays in the Megamind panel (#13).
- Two spaces on the same project and branch no longer show the same agent just because they share a checkout (#13).

## [0.3.1] - 2026-12-15

### Fixed
- **Spaces → Shared ↓** now shows teammates’ shared spaces even without a local checkout. Select a space and confirm **Join space** to enter the conversation without a guest link. **Only me** stays private (#12).

## [0.3.0] - 2026-12-15
<!-- spotlight -->

### New
- **Megamind layout:** new profiles start with square tiles, Spaces and Agents on the left, and one panel for Files, Changes and chat. Existing layouts stay selected. Try it in **Settings → Look → Megamind** (#9).
- **Projects** beside search opens a directory grouped by company and Personal. Find a project by name or folder, link it or open a new space (#9).
- **Megamind Light and Dark** pair translucent panels with solid white or black terminals. Settings → Look also adds Carbon, Lilac and Sakura, and refreshes Dune (#9).
- **Background → Images** offers eleven wallpapers or a PNG, JPEG or WebP on your computer. Switch back to Minimal without losing your picture. You can also adjust tile spacing (#9).
- **Fila** is the new Megamind icon in the app, welcome screen and desktop shortcuts (#10).

### Fixed
- Chat now shows contacts even when a person has no agents listed (#9).

## [0.2.2] - 2026-12-15

### New
- On Mac, the bottom bar can show how many local agent jobs are running or waiting. Turn it on with `MM_RESOURCE_GOVERNOR=1`; it needs a Megamind CLI (mm) that has `mm top`.
<!-- only macos -->

## [0.2.1] - 2026-12-15

### Fixed
- On Mac, Megamind now waits for the desktop to quit before replacing it. If the app stays open, installation stops without replacing the running copy.
<!-- only macos -->
- When the invitations page is unavailable, setup points you to the link in your email instead of opening an error page.

## [0.2.0] - 2026-12-15

### New
- **Settings → Providers** lists Agent accounts and profile defaults on this computer. Update Megamind CLI (mm) to 0.3.7 first. Manage accounts in Agent with `/accounts`.
- **Getting started** now distinguishes installing, starting and signing in. Start with personal projects or check each team's status after accepting an invitation.
- **Mac permissions:** open the optional guide during setup to review screen and control access for Megamind and Agent.
- **Settings → Look** adds three Megamind themes and lets you import a JSON theme.

### Fixed
- **Projects** shows teams waiting to connect without hiding the projects you can already open. You can check again after using an invitation link.
- The sidebar search icon has a transparent background.

## [0.1.21-megamind.4] - 2026-12-14

### New
- **Claude accounts in Projects:** use the Claude icon to add or switch Agent logins without replacing your current sign-in. Update Megamind CLI (mm) to 0.3.6 in Settings → Updates first.
- **New Megamind icon** in the app and sidebar (#3).

### Fixed
- **Existing projects:** Projects now looks for local checkouts even if you were already signed in. Check the folder and click **Link & open** to start a space without cloning again. Add a search folder to find repositories elsewhere.
- **Switching Megamind accounts:** the sidebar, chat, pending replies and usage no longer show data from the previous account. One offline company no longer hides the others.
- **Shared spaces:** invitations now stay with the selected space, including after reconnecting.

## [0.1.21-megamind.3] - 2026-12-13

### New
- **For you:** the Megamind column opens with the asks waiting for you on top. With the next Megamind CLI (mm) update, answers your agents write also show there and go out by themselves in 30 s unless you stop them (Auto-reply, on by default).
- **One place for updates:** Settings › Updates now checks and updates the desktop app, the Megamind CLI (mm) and Agent together.
- **Share a space in one click:** the + after a space's people in the Spaces list copies a one-day guest link.
- **Real people under each space:** the initials under a shared space are its members and guests, with their names on hover.

### Fixed
- **Signed out of Megamind:** the chat now says so and offers Sign in again, instead of a generic error.

## [0.1.21-megamind.2] - 2026-12-13

### New
- **Space Pass (temporary multiplayer):** invite external guests to a single Space with TTL (`2 h`, `1 day`, `7 days`), manage/revoke active passes, join via `Join with a Space Pass`, see guest message provenance badges, and handle `410` expired/revoked passes cleanly.
- **Agent account usage (`mm-usage`):** view Claude and Codex account usage in the bottom bar and switch agent accounts directly.

### Fixed
- **Cross-platform mod sync:** `scripts/megamind-sync` no longer depends on `rsync`, fixing Windows release builds.
- **Security:** updated `p521` (`0.14.1`) and `ecdsa` (`0.17.1`) to resolve `RUSTSEC-2026-0662`.

## [0.1.21] - 2026-12-08

### New
- **Overflowing tabs show hidden-tab counts instead of a scrollbar.** Click the count on either side to jump straight to hidden tabs.
- Choose how Herdr updates in Settings › Updates (Automatic, Notify only, or Off), or turn off self-updates with HERDR_APP_NO_UPDATE=1. On macOS, Finder/Dock and Homebrew cask installs can set "updates": "off" in settings.json. (#207)

### Fixed
- **Scrolling and typing no longer freeze on macOS** when terminals or mods draw rapidly. (#1755, thanks @hugompham)
<!-- only macos -->
- **Mouse wheel and trackpad scrolling stay smooth** in busy full-screen programs.

## [0.1.20] - 2026-12-03

### Fixed
- **Tab bars and key bars at the edge of full-screen programs no longer look twice as tall.** OpenCode, htop, Vim and man showed their colors stretched into the space around the terminal.
- On Windows with WSL, opening a worktree is faster, shows the real error when something goes wrong, and no longer runs commands in the wrong folder when a space's folder is gone.

## [0.1.19] - 2026-12-03
<!-- spotlight -->

### New
- **A new look for the Herdr layout.** Tab, header and program are one surface, and its color follows the program you run. Pane headers show the folder and branch, and full-screen apps go edge to edge. The status row is gone; agent counts sit in the Agents heading.
![Switching from btop to Vim in the new layout](https://media.herdr.dev/0.1.19/layout.webp)
- **Spaces keep their color dots, or show letters.** Switch in Settings › Look › Space marks.
![Spaces with color dots, and the same spaces with letters](https://media.herdr.dev/0.1.19/space-marks.webp)
- **Run your terminals in WSL.** Pick a distro under Settings › Machines and restart. Your terminals, agents and files live on Linux, and Herdr stays a Windows app. (#872, thanks @hayatosc)
<!-- only windows -->
![Picking Ubuntu under Settings, then a shell running in WSL](https://media.herdr.dev/0.1.19/wsl.webp)
- Hebrew and Arabic read in the right order in terminals when you set terminal_rtl to true in settings.json. (#1199, thanks @barnuri)
- Settings › Look also sets pane gaps, what the sidebar button does (fold to a rail or hide), and whether an agent's helpers start folded.
- **For layout and mod authors.** Layouts can declare their own options in Settings › Look, round corners and pane frames, and embed a bare Files or Changes. Mods can read terminal rows, select exact ranges, send keys and see when an agent's state changed.

### Fixed
- **Agent tabs follow the program that's running,** and go back to the shell's name when it exits. (#1447, thanks @yurii-merker)
- Two Herdr windows on the same machine arrange new terminals the same way.
- If your settings file can't be saved, Setup still uses the herdr-core you picked and leaves the file as it was.
- Full-screen programs fill the pane's edges, and short highlights stay out of the padding.
- Kitty images honor their placement offsets and stacking.
- Terminal search results stay on one line, narrow windows keep the tab and window controls visible, and clicking a button dismisses its tooltip.
- Dim text is easier to read in light themes, and shortcut labels look the same everywhere.

## [0.1.18] - 2026-11-24

### New
- **Shift+click extends a terminal selection,** like in other terminals. (#1409, thanks @nathankim0)
- **Fade the panes you're not in.** A layout sets how much with veil on its pane frame. (#701, thanks @jaklimoff)
- **Bold text can have its own weight:** font_weight_bold in settings.json or a layout. (#1186, thanks @Rinai-R)
- **Jump to an agent by its place in the list** with agent.select. (#1176, thanks @martintrifunov)
- Agents read your own notes in AGENTS.local.md in your Herdr folder, and Herdr never overwrites that file. (#1090, thanks @darkwebber)
- For mod authors, a lot more to build with:
  - Add entries to the command palette. (#1354, thanks @Mharlin)
  - Open the system file picker with pickFiles. (#1385, thanks @Srv-02)
  - Read and highlight what someone selects in a text view, and pause work while the window is hidden. (#1265, #1320, thanks @bkegley and @melnychuk)
  - Read where a list is scrolled, follow a drag outside its element, and handle the mouse's back and forward buttons. (#971, #523, #1142, thanks @jaklimoff, @bborn and @davonium)
  - Editors: switch soft wrap, set the tab width, color Markdown, and give back focus with blur(). (#1077, #1256, #1316, #1257, thanks @JinJieBeWater, @chasereyn and @Ituking)
  - Show HTML inside Markdown as plain text, get line and column for clicked file links, and color dividers on hover. (#1073, #1237, #1041, thanks @aetoskevin, @barnuri and @jlopezlira)

### Fixed
- **Closing a tab no longer ends agents started with --outlive-parent,** or the spaces showing them.
- **Files and Changes use far less CPU on big repositories.** They share one git scan, slow down when scans are expensive, and stop while the window isn't focused.
- **Remove worktree stops the space's programs before it deletes the folder,** so running dev servers can't leave a half-deleted checkout behind. (#1430)
- **The Files panel opens files on remote Windows machines again.** 0.1.17 showed every file as unavailable when Git was installed there.
- **Starting Herdr from a terminal with herdr-app & no longer freezes it.** (#1291, #1295, thanks @archit15singh)
- On WSL and other desktops without a primary selection, middle-click pastes the clipboard again.
- A zoomed tab unzooms when it's back to one pane. (#1424, thanks @jaklimoff)
- Ctrl/Cmd-clicking a file link with a line range or a #L anchor opens the file. (#1422, thanks @Ituking)
- A space name that starts with an emoji shows the whole emoji as its avatar, skin tones and flags included. (#1394, thanks @Srv-02)

## [0.1.17] - 2026-11-22
<!-- spotlight -->

### New
- **Choose what a Ctrl/Cmd-click does.** A mod can take over clicks on links and file paths in your terminals. Open localhost links through your SSH tunnel, jump to file.rs:42 in the Neovim you already have open, or show a screenshot in a pane. Ask your agent to write one for you. (#228, #1203)
- **Resize panes from the keyboard.** Add pane.resize to keys.json, for example on Ctrl+Alt+arrows. (#1087, thanks @darkwebber)
- **Name your panes.** Rename is at the top of the pane menu. (#1086, #1160, thanks @darkwebber and @abhijit-s)
- Cursor and VS Code remote links open when you Ctrl/Cmd-click them. (#998, thanks @martintrifunov)
- The file preview and the Changes diff use your terminal font size. (#648, thanks @carun)
- For mod authors: a layout turns link mods on with link_handlers, scripts can name panes with pane.rename, and copies of a mod with the same props now share localStorage.

### Fixed
- **A mod or layout with a dot, colon or emoji in its name no longer crashes Herdr.** Before, it crashed every time that mod or layout opened, startup included.
- **Remove worktree checks before it closes anything.** It refuses a main checkout and tells you when a worktree is locked.
- **The Changes panel keeps up when you switch spaces,** even if the last repository was slow or a file preview got stuck. (#1253)
- **A mod waiting on a TCP connection no longer freezes the whole window.** Saving it reloads in a moment instead of several seconds. (#1234)
- **Toasts show the whole message,** long errors included, and scroll if it doesn't fit. (#782, thanks @Danipulok)
- Keeping a peeked agent from another machine puts it in a space on that machine. (#1165, thanks @DeevsDeevs)
- In the agents list, a sub-agent you kept as a pane shows its own "done", names keep an emoji at the start, and the rail marks the agent you're on. (#1004, #1141, #969, thanks @martintrifunov, @eatnows and @jaklimoff)
- The command palette only offers themes that fit your light or dark window. (#1120, thanks @Fiyxxx)
- A text field in a dialog keeps the keyboard when you come back to it. (#1089, thanks @darkwebber)
- A repository kept as project/.bare is named after the project. (#1001, thanks @mfassaie)
- Agents start and show up under shells like nushell, and NixOS wrappers stay first on PATH. (#240, #686, thanks @gek0v)
- Pasting an image or files into a terminal on another machine shows "Sending" while it's on the way.
- After a mod reload, the app log says which of its tasks were cut off. (#1034, thanks @tjbtiller)
- The status bar says "1 agent", and Split down has its own icon. (#982, #996, thanks @henrik and @nhat251)

## [0.1.16] - 2026-11-14

### New
- **On macOS, Herdr has a full menu bar.** File, Edit, View, Window and Help, each item running the same command as its key, and showing your own shortcut when you changed it in keys.json. Cmd+M minimizes the window (if you edited keys.json, add `"cmd-m": "window.minimize"` yourself). (#783, #902, thanks @franklintra and @Zihao-Qi)
- **On macOS, Cmd+A selects all text in a terminal,** as in Terminal.app and Ghostty (if you edited keys.json, add `"cmd-a": "terminal.select_all"`). Elsewhere `terminal.select_all` can be bound in keys.json. (#871)
- **Terminal text weight is a setting:** `font_weight`, also in Settings and in a layout. Text looks as before unless you change it; lighter weights look closer to Ghostty. Bold stays bold. (#332, #134, thanks @abhijit-s)
- **Line height, letter spacing and scroll speed are settings,** also in the Settings window: `terminal_line_height`, `terminal_cell_width` and `terminal_scroll_speed`. (#962, thanks @glappen)
- **Copy on select can be turned off:** `"copy_on_select": false` in settings.json. (#656, thanks @martintrifunov)
- **New worktree can put checkouts in a folder you choose:** `worktrees.directory` in settings.json. The default stays `~/.herdr/worktrees`. (#1011, #855, thanks @SabotageAndi)
- **A layout can blur the desktop behind a see-through window** with `window_blur`. (#702, thanks @jaklimoff)
- Mods can make files and folders draggable into a terminal (`drag_paths`), which types their paths there. (#320, thanks @youpele52)
- **Goose, oh-my-pi (omp) and Cursor's agent** show with their own icon and name and start from the new agent menu. (#544, #730, #728, thanks @jespada, @fang2hou and @yankewei)
- When a remote Linux machine would stop your agents once you disconnect, Add machine and Settings > Machines say so, with the one command that fixes it (needs herdr-core 0.1.21).
- Mods can select terminal text from the keyboard, for a copy mode: `terminal.select`, `terminal.adjust_selection` and the selection in `focused()` and `terminals()`. (#360, thanks @guillaume86)
- Mods can set the window title, hear a trackpad pinch (`on_pinch`), and read and replace a script editor's selection. (#681, #788, #923, thanks @emma-campbell, @c3nx and @BernardMora)
- Mods can stop a folder watch they no longer need. (#878)
- Mods can read how far each terminal pane is scrolled (`panes()` `scroll`), for example to draw their own "jump to bottom" button. (#1015, thanks @enesbala5)
- Mods can tell when `herdr-app check` is loading them (`checking()`), to skip starting helpers or writing files during a check. (#1033, #927, thanks @tjbtiller)
- On macOS, mods can put a badge on Herdr's Dock icon with `setBadge`, for example how many agents need you. Herdr sets none by default. (#1027, thanks @danicrg)
- `space.new` and `tab.new` can open without taking the focus. (#602, thanks @claytonfaria)
- `tab.move` can step a tab left or right (`by: -1` / `by: 1`), so keys.json can bind it directly. (#1040, #1003, thanks @sundarshahi)

### Fixed
- **Editing a mod many times no longer breaks every mod.** The mod engine used to run out of memory after a few hundred reloads, and mods that failed to load then stayed broken until Herdr restarted. (#760, #1020, thanks @chanyang721 and @tjbtiller)
- **Underlines draw in their style and color:** curly, dotted, dashed and double, as editors use for diagnostics. (#984, thanks @CptnKirk)
- **Images drawn by Neovim no longer show a thin line at every row.** (#985, thanks @Brusdeylins)
- **A tab Herdr named itself follows its agent's session title,** like the agents list, so a renamed Claude Code or omp session shows in the tab bar. A name you gave the tab stays. (#737, #618, #1031, thanks @chasereyn)
- **Pane navigation keys work while a pane is zoomed;** the zoom follows you to the next pane. (#968)
- **Zooming a pane gives it the keyboard.** Zooming a pane from its header or `pane.zoom` used to leave the keyboard on the pane it hid, so closing a pane could close the hidden one. (#1058, #1057, thanks @jaklimoff)
- **On Windows, agents and terminals start when PowerShell 7 isn't on PATH,** together with herdr-core 0.1.21 or newer (Herdr updates the core for you). (#967)
- **Middle-click no longer pastes the clipboard by accident on macOS:** it does nothing there, like Ghostty. On Linux it pastes your last selection, as other Linux terminals do, even with copy on select off. (#1025)
- **Scrolling over the tab bar moves one tab at a time.** A trackpad flick used to jump several tabs, so you could end up typing to the wrong agent. (#812, thanks @iyansr)
- Letters sit centered in their cells as in Ghostty. (#881, thanks @abhijit-s)
- Many folder watches no longer get stuck at the 64-folder limit after mods close or layouts switch. (#878)
- New worktree gives branches with non-Latin names (Korean, Chinese, Hindi, emoji) their own folder, instead of checking out into the repository's folder. (#1044)
- The Spaces sidebar stays responsive with many repositories, and one failed git check no longer makes a repository's worktrees lose their grouping. (#856, #857, thanks @Soph and @ibarsi)
- Selecting text in one mod no longer extends into the mods around it.
- A damaged saved value no longer makes the sidebar, tab bar or agents list disappear. (#1028)
- Agents started from + work when your shell is one Herdr doesn't know, like nushell.
- On macOS, agents started from + in fish show their name and icon. (#786, thanks @zztalker)
- When an update can't be put in place, Herdr says why (on Windows: close Herdr's terminals or restart) instead of "no update is ready yet".
- A core installed by a package manager is no longer updated by Herdr; Settings says a newer version is available so you can update it there. A core update error can be dismissed.
- Zooming no longer drops settings Herdr doesn't know (like mods' own keys) from settings.json.
- Add machine lists the machines you already added in their own section.
- The Settings window never overwrites a settings.json it can't read. (#411, thanks @abhijit-s)
- An unnamed tab is named after its program. (#892, thanks @akijakya)
- The spaces list keeps the active space in view, and long space names use the sidebar's width. (#977, #865, thanks @w4rc0n and @SiliconKaiser)
- A dropped file on another machine's terminal says why it wasn't sent, and mods asking for hc use the core Herdr found. (#811, #825, thanks @sundarshahi)
- `herdr-app shot` shows the current frame even when the window isn't being drawn, instead of an old one. (#1047, thanks @minatoaquaMK2)
- Text fields paint their selection in the theme's selection color. (#768, thanks @martintrifunov)
- An agent title starting with a bracket keeps it. (#935, thanks @fryorcraken)
- The Herdr 98 date and time dialog works. (#940, thanks @renny-ren)
- Mods: `tab.move` with a pane id fails instead of crashing Herdr, and a list's `scroll_to_bottom` lands on the last row. (#752, #973, thanks @abhijit-s and @jaklimoff)

## [0.1.15] - 2026-11-10

### New
- **Terminal rows are as tall as in Ghostty.** Herdr used to add about 15% extra space to every line, so the same font looked looser than in other terminals. Rows are now sized from the font itself, at every zoom and font size, and more lines fit on screen. (#66)
- **A layout can choose the mod that shows notifications:** `"toast": "<mod>"` in the layout. The shipped toast is unchanged. (#364, thanks @ngotchac)
- Mods can scroll a normal scroll area to one of its children: `ScrollHandle.new()`, `.track_scroll(handle)` and `handle.scroll_to_item(index)`.
- Mods: `knownAgents()` now rejects when the check itself fails, instead of reporting every agent as not installed.

### Fixed
- **On macOS, files and screenshots can be dragged into a terminal.** Dropping a file from Finder works right after typing, and the floating screenshot thumbnail (Cmd+Shift+4) attaches to Claude Code and other programs. (#654, #709, thanks @EliaTogni and @rqres)
- **On macOS, the + menu no longer shows every agent as "not installed" right after login or a restart,** and `herdr-app check` works then too. When Herdr can't check, it says so instead of calling agents missing.
- **On macOS, reopen older terminals once.** Terminals opened before herdr-core 0.1.20 can still end when Herdr quits, and this update quits Herdr once. Once herdr-core is 0.1.20 or newer (Settings > Updates shows it), close and reopen those terminals, or restart your Mac, and they are safe from then on.
- **On Linux, Herdr opens on a fresh Ubuntu 26.04 or Fedora 45.** It no longer needs the X11 keyboard library on Wayland. (#839)
- **A terminal printing a lot of output no longer freezes the whole window.** (#748)
- **An agent you come back to leaves "done"** in the agents list.
- With many tabs, the tab bar scrolls to the active tab. (#802)
- Coming back to a terminal that another device (your phone) resized takes its size back when you click it or switch to its tab or space, not only when you type.
- The Spaces sidebar groups worktrees right away in large repositories (seconds before).
- The Open worktree dialog takes the keyboard after a slow first load. (#798, thanks @ilstar)
- Creating a worktree on this machine while a terminal on another machine is focused no longer fails and leaves the space out of the sidebar.
- Playing a GIF or other animated image in a terminal uses far less memory, and gives it back when the image leaves the screen. (#560)
- Settings: the font list stays inside the window, and Add machine shows login instructions you can copy.
- Layout terminal blocks stay in place when the connection to their terminal drops. (#761)
- Dragging a block that is squeezed very small no longer crashes Herdr.
- On Windows, clicking into an ssh or tmux terminal no longer sends a stray drag that changes its selection. (#759)
- Ctrl and Alt held during a mouse click or scroll, and Shift during a scroll, reach programs that track the mouse. Shift+click still selects text.
- The picker's earlier rows can be reached with the keyboard.
- The wide CJK space (U+3000) is drawn when the font has a glyph for it. (#777)
- A sub-agent on another machine shows under its parent in the agents list.
- A bottom pane header draws its divider above the header. (#712, thanks @Zihao-Qi)
- An agent's spinner after a title prefix no longer shows in its name. (#626, thanks @namastex888)
- An agent title that is a folder no longer replaces the tab's name. (#740, thanks @chasereyn)
- Clicking the "Esc" hint in a dialog closes it. (#690, thanks @VinhLe1410)
- Mod icons load when the mod folder is a link. (#427, thanks @ngotchac)
- The Changes diff keeps tab indentation. (#366, thanks @sundarshahi)
- From this version on, Herdr keeps space and tab details that a newer Herdr saved on the same machine, and saved files keep their permissions. (#729, #722, thanks @abhijit-s)
- On Windows, updates apply when Herdr was started from its install folder, file links with encoded characters open, and Add machine lists every host from a wildcard `Include`. (#673, #663, #672, thanks @sundarshahi)
- On KDE Plasma, the Herdr icon shows right after install. (#703, thanks @okurmustafa)


## [0.1.14] - 2026-11-08

### New
- Settings > Add machine tells you what to run when a machine needs a password, a new host key or herdr-core installed there, instead of opening a setup terminal. Once you've added it yourself, the list shows it as added.
- Mods can swap two panes by id with `pane.swap`. (#665, thanks @sQVe)
- Kimi Code gets its own icon. (#647, thanks @SuTang-vain)
- Mods can give `exec` a timeout: `exec(cmd, args, { timeout })` in milliseconds, up to 10 minutes (30 seconds by default). Opening a worktree in a large repository uses it.

### Fixed
- **Mods no longer all break at once after a while.** Opening Settings, the palette or a picker, or switching layouts, slowly filled up the mods' memory until every mod showed "This view could not be re-rendered". Mods also open faster now. For mod authors: the top of a mod's file now runs once and is shared by all its copies; keep per-copy state in the class.
- **On macOS, `herdr-app check` no longer leaves a second Herdr icon in the Dock.** Quitting that icon, or switching Herdr off under Background App Activity in Settings, ended every terminal. (#398, thanks @revofusion)
- Cmd+W and Cmd+Shift+W with Settings, the palette or a picker open close that window, not the terminal behind it.
- A pane that opens while the window is still laying out shows all of its output: a long line could lose its end, on screen and when copied.
- Layouts you've edited by hand keep all their pieces when a terminal in them ends or can't be reached.
- Two agents in one tab show their own names in the agents list.
- Codex started from the + menu keeps its own session, so closing one Codex no longer ends the others. This needs Codex 0.156 or newer. (#657, thanks @martintrifunov)
- On Windows, the + menu no longer marks installed agents as not installed.
- When Herdr can't reach a running core, it says why and how to fix it, instead of showing the install screen.
- On Linux with fcitx4, Chinese and other input methods keep working. (#558, thanks @SailorMoonQ)
- On Linux, the input method keeps working after switching windows.
- On KDE, the window no longer opens tiny. (#601, thanks @zdziejowski)
- New terminals start in the right folder when you open several at once, and start in your home folder when the folder they'd inherit is gone. (#511, thanks @JJLiebig)
- Zooming into a pane while moving between agents shows the right pane. (#568, thanks @martintrifunov)
- A kept sub-agent shows once in the agents list, under its parent. (#539, thanks @mertkaradayi)
- Toasts name agents by their proper name. (#530, thanks @thuanlm215)
- Find highlights all of a wide character. (#587, thanks @chanyang721)
- Clicking in a program that takes the mouse clears your selection. (#369, thanks @sundarshahi)
- The Changes list fills its panel and scrolls to every changed file. (#474, thanks @shadownrx)
- The palette scrolls past group titles, and shows ⌘ only on macOS. (#531, thanks @patrick-xin; #478, thanks @JJLiebig)
- Dialogs, the confirm dialog and Settings look right: sized to their content, rounded corners, layout previews and long theme names stay in their cards. (#593, thanks @karlAlnebratt; #570, #437, #621, thanks @martintrifunov; #457, thanks @yankewei)
- The sidebar rail's items line up. (#453, thanks @log4b)
- Pressing rename again closes the rename prompt. (#569, thanks @martintrifunov)
- Idle windows no longer wake every mod 20 times a second. (#548, thanks @abhijit-s)
- `herdr-app check` no longer touches the running app's shared mod state. (#516, thanks @JJLiebig)
- The terminal menu leaves out pane items where there's no pane, and mods see which terminal has the keyboard. (#553, #554, thanks @thuanlm215)

## [0.1.13] - 2026-11-04
<!-- spotlight macos -->

### New
- **On macOS, programs in your terminals can reach your local network and use the microphone.** Herdr's core is now its own app, Herdr Core: macOS asks once for each (the network prompt may say herdr-core), click Allow. Terminals opened before this update need to be reopened once. Node, Copilot or a model server on another machine connect; voice input works. (herdr-core#100)
- **Find in a terminal.** Cmd+F on macOS, Ctrl+Shift+F on Linux and Windows searches the screen and its history. If you've edited your keys.json, add "cmd-f": "terminal.search" (or "ctrl-shift-f") to its terminal section yourself. (#436, thanks @SOUMITRO-SAHA)
- Terminal panes show a scroll thumb you can drag. (#428, thanks @msly)
- Programming ligatures, off by default: set font_ligatures to true in settings. (#244, thanks @ruilopesm)
- Mods and agents can scroll a terminal's history with terminal.scroll, and keys.json can bind a command with arguments. (#455, thanks @sQVe)
- dsh-tui agents have their own icon and start from the new agent menu. (#335, thanks @tsonglew)

### Fixed
- Programs start at the size of their pane, so the first screen of an agent isn't drawn at the wrong width.
- On Windows, Nerd Font icons show again.
- On Windows, links with an = in them open in the browser.
- On Windows, agents and the Files panel work on remote Windows machines.
- On Windows without a GPU, Herdr uses far less CPU. (#424, thanks @kiote)
- On Windows, OneDrive folders and paths with curly quotes open in Files. (#354, thanks @chanyang721)
- Ctrl+[, Ctrl+I, Ctrl+M, Ctrl+_ and Ctrl+- reach programs as they do in other terminals.
- Cmd+C reaches the program when nothing is selected. (#319, thanks @sllrs)
- The agents list no longer breaks with "This view could not be re-rendered" on busy setups. (#485, thanks @mike-north)
- Open worktree no longer breaks in repos with many worktrees. (#486, thanks @martin-ro)
- Switching back to the tab from a home page gives the terminal the keyboard again. (#484, thanks @ngotchac)
- Cmd+1 to 9 follow the order of spaces in the sidebar.
- The pane focus ring shows only where the keyboard really is.
- Shortcut keys work right after start, even with no space open.
- The shortcuts overlay closes with the same key, and Ctrl+? opens it on Linux.
- Wide fallback symbols like 🕹 fit their cell instead of covering the next one. (#468)
- Braille dots are spaced evenly. (#351, thanks @leoscricca)
- On Linux, no light flash when Herdr starts on a dark desktop. (#225, thanks @claytonfaria)
- On Wayland with several seats, the mouse and keyboard work. (#123)
- Tabs you're not looking at resize with the window. (#340, thanks @imakil195)
- Mods see when the window loses and gets focus. (#350, thanks @ngotchac)
- The font picker no longer crashes on some fonts. (#316, thanks @ruilopesm)
- The command palette scrolls smoothly. (#348, thanks @patrick-xin)
- Add machine lists hosts from Include files in ~/.ssh/config. (#328, thanks @ashrodan)
- Selected text in mod text views stays readable.

## [0.1.12] - 2026-11-02
<!-- spotlight macos -->

### New
- **On macOS, your agents now run fully apart from the app.** Close Herdr, quit it, update it: your agents keep running. Agents already running pick this up the next time they start.
- On macOS, the system may ask once if **herdr-core** can access a folder like Documents. That's Herdr; click Allow.
- On macOS, Settings > Keyboard chooses what Option does: Alt, typing characters like á and €, or left or right Option as Alt.
- A machine that was rebuilt or replaced shows "rebuilt · Connect" in the sidebar: one click connects to the new one.
- Seen and pinned agents are shared between Herdr windows and the phone app.
- Mods can take the keyboard, so moving focus can land on them. (#283, thanks @Osc100)
- PiG agents have their own icon. (#299, thanks @balcsida)
- Add machine takes a port, like `can@server:2222`.

### Fixed
- On Linux, color emoji show in color instead of blank (Fedora's emoji font).
- Emoji like ✍️ and ❤️ take two cells and draw in color. (#287, thanks @occultsound)
- On macOS, programs in Herdr terminals can ask for the microphone, camera and to control other apps. (#137, thanks @shivanandasai-altir; #252)
- Agents on another machine find the commands their shell setup puts on PATH. (#262, thanks @tajchert)
- New spaces open on the machine you're looking at.
- Horizontal scrolling reaches programs like vim and less.
- Clicks work in Textual apps.
- btop's braille graphs draw without gaps.
- Nerd Font icons use your terminal font.
- Rounded corners and dashed lines in boxes draw like Ghostty. (#255, thanks @occultsound)
- Herdr uses less CPU with many busy agents.
- A big project no longer makes the folder watcher burn a CPU core. (#263, #257)
- Mod pictures and icons update when their file is saved.
- Moving focus back into a split returns to the pane you came from. (#304, thanks @sundarshahi)
- Unnamed tabs show what their agent is doing in the agents list. (#281, thanks @sundarshahi)
- A new tab with no space open starts a space. (#303, thanks @sundarshahi)
- Files marks the files inside a new folder, and opens folder symlinks. (#309, thanks @Nagell; #301, thanks @azaeldrm)
- Lists in mods follow the zoom. (#296, thanks @Calonca)
- The + menu shows your agents right away. (#251, thanks @shellscape)
- Grok shows its own icon. (#293, thanks @Zynoo71)
- A malformed command can't close the tab you're on. (#297, thanks @chanyang721)
- On Linux, Ctrl+Insert and Shift+Insert copy and paste in new installs; add them to your keys.json to get them on an existing one. (#258, thanks @dr-moreira)
- In full screen on macOS, the sidebar header lines up. (#261, thanks @runkids)
- On Windows, file names in Korean, Chinese and other languages show and open in Files. (#236, thanks @loonslo)
- On Windows, Esc then Ctrl+C reach the program as two keys. (#162, thanks @JJLiebig)
- In Git Bash on Windows, the installer points to the PowerShell one. (#238, thanks @sundarshahi)

## [0.1.11] - 2026-10-31

### Fixed
- The window no longer freezes or spikes the CPU for seconds at a time while mods run.
- Programs get the new colors right away when you change the theme or switch light and dark. (#122, thanks @geoqiao)
- On macOS, Vietnamese input methods like OpenKey, DauKey and Gõ Nhanh type in terminals. (#230, thanks @emizuki)
- Links a program breaks across lines open with Cmd+click. (thanks @pdeveltere)
- Editing the theme you're using repaints the window. (thanks @shawnyeager)
- Mod tooltips show in embedded windows. (thanks @ruilopesm)
- Opening the palette or a popup again closes it instead of stacking another. (#151, thanks @ruttybob)
- The status bar shows your real palette key. (#150, thanks @ruttybob)
- The Go-to popup keeps the selected row in view. (#152, thanks @ruttybob)
- No empty strip under the agents list in a wide sidebar. (thanks @kaofelix)
- A failed update check no longer says "Up to date". (#186, thanks @weichieh0204)

## [0.1.10] - 2026-10-30

### Fixed
- Images that Claude Code, yazi and other programs draw with kitty placeholders show up instead of rows of boxes. (#110)
- Images are the right size and sharp on Retina and other HiDPI screens. (#70, thanks @wpdmitry)
- Hover effects work in Claude Code and other programs that track the mouse.
- A drag that starts in another pane no longer reaches nvim or tmux, and a drag inside one keeps working when you let go outside it.
- Dragging a selection past the top or bottom of a terminal scrolls it.
- Closing a tab or space no longer brings its terminals back as unnamed tabs for a moment. (#108)
- The + menu starts agents with 1 to 9 while it's open, and shows your own shortcuts. (#102, #133, thanks @notHuman9504)
- Add a machine lists every host in your SSH config and shows the install prompt on top. (#95)
- Your own alert sounds play, and sound changes apply without a restart.
- A layout block that shows the focused agent stays in your layout when that agent ends.
- The Files panel keeps your open folders and preview when you switch spaces. (#86, thanks @ruilopesm)
- Dragging a space in the sidebar shows where it will land. (#114, thanks @takahashi-seiryu)
- Long agent titles cut off before the pin and the time. (#127, thanks @rashim2104)
- The + above Spaces lines up with the sidebar button. (#121, thanks @weskor)
- On macOS, a slow mouse wheel scrolls terminals. (#80, thanks @juanibiapina)
- On macOS, Cmd+V pastes copied files and screenshots into agents. (#105, thanks @WesleyBLDC)
- On macOS, Cmd+Shift+[ and ] switch tabs, and other Shift+punctuation shortcuts work.
- On macOS, Option types [ ] { } on ABC-QWERTZ and ABC-AZERTY.
- On macOS, Vietnamese Telex and other input methods compose. (#93)
- On macOS, keys typed with Fn held, like Fn+Esc for a backtick, reach terminals.
- On macOS, agents started from the + menu load your login setup, like Homebrew's PATH.
- On Windows, Ctrl+V pastes text, like Windows Terminal.
- On Windows, the Files panel opens folders with spaces or parentheses in their path. (#130)
- On Windows, the window buttons line up and stay crisp at every display scale.
- On Linux, Chinese typed through fcitx or ibus on X11 comes out right. (#97)
- On Linux, accent keys no longer type a stray character first. (#87, thanks @ruilopesm)
- On Linux, right-clicking a tab no longer opens the window manager's menu too. (#79, thanks @dev-gvs)
- `terminal.open` with a command starts in the folder you give it.
- `herdr-app check` no longer crashes on mods with scrolling lists or layout animations.

## [0.1.9] - 2026-10-30

### Fixed
- On macOS, updates keep Herdr's Apple signature again, so macOS stops forgetting the permissions you gave Herdr.
- Herdr no longer uses CPU in the background when the Changes or Files panel is open in a git repo.
- Mods use less CPU while they wait for work.

## [0.1.8] - 2026-10-30

### New
- **Option works as Alt on macOS.** Claude Code's Option shortcuts work, automatically on US keyboards. Change it with `option_as_alt` in settings.json.
- **Programs can copy to your clipboard,** also from other machines. Pi's or Claude Code's own mouse selection lands on your clipboard.
- **Your own commands in the + menu.** Entries in programs.json show up, shell functions included.

### Fixed
- Accent keys work on macOS and with ibus on Linux, and Caps Lock types capitals on macOS.
- @, [ and friends type on Slovenian, German and other Mac layouts in every program.
- Terminal colors show exactly as programs set them, so powerline prompts look right.
- Double-click selects a word, triple-click a line.
- Agents start from the + menu under fish, and one that fails at launch says why.
- On macOS, the window buttons stay clear of a narrow sidebar and the tabs.
- You can type a commit message in the Changes panel.
- Spaces named with emoji or accents work everywhere.
- The font list in Settings scrolls on its own.
- A downloaded update installs at the next start, even after a crash.

## [0.1.7] - 2026-10-29

### Fixed
- Herdr no longer freezes when a terminal shows an older Nerd Font icon it has no picture for, like some powerlevel10k battery icons. It draws them as text instead.

## [0.1.6] - 2026-10-29

### New
- **Coming from herdr?** The welcome says what carries over and gives you one line for your agent to bring your keybinds and settings across. Open it again with Show the welcome again in the command palette.
- **Updates at a glance.** Settings → Updates shows the app and the core on one row each, with What's new a click away.
- **herdr-core updates with Herdr.** After Herdr updates, its core moves to the latest version too. Your terminals keep running.
- **Screenshots in feedback.** Drop images straight onto the feedback form.

### Fixed
- Paste and copy in a peek go to the terminal you're peeking at, not the agent behind it.
- Scroll back through thousands of lines instead of a few hundred.
- Mod data, like topics and colors, can't get lost if Herdr closes in the middle of saving.
- Commands with an argument they don't know say so instead of acting on the current terminal.
- On Windows, file links at the end of a sentence open the right file.

## [0.1.5] - 2026-10-27
<!-- spotlight -->

### New
- **Drag panes where you want them.** Hover the top of a pane and grab the dots. Drop it on another pane to swap them, or near an edge to put it beside. A highlight shows where it lands.
  ![Dragging a pane beside another](https://media.herdr.dev/0.1.5/pane-drag.webp)
- **Ctrl-click a terminal to peek at it.** When an agent mentions another terminal, like t2, Ctrl-click (Cmd on macOS) its address to see it over your tab. Go to jumps there.
  ![Peeking at a terminal an agent mentioned](https://media.herdr.dev/0.1.5/peek.webp)
- **Agents can see the window.** `herdr-app shot` saves a picture of Herdr as it looks right now, so an agent building a mod can check its work. `herdr-app --skill` and `hc --skill` teach an agent the rest.
- **What changed, after every update.** Release notes like these, in Settings → Updates, including versions you skipped.

### Fixed
- nvim and other full-screen programs redraw right after you resize their pane.
- On Windows, AltGr and accent keys type the right characters, and Shift+Enter adds a new line in Claude Code.
- On Windows, new terminals start in PowerShell 7 when you have it, and Herdr follows their folder.
- On macOS, Herdr keeps the permissions you gave it across updates.
- Short menus open next to the pointer instead of near the top of the window.
- Removing a worktree asks once, then removes it.
- Mods can fetch from the web, know their size, and clean up when they close.

## [0.1.4] - 2026-10-23
<!-- spotlight -->

### New
- **See the agents that need you first.** Pick Priority beside the Agents title: agents waiting on you, then the ones that just finished, then the ones still working. Grouped by space is still there.
- **Pin the ones you're watching.** Hover an agent and click the pin. Pinned agents stay on top in both views until they end.
- **Fold what you don't need.** Click a space or section header to fold it; the header still shows how many agents are inside.

### Fixed
- Temporary agent sandboxes stay out of your spaces and machine lists.
- The agents list keeps its place when you scroll.
- An agent you're in moves to its new section right away.
- A pane closes when its terminal finishes instead of showing “has finished”.
- On macOS, the red close button hides Herdr instead of leaving it without a window.
- Mods reload cleanly when you save them, and tell you when a save didn't load.
