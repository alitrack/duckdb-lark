//! Parser for Feishu/Lark spreadsheet URLs.
//!
//! Extracts the spreadsheet token from links of the form
//! `https://<host>/sheets/<TOKEN>`, returning the token or an error.

use url::Url;

/// A host label: ASCII alphanumerics, internal hyphens allowed, no leading/trailing hyphen.
fn is_valid_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// True if the host is `<tenant>.feishu.cn` / `<tenant>.larksuite.com` with valid labels.
fn is_site_host(host: &str, lark: bool) -> bool {
    let suffix = if lark { "larksuite.com" } else { "feishu.cn" };
    let host = host.to_ascii_lowercase();
    if host == suffix {
        return true;
    }
    let Some(rest) = host.strip_suffix(&format!(".{suffix}")) else {
        return false;
    };
    rest.split('.').all(is_valid_label) && !rest.contains("..")
}

/// Parse a spreadsheet link and return the spreadsheet token.
///
/// `lark` selects the site family: `false` for `*.feishu.cn`, `true` for `*.larksuite.com`.
/// The token must be 1..=128 ASCII alphanumeric characters and is returned verbatim.
/// Errors never contain any part of the input.
pub fn parse(link: &str, lark: bool) -> Result<String, String> {
    parse_path(link, lark, "sheets/")
}

pub fn base(link: &str, lark: bool) -> Result<String, String> {
    parse_path(link, lark, "base/")
}

pub(crate) fn parse_path(link: &str, lark: bool, prefix: &str) -> Result<String, String> {
    let invalid = || "invalid link".to_owned();
    if link.contains('\\') || link.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid());
    }
    // Inspect raw components before URL canonicalization folds ports or dot segments.
    let (host, path) = link
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .ok_or_else(invalid)?;
    if !host.is_ascii()
        || host.len() > 253
        || !host.split('.').all(|l| l.len() <= 63 && is_valid_label(l))
    {
        return Err(invalid());
    }
    let url = Url::parse(link).map_err(|_| invalid())?;
    if !is_site_host(url.host_str().unwrap_or_default(), lark) {
        return Err("wrong site".into());
    }
    let path = path.split(['?', '#']).next().ok_or_else(invalid)?;
    let token = path
        .strip_suffix('/')
        .unwrap_or(path)
        .strip_prefix(prefix)
        .ok_or_else(invalid)?;
    if token.is_empty() || token.len() > 128 || !token.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(invalid());
    }
    Ok(token.into())
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn accepts_plain_feishu_token() {
        assert_eq!(
            parse("https://tenant.feishu.cn/sheets/abcDEF123", false).unwrap(),
            "abcDEF123"
        );
    }

    #[test]
    fn accepts_base_domain_and_subdomains() {
        assert!(parse("https://feishu.cn/sheets/tok", false).is_ok());
        assert!(parse("https://a.b.c.feishu.cn/sheets/tok", false).is_ok());
    }

    #[test]
    fn accepts_query_and_fragment() {
        assert!(parse("https://t.feishu.cn/sheets/tok?from=x#y", false).is_ok());
    }

    #[test]
    fn accepts_optional_trailing_slash() {
        assert_eq!(
            parse("https://t.larksuite.com/sheets/tok/", true).unwrap(),
            "tok"
        );
    }

    #[test]
    fn accepts_token_at_length_limits() {
        let t = "a".repeat(128);
        assert!(parse(&format!("https://t.feishu.cn/sheets/{t}"), false).is_ok());
    }

    #[test]
    fn rejects_empty_or_too_long_token() {
        assert!(parse("https://t.feishu.cn/sheets/", false).is_err());
        let t = "a".repeat(129);
        assert!(parse(&format!("https://t.feishu.cn/sheets/{t}"), false).is_err());
    }

    #[test]
    fn rejects_non_https_and_port_and_userinfo() {
        assert!(parse("https://t.feishu.cn:443/sheets/tok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/tok//x", false).is_err());
        assert!(parse("http://t.feishu.cn/sheets/tok", false).is_err());
        assert!(parse("file:///etc/passwd", false).is_err());
        assert!(parse("https://t.feishu.cn:8443/sheets/tok", false).is_err());
        assert!(parse("https://u@t.feishu.cn/sheets/tok", false).is_err());
        assert!(parse("https://u:p@t.feishu.cn/sheets/tok", false).is_err());
    }

    #[test]
    fn rejects_whitespace_and_control_chars() {
        assert!(parse(" https://t.feishu.cn/sheets/tok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/tok ", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/ta\nok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/\ttok", false).is_err());
    }

    #[test]
    fn rejects_backslash_confusion() {
        assert!(parse("https://t.feishu.cn\\\\sheets\\tok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets\\tok", false).is_err());
    }

    #[test]
    fn rejects_lookalike_hosts() {
        assert!(parse("https://t.feishu.cn.evil.com/sheets/tok", false).is_err());
        assert!(parse("https://evilfeishu.cn/sheets/tok", false).is_err());
        assert!(parse("https://t.feishuncn.com/sheets/tok", false).is_err());
        assert!(parse("https://t.larksuite.cn/sheets/tok", false).is_err());
        assert!(parse("https://t.feishu.com/sheets/tok", false).is_err());
        // right site, wrong family flag
        assert!(parse("https://t.feishu.cn/sheets/tok", true).is_err());
        assert!(parse("https://t.larksuite.com/sheets/tok", false).is_err());
    }

    #[test]
    fn rejects_invalid_subdomain_labels() {
        assert!(parse("https://-t.feishu.cn/sheets/tok", false).is_err());
        assert!(parse("https://t-.feishu.cn/sheets/tok", false).is_err());
        assert!(parse("https://t_1.feishu.cn/sheets/tok", false).is_err());
    }

    #[test]
    fn rejects_traversal_and_normalized_paths() {
        assert!(parse("https://t.feishu.cn/sheets/../sheets/tok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/x/..", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets//tok", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/tok/extra", false).is_err());
        assert!(parse("https://t.feishu.cn/drive/tok", false).is_err());
    }

    #[test]
    fn rejects_encoded_tokens() {
        assert!(parse("https://t.feishu.cn/sheets/t%6Fk", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/%2Ftok", false).is_err());
    }

    #[test]
    fn rejects_non_ascii_token() {
        assert!(parse("https://t.feishu.cn/sheets/tök", false).is_err());
    }

    #[test]
    fn rejects_non_alphanumeric_token() {
        assert!(parse("https://t.feishu.cn/sheets/to-k", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/to_k", false).is_err());
        assert!(parse("https://t.feishu.cn/sheets/to.k", false).is_err());
    }

    #[test]
    fn errors_never_echo_input() {
        let secret = "SUPERSECRET-TOKEN";
        let err = parse(&format!("https://t.feishu.cn/sheets/{secret}?x"), true)
            .err()
            .unwrap();
        assert!(!err.contains(secret));
        assert!(!err.contains("feishu.cn"));
    }
}
