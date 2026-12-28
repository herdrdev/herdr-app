//! Repository files are only data until a person approves the captured bytes.
use crate::{mods, persist};
use anyhow::{Result, ensure, Context};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::{ErrorKind, Read}, path::{Path, PathBuf}};

struct Captured {
    bytes: Vec<u8>,
    executable: bool,
}
type Files = BTreeMap<PathBuf, Captured>;
pub type Records = BTreeMap<String, Record>;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Record {
    pub approved: Option<String>,
    declined: Option<String>,
    mods: BTreeMap<String, String>,
}

fn mod_id(repo: &str, name: &str) -> String {
    format!("project-{}-{name}", key(repo))
}

pub struct View {
    pub dir: PathBuf,
    pub manifest: Value,
    pub repo: String,
    pub name: String,
}

pub struct Offer {
    pub repo: String,
    pub names: Vec<String>,
    digest: String,
    files: Files,
}

fn key(repo: &str) -> String {
    format!("{:x}", Sha256::digest(repo.as_bytes()))[..16].into()
}

fn generation(home: &Path, repo: &str, digest: &str) -> PathBuf {
    home.join("mods/.projects").join(key(repo)).join(digest)
}

pub fn records(home: &Path) -> Result<Records> {
    let path = home.join("project-mods.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Records::new()),
        Err(e) => return Err(e.into()),
    };
    match parse_records(&bytes) {
        Ok(records) => Ok(records),
        Err(error) => {
            let saved = crate::window::aside(&path, "damaged");
            fs::rename(&path, &saved).with_context(|| format!("Cannot set aside {}", path.display()))?;
            anyhow::bail!("Saved damaged record as {}. {error}", saved.display())
        }
    }
}

fn parse_records(bytes: &[u8]) -> Result<Records> {
    let records: Records = serde_json::from_slice(bytes)?;
    for r in records.values() {
        if let Some(h) = &r.approved {
            ensure!(h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid approved digest");
        }
        for (name, hash) in &r.mods {
            ensure!(mods::valid_name(name) && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid project mod record");
        }
    }
    Ok(records)
}

pub fn views(home: &Path, records: &Records) -> BTreeMap<String, View> {
    let mut out = BTreeMap::new();
    for (repo, record) in records {
        let Some(digest) = &record.approved else { continue };
        for name in record.mods.keys() {
            let id = mod_id(repo, name);
            let dir = generation(home, repo, digest).join(&id);
            if dir.join("main.js").is_file() {
                let manifest = fs::read(dir.join("mod.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                out.insert(id, View { dir, manifest, repo: repo.clone(), name: name.clone() });
            }
        }
    }
    out
}

pub fn main_checkout(cwd: &str) -> Result<Option<String>> {
    let out = crate::spawn::command("git").env("LC_ALL", "C")
        .args(["-C", cwd, "-c", "core.quotePath=false", "worktree", "list", "--porcelain"]).output()?;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        ensure!(error.contains("not a git repository"), "{error}");
        return Ok(None);
    }
    let mut fields = std::str::from_utf8(&out.stdout)?.lines();
    let main = fields.next().and_then(|s| s.strip_prefix("worktree ")).context("Missing main checkout")?;
    if fields.next() == Some("bare") { return Ok(None); }
    let path = fs::canonicalize(main)?;
    let path = path.to_str().context("Invalid checkout path")?;
    #[cfg(windows)]
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        return Ok(Some(rest.strip_prefix(r"UNC\").map_or_else(|| rest.to_owned(), |unc| format!(r"\\{unc}"))));
    }
    Ok(Some(path.to_owned()))
}

fn checked(path: &Path) -> std::io::Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0;
    #[cfg(not(windows))]
    let link = meta.is_symlink();
    if link { return Err(std::io::Error::other(format!("Link in project mods: {}", path.display()))); }
    Ok(meta)
}

fn capture(root: &Path, mod_depth: usize) -> Result<Files> {
    let mut files = Files::new();
    let mut todo = vec![PathBuf::new()];
    let mut left = 16 * 1024 * 1024;
    let mut count = 0;
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let rel = dir.join(entry.file_name());
            let meta = checked(&entry.path())?;
            if meta.is_file() && dir.components().count() == mod_depth && matches!(entry.file_name().to_str(), Some("jsconfig.json" | "gpui-kit.d.ts")) {
                continue;
            }
            count += 1;
            ensure!(count <= 1024 && rel.components().count() <= 16, "Too many project mod files or directories");
            ensure!(rel.to_str().is_some(), "Invalid project mod filename");
            if meta.is_dir() {
                todo.push(rel);
            } else {
                ensure!(meta.is_file(), "Expected a regular file at {}", rel.display());
                let mut bytes = Vec::new();
                fs::File::open(entry.path())?.take(left + 1).read_to_end(&mut bytes)?;
                ensure!(bytes.len() as u64 <= left, "Project mods exceed 16 MiB");
                left -= bytes.len() as u64;
                #[cfg(unix)]
                let executable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
                #[cfg(not(unix))]
                let executable = false;
                files.insert(rel, Captured { bytes, executable });
            }
        }
    }
    Ok(files)
}

fn hash(files: &Files) -> String {
    let mut h = Sha256::new();
    for (path, Captured { bytes, executable }) in files {
        h.update([u8::from(*executable)]);
        for part in [path.as_os_str().as_encoded_bytes(), bytes.as_slice()] {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part);
        }
    }
    format!("{:x}", h.finalize())
}

pub fn offer(repo: &str, record: &Record) -> Result<Option<Offer>> {
    let mut root = PathBuf::from(repo);
    let mut files = Files::new();
    for part in [".herdr", "mods"] {
        root.push(part);
        match checked(&root) {
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            meta => ensure!(meta?.is_dir(), "{} is not a folder", root.display()),
        }
        if part == "mods" { files = capture(&root, 1)?; }
    }
    let mut names = Vec::new();
    for path in files.keys() {
        if let Some(parent) = path.parent().filter(|p| p.components().count() == 1)
            && path.ends_with("main.js")
        {
            let name = parent.to_str().unwrap();
            ensure!(mods::valid_name(name), "Invalid project mod name {name}");
            if let Some(Captured { bytes, .. }) = files.get(&parent.join("mod.json")) {
                ensure!(serde_json::from_slice::<Value>(bytes)?.is_object(), "{name}/mod.json must be an object");
            }
            names.push(name.to_owned());
        }
    }
    let digest = hash(&files);
    if (names.is_empty() && record.mods.is_empty()) || record.approved.as_ref() == Some(&digest) || record.declined.as_ref() == Some(&digest) {
        return Ok(None);
    }
    Ok(Some(Offer { repo: repo.into(), names, files, digest }))
}

fn installed_hash(path: &Path) -> Result<String> {
    ensure!(checked(path)?.is_dir(), "Expected an installed mod directory");
    Ok(hash(&capture(path, 0)?))
}

impl Offer {
    fn stage(&self, tmp: &Path, record: &mut Record) -> Result<()> {
        let repo = key(&self.repo);
        for name in &self.names {
            let id = mod_id(&self.repo, name);
            let dir = tmp.join(&id);
            fs::create_dir(&dir)?;
            let assets = format!(".projects/{repo}/{}/{id}", self.digest);
            for (path, Captured { bytes, executable }) in &self.files {
                let Ok(rel) = path.strip_prefix(name) else { continue };
                let dest = dir.join(rel);
                fs::create_dir_all(dest.parent().unwrap())?;
                let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&dest)?;
                use std::io::Write;
                if let Ok(source) = std::str::from_utf8(bytes) {
                    let mut text = mods::rewrite_mod(source, name, &id, &assets);
                    if rel == Path::new("mod.json") {
                        let mut manifest: Value = serde_json::from_str(&text)?;
                        if let Some(entries) = manifest.get_mut("palette").and_then(Value::as_array_mut) {
                            for entry in entries {
                                if entry["command"] == "mod.open" && entry["args"]["name"] == *name {
                                    entry["args"]["name"] = json!(id);
                                } else if let Some(cmd) = entry["command"].as_str().and_then(|s| s.strip_prefix(&format!("{name}."))) {
                                    entry["command"] = json!(format!("{id}.{cmd}"));
                                }
                            }
                        }
                        text = serde_json::to_string(&manifest)?;
                    }
                    file.write_all(text.as_bytes())?;
                } else {
                    file.write_all(bytes)?;
                }
                #[cfg(unix)]
                if *executable {
                    use std::os::unix::fs::PermissionsExt;
                    let mut permissions = file.metadata()?.permissions();
                    permissions.set_mode(permissions.mode() | 0o100);
                    file.set_permissions(permissions)?;
                }
            }
            record.mods.insert(name.clone(), installed_hash(&dir)?);
        }
        Ok(())
    }

    pub fn decide(&self, home: &Path, approve: bool) -> Result<(Records, Option<PathBuf>)> {
        let mut all = records(home)?;
        let record = all.entry(self.repo.clone()).or_default();
        let mut kept = None;
        if approve {
            *record = Record { approved: Some(self.digest.clone()), ..Default::default() };
            if !self.names.is_empty() {
                let dest = generation(home, &self.repo, &self.digest);
                let parent = dest.parent().unwrap();
                fs::create_dir_all(parent)?;
                let nonce = std::time::SystemTime::UNIX_EPOCH.elapsed()?.as_nanos();
                let tmp = parent.join(format!("tmp-{nonce}"));
                fs::create_dir(&tmp)?;
                let result = (|| -> Result<()> {
                    self.stage(&tmp, record)?;
                    if dest.try_exists()? {
                        if checked(&dest)?.is_dir() && record.mods.iter().all(|(name, expected)| {
                            installed_hash(&dest.join(mod_id(&self.repo, name))).is_ok_and(|h| &h == expected)
                        }) {
                            fs::remove_dir_all(&tmp)?;
                            return Ok(());
                        }
                        let backup = parent.join(format!("saved-{nonce}"));
                        fs::rename(&dest, &backup)?;
                        kept = Some(backup);
                    }
                    fs::rename(&tmp, &dest)?;
                    Ok(())
                })();
                if result.is_err() { let _ = fs::remove_dir_all(tmp); }
                result?;
            }
        } else {
            record.declined = Some(self.digest.clone());
        }
        persist::write_atomic(&home.join("project-mods.json"), serde_json::to_vec_pretty(&all)?)?;
        Ok((all, kept))
    }
}

pub fn retire(home: &Path, repo: &str, old: Record) -> Vec<Result<PathBuf>> {
    let mut notices = Vec::new();
    if let Some(digest) = old.approved {
        let root = generation(home, repo, &digest);
        for (name, expected) in old.mods {
            let path = root.join(mod_id(repo, &name));
            if !path.try_exists().unwrap_or(true) { continue; }
            match installed_hash(&path) {
                Ok(hash) if hash == expected => {
                    if let Err(e) = fs::remove_dir_all(&path) {
                        tracing::warn!("cannot remove old project mod {}: {e}", path.display());
                    }
                }
                Ok(_) => notices.push(Ok(path)),
                Err(e) => notices.push(Err(e.context(format!("Kept {}", path.display())))),
            }
        }
        let _ = fs::remove_dir(root);
    }
    notices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let base = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let root = base.join(format!("herdr-project-{test}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn approval_installs_the_offer_and_removal_keeps_edits() -> Result<()> {
        let home = scratch("approval");
        let repo = home.join("repo");
        let root = repo.join(".herdr/mods");
        let repo = repo.to_str().unwrap();
        for name in ["demo", "other"] {
            fs::create_dir_all(root.join(name))?;
            fs::write(root.join(name).join("main.js"), "v1")?;
        }
        fs::write(root.join("demo/mod.json"), br#"{"palette":[{"command":"mod.open","args":{"name":"demo"}}]}"#)?;
        let first = offer(repo, &Record::default())?.unwrap();
        let (declined, _) = first.decide(&home, false)?;
        assert!(offer(repo, &declined[repo])?.is_none());
        assert!(!home.join("mods").exists());
        fs::write(root.join("demo/main.js"), "v2")?;
        let second = offer(repo, &declined[repo])?.unwrap();
        fs::remove_dir_all(&root)?;
        let personal = home.join("mods").join(format!("project-{}-demo", key(repo)));
        fs::create_dir_all(&personal)?;
        fs::write(personal.join("main.js"), "private")?;
        let (approved, _) = second.decide(&home, true)?;
        assert!(second.decide(&home, true)?.1.is_none(), "identical generation reused");
        let installed = views(&home, &approved);
        let id = &mod_id(repo, "demo");
        assert_eq!(fs::read_to_string(personal.join("main.js"))?, "private");
        let demo = &installed[id];
        assert_eq!(demo.manifest["palette"][0]["args"]["name"], *id);
        assert_eq!(fs::read_to_string(demo.dir.join("main.js"))?, "v2");
        fs::write(demo.dir.join("main.js"), "edited")?;
        let removal = offer(repo, &approved[repo])?.unwrap();
        let (empty, _) = removal.decide(&home, true)?;
        assert!(views(&home, &empty).is_empty());
        assert_eq!(retire(&home, repo, approved[repo].clone()).into_iter().collect::<Result<Vec<_>>>()?, vec![demo.dir.clone()]);
        assert!(!installed[&mod_id(repo, "other")].dir.exists());
        let (_, backup) = second.decide(&home, true)?;
        assert_eq!(fs::read_to_string(backup.unwrap().join(id).join("main.js"))?, "edited");
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_in_parents_and_files() -> Result<()> {
        use std::os::unix::fs::symlink;
        let home = scratch("links");
        let repo = home.to_str().unwrap();
        symlink(&home, home.join(".herdr"))?;
        assert!(offer(repo, &Record::default()).is_err());
        fs::remove_file(home.join(".herdr"))?;
        let dir = home.join(".herdr/mods/demo");
        fs::create_dir_all(&dir)?;
        symlink(home.join("outside"), dir.join("main.js"))?;
        assert!(offer(repo, &Record::default()).is_err());
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[test]
    fn damaged_records_are_set_aside() -> Result<()> {
        let home = scratch("record");
        let path = home.join("project-mods.json");
        let digest = "a".repeat(64);
        for (name, hash) in [("../evil", digest.as_str()), ("demo", "../outside")] {
            let bytes = serde_json::to_vec(&json!({"repo":{"approved":hash,"declined":null,"mods":{(name):digest}}}))?;
            fs::write(&path, bytes)?;
            assert!(records(&home).err().unwrap().to_string().contains("project-mods.json.damaged"));
            assert!(records(&home)?.is_empty());
        }
        assert_eq!(fs::read_dir(&home)?.count(), 2);
        fs::create_dir(&path)?;
        assert!(records(&home).is_err());
        assert!(path.is_dir());
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[test]
    fn generated_files_only_at_mod_roots_are_ignored() -> Result<()> {
        let home = scratch("generated");
        let repo = home.to_str().unwrap();
        let dir = home.join(".herdr/mods/demo");
        fs::create_dir_all(dir.join("nested"))?;
        fs::write(dir.join("main.js"), "v1")?;
        let generated = ["jsconfig.json", "gpui-kit.d.ts"];
        for name in generated { fs::write(dir.join(name), "generated")?; }
        let (records, _) = offer(repo, &Record::default())?.unwrap().decide(&home, true)?;
        let installed = &views(&home, &records)[&mod_id(repo, "demo")].dir;
        for name in generated {
            assert!(!installed.join(name).exists());
            fs::write(installed.join(name), "local")?;
            fs::remove_file(dir.join(name))?;
        }
        assert_eq!(installed_hash(installed)?, records[repo].mods["demo"]);
        assert!(offer(repo, &records[repo])?.is_none());
        fs::write(dir.join("nested/jsconfig.json"), "asset")?;
        assert!(offer(repo, &records[repo])?.is_some());
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[test]
    fn bounded_capture() -> Result<()> {
        let home = scratch("limits");
        let big = home.join("big");
        fs::File::create(&big)?.set_len(16 * 1024 * 1024 + 1)?;
        assert!(capture(&home, 1).is_err());
        fs::remove_file(big)?;
        fs::create_dir_all(home.join("a/".repeat(17)))?;
        assert!(capture(&home, 1).is_err());
        fs::remove_dir_all(home.join("a"))?;
        for i in 0..1025 { fs::File::create(home.join(i.to_string()))?; }
        assert!(capture(&home, 1).is_err());
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn executable_changes_need_approval() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("exec");
        let repo = home.to_str().unwrap();
        let dir = home.join(".herdr/mods/demo");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("main.js"), "")?;
        let script = dir.join("run.sh");
        fs::write(&script, "exit 0")?;
        let (first, _) = offer(repo, &Record::default())?.unwrap().decide(&home, true)?;
        fs::set_permissions(script, fs::Permissions::from_mode(0o755))?;
        let (next, _) = offer(repo, &first[repo])?.unwrap().decide(&home, true)?;
        let installed = views(&home, &next).into_values().next().unwrap();
        assert_ne!(fs::metadata(installed.dir.join("run.sh"))?.permissions().mode() & 0o100, 0);
        fs::remove_dir_all(home)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn deletion_failure_does_not_raise_a_notice() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("retire");
        let repo = home.to_str().unwrap();
        let dir = home.join(".herdr/mods/demo");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("main.js"), "demo")?;
        let (approved, _) = offer(repo, &Record::default())?.unwrap().decide(&home, true)?;
        let installed = views(&home, &approved).into_values().next().unwrap().dir;
        fs::set_permissions(&installed, fs::Permissions::from_mode(0o555))?;
        let notices = retire(&home, repo, approved[repo].clone());
        if installed.exists() { fs::set_permissions(&installed, fs::Permissions::from_mode(0o755))?; }
        fs::remove_dir_all(home)?;
        assert!(notices.is_empty(), "{notices:?}");
        Ok(())
    }

    #[test]
    fn linked_checkout_uses_main() -> Result<()> {
        let root = scratch("worktrees");
        for args in [vec!["init", "main"], vec!["-C","main","-c","user.name=Test","-c","user.email=test@example.com","commit","--allow-empty","-m","initial"],
            vec!["-C","main","worktree","add","--detach","../linked"]] {
            assert!(crate::spawn::command("git").current_dir(&root).args(args).status()?.success());
        }
        let main = main_checkout(root.join("main").to_str().unwrap())?.unwrap();
        assert_eq!(main_checkout(root.join("linked").to_str().unwrap())?, Some(main));
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
