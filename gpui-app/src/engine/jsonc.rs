//! JSON as KiCad reads it: a byte order mark and comments are passed over.
use serde_json::{Error, Value};

pub fn parse(bytes: &[u8]) -> Result<Value, Error> {
    let bare = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // Nearly every file has no comments.
    serde_json::from_slice(bare).or_else(|e| match without_comments(bare) {
        Some(text) => serde_json::from_slice(&text),
        None => Err(e),
    })
}

/// With blanks for the comments, so that an error names the right line and column. Nothing when
/// there are none, or when one has no end.
fn without_comments(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = bytes.to_vec();
    let (mut i, mut quoted, mut any) = (0, false, false);
    while i < bytes.len() {
        let rest = &bytes[i..];
        let end = match rest {
            [b'\\', _, ..] if quoted => {
                i += 2;
                continue;
            }
            [b'"', ..] => {
                quoted = !quoted;
                None
            }
            [b'/', b'/', ..] if !quoted => Some(rest.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(rest.len())),
            [b'/', b'*', ..] if !quoted => Some(rest[2..].windows(2).position(|w| w == b"*/")? + 4),
            _ => None,
        };
        if let Some(n) = end {
            out[i..i + n].iter_mut().filter(|b| !matches!(**b, b'\r' | b'\n')).for_each(|b| *b = b' ');
            any = true;
        }
        i += end.unwrap_or(1);
    }
    any.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_are_passed_over_and_quoted_ones_are_text() {
        let text = "\u{feff}/* é \" */ {// \"x\": 1,\n\"url\": \"https://a.b/*c*/\", /**/ \"q\": \"\\\"// \\\\\" /* two\nlines */, \"n\": [1]\n} // end";
        assert_eq!(parse(text.as_bytes()).unwrap(), json!({"url": "https://a.b/*c*/", "q": "\"// \\", "n": [1]}));
        assert_eq!(parse(b"{}").unwrap(), json!({}));
        // Either end of a line ends one, as in KiCad.
        assert_eq!(parse(b"{// note\r\"a\": true\n}").unwrap(), json!({"a": true}));
    }
    #[test]
    fn what_is_wrong_besides_is_still_wrong() {
        for text in ["", "/", "{} /* no end", "{} /*/", "{\"a\": 1 / 2}", "// only", "{\"a\": \"// no end}"] {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
        assert_eq!(parse(b"/* a\nb */ {\n  x").unwrap_err().line(), 3);
    }
}
