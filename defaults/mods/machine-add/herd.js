import { div, PathBuilder, svg } from "gpui-kit";
import { h_flex, v_flex, Input, InputState } from "gpui-base";
import { exec, run, setShared, window } from "herdr";

async function core(args, timeout = 15000) {
  const result = await exec("hc", ["--json", ...args], { timeout });
  let value;
  try { value = JSON.parse(result.stdout || result.stderr); } catch {}
  if (result.code === 0 && value) return value;
  throw Object.assign(new Error(value?.error?.message ?? (result.stderr || result.stdout || "Herdr core didn't answer.").trim()),
    { kind: value?.error?.kind });
}

function text(t, content) {
  return div().text_size(12.5).line_height("18px").text_color(t.muted).child(content);
}

function button(t, id, label, action, { primary = false, disabled = false } = {}) {
  return div().id(id).h(30).px(10).flex_none().flex().items_center().rounded(7)
    .bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : t.foreground)
    .text_size(12).font_medium()
    .when(disabled, el => el.opacity(0.45))
    .when(!disabled, el => el.cursor_pointer().hover(s => s.opacity(0.84)).on_click(action))
    .child(label);
}

function card(t) {
  return v_flex().gap(8).p(12).rounded(9).border_1().border_color(t.border).bg(t.background);
}

function field(t, label, state) {
  return v_flex().flex_1().min_w(0).gap(4).child(text(t, label))
    .child(Input.new(state).h(32).px(9).items_center().rounded(7).border_1()
      .border_color(t.input).bg(t.canvas).text_size(13).text_color(t.foreground));
}

// Core returns unit squares with a four-module quiet zone. Paint that geometry
// at an integer scale with a white background so it stays scannable.
function qrGeometry(svgSource) {
  const size = Number(svgSource?.match(/viewBox="0 0 (\d+) \1"/)?.[1]);
  const modules = svgSource?.match(/fill="black" d="([^"]+)"/)?.[1];
  if (!size || size > 185 || !modules) return null;
  const step = Math.max(1, Math.floor(192 / size));
  const path = PathBuilder.fill();
  for (const [, x, y] of modules.matchAll(/M(\d+) (\d+)h1v1h-1z/g)) {
    const l = Number(x) * step, top = Number(y) * step;
    path.add_polygon([[l, top], [l + step, top], [l + step, top + step], [l, top + step]], true);
  }
  return { path: path.build(), side: size * step };
}

function remaining(expires) {
  const seconds = Math.max(0, Math.ceil(expires - Date.now() / 1000));
  return seconds ? Math.floor(seconds / 60) + "m " + seconds % 60 + "s" : "Expired";
}

const cancelInvite = id => core(["invite", "--cancel", id]);
const cancelLogin = () => core(["network", "login", "cancel"]);
const fallbackMessage = "Couldn't connect over SSH automatically — run this command on that machine instead.";
const quote = name => /^[\w.~\-]+$/.test(name) ? name : "'" + name.replace(/'/g, "'\\''") + "'";

export class HerdAdd {
  constructor(owner, options, cx) {
    this.owner = owner;
    this.ssh = options?.herdSsh;
    this.startName = InputState.new();
    this.joinName = InputState.new();
    this.code = InputState.new({ placeholder: "herdr-invite/2:…" });
    this.code.on("submit", (_e, cx) => this.join(cx));
    this.code.on("change", (_e, cx) => cx.notify());
    this.scope = new Set();
    this.expiry = "No end";
    cx.spawn(async cx => {
      const status = await core(["network", "status"]).catch(error => ({ error }));
      const server = !status.error && !status.joined && !status.own_name
        ? await core(["server", "status"]).catch(() => null) : null;
      if (this.closed) return;
      if (status.joined) setShared("herd.discoveryDismissed", true);
      const name = status.own_name ?? server?.core?.name ?? "";
      if (!this.startName.value()) this.startName.set_value(name);
      if (!this.joinName.value()) this.joinName.set_value(name);
      this.status = status;
      this.scope = new Set(this.machines().map(m => m.key));
      cx.notify();
      if (this.ssh && status.admin) this.invite(cx, false, this.ssh);
      else if (options?.tab === "invite" && status.admin) this.invite(cx);
    });
    cx.timer.every(1000, cx => {
      if (!window()?.visible || this.closed || !this.ticket || this.busy || this.polling) return;
      this.polling = true;
      cx.spawn(async cx => {
        const ticket = this.ticket;
        try {
          const { invites } = await core(["invite", "--list"]);
          const joined = invites.find(i => i.id === ticket.id)?.joined;
          if (joined) {
            const status = await core(["network", "status"]);
            if (this.ticket !== ticket) return;
            const member = status.members?.find(m => m.key === joined);
            if (member) {
              this.joined = member;
              this.status = status;
              this.ticket = null;
              this.error = null;
            }
          } else if (Date.now() / 1000 >= ticket.expires_at && this.ticket === ticket) {
            this.ticket = null;
            this.error = "This invite expired. Create another code to try again.";
          }
        } catch (error) {
          if (this.ticket === ticket) this.error = error.message;
        } finally {
          this.polling = false;
          cx.notify();
        }
      });
    });
  }

  machines() {
    return (this.status?.members ?? []).filter(m => !m.blocked && m.inbound !== "nobody");
  }

  get title() {
    if (this.inSheet) return "Invite a device";
    return this.status?.joined === false ? "Set up your herd" : "Add a machine";
  }

  close() {
    if (this.closing) return this.closing;
    this.closed = true;
    const calls = [];
    if (this.loginPending) calls.push(cancelLogin());
    if (this.ticket) calls.push(cancelInvite(this.ticket.id));
    else if (this.creating) calls.push(this.creating.then(ticket => cancelInvite(ticket.id)));
    if (this.tempSsh) calls.push(this.removeTempSsh());
    this.closing = Promise.allSettled(calls);
    return this.closing;
  }

  login(cx) {
    if (this.closed || this.busy || this.loginPending) return;
    this.loginPending = true;
    const attempt = {};
    this.loginAttempt = attempt;
    this.error = null;
    cx.notify();
    cx.spawn(async cx => {
      try {
        const name = this.startName.value().trim();
        const approval = await core(["network", "login", "start", ...(name ? ["--name", name] : [])]);
        if (this.loginAttempt !== attempt || this.closed) return;
        this.approval = approval;
        cx.open_url(approval.url);
        cx.notify();
        await core(["network", "login", "wait"], 600000);
        setShared("herd.discoveryDismissed", true);
        if (this.loginAttempt !== attempt || this.closed) return;
        this.loginPending = false;
        this.approval = null;
        this.status = await core(["network", "status"]);
        if (!this.closed) this.invite(cx);
      } catch (error) {
        if (this.loginAttempt === attempt && !this.closed) {
          this.error = error.kind === "conflict" && /already has a herd/i.test(error.message)
            ? "Your account already has a herd. Use Join an existing herd on this computer."
            : error.message;
          this.loginPending = false;
          this.approval = null;
        }
      } finally { cx.notify(); }
    });
  }

  cancelApproval(cx) {
    if (this.cancellingLogin) return;
    this.cancellingLogin = true;
    this.loginAttempt = null;
    cx.spawn(async cx => {
      try {
        await cancelLogin();
      } catch (error) {
        this.error = error.message;
      } finally {
        this.loginPending = false;
        this.approval = null;
        this.cancellingLogin = false;
        cx.notify();
      }
    });
  }

  join(cx) {
    const token = this.code.value().trim().match(/^(?:hc join\s+)?(herdr-invite\/2:[^\s]+)(?:\s+--name\s+.+)?$/)?.[1];
    if (!token && this.code.value().trim()) {
      this.error = "Paste the invite code or hc join command from another device.";
      cx.notify();
    }
    if (!token || this.closed || this.busy || this.loginPending) return;
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async cx => {
      try {
        const name = this.joinName.value().trim();
        await core(["join", ...(name ? ["--name", name] : []), "--", token], 90000);
        setShared("herd.discoveryDismissed", true);
        this.owner.dismiss(cx);
      } catch (error) { this.error = error.message; }
      finally { this.busy = false; cx.notify(); }
    });
  }

  invite(cx, limited = false, ssh = null) {
    if (this.closed || this.busy || !this.status?.admin) return;
    this.inSheet = true;
    this.busy = true;
    this.joined = null;
    this.error = null;
    this.sshFallback = null;
    this.copied = false;
    cx.notify();
    cx.spawn(async cx => {
      try {
        if (this.ticket) {
          await cancelInvite(this.ticket.id);
          this.ticket = null;
        }
        let args = ["invite"];
        if (limited) {
          args.push("--no-admin", "--outbound", this.scope.size
            ? this.scope.size === this.machines().length ? "everyone" : [...this.scope].join(",")
            : "off");
          if (this.expiry !== "No end") args.push("--ttl", this.expiry);
        }
        if (this.closed) return;
        this.creating = core(args);
        this.ticket = await this.creating;
        if (this.closed) return;
        this.ticket.qr = qrGeometry(this.ticket.qr_svg);
        if (ssh) {
          cx.notify();
          await this.inviteOverSsh(ssh);
        }
      } catch (error) { this.error = error.message; }
      finally { this.creating = null; this.busy = false; cx.notify(); }
    });
  }

  removeTempSsh() {
    const temp = this.tempSsh;
    if (!temp) return;
    // Bootstrap can finish after dismissal starts. Remove the entry only once
    // the add has returned, even when the add itself reported an error.
    temp.cleanup ??= temp.added.catch(() => null).then(async () => {
      try {
        await core(["machine", "rm", "--ssh", temp.name]);
      } catch (error) {
        if (error.kind !== "machine_unknown") this.error = error.message;
      } finally {
        this.tempSsh = null;
      }
    });
    return temp.cleanup;
  }

  async inviteOverSsh(ssh) {
    this.sshRunning = true;
    try {
      const machine = ssh.existing ? ssh.name : "herd-setup-" + this.ticket.id.slice(0, 10);
      if (!ssh.existing) {
        const added = core(["machine", "add", "--temp", "--name", machine, "--", ssh.target], 35000);
        this.tempSsh = { name: machine, added };
        await added;
      }
      if (this.closed) return;
      const result = await exec("hc", ["--json", "join", this.ticket.token, "--name", ssh.name], { on: machine, timeout: 30000 });
      if (result.code !== 0) this.sshFallback = ssh.name;
    } catch {
      this.sshFallback = ssh.name;
    } finally {
      await this.removeTempSsh();
      this.sshRunning = false;
    }
  }

  setup(t) {
    const start = card(t).border_color(t.accent + "55")
      .child(text(t, "First computer"))
      .child(div().font_semibold().child("Start a new herd"))
      .child(text(t, "Sign in with GitHub or Google in your browser. Free hosted relays included."))
      .child(h_flex().gap(8).items_end().child(field(t, "Device name", this.startName))
        .child(button(t, "herd-login", "Sign in with Herdr Cloud ↗", (_e, cx) => this.login(cx),
          { primary: true, disabled: this.loginPending || this.busy })))
      .when(this.loginPending, el => el.child(h_flex().gap(8).items_center().p(8).rounded(6).bg(t.blocked + "14")
        .child(text(t, this.approval ? "Waiting for browser approval…" : "Opening Herdr Cloud…").flex_1())
        .when(Boolean(this.approval), row => row.child(div().font_semibold().child(this.approval.user_code)))
        .child(button(t, "herd-login-cancel", "Cancel", (_e, cx) => this.cancelApproval(cx), { disabled: this.cancellingLogin }))));
    return v_flex().gap(10)
      .child(text(t, "Your herd is end-to-end encrypted — only a computer you already have can invite a new one.")
        .p(9).rounded(7).border_1().border_color(t.border))
      .child(start)
      .child(card(t).child(text(t, "Second computer")).child(div().font_semibold().child("Join an existing herd"))
        .child(text(t, "Open Herdr on a computer already in your herd (click Invite a device) or run hc invite there, and paste the code here."))
        .child(h_flex().gap(8).items_end().child(field(t, "Device name", this.joinName))
          .child(field(t, "Invite code", this.code))
          .child(button(t, "herd-join", this.busy ? "Joining…" : "Join herd", (_e, cx) => this.join(cx),
            { disabled: this.busy || this.loginPending || !this.code.value().trim() }))))
      .child(text(t, "Running your own relay? Set it up with hc network new.").text_center());
  }

  overview(t) {
    if (this.status?.error) {
      const unsupported = ["usage", "unknown_method", "method_not_found"].includes(this.status.error.kind);
      return text(t, unsupported ? "Update herdr-core to set up your herd." : this.status.error.message);
    }
    if (!this.status) return text(t, "Reading herd status…");
    if (!this.status.joined) return this.setup(t);
    const members = this.status.members ?? [];
    const hosts = (this.owner.hosts ?? []).filter(h => !this.owner.isAdded(h.alias)
      && !members.some(m => m.name === h.alias));
    const devices = members.filter(m => m.inbound === "nobody").length;
    const hosted = this.status.mode === "hosted";
    return v_flex().gap(10)
      .when(this.status.admin, el => el.child(card(t).border_color(t.accent + "55")
        .child(h_flex().gap(10).items_center()
          .child(svg("mods/workspace-chrome/server.svg").size(22).text_color(t.accent))
          .child(v_flex().flex_1().gap(4).child(div().font_semibold().child("Invite a computer or phone"))
            .child(text(t, "Create a one-time QR code and join command.")))
          .child(button(t, "herd-invite", "Create invite", (_e, cx) => this.invite(cx), { primary: true })))))
      .when(!this.status.admin, el => el.child(text(t, "Limited access")))
      .when(this.status.admin && hosts.length > 0, el => el.child(card(t)
        .child(div().font_semibold().child("Add an SSH host to your herd"))
        .children(hosts.map(h => h_flex().justify_between().items_center().gap(8).child(text(t, h.alias))
          .child(button(t, "herd-ssh-" + h.alias, "Add to herd", (_e, cx) => this.invite(cx, false, { name: h.alias, target: h.alias })))))))
      .child(h_flex().gap(8).items_center().justify_between()
        .child(text(t, (hosted ? "Connected to Herdr Cloud" : "Self-hosted") + " · " + (members.length - devices) + " machines, " + devices + " devices"))
        .child(button(t, "herd-settings", "Your herd settings →", (_e, cx) => {
          this.owner.dismiss(cx);
          run("app.settings", { section: "machines" });
        })));
  }

  inviteSheet(t) {
    if (this.joined) {
      const group = this.joined.inbound === "nobody" ? "Other devices" : "Machines";
      const access = this.joined.outbound === "everyone" && !this.joined.expires_at ? "Full access" : "Limited access";
      return card(t).border_color(t.ansi2 + "55")
        .child(div().font_semibold().child(this.joined.name + " joined your herd"))
        .child(text(t, group + " · " + access))
        .child(h_flex().gap(8).justify_end()
          .child(button(t, "herd-again", "Invite another", (_e, cx) => {
            this.limited = false;
            this.expiry = "No end";
            this.scope = new Set(this.machines().map(m => m.key));
            this.invite(cx);
          }))
          .child(button(t, "herd-done", "Done", (_e, cx) => this.owner.dismiss(cx), { primary: true })));
    }
    const ticket = this.ticket;
    if (!ticket) return this.busy ? text(t, "Creating an invite…")
      : button(t, "herd-retry", "Create invite", (_e, cx) => this.invite(cx));
    const command = "hc join " + ticket.token + (this.sshFallback ? " --name " + quote(this.sshFallback) : "");
    return v_flex().gap(12)
      .child(text(t, this.sshFallback ? fallbackMessage : "Scan with Herdr on iOS or Android, or paste the command on another computer."))
      .child(h_flex().gap(14).items_center()
        .when(Boolean(ticket.qr), row => row.child(div().size(ticket.qr.side).flex_none().bg("#ffffff")
          .child(globalThis.window.paint_path(ticket.qr.path, "#000000").size_full())))
        .child(v_flex().flex_1().min_w(0).gap(8)
          .child(div().font_semibold().child("On another laptop or server"))
          .child(text(t, "Paste this code in Herdr, or run the command in a terminal."))
          .child(h_flex().gap(6).items_center().p(7).rounded(7).bg(t.background)
            .child(div().flex_1().min_w(0).truncate().text_size(12).child(command))
            .child(button(t, "herd-copy", this.copied ? "Copied" : "Copy", (_e, cx) => {
              cx.write_to_clipboard(command); this.copied = true; cx.notify();
            })))
          .child(h_flex().gap(8).justify_between()
            .child(text(t, this.sshRunning ? "Connecting over SSH…" : "Waiting for device to join…"))
            .child(text(t, remaining(ticket.expires_at))))
          .child(h_flex().gap(8).justify_between().items_center()
            .child(text(t, (ticket.admin ? "Full access" : "Limited access") + " · One-time code"))
            .child(button(t, "herd-invite-cancel", "Cancel invite", (_e, cx) => this.owner.dismiss(cx))))))
      .child(card(t)
        .child(h_flex().items_center().gap(8)
          .child(button(t, "herd-limited", (this.limited ? "⌄" : "›") + "  Limited access", (_e, cx) => { this.limited = !this.limited; cx.notify(); }))
          .child(text(t, "Restrict which machines it can reach or set an expiry.")))
        .when(this.limited, el => el.child(text(t, "Can reach these machines"))
          .child(h_flex().gap(5).flex_wrap().children(this.machines().map(m => button(t, "herd-scope-" + m.key,
            (this.scope.has(m.key) ? "✓ " : "") + m.name, (_e, cx) => {
              if (!this.scope.delete(m.key)) this.scope.add(m.key);
              cx.notify();
            }, { primary: this.scope.has(m.key) }))))
          .child(text(t, "Access ends after"))
          .child(h_flex().gap(5).flex_wrap().children(["2h", "24h", "7d", "No end"].map(expiry => button(t, "herd-expiry-" + expiry, expiry, (_e, cx) => {
            this.expiry = expiry; cx.notify();
          }, { primary: this.expiry === expiry }))))
          .child(h_flex().justify_end().child(button(t, "herd-update", "Update code", (_e, cx) => this.invite(cx, true), { disabled: this.busy })))));
  }

  render(t) {
    return v_flex().gap(10)
      .child(this.inSheet ? this.inviteSheet(t) : this.overview(t))
      .when(Boolean(this.error), el => el.child(text(t, this.error).text_color(t.blocked)));
  }
}
