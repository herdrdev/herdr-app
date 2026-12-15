import { View, div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { theme, props, closeOverlay, setShared, shared, window, checking } from "herdr";
import { macAccess } from "./mac-access.js";
import { ProjectSetup } from "./setup.js";
import { mmApi, mmCall } from "./mm.js";
import { PAGES, siteUrl, diagnose, teamState, TeamSync, FollowUp, syncNote, installCommand } from "./entry.js";
import { mmInstalled, mmResume } from "./local.js";

const STARTING = 30000; // how long "Start Megamind" waits for mm to answer
const PROBE = 30000; // how long a look for the mm program counts

// First run and recovery, opened by mm-projects or the palette: find mm (download it, or start its
// service), sign in, then the account's teams one by one; once a team is connected, the project setup.
// Nothing here says "done" before mm does: each team shows its own state until it is connected.
export default class MegamindOnboard extends View {
  init(_props, cx) {
    this.diag = { kind: "checking" };
    this.teams = null; // null until the first look after sign-in
    this.follow = new FollowUp();
    this.sync = new TeamSync({
      call: (method, path, body) => mmCall(this.api, method, path, body, this.account),
      last: () => shared("mm.sync")?.at ?? 0,
      mark: (at) => setShared("mm.sync", { at }),
    });
    if (checking()) return;
    cx.timer.after(0, (cx) => this.load(cx));
    cx.timer.every(2000, (cx) => { if (!this.setup) this.load(cx, this.follow.tick(window()?.active)); });
  }

  // Looks again: mm, the sign-in and, once signed in, the teams. want = "manual" | "auto" asks mm to sync.
  // A request made while a look runs waits for it (a click is never lost to the timer).
  load(cx, want) {
    if (this.signingIn) return;
    if (this.busy) { if (want && this.queued !== "manual") this.queued = want; return; }
    this.busy = true;
    this.checkingNow = want === "manual";
    cx.spawn(async (cx) => {
      try { await this.read(cx, want); } catch (e) { this.error = String(e?.message ?? e); }
      this.busy = this.checkingNow = false;
      const next = this.queued;
      this.queued = null;
      cx.notify();
      if (next && !this.setup) this.load(cx, next);
    });
  }

  async read(cx, want) {
    let api = null, apiError = null, status = null, statusError = null;
    try { api = await mmApi(); } catch (e) { apiError = e; }
    if (api) status = await mmCall(api, "GET", "/v1/status").catch((e) => { statusError = e; return null; });
    const unreachable = (!api && !apiError) || (statusError && !statusError.status);
    const starting = Boolean(this.starting) && Date.now() - this.starting < STARTING;
    this.api = api;
    this.status = status ?? this.status;
    this.diag = diagnose({ api, apiError, status, statusError, starting, installed: unreachable ? await this.installed() : undefined });
    if (this.diag.kind !== "starting" && this.starting) { this.resumeFailed = this.diag.kind === "stopped"; this.starting = null; }
    if (this.diag.kind !== "signed_in") { this.account = null; this.teams = null; this.error = null; return; }
    if (this.diag.account !== this.account) { this.account = this.diag.account; this.teams = null; this.shown = false; this.inviteNote = null; }
    // The first look (right after a sign-in, too) and every follow-up ask mm to sync (spaced): mm's
    // /v1/sync waits for a sync already running, so a fresh sign-in never reads as "no team yet".
    // Otherwise mm's cached view is enough.
    const first = this.teams === null;
    const r = want || first ? await this.sync.refresh({ manual: want === "manual" || first }) : { companies: await this.sync.read() };
    const latest = await mmCall(api, "GET", "/v1/status");
    if (!latest.signed_in || latest.account?.id !== this.account) {
      this.teams = this.account = null;
      this.diag = { kind: "checking" };
      return;
    }
    this.teams = (r.companies ?? []).map(teamState);
    if (r.synced) this.syncError = r.error ?? null;
    this.error = null;
    // Happy path as before: every team already connected at the first look goes straight to the projects.
    if (!this.shown && this.teams.length && this.teams.every((t) => t.usable)) this.startSetup(cx);
    this.shown = true;
  }

  async installed() {
    if (!this.probe || Date.now() - this.probe.at > PROBE) this.probe = { at: Date.now(), value: await mmInstalled() };
    return this.probe.value;
  }

  startSetup(cx) {
    this.follow.stop();
    (this.setup = new ProjectSetup(this.account, this.teams ?? [])).load(cx);
  }

  backFromSetup(cx) {
    this.setup = null;
    this.load(cx, "manual");
  }

  login(cx) {
    if (this.signingIn || this.diag.kind === "login_pending") return;
    this.signingIn = true;
    cx.spawn(async (cx) => {
      try {
        const api = await mmApi();
        if (!api) throw Error("Megamind (mm) is not running.");
        await mmCall(api, "POST", "/v1/account/login", { open_browser: true });
        this.status = { ...this.status, login: { state: "pending" } };
        this.diag = { kind: "login_pending" };
        this.error = null;
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      this.signingIn = false;
      cx.notify();
    });
  }

  resume(cx) {
    this.starting = Date.now();
    this.resumeFailed = false;
    this.diag = { kind: "starting" };
    cx.spawn(async (cx) => {
      const r = await mmResume();
      if (!r.ok) { this.starting = null; this.resumeFailed = true; this.resumeReason = r.reason; this.diag = { kind: "stopped" }; }
      cx.notify();
    });
  }

  // Older sites don't have the private invitation list. Never send mm's local
  // headers to the website or open a 404 instead of explaining the fallback.
  invites(cx) {
    if (this.openingInvites) return;
    const account = this.account;
    this.openingInvites = true;
    this.inviteNote = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const page = await fetch(siteUrl(this.status, "/app"), { method: "HEAD" });
        if (account !== this.account || this.diag.kind !== "signed_in") return;
        if (page.status === 404 || page.status === 405) this.inviteNote = "Open the invitation link in your email, then choose Check again.";
        else this.browse(cx, PAGES.home);
      } catch {
        this.inviteNote = "Couldn’t reach the site. Check your connection or open the invitation link in your email.";
      } finally {
        this.openingInvites = false;
        cx.notify();
      }
    });
  }

  // Opens a site page in the person's browser and checks again when they come back.
  browse(cx, path, follow = true) {
    cx.open_url(siteUrl(this.status, path));
    if (follow) this.follow.start();
  }

  close(outcome) {
    setShared("mm.onboard", { outcome, account: this.account, at: Date.now() }); // mm-projects re-reads the projects when it changes
    if (props()?.overlay) closeOverlay(props().overlay);
  }

  button(t, id, label, primary, onClick) {
    return div().id(id).px(14).py(7).rounded(8).cursor_pointer().text_size(13).font_semibold()
      .bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : t.foreground)
      .border_1().border_color(primary ? t.solid : t.border).hover((s) => s.opacity(0.9)).on_click(onClick).child(label);
  }

  para(t, text, color) {
    return div().text_size(13).line_height("20px").text_color(color ?? t.muted).child(text);
  }

  // Title, body and buttons for everything before the teams.
  service(t) {
    const d = this.diag, later = ["mm-later", "Not now", false, () => this.close("skipped")];
    const download = (primary) => ["mm-download", "Download Megamind", primary, (_e, cx) => this.browse(cx, PAGES.download, false)];
    const terminal = () => {
      if (!this.showCommand) return div().id("mm-terminal").cursor_pointer().text_size(12).text_color(t.dim).hover((s) => s.text_color(t.muted))
        .on_click((_e, cx) => { this.showCommand = true; cx.notify(); }).child("Prefer a terminal? Show the install command");
      const cmd = installCommand(window()?.platform, this.status);
      return h_flex().gap(8).p(10).rounded(8).bg(t.background).border_1().border_color(t.input).items_center()
        .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(t.foreground).child(cmd))
        .child(this.button(t, "mm-copy", this.copied ? "Copied" : "Copy", false, (_e, cx) => { cx.write_to_clipboard(cmd); this.copied = true; cx.notify(); }));
    };
    const intro = "Megamind connects you with your team and their agents: conversations, requests and the team's projects. Terminals work without an account.";
    switch (d.kind) {
      case "checking": return ["Megamind", [this.para(t, "Looking for Megamind on this computer…")], [later]];
      case "missing": return ["Install Megamind", [
        this.para(t, "Megamind's background service (mm) isn't on this computer yet. It keeps your sign-in and connects this computer to your teams."),
        this.para(t, "Download it from the Megamind site. This screen continues on its own once it is running."),
        terminal()], [later, download(true)]];
      case "starting": return ["Starting Megamind", [this.para(t, "Waiting for Megamind's background service to answer…")], [later]];
      case "stopped": {
        const canStart = ["macos", "windows"].includes(window()?.platform) && this.resumeReason !== "no_service";
        const why = this.resumeFailed
          ? this.resumeReason === "no_service" ? "Megamind's background service isn't registered on this computer. Download Megamind again to repair it; your sign-in and projects are kept."
            : "Megamind didn't start. Try again, or download Megamind again to repair it; your sign-in and projects are kept."
          : "Megamind is installed, but its background service (mm) isn't answering. Your sign-in and teams are kept.";
        return ["Megamind isn't running", [this.para(t, why, this.resumeFailed ? t.blocked : undefined)],
          [later, download(!canStart), canStart && ["mm-start", "Start Megamind", true, (_e, cx) => this.resume(cx)]]];
      }
      case "api_error": return ["Megamind had a problem", [
        this.para(t, "Megamind's background service answered with an error. Your sign-in isn't affected."),
        this.para(t, d.detail, t.blocked)], [later, ["mm-retry", "Try again", true, (_e, cx) => this.load(cx)]]];
      default: {
        const pending = d.kind === "login_pending";
        const note = pending ? this.para(t, "Finish signing in in your browser. This screen updates on its own.")
          : this.error ? this.para(t, this.error, t.blocked)
            : d.kind === "login_failed" ? this.para(t, d.detail, t.blocked)
              : d.email ? this.para(t, `Megamind signed you out of ${d.email}. Sign in again to reconnect your teams.`) : div();
        return ["Sign in to Megamind", [this.para(t, intro), note],
          [later, ["mm-login", pending ? "Waiting for the browser…" : "Sign in with the browser", true, (_e, cx) => this.login(cx)]]];
      }
    }
  }

  team(t, team) {
    const color = { done: t.done, working: t.working, blocked: t.blocked }[team.tone] ?? t.muted;
    const site = ["link_required", "failed", "error"].includes(team.state);
    return v_flex().id("team-" + team.slug).gap(2).py(8).border_t_1().border_color(t.border)
      .child(h_flex().gap(8).items_center()
        .child(div().size(7).rounded_full().flex_none().bg(color))
        .child(div().flex_1().min_w(0).truncate().text_size(13).font_semibold().text_color(t.foreground).child(team.name))
        .child(div().flex_none().text_size(12).text_color(color).child(team.label)))
      .when(Boolean(team.detail), (el) => el.child(div().pl(15).text_size(12).line_height("18px").text_color(t.muted).child(team.detail)))
      .when(Boolean(team.error), (el) => el.child(div().pl(15).truncate().text_size(11.5).text_color(t.dim).child(team.error)))
      .when(site, (el) => el.child(div().id("site-" + team.slug).pl(15).self_start().cursor_pointer().text_size(12).text_color(t.accent)
        .hover((s) => s.opacity(0.8)).on_click((_e, cx) => this.browse(cx, PAGES.team(team.slug))).child("Open this team on the site")));
  }

  // Signed in: no team (personal use, invites in the browser) or each team's state.
  teamsView(t) {
    const email = this.diag.email, teams = this.teams;
    const as = email ? ` signed in as ${email}` : "";
    const later = ["mm-later", "Not now", false, () => this.close("signed_in")];
    const invites = ["mm-invites", this.openingInvites ? "Checking…" : "View invites", false, (_e, cx) => this.invites(cx)];
    const again = (primary) => ["mm-check", this.checkingNow ? "Checking…" : "Check again", primary, (_e, cx) => this.load(cx, "manual")];
    const note = this.error || this.inviteNote || syncNote(this.syncError, teams ?? []);
    if (!teams) return this.error ? ["Couldn't read your teams", [this.para(t, this.error, t.blocked)], [later, again(true)]]
      : ["Checking your teams", [this.para(t, "Megamind is reading your teams from the site…")], [later]];
    if (!teams.length) return ["You're signed in", [
      this.para(t, `${email ? email + " isn't" : "This account isn't"} on a team yet. Start with your own projects now; nothing is shared until you join a team.`),
      this.para(t, `Invited by email? Open your invites in the browser${as} and accept them there. Back here, the team shows up on its own.`),
      note ? this.para(t, note, t.blocked) : div()],
    [invites, again(false), ["mm-personal", "Start with my projects", true, () => this.close("personal")]]];
    const ready = teams.filter((x) => x.usable).length;
    const head = teams.every((team) => team.live) ? "Your teams are connected." : ready === teams.length ? "This computer is registered with your teams." : ready ? `Registered with ${ready} of ${teams.length} teams. The others keep updating here.` : "Your teams aren't connected yet. This updates on its own.";
    return [teams.length > 1 ? "Your teams" : "Your team", [
      this.para(t, head + (email ? ` Signed in as ${email}.` : "")),
      note ? this.para(t, note, t.blocked) : div(),
      v_flex().id("teams").flex_1().min_h(0).overflow_y_scrollbar().children(teams.map((x) => this.team(t, x)))],
    ready ? [invites, again(false), ["mm-continue", "Continue", true, (_e, cx) => this.startSetup(cx)]] : [later, invites, again(true)]];
  }

  render() {
    const t = theme();
    if (this.setup) return this.setup.render(t, this);
    const [title, body, buttons] = this.diag.kind === "signed_in" ? this.teamsView(t) : this.service(t);
    return v_flex().id("root").size_full().bg(t.popover).p(22).gap(12)
      .child(div().text_size(17).font_semibold().text_color(t.foreground).child(title))
      .children(body)
      .map((el) => macAccess(el, this, t))
      .child(h_flex().gap(8).pt(4).mt_auto().justify_end().flex_wrap()
        .children(buttons.filter(Boolean).map((b) => this.button(t, ...b))));
  }
}
