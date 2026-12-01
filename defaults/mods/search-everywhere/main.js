import { View, div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, ScrollHandle } from "gpui-base";
import { closeOverlay, focused, panes, props, run, spaces, terminalRows, theme } from "herdr";
import { CHUNK_ROWS, HISTORY_ROWS, QUERY_LIMIT, RESULT_LIMIT, literalPattern, scanRows } from "./search.js";

function targets() {
  const tabs = new Map(spaces().flatMap((space) => space.tabs.map((tab) => [tab.id, `${space.name} / ${tab.name}`])));
  const current = focused()?.pane;
  return panes().filter((pane) => pane.terminal).map((pane) => ({
    pane: pane.pane,
    terminal: pane.terminal,
    label: `${tabs.get(pane.tab) ?? "Terminal"} · ${pane.name || pane.terminal}`,
  })).sort((a, b) => Number(b.pane === current) - Number(a.pane === current));
}

export default class SearchEverywhere extends View {
  init(_props, cx) {
    this.query = "";
    this.generation = 0;
    this.at = 0;
    this.results = [];
    this.message = "Type to search.";
    this.focus = cx.focus_handle();
    this.scroll = ScrollHandle.new();
    this.input = InputState.new({ placeholder: "Find text in open terminals…" });
    this.input.on("change", (_e, cx) => this.search(this.input.value(), cx));
    this.input.on("submit", (_e, cx) => this.open(this.results[this.at], cx));
    this.input.focus();
  }

  search(query, cx) {
    const generation = ++this.generation;
    this.query = query;
    this.results = [];
    this.at = 0;
    if (!query.trim() || query.length > QUERY_LIMIT) {
      this.message = query.trim() ? `Enter at most ${QUERY_LIMIT} characters.` : "Type to search.";
    } else {
      const pattern = literalPattern(this.query);
      this.message = "Searching terminal text…";
      cx.spawn(async (cx) => {
        await cx.sleep(160);
        if (generation !== this.generation) return;
        let unavailable = 0;
        const terminals = targets();
        for (const target of terminals) {
          const view = terminalRows(target.terminal, 0, 0);
          if (!view) {
            unavailable++;
            continue;
          }
          const first = Math.max(0, view.total - HISTORY_ROWS);
          let end = view.total;
          let next = "";
          while (end > first && this.results.length < RESULT_LIMIT) {
            const from = Math.max(first, end - CHUNK_ROWS);
            const chunk = terminalRows(target.terminal, from, end - from);
            if (chunk?.rows.length !== end - from) {
              unavailable++;
              break;
            }
            const found = scanRows(chunk.rows, from, pattern, next);
            next = found.next;
            end = from;
            if (found.matches.length) {
              const firstResult = this.results.length === 0;
              this.results.push(...found.matches.slice(0, RESULT_LIMIT - this.results.length).map((hit) => ({ ...target, ...hit })));
              if (firstResult) this.scroll.scroll_to_item(0);
              cx.notify();
            }
            // Yield between reads so typing and closing the dialog stay responsive.
            await cx.sleep(4);
            if (generation !== this.generation) return;
          }
          if (this.results.length === RESULT_LIMIT) break;
        }
        const n = this.results.length;
        this.message = n === RESULT_LIMIT ? `Showing ${RESULT_LIMIT} matches. Refine your search.`
          : n === 1 ? "1 matching row" : n ? `${n} matching rows`
          : terminals.length ? "No matches in the rows searched." : "No open terminal panes.";
        if (unavailable) this.message += ` · ${unavailable} unavailable or incomplete`;
        cx.notify();
      });
    }
    cx.notify();
  }

  open(hit, cx) {
    if (!hit) return;
    const pane = panes().find((pane) => pane.pane === hit.pane && pane.terminal === hit.terminal);
    const chunk = pane && terminalRows(hit.terminal, hit.row, QUERY_LIMIT + 1);
    const current = chunk && scanRows(chunk.rows, hit.row, literalPattern(this.query)).matches.find((row) => row.row === hit.row);
    if (!current || hit.preview !== current.preview) {
      this.search(this.query, cx);
      this.message = "Terminal output changed. Refreshing results…";
      return;
    }
    closeOverlay(props().overlay);
    run("pane.focus", { pane: hit.pane });
    run("terminal.scroll", { terminal: hit.terminal, to: "top" });
    if (hit.row) run("terminal.scroll", { terminal: hit.terminal, lines: hit.row });
  }

  render() {
    const t = theme();
    return v_flex().id("search-everywhere").track_focus(this.focus).size_full().p(16).gap(10).bg(t.popover)
      .on_key_down((e, cx) => {
        if (e.key === "escape") {
          cx.stop_propagation();
          closeOverlay(props().overlay);
          return;
        }
        const count = this.results.length;
        if (!count || (e.key !== "up" && e.key !== "down")) return;
        this.at = (this.at + (e.key === "down" ? 1 : count - 1)) % count;
        this.scroll.scroll_to_item(this.at);
        cx.stop_propagation();
        cx.notify();
      })
      .child(h_flex().items_center().gap(12)
        .child(div().flex_1().font_semibold().text_size(16).text_color(t.foreground).child("Search Everywhere"))
        .child(div().id("search-close").px(7).py(3).rounded(5).text_size(11).text_color(t.muted).cursor_pointer()
          .hover((s) => s.bg(t.hover)).on_click(() => closeOverlay(props().overlay)).child("Esc")))
      .child(Input.new(this.input).h(36).flex_none().px(10).rounded(7).border_1().border_color(t.accent).bg(t.background).text_size(13).text_color(t.foreground))
      .child(div().text_size(11).text_color(t.muted).child(this.message))
      .child(v_flex().id("search-results").flex_1().min_h(0).overflow_y_scrollbar().track_scroll(this.scroll)
        .children(this.results.map((hit, i) => v_flex().id(`hit-${i}`).flex_none().px(9).py(5).gap(2).rounded(6).cursor_pointer()
          .when(i === this.at, (el) => el.bg(t.selected)).hover((s) => s.bg(t.hover))
          .on_click((_e, cx) => this.open(hit, cx))
          .child(div().truncate().text_size(11).text_color(t.muted).child(hit.label))
          .child(div().truncate().text_size(13).text_color(t.foreground).child(hit.preview)))))
      .child(div().text_size(11).text_color(t.muted).child(`Last ${HISTORY_ROWS} rows per pane · ↑↓ select · Enter jumps to the terminal`));
  }
}
