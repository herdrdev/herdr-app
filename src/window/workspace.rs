//! Private Desktop adapter (FORK.md). `space.new` does not return an ID to
//! mods and there's no mod hook between assigning an ID and starting a shell.
//! Use the normal local launch path, not a shell wrapper or a pending map.
use super::*;
use herdr_shell::{HostError, HostModule, HostValue};

pub struct Workspace {
    args: Value,
    record: Value,
    reply: async_channel::Sender<String>,
}

// Only installed for the bundled mm-new-space dialog, not the shared mod API.
pub(crate) fn install(module: HostModule) -> HostModule {
    module.async_function("launchWorkspace", |a| {
        let args = mods::from_host(a.value(0)?);
        let record = mods::from_host(a.value(1)?);
        let (reply, rx) = async_channel::bounded(1);
        mods::request(Request::Workspace(Workspace {
            args,
            record,
            reply,
        }));
        Ok(async move {
            rx.recv().await.map(HostValue::Str).map_err(|_| {
                HostError::new("Could not open workspace. Check Spaces before retrying.")
            })
        })
    })
}

impl AppWindow {
    pub(super) fn open_workspace(
        &mut self,
        workspace: Workspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.require_document(None).is_err() || !current(&workspace.record) {
            return;
        }
        let mut args = workspace.args.clone();
        if !args.is_object() || Self::arg(&args, "folder").is_none() {
            return;
        }
        args["machine"] = json!("");
        if let Ok(Some(launch)) = self.prepare_launch("space.new", &args, true, window) {
            self.start_launch(launch, "space.new", None, Some(workspace), window, cx);
        }
    }
}

impl Workspace {
    pub(super) fn committed(self, id: String) {
        let _ = self.reply.try_send(id);
    }
}

fn current(record: &Value) -> bool {
    let catalog = mods::shared("mm.catalog").unwrap_or_default();
    record["account"].as_str().is_some_and(|s| !s.is_empty())
        && catalog["account"] == record["account"]
}

pub(super) fn destination(launch: &TerminalLaunch, opening: Option<&Workspace>) -> Option<String> {
    if launch.machine.is_some() {
        return None;
    }
    let catalog = mods::shared("mm.catalog")?;
    let account = catalog["account"].as_str()?;
    if let Some(opening) = opening {
        return route(&catalog, &opening.record);
    }
    if matches!(launch.target, LaunchTarget::Space { .. }) {
        return None;
    }
    let key = json!([account, launch.space]).to_string();
    if let Some(records) = mods::shared("mm.spaces")
        && let Some(record) = records.get(key)
    {
        return route(&catalog, record);
    }
    // Old folder-keyed records are usable only after the mod has authenticated
    // the membership and resolved a single local ID, never by name or branch.
    let team = mods::shared("mm.teamSpaces")?;
    if team["account"] != account
        || team["session"] != mods::shared("mm.sessionChanged").unwrap_or_default()
    {
        return None;
    }
    let mut rows = team["rows"]
        .as_array()?
        .iter()
        .filter(|s| s["localId"] == launch.space && s["work"] == true);
    let row = rows.next()?;
    if rows.next().is_some() {
        return None;
    }
    target(row["slug"].as_str()?, row["id"].as_str()?)
}

fn route(catalog: &Value, record: &Value) -> Option<String> {
    let account = catalog["account"].as_str()?;
    let company = record["company"].as_str()?;
    if account.is_empty()
        || record["account"] != account
        || record["hub"]["account"] != account
        || record["noCheckout"] == true
        || record["shared"] == false
    {
        return None;
    }
    let companies = catalog["companies"].as_array()?;
    if !companies.iter().any(|c| {
        c["slug"] == company
            && c["role"] != "guest"
            && c["user"].as_str().is_some_and(|s| !s.is_empty())
    }) {
        return None;
    }
    target(company, record["hub"]["id"].as_str()?)
}

fn target(company: &str, id: &str) -> Option<String> {
    let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    ((1..=40).contains(&company.len())
        && company.bytes().all(|c| valid(c) || c == b'-')
        && id.len() == 15
        && id.bytes().all(valid))
    .then(|| format!("{company}:{id}"))
}

#[cfg(test)]
mod tests {
    use super::{route, target};
    use serde_json::{Value, json};

    #[test]
    fn explicit_binding_only_for_the_current_member_and_checkout() {
        let mut catalog =
            json!({"account":"a", "companies":[{"user":"ana","role":"member","slug":"acme"}]});
        let mut record = json!({"company":"acme","account":"a","project":"web","branch":"main", "shared":true,
            "hub":{"account":"a","id":"123456789012345"}});
        assert_eq!(
            route(&catalog, &record).as_deref(),
            Some("acme:123456789012345")
        );
        for (key, value) in [
            ("account", json!("b")),
            ("company", json!("other")),
            ("noCheckout", json!(true)),
            ("shared", json!(false)),
            ("hub", Value::Null),
        ] {
            let mut bad = record.clone();
            bad[key] = value;
            assert_eq!(route(&catalog, &bad), None);
        }
        record["hub"]["id"] = json!("abcdefghijklmno");
        assert_eq!(
            route(&catalog, &record).as_deref(),
            Some("acme:abcdefghijklmno")
        );
        catalog["companies"][0]["role"] = json!("guest");
        assert_eq!(route(&catalog, &record), None);
        assert_eq!(target("acme", "unexpected:1234"), None);
        assert_eq!(target("acme:other", "123456789012345"), None);
    }
}
