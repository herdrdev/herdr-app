import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { checking, shared } from "herdr";
import { endpoint } from "../mm-api.js";

const names = new Map([["anthropic", "Anthropic"], ["openai-codex", "OpenAI Codex"], ["openai", "OpenAI"], ["google", "Google"]]);
const changed = "Account changed. Refresh to see your accounts.";

// This view never reads Agent files, calls a provider or writes account names
// into shared state. A new request (or leaving the page) retires the old one.
function current(list) {
  return list.session === shared("mm.sessionChanged") && list.catalog === shared("mm.catalog")?.account;
}

export const providersPage = {
  refreshProviders(cx) {
    if (checking()) return;
    const list = this.providerList = { session: shared("mm.sessionChanged"), catalog: shared("mm.catalog")?.account, busy: true };
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const api = await endpoint();
        if (!api) { list.message = "Start Megamind CLI (mm) and refresh."; return; }
        const headers = { Authorization: "Bearer " + api.token };
        const status = await fetch(api.url + "/v1/status", { headers });
        if (!status.ok) throw Error();
        const { signed_in, account, features } = await status.json();
        if (!signed_in || !account?.id) { list.message = "Sign in to Megamind to see Agent accounts."; return; }
        if (!features?.includes("agent_providers_v1")) {
          list.message = "Update Megamind CLI (mm) in Settings → Updates to see Agent accounts.";
          return;
        }
        if (list !== this.providerList || !current(list)) return;
        if (list.catalog && list.catalog !== account.id) { list.message = changed; return; }
        const response = await fetch(api.url + "/v1/agent/providers", {
          headers: { ...headers, "Megamind-Account": account.id },
        });
        if (response.status === 409) { list.message = changed; return; }
        if (!response.ok) throw Error();
        const { providers } = await response.json();
        if (!Array.isArray(providers) || !providers.every(p => typeof p?.id === "string" && Array.isArray(p.accounts)
          && p.accounts.every(a => typeof a?.name === "string" && typeof a.default === "boolean"))) throw Error();
        if (list === this.providerList && current(list)) list.groups = providers;
      } catch {
        list.message = "Couldn’t read Agent accounts. Check that Megamind CLI (mm) is running.";
      } finally {
        if (list === this.providerList) { list.busy = false; cx.notify(); }
      }
    });
  },

  providers(t) {
    const list = this.providerList;
    const message = !list ? "Loading accounts…" : !current(list) ? changed : list.busy ? "Loading accounts…" : list.message;
    const groups = message ? [] : list.groups;
    return v_flex().w_full().gap(16)
      .child(h_flex().items_center().gap(12).flex_wrap()
        .child(v_flex().flex_grow(1).flex_basis(180).gap(4)
          .child(div().text_size(14).font_semibold().text_color(t.foreground).child("Agent accounts"))
          .child(div().text_size(12).line_height("17px").text_color(t.muted)
            .child("Accounts on this computer. A session can use a different account from the profile default.")))
        .child(this.button(t, "st-providers-refresh", "Refresh", list?.busy ? null : (_e, cx) => this.refreshProviders(cx))))
      .when(!groups.length, el => el.child(this.card(t, [this.row(t, message ?? "No accounts linked yet.")])))
      .children(groups.map(({ id, accounts }) => this.group(t, names.get(id) ?? id,
        accounts.map(a => this.row(t, a.name || "Unnamed login", null, a.default ? this.pill(t, "Profile default") : null)),
        null, `${accounts.length} ${accounts.length === 1 ? "account" : "accounts"}`)))
      .child(this.caption(t, "Manage accounts in Agent with /accounts."));
  },
};
