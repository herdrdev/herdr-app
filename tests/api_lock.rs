//! Gate 1 of the mod API lock: ensures `api/gpui-kit.d.ts` and `api/herdr.d.ts`
//! stay in sync with what the current build generates (ignoring comment-only
//! edits, which are not API).
//!
//! Gate 2 (`scripts/api-lock.test.ts`, run in `just check` and Linux CI) uses
//! the TypeScript compiler to verify backwards compatibility against
//! `api/released/`.

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn current_gpui_kit_dts() -> String {
    herdr_shell::type_declarations(&herdr_shell::FrozenComponentRegistry::default())
        .replace("\r\n", "\n")
}

fn current_herdr_dts() -> String {
    std::fs::read_to_string(repo_root().join("defaults/herdr.d.ts"))
        .expect("read defaults/herdr.d.ts")
        .replace("\r\n", "\n")
}

/// Strips `//` and `/* ... */` comments outside string/template literals and
/// trims blank lines so doc-comment-only edits do not require regenerating
/// `api/`, while any real declaration change fails Gate 1.
fn strip_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            out.push(quote as char);
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                let ch = source[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
                if c == b'\\' && i < bytes.len() {
                    let esc = source[i..].chars().next().unwrap();
                    out.push(esc);
                    i += esc.len_utf8();
                    continue;
                }
                if c == quote {
                    break;
                }
            }
            continue;
        }
        let ch = source[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn write_lf(path: &Path, content: &str) {
    std::fs::write(path, content.replace("\r\n", "\n"))
        .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

#[test]
fn api_baseline_matches_generated() {
    let api_dir = repo_root().join("api");
    let mut stale = Vec::new();
    for (name, current) in [
        ("gpui-kit.d.ts", current_gpui_kit_dts()),
        ("herdr.d.ts", current_herdr_dts()),
    ] {
        let path = api_dir.join(name);
        let committed = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing {} ({e}); run `just api-update`", path.display()))
            .replace("\r\n", "\n");
        if strip_comments(&committed) != strip_comments(&current) {
            stale.push(name);
        }
    }
    assert!(
        stale.is_empty(),
        "Mod API baseline in api/ is out of date ({}).\n\
         Run `just api-update` to regenerate api/ so the change appears in the PR diff.",
        stale.join(", ")
    );
}

#[test]
fn comment_only_edit_matches_gate_one() {
    let a = "/** old */\nexport function home(): \"/* literal */\";\n";
    let b = "// new banner\n/** rewritten\n * multi-line */\nexport function home(): \"/* literal */\";\n";
    assert_eq!(strip_comments(a), strip_comments(b));
    let c = "export function home(): string | null;\n";
    assert_ne!(strip_comments(a), strip_comments(c));
}

/// Regenerates `api/gpui-kit.d.ts` and `api/herdr.d.ts`. Invoked by `just api-update`.
#[test]
#[ignore = "writes api/ baseline files; run via `just api-update`"]
fn update_api_baseline() {
    let api_dir = repo_root().join("api");
    std::fs::create_dir_all(&api_dir).expect("create api/");
    write_lf(&api_dir.join("gpui-kit.d.ts"), &current_gpui_kit_dts());
    write_lf(&api_dir.join("herdr.d.ts"), &current_herdr_dts());
    println!("Updated api/gpui-kit.d.ts and api/herdr.d.ts");
}

/// Advances the locked compatibility floor in `api/released/` (requires Can's OK).
#[test]
#[ignore = "writes api/released/ compatibility floor; run via `just api-bless` only with Can's OK"]
fn bless_api_baseline() {
    let api_dir = repo_root().join("api");
    let released_dir = api_dir.join("released");
    std::fs::create_dir_all(&released_dir).expect("create api/released/");
    let kit = current_gpui_kit_dts();
    let herdr = current_herdr_dts();
    write_lf(&api_dir.join("gpui-kit.d.ts"), &kit);
    write_lf(&api_dir.join("herdr.d.ts"), &herdr);
    write_lf(&released_dir.join("gpui-kit.d.ts"), &kit);
    write_lf(&released_dir.join("herdr.d.ts"), &herdr);
    println!("Blessed api/ and api/released/ baselines");
}
