//! Minimal `{name}` placeholder renderer used for engine URLs.
//!
//! Deliberately tiny: no expressions, no escaping syntax. Engine templates
//! that need a literal brace must percent-encode it (`%7B` / `%7D`).

use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TemplateError {
    #[error("unknown placeholder `{{{0}}}`")]
    UnknownPlaceholder(String),
    #[error("unterminated placeholder starting at byte {0}")]
    Unterminated(usize),
}

/// Returns the placeholder names used by `template`, in order of appearance.
pub fn placeholders(template: &str) -> Result<Vec<&str>, TemplateError> {
    let mut out = Vec::new();
    let mut rest = template;
    let mut offset = 0;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let end = after
            .find('}')
            .ok_or(TemplateError::Unterminated(offset + start))?;
        out.push(&after[..end]);
        let consumed = start + 1 + end + 1;
        offset += consumed;
        rest = &rest[consumed..];
    }
    Ok(out)
}

/// Replaces every `{name}` with `vars[name]`, percent-encoded when
/// `encode` is set.
pub fn render(
    template: &str,
    vars: &BTreeMap<&str, String>,
    encode: bool,
) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    let mut offset = 0;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after
            .find('}')
            .ok_or(TemplateError::Unterminated(offset + start))?;
        let name = &after[..end];
        let value = vars
            .get(name)
            .ok_or_else(|| TemplateError::UnknownPlaceholder(name.to_owned()))?;
        if encode {
            out.push_str(&percent_encode(value));
        } else {
            out.push_str(value);
        }
        let consumed = start + 1 + end + 1;
        offset += consumed;
        rest = &rest[consumed..];
    }
    out.push_str(rest);
    Ok(out)
}

/// RFC 3986 percent-encoding: everything except unreserved characters.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0F) as usize] as char);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&'static str, &str)]) -> BTreeMap<&'static str, String> {
        pairs.iter().map(|(k, v)| (*k, (*v).to_owned())).collect()
    }

    #[test]
    fn renders_and_encodes() {
        let v = vars(&[("q", "a b/ж"), ("n", "1")]);
        assert_eq!(
            render("https://x/?q={q}&n={n}", &v, true).unwrap(),
            "https://x/?q=a%20b%2F%D0%B6&n=1"
        );
        assert_eq!(render("{q}", &v, false).unwrap(), "a b/ж");
    }

    #[test]
    fn rejects_unknown_and_unterminated() {
        let v = vars(&[]);
        assert_eq!(
            render("x{nope}", &v, true),
            Err(TemplateError::UnknownPlaceholder("nope".into()))
        );
        assert_eq!(
            render("ab{c", &v, true),
            Err(TemplateError::Unterminated(2))
        );
    }

    #[test]
    fn lists_placeholders() {
        assert_eq!(placeholders("{a}/x/{b}").unwrap(), vec!["a", "b"]);
        assert!(placeholders("no braces %7B").unwrap().is_empty());
    }
}
