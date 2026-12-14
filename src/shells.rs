//! Windows: the shells a new terminal can start in (PowerShell 7, Windows
//! PowerShell, Command Prompt, Git Bash), and starting one as administrator
//! through Windows' own sudo in its inline mode (Settings › System › For
//! developers). Only for this computer's terminals when they are Windows ones:
//! not in WSL mode, not on macOS or Linux.
//!
//! Finding them starts no program: files and the registry only (`sys::probe`).
//! `build` and `admin_verdict` decide from what was found, so their rules are
//! tested everywhere.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pwsh,
    PowerShell,
    Cmd,
    GitBash,
}

impl Kind {
    /// In the order lists show them (Windows Terminal's).
    pub const ALL: [Kind; 4] = [Kind::Pwsh, Kind::PowerShell, Kind::Cmd, Kind::GitBash];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Pwsh => "pwsh",
            Kind::PowerShell => "powershell",
            Kind::Cmd => "cmd",
            Kind::GitBash => "git-bash",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Pwsh => "PowerShell 7",
            Kind::PowerShell => "Windows PowerShell",
            Kind::Cmd => "Command Prompt",
            Kind::GitBash => "Git Bash",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    /// The program's name without `.exe`, as a terminal's argv shows it.
    fn program_name(self) -> &'static str {
        match self {
            Kind::Pwsh => "pwsh",
            Kind::PowerShell => "powershell",
            Kind::Cmd => "cmd",
            Kind::GitBash => "bash",
        }
    }
}

/// herdr-core's prompt hook for its own PowerShell (`platform/windows_exec.rs`
/// `PROMPT_HOOK`): PowerShell's `cd` never tells Windows, so without it the core
/// couldn't see the folder. A PowerShell we start ourselves needs the same.
const PROMPT_HOOK: &str = "$global:__hc_prompt = $function:prompt; function global:prompt { $p = & $global:__hc_prompt; \
     $l = $ExecutionContext.SessionState.Path.CurrentLocation; \
     if ($l.Provider.Name -eq 'FileSystem') { try { [Environment]::CurrentDirectory = $l.ProviderPath } catch {} }; $p }";

/// Where each shell's program was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub pwsh: Option<PathBuf>,
    /// PowerShell 7 is on PATH, so it is the core's own shell (else Windows PowerShell).
    pub pwsh_on_path: bool,
    pub powershell: Option<PathBuf>,
    pub cmd: Option<PathBuf>,
    pub git_bash: Option<PathBuf>,
}

/// Windows' sudo, as the file system and the registry describe it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sudo {
    /// `%SystemRoot%\System32\sudo.exe` (Windows 11 24H2 and later).
    pub program: Option<PathBuf>,
    /// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo` `Enabled`:
    /// 0 off, 1 in a new window, 2 with input disabled, 3 inline.
    pub setting: Option<u32>,
    /// `HKLM\SOFTWARE\Policies\Microsoft\Windows\Sudo` `Enabled`: the most it may be.
    pub policy: Option<u32>,
    /// Herdr itself runs as administrator.
    pub elevated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shell {
    pub kind: Kind,
    pub program: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Admin {
    pub ok: bool,
    /// Why not, and how to fix it. None: nothing to offer (no sudo on this Windows).
    pub reason: Option<String>,
    sudo: Option<PathBuf>,
}

/// The shells this computer can start, and whether as administrator.
#[derive(Clone, Debug, PartialEq)]
pub struct Shells {
    pub list: Vec<Shell>,
    pub admin: Admin,
    /// What a terminal started with no argv runs: the core's own shell.
    pub core_default: Kind,
}

/// A shell to start, as administrator or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub kind: Kind,
    program: PathBuf,
    sudo: Option<PathBuf>,
}

pub fn build(found: &Found) -> Vec<Shell> {
    Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            let program = match kind {
                Kind::Pwsh => &found.pwsh,
                Kind::PowerShell => &found.powershell,
                Kind::Cmd => &found.cmd,
                Kind::GitBash => &found.git_bash,
            };
            program.clone().map(|program| Shell { kind, program })
        })
        .collect()
}

/// Whether a terminal can start as administrator. Only sudo's inline mode
/// runs it inside the terminal; the others open a window of their own or take
/// the keyboard away.
pub fn admin_verdict(sudo: &Sudo) -> Admin {
    const WHERE: &str = "Settings › System › For developers";
    let no = |reason: String| Admin { ok: false, reason: Some(reason), sudo: None };
    if sudo.elevated {
        return no("Herdr runs as administrator, so every terminal does.".into());
    }
    let Some(program) = sudo.program.clone() else {
        return Admin { ok: false, reason: None, sudo: None };
    };
    let setting = sudo.setting.unwrap_or(0).min(3);
    // A policy caps the setting (microsoft/sudo: the allowed mode is the lower one).
    if let Some(policy) = sudo.policy.filter(|p| *p < setting) {
        return no(if policy == 0 {
            "Your organization turned Windows sudo off.".into()
        } else {
            "Your organization's policy doesn't allow Windows sudo's Inline mode.".into()
        });
    }
    match setting {
        3 => Admin { ok: true, reason: None, sudo: Some(program) },
        0 => no(format!("Turn on Enable sudo in {WHERE}, and set it to Inline.")),
        1 => no(format!("Windows sudo runs in a new window. Set it to Inline in {WHERE}.")),
        _ => no(format!("Windows sudo runs with input disabled. Set it to Inline in {WHERE}.")),
    }
}

/// The folder in `%ProgramFiles%\PowerShell` to use: a release over a preview,
/// then the highest version.
#[cfg(any(windows, test))]
pub fn pick_pwsh_dir(names: &[String]) -> Option<String> {
    let major = |n: &str| n.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0);
    names
        .iter()
        .filter(|n| major(n) > 0)
        .max_by_key(|n| (!n.to_ascii_lowercase().contains("preview"), major(n)))
        .cloned()
}

/// A program path's name, lowercase and without `.exe`.
fn program_base(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
    name.strip_suffix(".exe").map(str::to_owned).unwrap_or(name)
}

/// The shell an argv starts, and whether through sudo.
pub fn kind_of(argv: &[String]) -> Option<(Kind, bool)> {
    let admin = argv.first().is_some_and(|a| program_base(a) == "sudo");
    let program = if admin { argv[1..].iter().find(|a| !a.starts_with('-')) } else { argv.first() }?;
    let base = program_base(program);
    Kind::ALL.into_iter().find(|k| k.program_name() == base).map(|k| (k, admin))
}

/// The shell a person picked for a running terminal (`herdr.shell`), while it
/// still runs it: the core restarts a lost terminal as its own shell.
pub fn picked(record: &Value) -> Option<Kind> {
    let kind = record.pointer("/labels/herdr.shell").and_then(Value::as_str).and_then(Kind::from_id)?;
    let argv: Vec<String> = record.get("argv").and_then(Value::as_array)?.iter().filter_map(|a| a.as_str().map(str::to_owned)).collect();
    kind_of(&argv).filter(|(k, _)| *k == kind).map(|(k, _)| k)
}

impl Shells {
    pub fn none() -> Shells {
        Shells { list: Vec::new(), admin: Admin { ok: false, reason: None, sudo: None }, core_default: Kind::Pwsh }
    }

    pub fn from_probe(found: &Found, sudo: &Sudo) -> Shells {
        Shells {
            list: build(found),
            admin: admin_verdict(sudo),
            core_default: if found.pwsh_on_path { Kind::Pwsh } else { Kind::PowerShell },
        }
    }

    pub fn has(&self, kind: Kind) -> bool {
        self.list.iter().any(|s| s.kind == kind)
    }

    /// What a new terminal starts when nobody picks: the person's choice while
    /// it's here, else the core's own shell.
    pub fn default_kind(&self, preferred: Option<&str>) -> Kind {
        preferred.and_then(Kind::from_id).filter(|k| self.has(*k)).unwrap_or(self.core_default)
    }

    /// The launch for a shell id, as administrator or not.
    pub fn plan(&self, kind: Kind, admin: bool) -> Result<Launch, String> {
        let shell = self.list.iter().find(|s| s.kind == kind).ok_or_else(|| format!("{} isn't on this computer", kind.name()))?;
        let sudo = if admin {
            if !self.admin.ok {
                return Err(self.admin.reason.clone().unwrap_or_else(|| "Windows sudo isn't on this computer (Windows 11 24H2 and later have it)".into()));
            }
            self.admin.sudo.clone()
        } else {
            None
        };
        Ok(Launch { kind, program: shell.program.clone(), sudo })
    }

    /// For mods (`shells()` in herdr.d.ts).
    pub fn listing(&self, preferred: Option<&str>) -> Value {
        let default = self.default_kind(preferred);
        let list: Vec<Value> = self.list.iter().map(|s| json!({ "id": s.kind.id(), "name": s.kind.name(), "default": s.kind == default })).collect();
        json!({ "list": list, "admin": { "ok": self.admin.ok, "reason": self.admin.reason } })
    }
}

/// A shell id from a command, or why it isn't one.
pub fn parse_id(id: &str) -> Result<Kind, String> {
    Kind::from_id(id).ok_or_else(|| {
        let ids: Vec<&str> = Kind::ALL.iter().map(|k| k.id()).collect();
        format!("no shell {id:?}: {}", ids.join(", "))
    })
}

impl Launch {
    #[cfg(test)]
    pub fn admin(&self) -> bool {
        self.sudo.is_some()
    }

    /// The argv, and the environment it needs, to start in `cwd`.
    pub fn command(&self, cwd: &str) -> (Vec<String>, Vec<(String, String)>) {
        let program = self.program.to_string_lossy().into_owned();
        let (mut argv, env) = match self.kind {
            // As administrator the core can't see the shell anyway: no hook to quote through sudo.
            Kind::Pwsh | Kind::PowerShell if self.sudo.is_none() => (vec![program, "-NoExit".into(), "-Command".into(), PROMPT_HOOK.into()], Vec::new()),
            Kind::Pwsh | Kind::PowerShell | Kind::Cmd => (vec![program], Vec::new()),
            // CHERE_INVOKING: Git Bash's profile stays in the start folder instead of going home.
            Kind::GitBash => (
                vec![program, "--login".into(), "-i".into()],
                vec![("CHERE_INVOKING".into(), "1".into()), ("MSYSTEM".into(), "MINGW64".into())],
            ),
        };
        if let Some(sudo) = &self.sudo {
            // Inline: in this terminal. -E: the terminal's environment, so `hc` inside
            // finds this core. --chdir: Windows' own programs would start in System32.
            let mut run = vec![sudo.to_string_lossy().into_owned(), "--inline".into(), "-E".into()];
            if !cwd.is_empty() {
                // One word, so a folder is never read as the program (programs.rs).
                run.push(format!("--chdir={cwd}"));
            }
            run.append(&mut argv);
            argv = run;
        }
        (argv, env)
    }
}

static PREFERRED: Mutex<Option<String>> = Mutex::new(None);
static CACHE: Mutex<Option<(Instant, Shells)>> = Mutex::new(None);

/// The person's choice (settings.json `shell`), kept here for mods.
pub fn set_preferred(id: Option<String>) {
    *PREFERRED.lock().unwrap_or_else(|e| e.into_inner()) = id;
}

pub fn preferred() -> Option<String> {
    PREFERRED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
thread_local! {
    static TEST: std::cell::RefCell<Option<Shells>> = const { std::cell::RefCell::new(None) };
}

/// Tests: what `current` answers on this thread (None: the real one).
#[cfg(test)]
pub fn set_for_test(shells: Option<Shells>) {
    TEST.with(|t| *t.borrow_mut() = shells);
}

/// The shells for this computer's terminals now: none unless they are Windows
/// ones. Looked up again after a few seconds, so an install shows up.
pub fn current() -> Shells {
    #[cfg(test)]
    if let Some(shells) = TEST.with(|t| t.borrow().clone()) {
        return shells;
    }
    if !cfg!(windows) || crate::wsl::active().is_some() {
        return Shells::none();
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, shells)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(10)
    {
        return shells.clone();
    }
    let (found, sudo) = sys::probe();
    let shells = Shells::from_probe(&found, &sudo);
    *cache = Some((Instant::now(), shells.clone()));
    shells
}

/// Tests: what a Windows with all four shells and sudo inline finds.
#[cfg(test)]
fn test_found() -> Found {
    Found {
        pwsh: Some(r"C:\Program Files\PowerShell\7\pwsh.exe".into()),
        pwsh_on_path: true,
        powershell: Some(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into()),
        cmd: Some(r"C:\Windows\System32\cmd.exe".into()),
        git_bash: Some(r"C:\Program Files\Git\bin\bash.exe".into()),
    }
}

#[cfg(test)]
fn test_sudo() -> Sudo {
    Sudo { program: Some(r"C:\Windows\System32\sudo.exe".into()), setting: Some(3), policy: None, elevated: false }
}

/// Tests: the shells a Windows window sees (all four, sudo inline).
#[cfg(test)]
pub fn test_shells() -> Shells {
    Shells::from_probe(&test_found(), &test_sudo())
}

#[allow(dead_code)]
fn exists(path: &Path) -> bool {
    // Store installs are execution aliases (reparse points) that `is_file` can miss.
    std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_dir())
}

#[cfg(not(windows))]
mod sys {
    pub fn probe() -> (super::Found, super::Sudo) {
        Default::default()
    }
}

#[cfg(windows)]
mod sys {
    use super::{exists, pick_pwsh_dir, Found, Sudo};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    pub fn probe() -> (Found, Sudo) {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let system = env("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32");
        let some = |p: PathBuf| exists(&p).then_some(p);
        // Like the core's own shell (herdr-core `own_shell`): PowerShell 7 on PATH.
        let on_path = std::env::var_os("PATH")
            .and_then(|path| std::env::split_paths(&path).map(|dir| dir.join("pwsh.exe")).find(|exe| exe.is_file()));
        let installed = || {
            let root = env("ProgramFiles")?.join("PowerShell");
            let names: Vec<String> = std::fs::read_dir(&root).ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
            some(root.join(pick_pwsh_dir(&names)?).join("pwsh.exe"))
        };
        let store = || some(env("LOCALAPPDATA")?.join(r"Microsoft\WindowsApps\pwsh.exe"));
        let git = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
            .into_iter()
            .find_map(|root| string(root, r"SOFTWARE\GitForWindows", "InstallPath"))
            .map(PathBuf::from)
            .or_else(|| Some(env("ProgramFiles")?.join("Git")))
            .and_then(|dir| some(dir.join(r"bin\bash.exe")));
        let found = Found {
            pwsh_on_path: on_path.is_some(),
            pwsh: on_path.or_else(installed).or_else(store),
            powershell: some(system.join(r"WindowsPowerShell\v1.0\powershell.exe")),
            cmd: some(system.join("cmd.exe")),
            git_bash: git,
        };
        let sudo = Sudo {
            program: some(system.join("sudo.exe")),
            setting: dword(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo", "Enabled"),
            policy: dword(HKEY_LOCAL_MACHINE, r"SOFTWARE\Policies\Microsoft\Windows\Sudo", "Enabled"),
            elevated: elevated(),
        };
        (found, sudo)
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
        let (key, value) = (wide(key), wide(value));
        let (mut data, mut size) = (0u32, std::mem::size_of::<u32>() as u32);
        // SAFETY: NUL-terminated names; the buffer is a u32 and its size says so.
        let r = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut data).cast(), &mut size) };
        (r == 0).then_some(data)
    }

    fn string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut size = 0u32;
        // SAFETY: a null buffer asks only for the size, in bytes.
        let r = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) };
        if r != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: the buffer holds `size` bytes, as the call above asked for.
        let r = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
        if r != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len])).filter(|s| !s.trim().is_empty())
    }

    /// Whether this process runs as administrator.
    fn elevated() -> bool {
        // SAFETY: our own token, opened to read, into a struct of the size given, then closed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(token, TokenElevation, (&raw mut elevation).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
            CloseHandle(token);
            ok != 0 && elevation.TokenIsElevated != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Found {
        test_found()
    }

    fn inline() -> Sudo {
        test_sudo()
    }

    fn all() -> Shells {
        test_shells()
    }

    #[test]
    fn shells_list_in_windows_terminals_order_and_only_what_was_found() {
        let ids = |f: &Found| build(f).iter().map(|s| s.kind.id()).collect::<Vec<_>>();
        assert_eq!(ids(&found()), ["pwsh", "powershell", "cmd", "git-bash"]);
        let without = Found { pwsh: None, pwsh_on_path: false, git_bash: None, ..found() };
        assert_eq!(ids(&without), ["powershell", "cmd"]);
        assert!(ids(&Found::default()).is_empty());
    }

    #[test]
    fn the_default_is_the_persons_choice_while_it_is_here_else_the_cores_own() {
        let shells = all();
        assert_eq!(shells.default_kind(None), Kind::Pwsh);
        assert_eq!(shells.default_kind(Some("cmd")), Kind::Cmd);
        assert_eq!(shells.default_kind(Some("nope")), Kind::Pwsh);
        let no_bash = Shells::from_probe(&Found { git_bash: None, pwsh_on_path: false, ..found() }, &inline());
        assert_eq!(no_bash.default_kind(Some("git-bash")), Kind::PowerShell, "PowerShell 7 off PATH: the core starts Windows PowerShell");
        let listing = shells.listing(Some("cmd"));
        assert_eq!(listing["list"][2], json!({"id":"cmd","name":"Command Prompt","default":true}));
        assert_eq!(listing["list"][0]["default"], false);
        assert_eq!(listing["admin"], json!({"ok":true,"reason":null}));
        assert_eq!(Shells::none().listing(None), json!({"list":[],"admin":{"ok":false,"reason":null}}));
    }

    #[test]
    fn pwsh_folders_prefer_a_release_then_the_highest_version() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_pwsh_dir(&names(&["6", "7", "7-preview"])).as_deref(), Some("7"));
        assert_eq!(pick_pwsh_dir(&names(&["7-preview", "Modules"])).as_deref(), Some("7-preview"));
        assert_eq!(pick_pwsh_dir(&names(&["Modules"])), None);
    }

    #[test]
    fn only_sudo_inline_starts_an_administrator_terminal() {
        let verdict = |sudo: Sudo| admin_verdict(&sudo);
        assert!(verdict(inline()).ok);
        let none = verdict(Sudo { program: None, ..inline() });
        assert!(!none.ok && none.reason.is_none(), "no sudo on this Windows: nothing to offer");
        for (setting, says) in [(None, "Turn on Enable sudo"), (Some(0), "Turn on Enable sudo"), (Some(1), "new window"), (Some(2), "input disabled")] {
            let v = verdict(Sudo { setting, ..inline() });
            assert!(!v.ok && v.reason.as_deref().is_some_and(|r| r.contains(says) && r.contains("Inline")), "{setting:?}: {v:?}");
        }
        assert!(verdict(Sudo { setting: Some(7), ..inline() }).ok, "values past 3 are inline (microsoft/sudo clamps them)");
        assert!(verdict(Sudo { policy: Some(3), ..inline() }).ok);
        let capped = verdict(Sudo { policy: Some(1), ..inline() });
        assert!(!capped.ok && capped.reason.unwrap().contains("policy"));
        let off = verdict(Sudo { policy: Some(0), ..inline() });
        assert!(!off.ok && off.reason.unwrap().contains("turned Windows sudo off"));
        let admin = verdict(Sudo { elevated: true, ..inline() });
        assert!(!admin.ok && admin.reason.unwrap().contains("Herdr runs as administrator"));
    }

    #[test]
    fn each_shell_starts_with_what_it_needs_and_administrator_goes_through_sudo_inline() {
        let shells = all();
        let run = |kind, admin, cwd| shells.plan(kind, admin).unwrap().command(cwd);
        let (argv, env) = run(Kind::Pwsh, false, r"C:\work");
        assert_eq!(argv[..3], [r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoExit", "-Command"]);
        assert!(argv[3].contains("[Environment]::CurrentDirectory"), "the core's folder hook");
        assert!(env.is_empty());
        assert_eq!(run(Kind::Cmd, false, r"C:\work").0, [r"C:\Windows\System32\cmd.exe"]);
        let (argv, env) = run(Kind::GitBash, false, r"C:\work");
        assert_eq!(argv, [r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]);
        assert_eq!(env, [("CHERE_INVOKING".to_owned(), "1".to_owned()), ("MSYSTEM".to_owned(), "MINGW64".to_owned())]);

        let (argv, _) = run(Kind::PowerShell, true, r"C:\my work");
        assert_eq!(argv, [r"C:\Windows\System32\sudo.exe", "--inline", "-E", r"--chdir=C:\my work", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"]);
        let (argv, env) = run(Kind::GitBash, true, "");
        assert_eq!(argv, [r"C:\Windows\System32\sudo.exe", "--inline", "-E", r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]);
        assert_eq!(env.len(), 2, "-E carries it to the shell");
    }

    #[test]
    fn plans_refuse_what_this_computer_cannot_start() {
        let shells = Shells::from_probe(&Found { git_bash: None, ..found() }, &Sudo { setting: Some(1), ..inline() });
        assert_eq!(shells.plan(Kind::GitBash, false).unwrap_err(), "Git Bash isn't on this computer");
        assert!(shells.plan(Kind::Cmd, true).unwrap_err().contains("new window"));
        assert!(shells.plan(Kind::Cmd, false).is_ok_and(|l| !l.admin()));
        let no_sudo = Shells::from_probe(&found(), &Sudo::default());
        assert!(no_sudo.plan(Kind::Cmd, true).unwrap_err().contains("24H2"));
        assert_eq!(parse_id("bash").unwrap_err(), r#"no shell "bash": pwsh, powershell, cmd, git-bash"#);
        assert_eq!(parse_id("git-bash"), Ok(Kind::GitBash));
    }

    #[test]
    fn a_terminals_argv_tells_its_shell_and_whether_it_runs_as_administrator() {
        let shells = all();
        for kind in Kind::ALL {
            for admin in [false, true] {
                let (argv, _) = shells.plan(kind, admin).unwrap().command(r"C:\x");
                assert_eq!(kind_of(&argv), Some((kind, admin)), "{argv:?}");
            }
        }
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(kind_of(&words(&["CMD.EXE", "/k"])), Some((Kind::Cmd, false)));
        assert_eq!(kind_of(&words(&["sudo", "apt", "update"])), None);
        assert_eq!(kind_of(&words(&["vim"])), None);
        assert_eq!(kind_of(&[]), None);
    }

    #[test]
    fn a_picked_shell_counts_only_while_the_terminal_still_runs_it() {
        let record = |label: &str, argv: &[&str]| json!({ "labels": { "herdr.shell": label }, "argv": argv });
        assert_eq!(picked(&record("cmd", &[r"C:\Windows\System32\cmd.exe"])), Some(Kind::Cmd));
        assert_eq!(picked(&record("cmd", &[r"C:\Windows\System32\sudo.exe", "--inline", "-E", r"C:\Windows\System32\cmd.exe"])), Some(Kind::Cmd));
        // The core restarted it as its own shell.
        assert_eq!(picked(&record("cmd", &["pwsh.exe", "-NoExit", "-Command", "x"])), None);
        assert_eq!(picked(&json!({ "argv": ["cmd.exe"] })), None, "not picked: the default");
        assert_eq!(picked(&record("nope", &["cmd.exe"])), None);
    }
}
