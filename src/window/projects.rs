use super::*;
use crate::project_mods::{self as project, Offer, Records, View as ProjectView};

#[derive(Default)]
pub(super) struct Projects {
    records: Records,
    views: BTreeMap<String, (Found, ProjectView)>,
    known: HashMap<String, String>,
    errors: HashMap<String, String>,
    pane: Option<String>,
    space: Option<String>,
    pub(super) opener: Option<String>,
    cwd: Option<String>,
    repo: Option<String>,
    offer: Option<Arc<Offer>>,
    busy: bool,
    check: bool,
}

impl AppWindow {
    pub(super) fn restore_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.projects.busy = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async {
                let home = mods::app_dir();
                project::records(&home).map(|records| {
                    let views = project::views(&home, &records);
                    (records, views)
                })
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.projects.busy = false;
                match result {
                    Ok((records, views)) => {
                        for task in this.apply_projects(None, records, views, window, cx) { task.detach(); }
                    }
                    Err(e) => this.error_notice("Cannot read project mods", &e.to_string(), window, cx),
                }
            });
        }).detach();
    }

    fn project_cwd(&self, window: &Window, cx: &App) -> Option<String> {
        if crate::wsl::active().is_some() { return None; }
        if self.model.focused_pane() == self.projects.pane && self.shown_overlays().any(|o| o.kind.modal_keys())
            && !self.terms.values().any(|t| t.view.read(cx).owns_keyboard_focus(window, cx))
        {
            return self.projects.cwd.clone();
        }
        let pane = self.model.focused_pane();
        let content = pane.as_ref().and_then(|p| self.model.active_tab()?.root.find(p)?.content());
        if let Some(Content::Mod { name, .. }) = content && let Some((_, view)) = self.projects.views.get(name) {
            return Some(view.repo.clone());
        }
        if let Some(term) = self.focused_terminal(window, cx) {
            if term.address.contains('/') { return None; }
            if let Some(cwd) = self.cwds.get(&term.address) { return Some(cwd.clone()); }
        }
        let space = self.model.active_space()?;
        if space.machine.is_some() { return None; }
        if self.projects.space.as_ref() == Some(&space.id) && matches!(content, Some(Content::Mod { .. })) {
            return self.projects.cwd.clone();
        }
        let terminal = space.active_tab().and_then(|tab| tab.root.terminals().into_iter().find_map(|pane| {
            let address = self.pane_term(&pane.id).map(|t| t.address.as_str()).or_else(|| pane.terminal())?;
            self.cwds.get(address).filter(|_| !address.contains('/')).cloned()
        }));
        terminal.or_else(|| Some(space.folder.clone()))
    }

    pub(super) fn track_projects(&mut self, window: &mut Window, cx: &mut Context<Self>, recheck: bool) {
        let cwd = self.project_cwd(window, cx);
        self.projects.pane = self.model.focused_pane();
        self.projects.space = self.model.active_space().map(|s| s.id.clone());
        if self.projects.cwd != cwd {
            self.projects.cwd = cwd.clone();
            self.projects.offer = None;
            self.projects.check = true;
            let repo = cwd.as_deref().and_then(|dir| {
                std::path::Path::new(dir).ancestors().find_map(|a| self.projects.known.get(a.to_str()?)).cloned()
                    .or_else(|| self.projects.repo.clone().filter(|r| std::path::Path::new(dir).starts_with(r)))
            });
            self.show_project(repo, window, cx);
            cx.notify();
        }
        let p = &mut self.projects;
        p.check |= recheck;
        let Some(cwd) = cwd else { return };
        if !p.check || p.busy || p.offer.is_some() { return; }
        p.check = false;
        p.busy = true;
        let records = p.records.clone();
        cx.spawn_in(window, async move |this, cx| {
            let asked = cwd.clone();
            let answer = cx.background_executor().spawn(async move {
                let Ok(repo) = project::main_checkout(&asked) else { return None };
                let result = match &repo {
                    Some(r) => project::offer(r, records.get(r).unwrap_or(&Default::default())),
                    None => Ok(None),
                };
                Some((repo, result))
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.projects.busy = false;
                if this.projects.cwd.as_ref() != Some(&cwd) { return; }
                let Some((repo, result)) = answer else { return };
                if let Some(r) = &repo { this.projects.known.insert(cwd.clone(), r.clone()); }
                else { this.projects.known.remove(&cwd); }
                this.show_project(repo.clone(), window, cx);
                if let Some(repo) = repo {
                    match result {
                        Ok(offer) => {
                            this.projects.errors.remove(&repo);
                            this.projects.offer = offer.map(Arc::new);
                        }
                        Err(e) => {
                            let message = e.to_string();
                            if this.projects.errors.insert(repo, message.clone()).as_ref() != Some(&message) {
                                this.error_notice("Cannot read project mods", &message, window, cx);
                            }
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn show_project(&mut self, repo: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.repo == repo { return; }
        let had_modal = self.shown_overlays().any(|o| o.kind.modal_keys());
        if let Some(o) = self.overlays.iter_mut().rev().find(|o| o.project.is_some() && o.kind.modal_keys() && o.focus.contains_focused(window, cx)) {
            o.return_focus = window.focused(cx).map(|f| f.downgrade());
        }
        self.projects.repo = repo;
        if self.projects.views.is_empty() { return; }
        if self.copies.get("overlay:palette").is_some_and(|c| c.inst.props["projects"].as_array().is_some_and(|entries| !entries.is_empty())) {
            self.close_overlay("palette", window, cx);
        }
        if self.overlays.iter().any(|o| o.project.is_some()) {
            self.sync(window, cx);
        } else {
            self.publish_shown_copies();
        }
        let modal = self.shown_overlays().rev().find(|o| o.kind.modal_keys());
        if let Some(focus) = modal.and_then(|o| o.return_focus.as_ref()?.upgrade()) {
            focus.focus(window, cx);
        } else if had_modal || modal.is_some() {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn shown_overlays(&self) -> impl DoubleEndedIterator<Item = &Overlay> {
        self.overlays.iter().filter(|o| o.project.as_ref().is_none_or(|name| self.project_shown(name)))
    }

    pub(super) fn project_owner(&self, name: &str) -> Option<String> {
        (!self.folders.contains_key(name) && self.projects.views.contains_key(name)).then(|| name.to_owned())
    }

    pub(super) fn project_shown(&self, name: &str) -> bool {
        self.projects.views.get(name).is_none_or(|(_, view)| self.projects.repo.as_ref() == Some(&view.repo))
    }

    pub(super) fn project_folder(&self, id: &str) -> Option<&Found> {
        self.projects.views.get(id).map(|(folder, _)| folder)
    }

    pub(super) fn project_palette(&self, window: &Window, cx: &App) -> Vec<Value> {
        if self.project_cwd(window, cx) != self.projects.cwd { return vec![]; }
        self.projects.views.iter().filter_map(|(id, (_, v))| {
            (Some(&v.repo) == self.projects.repo.as_ref() && !self.folders.contains_key(id))
                .then(|| json!({"id":id,"name":v.name,"palette":v.manifest["palette"],"open":self.copies.contains_key(&format!("overlay:mod-{id}"))}))
        }).collect()
    }

    pub(super) fn overlay_defaults(&self, id: &str, folder: &Found) -> Value {
        if let Some((_, view)) = self.projects.views.get(id).filter(|_| !self.folders.contains_key(id)) {
            return view.manifest.get("overlay").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
        }
        mod_overlay(&folder.dir)
    }

    fn decide_project(&mut self, offer: &Arc<Offer>, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_cwd(window, cx) != self.projects.cwd || !self.projects.offer.as_ref().is_some_and(|o| Arc::ptr_eq(o, offer)) { return; }
        let offer = self.projects.offer.take().unwrap();
        self.projects.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let repo = offer.repo.clone();
            let result = cx.background_executor().spawn(async move {
                let home = mods::app_dir();
                offer.decide(&home, yes).map(|(records, saved)| {
                    let views = yes.then(|| project::views(&home, &records));
                    (records, views, saved)
                })
            }).await;
            let old = this.update_in(cx, |this, window, cx| {
                this.projects.check = true;
                this.projects.busy = false;
                match result {
                    Ok((records, Some(views), saved)) => {
                        let old = this.projects.records.remove(&repo);
                        let closing = this.apply_projects(Some(&repo), records, views, window, cx);
                        if let Some(path) = saved { this.layout_notice("Kept previous project mods", &path.display().to_string(), window, cx); }
                        this.projects.busy = true;
                        return Some((old.unwrap_or_default(), closing));
                    }
                    Ok((records, None, _)) => this.projects.records = records,
                    Err(e) => this.error_notice("Could not save project mods", &e.to_string(), window, cx),
                }
                None
            });
            if let Ok(Some((old, closing))) = old {
                for task in closing { task.await; }
                let result = cx.background_executor().spawn(async move { project::retire(&mods::app_dir(), &repo, old) }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.projects.busy = false;
                    for notice in result {
                        match notice {
                            Ok(path) => this.layout_notice("Kept edited project mod", &path.display().to_string(), window, cx),
                            Err(e) => this.error_notice("Could not clean up project mods", &format!("{e:#}"), window, cx),
                        }
                    }
                });
            }
        }).detach();
    }

    pub(super) fn apply_projects(&mut self, decided: Option<&str>, records: Records, views: BTreeMap<String, ProjectView>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Task<()>> {
        self.projects.records = records;
        let mut changed = HashSet::new();
        let affected = |v: &ProjectView| decided.is_none_or(|repo| v.repo == repo);
        let old: BTreeMap<_, _> = self.projects.views.extract_if(.., |_, (_, v)| affected(v)).collect();
        for (id, view) in views.into_iter().filter(|(_, v)| affected(v)) {
            if self.folders.contains_key(&id) {
                self.layout_notice("Skipped project mod", &format!("{id} already exists"), window, cx);
                continue;
            }
            if old.get(&id).is_none_or(|(_, v)| v.dir != view.dir) { changed.insert(id.clone()); }
            let folder = Found {
                dir: view.dir.clone(), has_view: true, hint: serde_json::from_value(view.manifest.clone()).unwrap_or_default(),
                stamp: SystemTime::UNIX_EPOCH, link_rules: Default::default(), manifest_error: None,
            };
            self.projects.views.insert(id, (folder, view));
        }
        let removed = |name: &String| old.contains_key(name) && !self.projects.views.contains_key(name) && !self.folders.contains_key(name);
        let gone: Vec<_> = self.model.tabs().flat_map(|t| t.root.panes()).filter_map(|n| match n.content() {
            Some(Content::Mod {name, ..}) if removed(name) => Some(n.id.clone()),
            _ => None,
        }).collect();
        let close: Vec<_> = self.overlays.iter().filter(|o| o.project.as_ref().is_some_and(removed)
            || o.instance.as_ref().is_some_and(|inst| removed(&inst.name))).map(|o| o.id.clone()).collect();
        let slots: Vec<_> = self.copies.iter().filter(|(_, c)| changed.contains(&c.inst.name) || removed(&c.inst.name)).map(|(s, _)| s.clone()).collect();
        let closing = slots.iter().filter_map(|s| self.close_copy(s, window, cx)).collect();
        if !gone.is_empty() {
            for id in gone { self.model.remove_pane(&id); }
            self.save();
        }
        for id in close { self.close_overlay(&id, window, cx); }
        if !old.is_empty() || !changed.is_empty() { self.sync(window, cx); }
        closing
    }

    pub(super) fn project_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let offer = self.projects.offer.as_ref()?;
        let update = self.projects.records.get(&offer.repo).is_some_and(|r| r.approved.is_some());
        let count = offer.names.len();
        let title = if update { "Project mods changed. Update?".into() }
            else if count == 1 { "This project has 1 mod. Use it?".into() }
            else { format!("This project has {count} mods. Use them?") };
        let button = |label: &'static str, yes| {
            let snapshot = offer.clone();
            div().id(label).cursor_pointer().rounded_md().px(settings::z(10.0)).py(settings::z(6.0))
                .bg(c("raised")).hover(|s| s.text_color(c("accent"))).child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.decide_project(&snapshot, yes, window, cx)))
        };
        Some(div().occlude().w(settings::z(360.0)).flex_none().flex().flex_col().gap(settings::z(6.0))
            .p(settings::z(14.0)).rounded_lg().bg(c("popover")).border_1().border_color(c("border"))
            .text_size(settings::z(13.0)).text_color(c("foreground"))
            .child(title).child(div().text_color(c("dim")).child(offer.repo.clone()))
            .child(if count == 0 { "Remove all project mods".into() } else { offer.names.join(", ") })
            .child("These mods can run programs as you.")
            .child(div().flex().justify_end().gap(settings::z(8.0)).child(button("Not now", false))
                .child(button(if update { "Update" } else { "Use mods" }, true))).into_any_element())
    }
}
