import { View, div, svg, image } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, spaces, panes, knownAgents, run, openOverlay, closeOverlay, props, window, keys, shared, setShared } from "herdr";

// The last agents each machine reported, shown at once while knownAgents() checks again.
const KNOWN = "new-menu.agents";
const RECENT = "new-menu.recent";
const SELECTED = "new-menu.selected";

function formatShortcut(keys, mac) {
  const labels = mac
    ? { control: "⌃", alt: "⌥", shift: "⇧", platform: "⌘", function: "Fn" }
    : { control: "Ctrl", alt: "Alt", shift: "⇧", platform: "Super", function: "Fn" };
  const modifier = new Map([
    ["ctrl", "control"], ["alt", "alt"], ["shift", "shift"], ["fn", "function"],
    ["cmd", "platform"], ["super", "platform"], ["win", "platform"],
    ["secondary", mac ? "platform" : "control"],
  ]);
  const keyLabels = new Map([...Object.entries(labels), ["escape", "Esc"], ["pageup", "Page Up"], ["pagedown", "Page Down"]]);
  const lowerAscii = text => text.replace(/[A-Z]/g, letter => letter.toLowerCase());

  return (keys ?? "").split(/\p{White_Space}+/u).filter(Boolean).map(stroke => {
    const parts = stroke.split("-");
    const held = new Set();
    let key;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const lower = lowerAscii(part);
      const mod = modifier.get(lower);
      if (mod) {
        held.add(mod);
      } else if (i === parts.length - 1) {
        if (/^[A-Z]$/.test(part)) held.add("shift");
        key = lower;
      } else if (parts[i + 1] === "" && stroke.endsWith("-")) {
        key = "-";
        break;
      } else if (parts[i + 1].length > 1 && parts[i + 1].startsWith(">")) {
        key = part;
        i++;
      } else {
        return stroke;
      }
    }
    // A modifier-only stroke presses the first held key in GPUI's priority order.
    if (key === undefined) {
      key = ["shift", "control", "alt", "platform", "function"].find(mod => held.has(mod));
      if (key === undefined) return stroke;
      held.delete(key);
    }
    const first = [...key][0] ?? "";
    const label = keyLabels.get(key) ?? first.toUpperCase() + key.slice(first.length);
    return [...Object.keys(labels).filter(mod => held.has(mod)).map(mod => labels[mod]), label].join(mac ? "" : " ");
  }).join(", ");
}

function shortcut(name) {
  const k = keys().find(b => b.section === "global" && b.action === name);
  return formatShortcut(k?.keys, window()?.platform === "macos");
}

function orderAgents(agents, recentKeys = []) {
  const groups = [];
  for (const agent of agents) {
    const baseName = (agent.name ?? "").trim().split(/[\s(]+/)[0].toLowerCase();
    let targetGroup = null;
    for (let i = groups.length - 1; i >= 0; i--) {
      const hasRelated = groups[i].some(other => {
        const otherBaseName = (other.name ?? "").trim().split(/[\s(]+/)[0].toLowerCase();
        const relatedKey =
          agent.key === other.key ||
          agent.key.startsWith(`${other.key}-`) ||
          other.key.startsWith(`${agent.key}-`);
        return relatedKey || (baseName && otherBaseName === baseName);
      });
      if (hasRelated) {
        targetGroup = groups[i];
        break;
      }
    }
    if (targetGroup) targetGroup.push(agent);
    else groups.push([agent]);
  }
  if (recentKeys.length > 0) {
    const rank = group => {
      const indices = group.map(a => recentKeys.indexOf(a.key)).filter(i => i !== -1);
      return indices.length > 0 ? Math.min(...indices) : Number.MAX_SAFE_INTEGER;
    };
    groups.sort((a, b) => rank(a) - rank(b));
  }
  return groups.flat();
}

export default class NewMenu extends View {
  init(_props, cx) {
    const machine = spaces().find(s => s.active)?.machine;
    const where = machine ?? "";
    this.agents = shared(KNOWN)?.[where] ?? [];
    setShared(SELECTED, 0);
    this.handle = cx.focus_handle();
    this.handle.focus();
    cx.spawn(async cx => {
      try {
        this.agents = await knownAgents({ on: machine });
        setShared(KNOWN, { ...shared(KNOWN), [where]: this.agents });
      }
      catch { this.failed = true; }
      cx.notify();
    });
  }
  row(id, icon, name, action, hint = "", enabled = true, selected = false) {
    const t = theme();
    return h_flex().id(id).h(31).px(9).gap(10).rounded(7).items_center().flex_none()
      .text_color(enabled ? t.foreground : t.dim)
      .when(selected && enabled, el => el.bg(t.selected))
      .when(enabled, el => el.hover(s => s.bg(t.selected)))
      .on_click(() => { if (enabled) { closeOverlay(props().overlay); action(); } })
      .child(icon).child(div().flex_1().child(name)).child(div().text_size(11).text_color(t.dim).child(hint));
  }
  render() {
    const t = theme();
    const space = spaces().find(s => s.active);
    const recentKeys = shared(RECENT) ?? [];
    const agents = orderAgents(this.agents, recentKeys);
    const installed = agents.filter(a => a.installed);
    const selectedIndex = installed.length > 0
      ? Math.min(Math.max(0, shared(SELECTED) ?? 0), installed.length - 1)
      : 0;
    const recordRecent = agent => {
      const next = [agent.key, ...recentKeys.filter(k => k !== agent.key)].slice(0, 5);
      setShared(RECENT, next);
    };
    const startAgent = agent => {
      recordRecent(agent);
      run("tab.new", { space: space?.id, argv: agent.run });
    };
    const choices = this.failed ? installed : [...installed, ...agents.filter(a => !a.installed).slice(0, 2)];
    return v_flex().min_h(0).w_full().h(Math.min(491, 167 + Math.max(1, choices.length + (this.failed ? 1 : 0)) * 31)).bg(t.popover).p(5).text_size(12.8)
      .id("new-menu").track_focus(this.handle)
      .on_key_down((e, cx) => {
        if (e.modifiers.control || e.modifiers.platform || e.modifiers.alt) return;
        if ((e.key === "down" || e.key === "ArrowDown") && installed.length > 0) {
          setShared(SELECTED, (selectedIndex + 1) % installed.length);
          cx?.notify?.();
          return;
        }
        if ((e.key === "up" || e.key === "ArrowUp") && installed.length > 0) {
          setShared(SELECTED, (selectedIndex - 1 + installed.length) % installed.length);
          cx?.notify?.();
          return;
        }
        if ((e.key === "enter" || e.key === "Enter") && installed[selectedIndex]) {
          closeOverlay(props().overlay);
          startAgent(installed[selectedIndex]);
          return;
        }
        const agent = /^[1-9]$/.test(e.key) ? installed[Number(e.key) - 1] : null;
        if (!agent) return;
        closeOverlay(props().overlay);
        startAgent(agent);
      })
      .child(this.row("terminal", svg("icons/shell.svg").size(14), "Terminal", () => run("tab.new", { space: space?.id }), shortcut("tab.new")))
      .child(div().px(9).pt(8).pb(4).text_size(11).text_color(t.dim).child("Start an agent"))
      .child(v_flex().flex_1().min_h(0).overflow_y_scrollbar()
        .children(choices.map((a, i) => {
          const isRecent = a.installed && recentKeys[0] === a.key;
          const shortcutHint = i < 9 ? String(i + 1) : "";
          const hint = a.installed
            ? (isRecent ? (shortcutHint ? `recent · ${shortcutHint}` : "recent") : shortcutHint)
            : "not installed";
          return this.row(a.key, a.tint ? svg(a.icon).size(14).text_color(t.foreground) : image(a.icon).size(14), a.name,
            () => startAgent(a), hint, a.installed, a.installed && i === selectedIndex);
        }))
        .when(this.failed || this.agents.length === 0, el => el.child(div().px(9).py(6).text_color(t.dim).child(this.failed ? "Could not check installed agents" : "Checking installed agents\u2026"))))
      .child(div().h(1).mx(4).my(5).bg(t.border))
      .child(this.row("space", div().w(14).child("+"), "New space", () => run("space.new"), shortcut("space.new")))
      .child(this.row("worktree", svg("mods/workspace-chrome/branch.svg").size(14), "New worktree\u2026", () => openOverlay({ mod: "worktree", kind: "dialog", width: 460, height: 280, props: { space: space?.id, folder: panes().find(p => p.focused)?.cwd, action: "new" } }), "", Boolean(space)))
      .child(this.row("worktree-open", svg("mods/workspace-chrome/branch.svg").size(14), "Open worktree\u2026", () => openOverlay({ mod: "worktree", kind: "dialog", width: 560, height: 480, props: { space: space?.id, folder: panes().find(p => p.focused)?.cwd, action: "open" } }), "", Boolean(space)));
  }
}
