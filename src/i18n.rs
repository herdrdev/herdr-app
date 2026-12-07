//! Bond's languages: English and Spanish.
//!
//! The texts live in `defaults/i18n/<language>/<namespace>.json`, one flat object per
//! namespace (a mod's name, or `app` for Rust's own): `{"launch.title": "Launch «{title}»"}`
//! is the key `bond-board.launch.title`. They are embedded at build time (build.rs).
//!
//! The language: the person's `language` in settings.json, else `BOND_LANGUAGE`, else (in
//! tests) English, else the system's (Spanish when it is Spanish, English otherwise).
//! A text missing in the language falls back to English, then to its key.
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/i18n.rs"));

/// The languages Bond is translated into, the first being the fallback.
pub const LANGUAGES: &[&str] = &["en", "es"];
pub const FALLBACK: &str = "en";

type Catalog = HashMap<String, String>;

fn catalogs() -> &'static HashMap<String, Catalog> {
    static CATALOGS: OnceLock<HashMap<String, Catalog>> = OnceLock::new();
    CATALOGS.get_or_init(|| {
        let mut all: HashMap<String, Catalog> = HashMap::new();
        for (path, bytes) in I18N {
            let Some((lang, file)) = path.split_once('/') else { continue };
            let Some(ns) = file.strip_suffix(".json") else { continue };
            let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
                tracing::warn!("i18n: {path} is not a JSON object");
                continue;
            };
            let catalog = all.entry(lang.to_owned()).or_default();
            for (key, text) in map {
                if let Value::String(text) = text {
                    catalog.insert(format!("{ns}.{key}"), text);
                }
            }
        }
        all
    })
}

/// A supported language from a tag like "es", "es-ES" or "es_ES.UTF-8"; None otherwise.
pub fn normalize(tag: &str) -> Option<&'static str> {
    let lang = tag.trim().split(['-', '_', '.', '@']).next()?.to_ascii_lowercase();
    LANGUAGES.iter().copied().find(|l| *l == lang)
}

/// The language Bond shows, from the person's choice (settings.json's `language`).
pub fn resolve(chosen: Option<&str>) -> &'static str {
    if let Some(lang) = chosen.and_then(normalize) {
        return lang;
    }
    if let Some(lang) = std::env::var("BOND_LANGUAGE").ok().as_deref().and_then(normalize) {
        return lang;
    }
    if cfg!(test) {
        return FALLBACK;
    }
    sys_locale::get_locale().as_deref().and_then(normalize).unwrap_or(FALLBACK)
}

/// The text of `key` in `lang`, with `{name}` replaced by `vars.name`. With a number `count`
/// in `vars`, `key_one` (count 1) or `key_other` are tried first.
pub fn text(lang: &str, key: &str, vars: &Value) -> String {
    let count = vars.get("count").and_then(Value::as_f64);
    let plural = count.map(|n| if n == 1.0 { "_one" } else { "_other" });
    let lookup = |lang: &str, k: &str| catalogs().get(lang).and_then(|c| c.get(k)).cloned();
    let found = plural
        .and_then(|suffix| {
            let k = format!("{key}{suffix}");
            lookup(lang, &k).or_else(|| lookup(FALLBACK, &k))
        })
        .or_else(|| lookup(lang, key))
        .or_else(|| lookup(FALLBACK, key));
    match found {
        Some(text) => interpolate(&text, vars),
        None => key.to_owned(),
    }
}

/// `text` in the language Bond shows now.
pub fn t(key: &str) -> String {
    text(&crate::settings::get().language, key, &Value::Null)
}

/// `t` with variables: `t_with("app.update.ready", json!({"version": v}))`.
pub fn t_with(key: &str, vars: Value) -> String {
    text(&crate::settings::get().language, key, &vars)
}

fn interpolate(text: &str, vars: &Value) -> String {
    let Some(map) = vars.as_object() else { return text.to_owned() };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        let name = &rest[open + 1..open + close];
        out.push_str(&rest[..open]);
        match map.get(name) {
            Some(Value::String(s)) => out.push_str(s),
            Some(Value::Null) | None => out.push_str(&rest[open..=open + close]),
            Some(other) => out.push_str(&other.to_string()),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// Every key in a language's catalogs (tests check both languages have the same keys).
#[cfg(test)]
pub fn keys(lang: &str) -> Vec<String> {
    let mut keys: Vec<String> = catalogs().get(lang).map(|c| c.keys().cloned().collect()).unwrap_or_default();
    keys.sort();
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn languages_from_tags() {
        assert_eq!(normalize("es"), Some("es"));
        assert_eq!(normalize("es-ES"), Some("es"));
        assert_eq!(normalize("es_MX.UTF-8"), Some("es"));
        assert_eq!(normalize("EN-us"), Some("en"));
        assert_eq!(normalize("fr-FR"), None);
        assert_eq!(normalize(""), None);
        assert_eq!(resolve(Some("es")), "es");
        assert_eq!(resolve(Some("fr")), resolve(None), "an unknown choice is no choice");
    }

    #[test]
    fn texts_with_variables_plurals_and_fallbacks() {
        assert_eq!(text("es", "app.test.hello", &json!({"name": "Ana"})), "Hola, Ana");
        assert_eq!(text("en", "app.test.hello", &json!({"name": "Ana"})), "Hello, Ana");
        assert_eq!(text("es", "app.test.runs", &json!({"count": 1})), "1 run");
        assert_eq!(text("es", "app.test.runs", &json!({"count": 3})), "3 runs");
        assert_eq!(text("en", "app.test.hello", &Value::Null), "Hello, {name}", "a missing variable stays");
        assert_eq!(text("es", "app.test.only_english", &Value::Null), "Only in English", "English when Spanish lacks it");
        assert_eq!(text("es", "app.test.nowhere", &Value::Null), "app.test.nowhere", "the key when nobody has it");
    }

    #[test]
    fn both_languages_have_the_same_keys() {
        let en = keys("en");
        let es = keys("es");
        let only = |a: &[String], b: &[String]| a.iter().filter(|k| !b.contains(k) && !k.starts_with("app.test.")).cloned().collect::<Vec<_>>();
        assert!(only(&en, &es).is_empty(), "missing in es: {:?}", only(&en, &es));
        assert!(only(&es, &en).is_empty(), "missing in en: {:?}", only(&es, &en));
    }

    #[test]
    fn same_variables_in_both_languages() {
        let vars = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_owned())).collect();
            v.sort();
            v
        };
        for key in keys("en") {
            let (en, es) = (text("en", &key, &Value::Null), text("es", &key, &Value::Null));
            assert_eq!(vars(&en), vars(&es), "{key}: {en:?} / {es:?}");
        }
    }
}
