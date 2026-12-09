// Personal tickets: small shared pieces every screen draws with. All colors come from theme().
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";

/** A theme color with an alpha suffix ("26" ≈ 15%). */
export const tint = (c, a) => `${(c ?? "#888888").slice(0, 7)}${a}`;

/** A stable color per label name, from the theme's ANSI colors. */
export function labelColor(t, name) {
  const palette = [t.ansi4, t.ansi5, t.ansi2, t.ansi3, t.ansi6, t.ansi1].map((c) => c ?? t.accent);
  let h = 0;
  for (const ch of String(name ?? "")) h = (h * 31 + ch.codePointAt(0)) >>> 0;
  return palette[h % palette.length];
}

export function statusColor(t, status) {
  return { todo: t.dim ?? t.muted, doing: t.ansi4, blocked: t.ansi1, done: t.ansi2 }[status] ?? t.muted;
}

export function priorityColor(t, priority) {
  return { high: t.ansi1, medium: t.ansi3, low: t.dim ?? t.muted }[priority] ?? t.muted;
}

/** A small rounded tag in a color. */
export function pill(t, text, color = t.muted) {
  return div().flex_none().px(6).h(18).flex().items_center().rounded(9).bg(tint(color, "26")).text_color(color)
    .text_size(10.5).font_medium().child(String(text));
}

/** The label chip; nothing when there's no label. */
export function labelChip(t, name) {
  return name ? pill(t, name, labelColor(t, name)) : div();
}

/** ↑ high, = medium, ↓ low. */
export function priorityMark(t, priority) {
  const glyph = { high: "↑", medium: "=", low: "↓" }[priority] ?? "=";
  return div().flex_none().w(14).text_size(12).font_bold().text_color(priorityColor(t, priority)).tooltip(`${priority ?? "medium"} priority`).child(glyph);
}

/** Story points in a small box; "–" when unestimated. */
export function pointsBadge(t, points) {
  return div().flex_none().min_w(20).h(18).px(5).flex().items_center().justify_center().rounded(4)
    .bg(t.hover).text_size(10.5).font_semibold().text_color(points == null ? t.muted : t.foreground)
    .child(points == null ? "–" : String(points));
}

/** A horizontal bar of segments [{ value, color }] out of max (default: their sum). */
export function progressBar(t, segments, max = null, height = 6) {
  const total = max ?? segments.reduce((n, s) => n + s.value, 0);
  const bar = h_flex().w_full().h(height).flex_none().rounded(height / 2).overflow_hidden().bg(t.hover);
  if (!total) return bar;
  return bar.children(segments.filter((s) => s.value > 0).map((s) =>
    div().h_full().flex_none().bg(s.color ?? t.accent).w(`${Math.min(100, (s.value / total) * 100)}%`)));
}

/** A bordered section with a title line and an optional element on the right of it. */
export function card(t, id, title, body, right = null) {
  return v_flex().id(id).min_w(0).gap(10).p(14).rounded(8).border(1).border_color(t.border).bg(t.background)
    .child(h_flex().gap(8).items_center()
      .child(div().flex_1().min_w(0).truncate().text_size(12).font_semibold().text_color(t.foreground).child(title))
      .when(right != null, (el) => el.child(right)))
    .child(body);
}

/** A button. o: { primary, disabled, tip } */
export function button(t, id, label, onClick, o = {}) {
  const on = !o.disabled;
  return div().id(id).flex_none().h(26).px(10).flex().items_center().rounded(6).border(1).text_size(12)
    .border_color(o.primary && on ? t.accent : t.border)
    .bg(o.primary && on ? t.accent : t.background)
    .text_color(!on ? t.muted : o.primary ? t.accent_foreground ?? t.background : t.foreground)
    .when(on, (el) => el.cursor_pointer().hover((s) => s.opacity(0.85)).on_click(onClick))
    .when(Boolean(o.tip), (el) => el.tooltip(o.tip))
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .child(label);
}

/** A muted heading over a group of rows. */
export function sectionLabel(t, text) {
  return div().pt(10).pb(4).text_size(11).font_medium().text_color(t.dim ?? t.muted).child(text);
}

/** A one-line error in the theme's red. */
export function errorLine(t, text) {
  return div().text_size(11).text_color(t.ansi1).truncate().tooltip(text).child(text);
}

/** A KPI tile: label, big value, small line under it. */
export function kpi(t, label, value, sub = "", tone = null) {
  return v_flex().flex_1().min_w(0).px(12).py(10).gap(2).rounded(8).border(1)
    .border_color(tone ?? t.border).bg(tone ? tint(tone, "14") : t.background)
    .child(div().text_size(11).text_color(t.muted).truncate().child(label))
    .child(div().text_size(22).font_semibold().text_color(t.foreground).child(String(value)))
    .child(div().text_size(11).text_color(t.muted).truncate().child(sub));
}

/** "2026-12-20" -> "Dec 20". */
export function shortDate(day) {
  if (!day) return "";
  const [, m, d] = day.split("-").map(Number);
  return `${["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m - 1] ?? "?"} ${d}`;
}

/** "5m", "3h", "2d" since an ISO time. */
export function ago(iso) {
  const m = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60000));
  return Number.isNaN(m) ? "" : m < 60 ? `${m}m` : m < 2880 ? `${Math.round(m / 60)}h` : `${Math.round(m / 1440)}d`;
}
