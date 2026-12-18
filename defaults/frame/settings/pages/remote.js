import { div, svg } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { palette } from "../ui.js";
import * as herdr from "herdr";

function validate(entry) {
  if (!entry.name || !entry.name.trim()) return "name is required";
  if (entry.name !== entry.name.trim()) return "name must not have leading/trailing whitespace";
  if (!entry.host || !entry.host.trim()) return "host is required";
  if (entry.host.startsWith("-")) return "host must not start with '-'"; 
  if (!/^[a-zA-Z0-9._-]+$/.test(entry.host) && !(/^\[.*\]$/.test(entry.host))) return "host contains invalid characters";
  if (!entry.user || !entry.user.trim()) return "user is required";
  if (entry.user.startsWith("-")) return "user must not start with '-'"; 
  if (!entry.key || !entry.key.trim()) return "key is required";
  if (!entry.port || entry.port < 1 || entry.port > 65535) return "port must be 1-65535";
  return null;
}

export const remotePage = {
  initRemote(cx) {
    this.remoteForm = null;
    this.remoteTest = null;
    this.remoteBusy = false;
    this.remoteError = null;
    this.remoteData = { remotes: [], active_remote: null, remote_errors: [] };
    this.nameInput = InputState.new({ placeholder: "e.g. prod" });
    this.hostInput = InputState.new({ placeholder: "example.com" });
    this.portInput = InputState.new({ placeholder: "22" });
    this.userInput = InputState.new({ placeholder: "alice" });
    this.keyInput = InputState.new({ placeholder: "~/.ssh/id_rsa" });
    // Wire input changes: InputEvent object has empty payload, read input.value() directly
    const bind = (input, key) => {
      if (!input || !input.on) return;
      input.on("change", (_event, cx) => {
        if (this.remoteForm) {
          this.remoteForm[key] = input.value();
          cx.notify();
        }
      });
    };
    bind(this.nameInput, "name");
    bind(this.hostInput, "host");
    bind(this.portInput, "port");
    bind(this.userInput, "user");
    bind(this.keyInput, "key");
  },
  enterRemote(cx) {
    this.loadRemote(cx);
  },
  leaveRemote(cx) {
    this.remoteForm = null;
  },
  loadRemote(cx) {
    cx.spawn(async (cx) => {
      try {
        const data = await herdr.remote.load();
        this.remoteData = data;
      } catch {}
      cx.notify();
    });
  },
  cancelRemoteEdit() {
    if (!this.remoteForm) return false;
    this.remoteForm = null;
    this.remoteError = null;
    return true;
  },
  browseKey(cx) {
    cx.spawn(async (cx) => {
      try {
        const picked = await herdr.pickFiles({ prompt: "Select SSH key" });
        if (picked && picked.length) {
          this.keyInput.set_value(picked[0]);
          if (this.remoteForm) this.remoteForm.key = picked[0];
          cx.notify();
        }
      } catch {}
    });
  },
  testRemote(entry, cx) {
    this.remoteTest = "testing";
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const e = { ...entry };
        if (!e.port || String(e.port).trim() === "") e.port = 22;
        else e.port = Number(e.port);
        const result = await herdr.remote.testConnection(e);
        this.remoteTest = result.ok ? `OK: ${result.version}` : `Error: ${result.error}`;
      } catch (e) {
        this.remoteTest = `Error: ${e}`;
      }
      cx.notify();
    });
  },
  saveRemote(cx) {
    const entry = { ...this.remoteForm };
    if (!entry.port || String(entry.port).trim() === "") entry.port = 22;
    else entry.port = Number(entry.port);
    const err = validate(entry);
    if (err) { this.remoteError = err; cx.notify(); return; }
    this.remoteBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        // Atomic save with original name handles rename without separate remove
        const original = this.remoteForm._original || null;
        const res = await herdr.remote.saveRemote(entry, original);
        if (res && res.error) throw new Error(res.error);
        await this.loadRemote(cx);
        this.remoteBusy = false;
        this.remoteForm = null;
        this.remoteError = null;
        cx.notify();
      } catch (e) {
        this.remoteError = String(e.message || e);
        this.remoteBusy = false;
        cx.notify();
      }
    });
  },
  remote(t, cx) {
    return this.renderRemote(cx, t);
  },
  renderRemote(cx, tOverride) {
    const t = tOverride || palette(herdr.theme());
    const data = this.remoteData || { remotes: [], active_remote: null, remote_errors: [] };
    const remotes = data.remotes || [];
    const active = data.active_remote;
    const errors = data.remote_errors || [];
    return v_flex().gap(12).p(16).children([
      div().text_color(t.foreground).text_size(16).font_semibold().child("Remote cores"),
      div().text_color(t.muted).child("Connect to a herdr-core running on a remote host over SSH."),
      // List with This computer + remotes
      v_flex().gap(8).children([
        h_flex().gap(8).items_center().child("This computer").child(
          div().on_click((_event, cx) => {
            cx.spawn(async (cx) => {
              await herdr.remote.setActiveRemote(null);
              try { herdr.remote.reconnectNow(); } catch {}
              await this.loadRemote(cx);
              cx.notify();
            });
          }).child(active == null ? "●" : "○")
        ),
        ...remotes.map(r => h_flex().gap(8).items_center().children([
          div().child(r.name).text_color(r.name === active ? t.accent : t.foreground),
          div().child(`${r.user}@${r.host}:${r.port}`).text_color(t.muted).text_size(12),
          div().on_click((_event, cx) => {
            this.remoteForm = { ...r, _original: r.name };
            if (this.nameInput) this.nameInput.set_value(r.name);
            if (this.hostInput) this.hostInput.set_value(r.host);
            if (this.portInput) this.portInput.set_value(String(r.port));
            if (this.userInput) this.userInput.set_value(r.user);
            if (this.keyInput) this.keyInput.set_value(r.key);
            cx.notify();
          }).child("Edit"),
          div().on_click((_event, cx) => {
            if (confirm(`Delete ${r.name}?`)) {
              cx.spawn(async (cx) => {
                await herdr.remote.removeRemote(r.name);
                await this.loadRemote(cx);
                cx.notify();
              });
            }
          }).child("Delete"),
          div().on_click((_event, cx) => {
            cx.spawn(async (cx) => {
              await herdr.remote.setActiveRemote(r.name);
              try { herdr.remote.reconnectNow(); } catch {}
              await this.loadRemote(cx);
              cx.notify();
            });
          }).child(r.name === active ? "Active" : "Use")
        ])),
        ...errors.map(e => h_flex().gap(8).text_color(t.blocked).child(`Invalid: ${e.detail} (${e.raw_name || 'unknown'})`))
      ]),
      this.remoteForm ? v_flex().gap(8).p(12).bg(t.raised).rounded(8).children([
        div().on_mouse_down("left", (_e, cx) => { this.nameInput.focus(cx); cx.stop_propagation(); }).child(Input.new(this.nameInput)),
        div().on_mouse_down("left", (_e, cx) => { this.hostInput.focus(cx); cx.stop_propagation(); }).child(Input.new(this.hostInput)),
        div().on_mouse_down("left", (_e, cx) => { this.portInput.focus(cx); cx.stop_propagation(); }).child(Input.new(this.portInput)),
        div().on_mouse_down("left", (_e, cx) => { this.userInput.focus(cx); cx.stop_propagation(); }).child(Input.new(this.userInput)),
        h_flex().gap(8).children([
          div().flex_1().on_mouse_down("left", (_e, cx) => { this.keyInput.focus(cx); cx.stop_propagation(); }).child(Input.new(this.keyInput)),
          div().on_click((_event, cx) => {
            cx.spawn(async (cx) => {
              await this.browseKey(cx);
            });
          }).child("Browse").bg(t.surface).p(6).rounded(6)
        ]),
        h_flex().gap(8).children([
          div().on_click((_event, cx) => this.saveRemote(cx)).child(this.remoteBusy ? "Saving..." : "Save").bg(t.accent).text_color(t.accent_foreground).p(8).rounded(6),
          div().on_click((_event, cx) => { this.remoteForm = null; cx.notify(); }).child("Cancel").p(8),
          div().on_click((_event, cx) => { this.testRemote(this.remoteForm, cx); }).child("Test connection").p(8)
        ]),
      ]).when(this.remoteError, el => el.child(div().text_color(t.blocked).child(this.remoteError)))
       .when(this.remoteTest, el => el.child(div().child(this.remoteTest)))
       : div().on_click((_event, cx) => {
        this.remoteForm = { name: "", host: "", port: 22, user: "", key: "" };
        if (this.nameInput) this.nameInput.set_value("");
        if (this.hostInput) this.hostInput.set_value("");
        if (this.portInput) this.portInput.set_value("22");
        if (this.userInput) this.userInput.set_value("");
        if (this.keyInput) this.keyInput.set_value("");
        cx.notify();
      }).child("+ Add remote").bg(t.surface).p(8).rounded(6),
    ]).when(active, el => el.child(div().text_color(t.muted).child("Restart is recommended to apply changes, but reconnect will also pick up the new target.")));
  }
};
