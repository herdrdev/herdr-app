//! The shell used to check and launch agents on another machine.

pub fn check(commands: &[String]) -> Vec<String> {
    let posix = "for c; do unalias -- \"$c\" 2>/dev/null; command -v \"$c\" >/dev/null 2>&1 && printf 'herdr-has:%s\\n' \"$c\"; done; printf '\\nherdr-check-complete\\n'";
    in_shell(posix, "for c in $argv[2..]; command -v $c >/dev/null 2>&1; and printf 'herdr-has:%s\\n' $c; end; printf '\\nherdr-check-complete\\n'", posix, commands.to_vec())
}

pub fn launch(command: Vec<String>) -> Vec<String> {
    in_shell(&posix_agent("-li"), &fish_agent("-li"), "\"$@\"; exec \"${SHELL:-sh}\" -i", command)
}

/// Runs the agent (`"$@"`), then the person's shell (`"$0" flags`) in its
/// pane. Ctrl+Z stops the agent as a job of this shell, which a shell exec'd
/// in its place would not know: a shell opens on top, and exiting it brings
/// the agent back.
pub fn posix_agent(flags: &str) -> String {
    format!("\"$@\"; while jobs %1 >/dev/null 2>&1; do printf '\\n%s is stopped: exit this shell to resume it.\\n' \"$1\"; \"$0\" {flags}; fg %1; done; exec \"$0\" {flags}")
}

/// [`posix_agent`] for fish (`$argv[1]` is the shell, the agent follows).
pub fn fish_agent(flags: &str) -> String {
    format!("command $argv[2..]; while jobs -q; printf '\\n%s is stopped: exit this shell to resume it.\\n' $argv[2]; $argv[1] {flags}; fg; end; exec $argv[1] {flags}")
}

/// Select the shell there, not the viewer's shell. The core may have started
/// with only the SSH session's minimal PATH; load login and interactive profiles
/// before checking or launching. Only our fixed scripts become shell source.
fn in_shell(posix: &str, fish: &str, fallback: &str, args: Vec<String>) -> Vec<String> {
    let quote = |s: &str| s.replace('\'', "'\\''");
    let script = format!(
        r#"shell=${{SHELL:-/bin/sh}}
case "${{shell##*/}}" in
  fish) exec "$shell" -lic '{}' "$shell" "$@" ;;
  sh|bash|zsh|dash|ksh) exec "$shell" -lic '{}' "$shell" "$@" ;;
  *) exec sh -c '{}' sh "$@" ;;
esac"#,
        quote(fish),
        quote(posix),
        quote(fallback),
    );
    // Keep the command at argv[4..]: the Windows fallback reads it there when
    // sh is unavailable. Passing it separately also preserves literal arguments.
    let mut argv = vec!["sh".into(), "-c".into(), script, "sh".into()];
    argv.extend(args);
    argv
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!("herdr-shell-{}-{} 'home", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(dir.join("agent bin")).unwrap();
            let login = "export HERDR_TEST_LOGIN=loaded\nexport HERDR_TEST_BIN=\"$HOME/agent bin\"\n";
            let interactive = "export PATH=\"$HERDR_TEST_BIN:$PATH\"\nprintf 'rc greeting without newline'\nsleep 0.1\nfixture_function() { :; }\nalias missing_agent='printf alias'\n";
            for (file, text) in [
                (".zprofile", login.to_owned()),
                (".zshrc", interactive.to_owned()),
                (".bash_profile", format!("{login}. \"$HOME/.bashrc\"\n")),
                (".bashrc", format!("case $- in *i*) ;; *) return;; esac\n{interactive}")),
            ] {
                std::fs::write(dir.join(file), text).unwrap();
            }
            let agent = dir.join("agent bin/fixture_agent");
            std::fs::write(&agent, "#!/bin/sh\nprintf '<%s>\\n' \"$HERDR_TEST_LOGIN\" \"$@\"\n").unwrap();
            std::fs::set_permissions(agent, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self(dir)
        }

        fn run(&self, argv: Vec<String>, shell: Option<&str>) -> Output {
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .env_clear()
                .env("HOME", &self.0)
                .env("ZDOTDIR", &self.0)
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("TERM", "dumb")
                .stdin(Stdio::null());
            if let Some(shell) = shell {
                cmd.env("SHELL", shell);
            }
            // Interactive zsh otherwise opens the test runner's controlling tty.
            use std::os::unix::process::CommandExt;
            unsafe extern "C" {
                fn setsid() -> std::ffi::c_int;
            }
            unsafe {
                cmd.pre_exec(|| {
                    if setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            cmd.output().unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn finds_agents(shell: &str) {
        let home = Home::new();
        let commands = ["fixture_agent", "fixture_function", "missing_agent", "missing'command;false"].map(String::from);
        let out = home.run(check(&commands), Some(shell));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("herdr-has:fixture_agent\n"), "{stdout:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("herdr-has:fixture_function\n"), "{stdout:?}");
        assert!(!stdout.contains("herdr-has:missing"), "{stdout:?}");
    }

    fn launches_agent(shell: &str) {
        let home = Home::new();
        let cmd = ["fixture_agent", "a 'quoted' task; $(not-a-command)\nnext line", ""].map(String::from).to_vec();
        let out = home.run(launch(cmd), Some(shell));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("<loaded>\n<a 'quoted' task; $(not-a-command)\nnext line>\n<>\n"), "{stdout:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A program on a pty of its own, as a pane runs it.
    struct Pty {
        child: std::process::Child,
        io: std::fs::File,
        seen: String,
    }

    impl Pty {
        fn spawn(home: &Home, argv: &[String], shell: &str) -> Self {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            use std::os::unix::process::CommandExt;
            let (mut master, mut slave) = (0, 0);
            assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
            let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .env_clear()
                .env("HOME", &home.0)
                .env("ZDOTDIR", &home.0)
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("TERM", "dumb")
                .env("SHELL", shell)
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave));
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().unwrap();
            let fd = master.as_raw_fd();
            unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
            Self { child, io: std::fs::File::from(master), seen: String::new() }
        }

        fn wait_for(&mut self, want: &str) {
            use std::io::Read;
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !self.seen.contains(want) {
                assert!(std::time::Instant::now() < end, "no {want:?} in {:?}", self.seen);
                let mut buf = [0u8; 4096];
                match self.io.read(&mut buf) {
                    Ok(n) if n > 0 => self.seen.push_str(&String::from_utf8_lossy(&buf[..n])),
                    Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => panic!("{e}"),
                    _ => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
            self.seen = self.seen.split_once(want).unwrap().1.to_owned();
        }

        fn type_line(&mut self, line: &str) {
            use std::io::Write;
            self.io.write_all(format!("{line}\n").as_bytes()).unwrap();
        }

        /// `exit`, then the shell must end well.
        fn exit(mut self) {
            use std::io::Read;
            self.type_line("exit");
            // Keep reading: a shell whose output nobody reads blocks before it exits.
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let status = loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    break status;
                }
                assert!(std::time::Instant::now() < end, "the shell didn't exit");
                let _ = self.io.read(&mut [0u8; 4096]);
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            assert!(status.success());
        }
    }

    /// Ctrl+Z on the agent (here it stops itself), then exit the shell that
    /// opens: the agent comes back, and once it ends the pane keeps a shell.
    fn resumes_a_stopped_agent(shell: &str) {
        let home = Home::new();
        let agent = "kill -TSTP $$; printf 'resumed: '; read a; echo \"got $a\"";
        let mut pty = Pty::spawn(&home, &launch(vec!["sh".into(), "-c".into(), agent.into()]), shell);
        pty.wait_for("sh is stopped: exit this shell to resume it.");
        pty.wait_for("rc greeting");
        pty.type_line("exit");
        pty.wait_for("resumed: ");
        pty.type_line("hi");
        pty.wait_for("got hi");
        pty.wait_for("rc greeting");
        pty.type_line("echo still-$((40+2))");
        pty.wait_for("still-42");
        pty.exit();
    }

    /// An agent started the way the person would type it, through a shell
    /// function: Ctrl+Z (here it stops itself) leaves it a job of their shell, and
    /// `fg` brings it back.
    fn function_agent_comes_back_with_fg(shell: &str) {
        let home = Home::new();
        let task = "a 'quoted' task; $(not-a-command)";
        let (argv, line) = crate::window::unix_agent_argv(shell.into(), vec!["fixture_stopper".into(), task.into(), "".into()], false);
        let mut pty = Pty::spawn(&home, &argv, shell);
        pty.wait_for("rc greeting");
        pty.type_line(r#"fixture_stopper() { command sh -c 'printf "<%s>" "$@"; echo; kill -TSTP $$; printf "resumed: "; read a; echo "got $a"' sh "$@"; }"#);
        pty.type_line(&line.unwrap());
        pty.wait_for(&format!("<{task}><>"));
        pty.type_line("fg");
        pty.wait_for("resumed: ");
        pty.type_line("hi");
        pty.wait_for("got hi");
        pty.type_line("jobs; echo no-$((40+2))-jobs");
        pty.wait_for("no-42-jobs");
        pty.exit();
    }

    #[test]
    fn bash_function_agent_comes_back_with_fg() {
        function_agent_comes_back_with_fg("/bin/bash");
    }

    #[test]
    fn zsh_function_agent_comes_back_with_fg() {
        if std::path::Path::new("/bin/zsh").exists() {
            function_agent_comes_back_with_fg("/bin/zsh");
        }
    }

    #[test]
    fn bash_resumes_a_stopped_agent_after_its_shell_exits() {
        resumes_a_stopped_agent("/bin/bash");
    }

    #[test]
    fn zsh_resumes_a_stopped_agent_after_its_shell_exits() {
        if std::path::Path::new("/bin/zsh").exists() {
            resumes_a_stopped_agent("/bin/zsh");
        }
    }

    #[test]
    fn bash_detects_agents_from_login_and_interactive_profiles() {
        finds_agents("/bin/bash");
    }

    #[test]
    fn bash_launches_agents_with_literal_arguments() {
        launches_agent("/bin/bash");
    }

    #[test]
    fn zsh_detects_agents_from_login_and_interactive_profiles() {
        if std::path::Path::new("/bin/zsh").exists() {
            finds_agents("/bin/zsh");
        }
    }

    #[test]
    fn zsh_launches_agents_with_literal_arguments() {
        if std::path::Path::new("/bin/zsh").exists() {
            launches_agent("/bin/zsh");
        }
    }

    #[test]
    fn fish_detects_and_launches_agents_with_literal_arguments() {
        let shell = "/usr/bin/fish";
        if !std::path::Path::new(shell).exists() {
            return;
        }
        let home = Home::new();
        let config = home.0.join(".config/fish");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("config.fish"), "if status is-interactive\nset -gx PATH \"$HOME/agent bin\" $PATH\necho rc greeting\nsleep 0.1\nend\n").unwrap();
        let out = home.run(check(&["fixture_agent".into(), "missing_agent".into()]), Some(shell));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("herdr-has:fixture_agent\n"), "{stdout:?}");
        assert!(!stdout.contains("herdr-has:missing"), "{stdout:?}");
        let out = home.run(launch(vec!["fixture_agent".into(), "a 'quoted' task; $(not-a-command)".into(), "".into()]), Some(shell));
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("<a 'quoted' task; $(not-a-command)>\n<>\n"), "{stdout:?}");
    }

    #[test]
    fn missing_shell_keeps_working_with_sh() {
        let home = Home::new();
        let out = home.run(check(&["printf".into()]), None);
        assert!(String::from_utf8(out.stdout).unwrap().contains("herdr-has:printf\n"));
        let out = home.run(launch(vec!["/usr/bin/printf".into(), "%s".into(), "literal 'argument'".into()]), None);
        // The account's own shell may still greet (zsh on macOS runners).
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(stdout.replace("rc greeting without newline", ""), "literal 'argument'", "{stdout:?}");
    }

    #[test]
    fn absolute_command_overrides_keep_paths_and_arguments_literal() {
        let home = Home::new();
        let agent = home.0.join("agent bin/fixture_agent").to_string_lossy().into_owned();
        let out = home.run(launch(vec![agent, "$(not-a-command); 'literal'".into()]), Some("/bin/bash"));
        assert!(String::from_utf8(out.stdout).unwrap().contains("<loaded>\n<$(not-a-command); 'literal'>\n"));
    }

    #[test]
    fn remote_shell_paths_with_spaces_are_not_split() {
        use std::os::unix::fs::symlink;
        let home = Home::new();
        let shell = home.0.join("bash");
        symlink("/bin/bash", &shell).unwrap();
        let shell = shell.to_str().unwrap();
        let out = home.run(check(&["fixture_agent".into()]), Some(shell));
        assert!(String::from_utf8(out.stdout).unwrap().contains("herdr-has:fixture_agent\n"));
        let out = home.run(launch(vec!["fixture_agent".into(), "literal".into()]), Some(shell));
        assert!(String::from_utf8(out.stdout).unwrap().contains("<loaded>\n<literal>\n"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn non_posix_login_shells_keep_the_existing_sh_launcher() {
        let home = Home::new();
        std::fs::write(home.0.join(".tcshrc"), "# scratch shell home\n").unwrap();
        let out = home.run(check(&["printf".into()]), Some("/bin/tcsh"));
        assert!(String::from_utf8(out.stdout).unwrap().contains("herdr-has:printf\n"));
        let out = home.run(launch(vec!["/usr/bin/printf".into(), "%s".into(), "literal 'argument'".into()]), Some("/bin/tcsh"));
        assert!(String::from_utf8(out.stdout).unwrap().contains("literal 'argument'"));
    }

    #[test]
    fn remote_commands_keep_windows_fallback_arguments() {
        let command = vec!["codex".into(), "a 'quoted' task".into(), "".into()];
        let argv = launch(command.clone());
        assert_eq!(argv[0], "sh");
        assert_eq!(argv[4..], command);
    }
}
