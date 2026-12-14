import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { openOverlay, pickFolder } from "herdr";
import { mmApi, mmCall, norm } from "./mm.js";

const icon = (name) => svg(`mods/workspace-chrome/${name}.svg`).size(13);
const key = (slug, id) => `${slug}/${id}`;
const match = (plan, slug, id) => plan.companies?.find((c) => c.slug === slug)?.matched?.find((m) => m.project_id === id);

// Matches are hints, not mappings. Never publish them to the other mods (or infer
// ownership from a folder name). Only mm can confirm a link for this account.
export class Discovery {
  constructor(account, linked) {
    this.account = account;
    this.linked = linked;
    this.found = new Map();
  }

  // One read-only search per set of unlinked projects, not every sidebar poll.
  update(cx, projects) {
    const missing = Object.entries(projects).flatMap(([slug, list]) => list.filter((p) => !p.folder).map((p) => key(slug, p.id)));
    const added = missing.some((id) => !this.missing?.has(id));
    this.missing = new Set(missing);
    if (added) this.search(cx);
  }

  async client() {
    const api = await mmApi();
    if (!api || !this.account) throw Error("Sign in to Megamind first.");
    return (method, path, body) => mmCall(api, method, path, body, this.account);
  }

  async checkAccount(mm) {
    const status = await mm("GET", "/v1/status");
    if (!status.signed_in || status.account?.id !== this.account) throw Error("Megamind account changed. Refresh Projects.");
    return status;
  }

  search(cx) {
    const scan = this.scan = {};
    this.note = "Looking for folders…";
    this.choice = this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const mm = await this.client();
        const plan = await mm("GET", "/v1/onboard/plan?dry_run=true");
        await this.checkAccount(mm);
        if (scan !== this.scan) return;
        this.found.clear();
        for (const c of plan.companies ?? []) for (const m of c.matched ?? []) {
          if (m.folder && m.by !== "already_mapped") this.found.set(key(c.slug, m.project_id), m);
        }
        this.note = plan.partial ? "Search incomplete. Choose a folder to link it." : null;
      } catch {
        if (scan !== this.scan) return;
        this.note = "Search unavailable. You can still choose a folder.";
      }
      this.scan = null;
      cx.notify();
    });
  }

  // Additional scan roots are persistent and device-wide. Append only the
  // selected directory; don't reset roots configured by mm or the old app.
  addRoot(cx) {
    cx.spawn(async (cx) => {
      try {
        const folder = await pickFolder({ prompt: "Include folder in future Megamind searches" });
        if (!folder) return;
        const mm = await this.client();
        const { roots } = await mm("GET", "/v1/onboard/scan-roots");
        await this.checkAccount(mm);
        if (!roots.some((r) => norm(r) === norm(folder))) {
          await mm("PUT", "/v1/onboard/scan-roots", { roots: [...roots, folder] });
        }
        this.search(cx);
      } catch {
        this.note = "Could not add this search folder. Choose the individual project below.";
        cx.notify();
      }
    });
  }

  choose(cx, slug, p) {
    cx.spawn(async (cx) => {
      const folder = await pickFolder({ prompt: `Link to ${p.title || p.id}` }).catch(() => null);
      if (folder) { this.choice = { slug, p, folder }; this.error = null; }
      cx.notify();
    });
  }

  link(cx, choice) {
    if (this.saving) return;
    this.saving = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const { slug, p, folder, suggested } = choice;
        const mm = await this.client();
        const path = `/v1/companies/${encodeURIComponent(slug)}/projects`;
        const status = await this.checkAccount(mm);
        if (!status.features?.includes("account_bound_company_writes_v1")) throw Error("Update mm in Settings → Updates to link a folder.");
        const current = (await mm("GET", path)).find((x) => x.id === p.id);
        if (!current || current.folder) throw Error("Project changed. Refresh the list.");
        if (suggested) {
          // Recheck the suggestion, but only write through the account-bound map route.
          const plan = await mm("GET", "/v1/onboard/plan?dry_run=true");
          const fresh = match(plan, slug, p.id);
          if (fresh?.by !== suggested || norm(fresh.folder) !== norm(folder)) throw Error("Folder changed. Search again.");
        }
        const mapped = await mm("PUT", `${path}/${encodeURIComponent(p.id)}/folder`, { folder });
        if (!mapped?.folder) throw Error("Refresh Projects to verify the linked folder.");
        this.choice = null;
        this.linked(cx, { ...choice, folder: mapped.folder });
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
        cx.notify();
      }
    });
  }

  action(t, id, title, click, glyph) {
    return h_flex().id(id).gap(6).items_center().px(6).py(5).rounded(5).text_size(12).text_color(t.muted)
      .when(!this.saving, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(click))
      .when(Boolean(glyph), (el) => el.child(icon(glyph))).child(title);
  }

  row(t, slug, p) {
    const m = this.found.get(key(slug, p.id));
    const choice = this.choice?.slug === slug && this.choice.p.id === p.id ? this.choice : null;
    const cancel = (_e, cx) => { this.choice = this.error = null; cx.notify(); };
    const pick = (_e, cx) => this.choose(cx, slug, p);
    return v_flex().id("unlinked-" + p.id).mx(8).flex_none().rounded(7)
      .when(Boolean(choice), (el) => el.bg(t.background))
      .child(h_flex().id("find-" + p.id).items_center().px(8).h(30).gap(7).rounded(7).text_size(13).text_color(t.muted)
        .when(!this.saving, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(choice ? cancel : !m ? pick : (_e, cx) => {
          this.choice = { slug, p, folder: m.folder, suggested: m.by };
          this.error = null;
          cx.notify();
        }))
        .child(icon(m ? "folder" : "folder-plus"))
        .child(div().flex_1().min_w(0).truncate().child(p.title || p.id))
        .child(div().text_size(11.5).text_color(t.dim).child(choice ? "Cancel" : m ? "Link…" : "Choose…")))
      .when(Boolean(choice), (el) => el.child(v_flex().px(8).pb(6).gap(4)
        .child(div().text_size(11.5).text_color(t.muted).child(choice.suggested === "name" ? "Name match only. Check the folder:" : "Link this folder?"))
        .child(div().text_size(12).text_color(t.foreground).child(choice.folder))
        .when(Boolean(this.error), (e) => e.child(div().text_size(12).text_color(t.blocked).child(this.error)))
        .child(h_flex().flex_wrap().child(this.action(t, "link-confirm", this.saving ? "Linking…" : "Link & open", (_e, cx) => this.link(cx, choice), "check"))
          .child(this.action(t, "link-other", "Other folder…", pick)))));
  }

  render(t, slug, missing, onboard) {
    const found = missing.filter((p) => this.found.has(key(slug, p.id)));
    const rest = missing.filter((p) => !this.found.has(key(slug, p.id)));
    const label = (s) => div().px(16).pt(7).pb(3).text_size(11.5).text_color(t.dim).child(s);
    return v_flex().flex_none()
      .when(found.length > 0, (el) => el.child(label("Found on this computer")).children(found.map((p) => this.row(t, slug, p))))
      .when(Boolean(this.note), (el) => el.child(label(this.note)))
      .child(h_flex().px(10).gap(4).flex_wrap()
        .child(this.action(t, "find-all", "Set up projects…", () => openOverlay(onboard), "layers"))
        .when(!this.scan, (el) => el.child(this.action(t, "find-again", "Rescan", (_e, cx) => this.search(cx), "search"))
          .child(this.action(t, "find-root", "Add search folder…", (_e, cx) => this.addRoot(cx), "folder-plus"))))
      .when(rest.length > 0, (el) => el.child(label("Not linked · choose a local folder")).children(rest.map((p) => this.row(t, slug, p))));
  }
}
