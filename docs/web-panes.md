# Embedded web panes (Fyso macOS build)

Status: macOS `cargo check` and a local application build passed. The locally installed prototype
was used for an authenticated OMB conversation. Complete real-window acceptance, attachment flows
and the full native test suite remain pending. No upstream release or maintainer approval is implied.

`web.open` adds a WKWebView as a pane in a tab of an existing local space. GPUI's NativeView
compositor handles placement, clipping, overlays, hit testing and keyboard focus. This is not
an external Electron window or a window positioned over Herdr.

Arguments: `url` (required HTTP(S) URL without embedded credentials), `space`, `name`, `key`
and optional `script`. An existing pane with the same key in the selected space is selected
instead of duplicated. The layout stores its URL and trusted bootstrap; do not put secrets in
either. The page receives no native bridge, trusted mod APIs or command execution.

The bootstrap runs at document start, only in the initial origin's main frame. For OMB,
Fyso's separate mod supplies its existing onChatLink callback with the public bot identifier.
All OMB-specific behavior stays in that mod; the desktop primitive is a generic browser pane.
Authentication remains the web site's own sign-in. The optional cookieJar argument imports
matching, unexpired cookies from a trusted mod's Netscape jar before navigation; it does not
import Electron's cookie profile.

Hidden tabs retain their page; closing a pane releases the NSView. Pop-up links navigate within
the same pane. File inputs use an AppKit open sheet. The macOS bundle permits HTTP in web
content so the project's local gateway can load; native URLSession policy is unchanged.

## Acceptance

- Build and run the existing nonvisual checks for URL validation and layout compatibility.
- In an isolated macOS profile, open a page in a named space and confirm it is inside the tab.
- Reopen its key, switch tabs, split a terminal beside it, resize and cover it with a dialog.
- Verify keyboard focus and close/reopen. Confirm it survives an application restart.
- Load the real OMB client, sign in through the project's gateway, select the intended bot,
  send a message, stream a reply, answer an approval, and upload/download an attachment.
- Keep the installed user's app and conversations running until the user chooses to reopen
  the app with the new binary. Do not treat compile checks as visual acceptance.

The user's Works on setting is Off, so no page has been opened or visually inspected by the
agent. The external Electron dispatch was removed from the active Herdr Fyso profile.

The optional `cookieJar` argument imports matching, unexpired Netscape cookies before navigation. Only the file path is stored; cookie values stay in native WebKit storage and never enter mod props.
