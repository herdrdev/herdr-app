import { div } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { MONO, palette } from "../ui.js";
import * as herdr from "herdr";

export function formatTarget(entry) {
  const port = entry.port ?? 22;
  return `${entry.user}@${entry.host}:${port}`;
}

export function formatDockerTarget(entry) {
  return `docker://${entry.user ? `${entry.user}@` : ""}${entry.container}`;
}

export function remoteEntries(data) {
  if (Array.isArray(data?.entries)) return data.entries;
  return [...(data?.remotes ?? []), ...(data?.docker_remotes ?? [])];
}

export function parseTarget(raw) {
  const trimmed = String(raw ?? "").trim();
  if (!trimmed) return { error: "Target is required (account@IP:port)" };
  const at = trimmed.lastIndexOf("@");
  if (at === -1) return { error: "Target must be in account@IP:port format" };
  const user = trimmed.slice(0, at);
  const rest = trimmed.slice(at + 1);
  if (!user) return { error: "Account (user) is required before @" };
  if (!rest) return { error: "Host is required after @" };

  let host = "";
  let port = 22;
  let portStr = null;

  if (rest.startsWith("[")) {
    const close = rest.indexOf("]");
    if (close === -1) return { error: "Invalid bracketed IPv6 host" };
    host = rest.slice(0, close + 1);
    const after = rest.slice(close + 1);
    if (after === "") {
      port = 22;
    } else if (after.startsWith(":")) {
      portStr = after.slice(1);
      if (!portStr) return { error: "Port is required after ':'" };
    } else {
      return { error: "Invalid port after host" };
    }
  } else {
    const firstColon = rest.indexOf(":");
    const lastColon = rest.lastIndexOf(":");
    if (firstColon === -1) {
      host = rest;
      port = 22;
    } else if (firstColon !== lastColon) {
      return { error: "Unbracketed IPv6 targets are not supported; use hostname or IPv4" };
    } else {
      host = rest.slice(0, firstColon);
      portStr = rest.slice(firstColon + 1);
      if (!host) return { error: "Host is required before ':'" };
      if (!portStr) return { error: "Port is required after ':'" };
    }
  }

  if (portStr !== null) {
    if (!/^\d+$/.test(portStr)) return { error: "Port must be 1-65535" };
    port = Number(portStr);
    if (!Number.isInteger(port) || port < 1 || port > 65535) return { error: "Port must be 1-65535" };
  }

  return { user, host, port };
}

export function validateRemoteEntry(entry, { allowExistingBracketedHost = null } = {}) {
  if (!entry.name || !entry.name.trim()) return "name is required";
  if (entry.name !== entry.name.trim()) return "name must not have leading/trailing whitespace";
  if (entry.kind === "docker") {
    if (!entry.container || !entry.container.trim()) return "container is required";
    if (entry.container !== entry.container.trim()) return "container must not have leading/trailing whitespace";
    if (!/^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/.test(entry.container)) {
      return "container must start with an alphanumeric character and contain only letters, digits, '.', '_', or '-'";
    }
    if (entry.user != null && entry.user !== "") {
      if (typeof entry.user !== "string") return "user must be a string";
      if (entry.user !== entry.user.trim()) return "user must not have leading/trailing whitespace";
      if (!/^[a-zA-Z0-9_][a-zA-Z0-9_.-]*(?::[a-zA-Z0-9_][a-zA-Z0-9_.-]*)?$/.test(entry.user)) {
        return "user must match <name-or-uid>[:<group-or-gid>]";
      }
    }
    return null;
  }
  if (!entry.host || !entry.host.trim()) return "host is required";
  if (entry.host.startsWith("-")) return "host must not start with '-'";
  if (entry.host.startsWith("[")) {
    if (!(allowExistingBracketedHost && entry.host === allowExistingBracketedHost && /^\[.+\]$/.test(entry.host))) {
      return "Bracketed IPv6 targets are not supported by SSH transport";
    }
  } else if (!/^[a-zA-Z0-9._-]+$/.test(entry.host)) {
    return "host contains invalid characters";
  }
  if (!entry.user || !entry.user.trim()) return "user is required";
  if (entry.user !== entry.user.trim()) return "user must not have leading/trailing whitespace";
  if (entry.user.startsWith("-")) return "user must not start with '-'";
  if (!/^[a-zA-Z0-9._-]+$/.test(entry.user)) return "user contains invalid characters";
  if (!entry.key || !entry.key.trim()) return "key is required";
  if (!Number.isInteger(entry.port) || entry.port < 1 || entry.port > 65535) return "port must be 1-65535";
  return null;
}

export function findDuplicateName(data, name, original = null) {
  const entries = remoteEntries(data);
  const errors = data?.remote_errors ?? [];
  return entries.some((r) => r.name === name && r.name !== original)
    || errors.some((e) => e.raw_name === name);
}

export const remotePage = {
  initRemote(_cx) {
    this.remoteEdit = null;
    this.remoteTest = null;
    this.remoteBusy = false;
    this.remoteFormError = null;
    this.remoteWriteError = null;
    this.remoteLoadError = null;
    this.remoteReconnectError = null;
    this.pendingReconnect = false;
    this.remoteFocused = null;
    this.remoteData = { remotes: [], docker_remotes: [], entries: [], active_remote: null, remote_errors: [], active_remote_error: null };

    this.remoteTargetInput = InputState.new({ placeholder: "alice@example.com:22" });
    this.remoteKeyInput = InputState.new({ placeholder: "~/.ssh/id_ed25519" });
    this.remoteContainerInput = InputState.new({ placeholder: "dev-box" });
    this.remoteUserInput = InputState.new({ placeholder: "alice or 1000:1000" });
    this.remoteNameInput = InputState.new({ placeholder: "prod" });

    const bind = (input, key) => {
      if (!input || !input.on) return;
      input.on("focus", (_event, cx) => {
        this.remoteFocused = key;
        cx.notify();
      });
      input.on("blur", (_event, cx) => {
        if (this.remoteFocused === key) this.remoteFocused = null;
        cx.notify();
      });
      input.on("change", (_event, cx) => {
        if (this.remoteEdit?.mode === "edit") {
          this.remoteEdit[key] = input.value();
          cx.notify();
        }
      });
      input.on("submit", (_event, cx) => {
        if (this.remoteEdit?.mode === "edit") this.saveRemoteEdit(cx);
      });
    };
    bind(this.remoteTargetInput, "target");
    bind(this.remoteKeyInput, "key");
    bind(this.remoteContainerInput, "container");
    bind(this.remoteUserInput, "user");
    bind(this.remoteNameInput, "name");
  },

  syncSharedRecovery() {
    if (herdr.shared?.("remote.pendingReconnect")) {
      this.pendingReconnect = true;
    }
    const sharedErr = herdr.shared?.("remote.reconnectError");
    if (sharedErr && !this.remoteReconnectError) {
      this.remoteReconnectError = sharedErr;
    }
  },

  enterRemote(cx) {
    this.syncSharedRecovery();
    this.loadRemote(cx);
  },

  leaveRemote(_cx) {
    this.cancelRemoteEdit();
  },

  async refreshRemote() {
    const data = await herdr.remote.load();
    this.remoteData = data ?? { remotes: [], docker_remotes: [], entries: [], active_remote: null, remote_errors: [], active_remote_error: null };
    this.remoteLoadError = null;
    return this.remoteData;
  },

  loadRemote(cx) {
    this.syncSharedRecovery();
    cx.spawn(async (cx) => {
      try {
        await this.refreshRemote();
        if (this.pendingReconnect) {
          await this.runReconnect("Reloaded");
        }
      } catch (e) {
        this.remoteLoadError = String(e?.message || e);
      }
      cx.notify();
    });
  },

  cancelRemoteEdit() {
    if (!this.remoteEdit) return false;
    this.remoteEdit = null;
    this.remoteFormError = null;
    this.remoteTest = null;
    this.remoteFocused = null;
    return true;
  },

  remoteHeaderAction(t) {
    return this.primaryButton(t, "st-remote-add", "+ Add a Remote", () => this.openRemoteAdd());
  },

  openRemoteAdd() {
    const { width } = globalThis.window.viewport_size();
    const zoom = herdr.settings().zoom;
    this.closeWindow();
    herdr.openOverlay({
      mod: "frame-remote-add",
      kind: "dialog",
      modal: true,
      width: Math.min(620, Math.max(1, width / zoom - 24)),
      props: { from: "settings" },
    });
  },

  startRemoteEdit(r, cx) {
    if (r.kind === "docker") {
      this.remoteEdit = {
        mode: "edit",
        kind: "docker",
        original: r.name,
        container: r.container ?? "",
        user: r.user ?? "",
        name: r.name,
      };
      this.remoteFormError = null;
      this.remoteTest = null;
      this.remoteContainerInput?.set_value?.(r.container ?? "");
      this.remoteUserInput?.set_value?.(r.user ?? "");
      this.remoteNameInput?.set_value?.(r.name);
      this.remoteFocused = "container";
      this.remoteContainerInput?.focus?.();
      cx.notify();
      return;
    }
    const target = formatTarget(r);
    this.remoteEdit = {
      mode: "edit",
      kind: "ssh",
      original: r.name,
      originalHost: r.host,
      target,
      key: r.key,
      name: r.name,
    };
    this.remoteFormError = null;
    this.remoteTest = null;
    this.remoteTargetInput?.set_value?.(target);
    this.remoteKeyInput?.set_value?.(r.key);
    this.remoteNameInput?.set_value?.(r.name);
    this.remoteFocused = "target";
    this.remoteTargetInput?.focus?.();
    cx.notify();
  },

  startRemoteDelete(r, cx) {
    this.remoteEdit = { mode: "delete", name: r.name };
    this.remoteFormError = null;
    this.remoteTest = null;
    this.remoteFocused = null;
    cx.notify();
  },

  browseRemoteKey(cx) {
    cx.spawn(async (cx) => {
      try {
        const picked = await herdr.pickFiles({ prompt: "Select SSH key" });
        if (picked && picked.length) {
          this.remoteKeyInput?.set_value?.(picked[0]);
          if (this.remoteEdit?.mode === "edit") this.remoteEdit.key = picked[0];
          cx.notify();
        }
      } catch (e) {
        this.remoteFormError = `File picker failed: ${String(e?.message || e)}`;
        cx.notify();
      }
    });
  },

  buildEditEntry({ defaultNameFromHost = false } = {}) {
    if (this.remoteEdit?.mode !== "edit") return { error: "No active edit" };
    if (this.remoteEdit.kind === "docker") {
      const rawContainer = String(this.remoteEdit.container ?? "");
      const rawUser = String(this.remoteEdit.user ?? "");
      const rawName = String(this.remoteEdit.name ?? "");
      if (rawContainer !== rawContainer.trim()) return { error: "container must not have leading/trailing whitespace" };
      if (rawUser !== "" && rawUser !== rawUser.trim()) return { error: "user must not have leading/trailing whitespace" };
      if (rawName !== rawName.trim()) return { error: "name must not have leading/trailing whitespace" };
      const container = rawContainer.trim();
      const name = rawName.trim() || (defaultNameFromHost ? container : "");
      const entry = {
        kind: "docker",
        name,
        container,
        ...(rawUser ? { user: rawUser } : {}),
      };
      const err = validateRemoteEntry(entry);
      if (err) return { error: err };
      return { entry };
    }
    const parsed = parseTarget(this.remoteEdit.target);
    if (parsed.error) return { error: parsed.error };
    const rawName = String(this.remoteEdit.name ?? "");
    if (rawName !== rawName.trim()) return { error: "name must not have leading/trailing whitespace" };
    const entry = {
      kind: "ssh",
      name: rawName.trim() || (defaultNameFromHost ? parsed.host : ""),
      host: parsed.host,
      port: parsed.port,
      user: parsed.user,
      key: (this.remoteEdit.key ?? "").trim(),
    };
    const err = validateRemoteEntry(entry, { allowExistingBracketedHost: this.remoteEdit.originalHost });
    if (err) return { error: err };
    return { entry };
  },

  testRemoteEdit(cx) {
    if (this.remoteBusy || this.remoteTest?.status === "testing") return;
    const { entry, error } = this.buildEditEntry({ defaultNameFromHost: true });
    if (error) {
      this.remoteFormError = error;
      cx.notify();
      return;
    }
    this.remoteFormError = null;
    this.remoteTest = { status: "testing" };
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const result = await herdr.remote.testConnection(entry);
        this.remoteTest = result?.ok
          ? { status: "ok", message: `Connected (${result.version})` }
          : { status: "error", message: result?.error || "Connection failed" };
      } catch (e) {
        this.remoteTest = { status: "error", message: String(e?.message || e) };
      }
      cx.notify();
    });
  },

  async runReconnect(prefix = "Saved") {
    try {
      await herdr.remote.reconnectNow();
      this.pendingReconnect = false;
      this.remoteReconnectError = null;
      herdr.setShared?.("remote.pendingReconnect", false);
      herdr.setShared?.("remote.reconnectError", null);
    } catch (e) {
      this.pendingReconnect = false;
      this.remoteReconnectError = `${prefix}, but reconnect failed: ${String(e?.message || e)}`;
      herdr.setShared?.("remote.pendingReconnect", false);
      herdr.setShared?.("remote.reconnectError", this.remoteReconnectError);
    }
  },

  saveRemoteEdit(cx) {
    if (this.remoteBusy || this.remoteEdit?.mode !== "edit") return;
    const { entry, error } = this.buildEditEntry();
    if (error) {
      this.remoteFormError = error;
      cx.notify();
      return;
    }
    const original = this.remoteEdit.original || null;
    this.remoteBusy = true;
    this.remoteFormError = null;
    this.remoteWriteError = null;
    cx.notify();

    cx.spawn(async (cx) => {
      let fresh;
      try {
        fresh = await herdr.remote.load();
      } catch (e) {
        this.remoteFormError = `Failed to verify existing remotes: ${String(e?.message || e)}`;
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      if (findDuplicateName(fresh, entry.name, original)) {
        this.remoteFormError = `A remote named "${entry.name}" already exists`;
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      try {
        const res = await herdr.remote.saveRemote(entry, original);
        if (res && res.error) throw new Error(res.error);
      } catch (e) {
        this.remoteFormError = String(e?.message || e);
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      this.remoteEdit = null;
      this.remoteFormError = null;
      this.remoteTest = null;
      this.remoteFocused = null;
      this.pendingReconnect = true;
      this.remoteReconnectError = null;
      herdr.setShared?.("remote.pendingReconnect", true);
      herdr.setShared?.("remote.reconnectError", null);

      try {
        await this.refreshRemote();
      } catch (e) {
        this.remoteLoadError = `Saved, but failed to reload remotes: ${String(e?.message || e)}`;
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      await this.runReconnect("Saved");
      this.remoteBusy = false;
      cx.notify();
    });
  },

  confirmDeleteRemote(name, cx) {
    if (this.remoteBusy) return;
    const wasActive = (this.remoteData?.active_remote ?? null) === name;
    this.remoteBusy = true;
    this.remoteWriteError = null;
    cx.notify();

    cx.spawn(async (cx) => {
      try {
        await herdr.remote.removeRemote(name);
      } catch (e) {
        this.remoteWriteError = String(e?.message || e);
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      this.remoteEdit = null;
      this.remoteFormError = null;
      this.remoteTest = null;
      this.remoteFocused = null;
      if (wasActive) {
        this.pendingReconnect = true;
        this.remoteReconnectError = null;
        herdr.setShared?.("remote.pendingReconnect", true);
        herdr.setShared?.("remote.reconnectError", null);
      }

      try {
        await this.refreshRemote();
      } catch (e) {
        this.remoteLoadError = `Removed, but failed to reload remotes: ${String(e?.message || e)}`;
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      if (this.pendingReconnect) {
        await this.runReconnect("Removed active remote");
      }
      this.remoteBusy = false;
      cx.notify();
    });
  },

  switchRemote(target, cx) {
    if (this.remoteBusy) return;
    if ((this.remoteData?.active_remote ?? null) === target) return;
    this.cancelRemoteEdit();
    this.remoteBusy = true;
    this.remoteWriteError = null;
    cx.notify();

    cx.spawn(async (cx) => {
      try {
        await herdr.remote.setActiveRemote(target);
      } catch (e) {
        this.remoteWriteError = String(e?.message || e);
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      this.pendingReconnect = true;
      this.remoteReconnectError = null;
      herdr.setShared?.("remote.pendingReconnect", true);
      herdr.setShared?.("remote.reconnectError", null);
      try {
        await this.refreshRemote();
      } catch (e) {
        this.remoteLoadError = `Switched target, but failed to reload remotes: ${String(e?.message || e)}`;
        this.remoteBusy = false;
        cx.notify();
        return;
      }

      await this.runReconnect("Switched target");
      this.remoteBusy = false;
      cx.notify();
    });
  },

  retryRefresh(cx) {
    if (this.remoteBusy) return;
    this.remoteBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await this.refreshRemote();
        if (this.pendingReconnect) {
          await this.runReconnect("Reloaded");
        }
      } catch (e) {
        this.remoteLoadError = String(e?.message || e);
      } finally {
        this.remoteBusy = false;
        cx.notify();
      }
    });
  },

  retryReconnect(cx) {
    if (this.remoteBusy) return;
    this.remoteBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await herdr.remote.reconnectNow();
        this.pendingReconnect = false;
        this.remoteReconnectError = null;
        herdr.setShared?.("remote.pendingReconnect", false);
        herdr.setShared?.("remote.reconnectError", null);
      } catch (e) {
        this.remoteReconnectError = `Reconnect failed: ${String(e?.message || e)}`;
        herdr.setShared?.("remote.reconnectError", this.remoteReconnectError);
      } finally {
        this.remoteBusy = false;
        cx.notify();
      }
    });
  },

  remoteInputField(t, label, inputState, focused, id) {
    return v_flex().gap(4)
      .child(div().text_size(11.5).font_medium().text_color(t.dim).child(label))
      .child(div().id(id)
        .on_mouse_down("left", (_e, cx) => { inputState?.focus?.(cx); cx.stop_propagation(); })
        .on_click((_e, cx) => cx.stop_propagation())
        .child(Input.new(inputState).w_full().h(32).px(10).rounded(7).border_1()
          .border_color(focused ? t.accent : t.input).bg(t.rail).text_size(13).text_color(t.foreground)));
  },

  remoteRow(t, r, active) {
    const isDocker = r.kind === "docker";
    const isActive = active === r.name;
    const editing = this.remoteEdit?.mode === "edit" && this.remoteEdit.original === r.name;
    const deleting = this.remoteEdit?.mode === "delete" && this.remoteEdit.name === r.name;
    const canSwitch = !isActive && !this.remoteBusy;
    const subtitle = isDocker ? formatDockerTarget(r) : `${r.user}@${r.host}:${r.port} · ${r.key}`;

    const controls = h_flex().flex_none().max_w_full().flex_wrap().gap(6).items_center()
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => cx.stop_propagation())
      .child(this.button(t, `st-remote-edit-${r.name}`, "Edit", this.remoteBusy ? undefined : (_e, cx) => {
        cx?.stop_propagation?.();
        this.startRemoteEdit(r, cx);
      }))
      .when(!deleting, (el) => el.child(this.button(t, `st-remote-delete-${r.name}`, "Delete", this.remoteBusy ? undefined : (_e, cx) => {
        cx?.stop_propagation?.();
        this.startRemoteDelete(r, cx);
      }, "danger")));

    const row = v_flex().id(`st-remote-${r.name}`).w_full().min_h(54).px(16).py(12).gap(10)
      .when(canSwitch, (el) => el.cursor_pointer().hover((s) => s.bg(t.rowHover)).on_click((_e, cx) => this.switchRemote(r.name, cx)))
      .child(h_flex().gap(12).items_center().flex_wrap()
        .child(this.iconBox(t, isDocker ? "box" : "network"))
        .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(3)
          .child(h_flex().gap(6).items_center()
            .child(div().text_size(13.5).font_medium().text_color(t.foreground).child(r.name)))
          .child(div().text_size(12).line_height("17px").text_color(t.muted).font_family(MONO)
            .child(subtitle)))
        .child(controls)
        .child(div().id(`st-remote-dot-${r.name}`).w(7).h(7).flex_none().rounded(4).bg(isActive ? t.ansi2 : t.dim)));

    if (deleting && !this.remoteBusy) {
      row.child(div()
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_click((_e, cx) => cx.stop_propagation())
        .child(this.confirmStrip(
          t,
          `st-remote-rm-${r.name}-strip`,
          `Remove ${r.name}?`,
          (_e, cx) => { cx?.stop_propagation?.(); this.cancelRemoteEdit(); this.handle?.focus?.(); cx.notify(); },
          (_e, cx) => { cx?.stop_propagation?.(); this.confirmDeleteRemote(r.name, cx); },
        )));
    }

    if (editing) {
      const testing = this.remoteTest?.status === "testing";
      const form = v_flex().id(`st-remote-edit-form-${r.name}`).gap(8).pt(4)
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_click((_e, cx) => cx.stop_propagation());
      if (this.remoteEdit.kind === "docker") {
        form
          .child(this.remoteInputField(t, "Container", this.remoteContainerInput, this.remoteFocused === "container", "st-remote-container-input"))
          .child(this.remoteInputField(t, "User (optional)", this.remoteUserInput, this.remoteFocused === "user", "st-remote-user-input"));
      } else {
        form
          .child(this.remoteInputField(t, "Target (account@IP:port)", this.remoteTargetInput, this.remoteFocused === "target", "st-remote-target-input"))
          .child(v_flex().gap(4)
            .child(div().text_size(11.5).font_medium().text_color(t.dim).child("Key file"))
            .child(h_flex().gap(8).items_center()
              .child(div().id("st-remote-key-input").flex_1().min_w(0)
                .on_mouse_down("left", (_e, cx) => { this.remoteKeyInput?.focus?.(cx); cx.stop_propagation(); })
                .on_click((_e, cx) => cx.stop_propagation())
                .child(Input.new(this.remoteKeyInput).w_full().h(32).px(10).rounded(7).border_1()
                  .border_color(this.remoteFocused === "key" ? t.accent : t.input).bg(t.rail).text_size(13).text_color(t.foreground)))
              .child(this.button(t, "st-remote-browse", "Browse", this.remoteBusy ? undefined : (_e, cx) => {
                cx?.stop_propagation?.();
                this.browseRemoteKey(cx);
              }))));
      }
      form
        .child(this.remoteInputField(t, "Name", this.remoteNameInput, this.remoteFocused === "name", "st-remote-name-input"))
        .child(h_flex().gap(8).items_center().pt(2).flex_wrap()
          .child(this.button(t, "st-remote-test", testing ? "Testing…" : "Test connection", this.remoteBusy || testing ? undefined : (_e, cx) => {
            cx?.stop_propagation?.();
            this.testRemoteEdit(cx);
          }))
          .child(div().flex_1())
          .child(this.button(t, "st-remote-cancel", "Cancel", this.remoteBusy ? undefined : (_e, cx) => {
            cx?.stop_propagation?.();
            this.cancelRemoteEdit();
            this.handle?.focus?.();
            cx.notify();
          }))
          .child(this.button(t, "st-remote-save", this.remoteBusy ? "Saving…" : "Save", this.remoteBusy ? undefined : (_e, cx) => {
            cx?.stop_propagation?.();
            this.saveRemoteEdit(cx);
          }, "primary")))
        .when(Boolean(this.remoteFormError), (el) => el.child(this.notice(t, this.remoteFormError)))
        .when(Boolean(this.remoteTest && this.remoteTest.status !== "testing"), (el) => el.child(
          div().text_size(12).text_color(this.remoteTest.status === "ok" ? t.ansi2 : t.danger).child(this.remoteTest.message),
        ));
      row.child(form);
    }

    return row;
  },

  remote(t, cx) {
    return this.renderRemote(cx, t);
  },

  renderRemote(_cx, tOverride) {
    const t = tOverride || palette(herdr.theme());
    const data = this.remoteData || { remotes: [], docker_remotes: [], entries: [], active_remote: null, remote_errors: [], active_remote_error: null };
    const entries = remoteEntries(data);
    const active = data.active_remote ?? null;
    const errors = data.remote_errors || [];
    const localActive = active == null;

    const localRow = h_flex().id("st-remote-local").w_full().min_h(54).px(16).py(12).gap(12).items_center()
      .when(!localActive && !this.remoteBusy, (el) => el.cursor_pointer().hover((s) => s.bg(t.rowHover)).on_click((_e, cx) => this.switchRemote(null, cx)))
      .child(this.iconBox(t, "monitor"))
      .child(v_flex().flex_1().min_w(0).gap(3)
        .child(div().text_size(13.5).font_medium().text_color(t.foreground).child("This computer"))
        .child(div().text_size(12).line_height("17px").text_color(t.muted).child("Local herdr-core on this computer")))
      .child(div().id("st-remote-local-dot").w(7).h(7).flex_none().rounded(4).bg(localActive ? t.ansi2 : t.dim));

    const errorRows = errors.map((e, i) => h_flex().id(`st-remote-err-${e.raw_name || i}`)
      .w_full().min_h(54).px(16).py(12).gap(12).items_center().opacity(0.65)
      .child(this.iconBox(t, e.raw_value?.kind === "docker" ? "box" : "network"))
      .child(v_flex().flex_1().min_w(0).gap(3)
        .child(div().text_size(13.5).font_medium().text_color(t.foreground).child(e.raw_name || "Invalid remote"))
        .child(div().text_size(12).line_height("17px").text_color(t.danger).child(e.detail)))
      .child(div().w(7).h(7).flex_none().rounded(4).bg(t.blocked)));

    const rows = [
      localRow,
      ...entries.map((r) => this.remoteRow(t, r, active)),
      ...errorRows,
    ];

    const footerItems = [];
    if (data.active_remote_error) {
      footerItems.push(this.notice(t, `Active remote error: ${data.active_remote_error.detail}`));
    }
    if (this.remoteWriteError) {
      footerItems.push(this.notice(t, this.remoteWriteError));
    }
    if (this.remoteLoadError) {
      footerItems.push(h_flex().gap(8).items_center()
        .child(div().flex_1().min_w(0).child(this.notice(t, this.remoteLoadError)))
        .child(this.button(t, "st-remote-retry-load", "Retry", this.remoteBusy ? undefined : (_e, cx) => this.retryRefresh(cx))));
    }
    if (this.remoteReconnectError) {
      footerItems.push(h_flex().gap(8).items_center()
        .child(div().flex_1().min_w(0).child(this.notice(t, this.remoteReconnectError)))
        .child(this.button(t, "st-remote-retry-reconnect", "Retry reconnect", this.remoteBusy ? undefined : (_e, cx) => this.retryReconnect(cx))));
    }

    return v_flex().gap(14)
      .child(this.group(t, "Remote cores", rows, "Connect to a herdr-core running on a remote host over SSH or inside a local Docker container."))
      .when(footerItems.length > 0, (el) => el.child(v_flex().gap(8).px(2).children(footerItems)));
  },
};
