//! Read only cookies applicable to the destination; never log cookie material.
pub(super) fn headers(jar: &str, host: &str, secure: bool, now: u64) -> Vec<String> {
    jar.lines().filter_map(|line| {
        let (line, http_only) = match line.strip_prefix("#HttpOnly_") {
            Some(line) => (line, true),
            None if line.starts_with('#') => return None,
            None => (line, false),
        };
        let fields: Vec<_> = line.splitn(7, '\t').collect();
        if fields.len() != 7 { return None; }
        let domain = fields[0].trim_start_matches('.').to_ascii_lowercase();
        let host = host.to_ascii_lowercase();
        if domain.is_empty() || !(host == domain || (fields[1] == "TRUE" && host.ends_with(&format!(".{domain}")))) { return None; }
        if fields[3] == "TRUE" && !secure { return None; }
        let expiry = fields[4].parse::<u64>().ok()?;
        if expiry != 0 && expiry <= now { return None; }
        // Prevent header attributes being injected by malformed jar records.
        if fields.iter().any(|v| v.contains(['\r', '\n', ';'])) || fields[5].is_empty() { return None; }
        let mut value = format!("{}={}; Path={}", fields[5], fields[6], fields[2]);
        if fields[1] == "TRUE" { value.push_str(&format!("; Domain={domain}")); }
        if expiry != 0 { value.push_str(&format!("; Max-Age={}", expiry - now)); }
        if fields[3] == "TRUE" { value.push_str("; Secure"); }
        if http_only { value.push_str("; HttpOnly"); }
        Some(value)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::headers;
    #[test]
    fn imports_only_live_cookies_for_the_destination() {
        let jar = "# Netscape HTTP Cookie File\n#HttpOnly_.env.localhost\tTRUE\t/\tFALSE\t200\tsession\tfake\nother.localhost\tFALSE\t/\tFALSE\t200\tother\tfake\n.env.localhost\tTRUE\t/\tFALSE\t50\texpired\tfake\n.env.localhost\tTRUE\t/\tTRUE\t200\tsecure\tfake\npanel.env.localhost\tFALSE\t/\tFALSE\t200\thostonly\tfake";
        assert_eq!(headers(jar, "omb.env.localhost", false, 100), vec!["session=fake; Path=/; Domain=env.localhost; Max-Age=100; HttpOnly"]);
        assert_eq!(headers(jar, "omb.env.localhost", true, 100).len(), 2);
        assert!(headers(jar, "omb.another.localhost", true, 100).is_empty());
        assert!(headers(".env.localhost\tTRUE\t/\tFALSE\t200\tx\tfake; injected", "omb.env.localhost", false, 100).is_empty());
    }
}
