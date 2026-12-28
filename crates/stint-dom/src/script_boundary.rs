//! Finding where a `<script>` element ends in a byte stream.
//!
//! The HTML tokenizer leaves script data on `</script` followed by
//! whitespace, `/` or `>`, wherever it appears, even inside a JavaScript
//! string. Scanning for that same pattern therefore finds exactly the points
//! at which a parser-blocking script has been fully parsed, which is where
//! the loader has to run it before parsing on.

const TAG: &[u8] = b"script";
const AFTER_NAME: &[u8] = b" \t\n\r\x0c/>";

/// How much of `input` to feed to the parser now.
///
/// Returns `(bytes, script_ends)`. Feed `input[..bytes]`. When `script_ends`
/// is true a `<script>` element closes at that point: run the pending script,
/// then call again on the rest. Whatever is left over waits for more input.
pub fn split(input: &[u8]) -> (usize, bool) {
    let mut i = 0;
    while i + 1 < input.len() {
        if input[i] != b'<' || input[i + 1] != b'/' {
            i += 1;
            continue;
        }
        let name = i + 2;
        let available = (input.len() - name).min(TAG.len());
        if !input[name..name + available].eq_ignore_ascii_case(&TAG[..available]) {
            i += 1;
            continue;
        }
        // The tag is cut off by the end of the buffer.
        if available < TAG.len() {
            return (i, false);
        }
        let after = name + TAG.len();
        return match input.get(after) {
            None => (i, false),
            Some(byte) if AFTER_NAME.contains(byte) => {
                match input[after..].iter().position(|&b| b == b'>') {
                    Some(offset) => (after + offset + 1, true),
                    None => (i, false),
                }
            }
            Some(_) => {
                i += 1;
                continue;
            }
        };
    }
    // Only a trailing `<` can still grow into an end tag.
    let hold = usize::from(input.last() == Some(&b'<'));
    (input.len() - hold, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> Vec<(&'static [u8], usize, bool)> {
        vec![
            // A complete end tag closes exactly after its `>`.
            (br#"<p>x</p><script>a<b</script><p>y"#, 28, true),
            // Tag names are case-insensitive and end tags may carry attributes.
            (b"<SCRIPT>x</SCRIPT >tail", 19, true),
            (b"<script>x</script foo=bar>", 26, true),
            // An end tag inside a string still ends the script, as in a browser.
            (br#"<script>const s = '</script>';</script>"#, 28, true),
            (br#"<script>const s = "<\/script>";</script>"#, 40, true),
            // A longer name is not a script end tag.
            (b"</scripty>", 10, false),
            (b"<div></scripts>", 15, false),
            // Nothing script-like: feed everything.
            (b"<p>hello</p>", 12, false),
            (b"<p>a < b</p>", 12, false),
            (b"", 0, false),
            (b"<p>text", 7, false),
            (b"x</scr ipt>", 11, false),
            // Cut-off end tags wait for more input.
            (b"<p>x</p></scri", 8, false),
            (b"<p>x</p></script", 8, false),
            (b"<p></script foo", 3, false),
            (b"</", 0, false),
            (b"<", 0, false),
            (b"abc</scr", 3, false),
            (b"a</", 1, false),
            (b"x<", 1, false),
        ]
    }

    #[test]
    fn splits_where_expected() {
        for (input, bytes, script_ends) in cases() {
            assert_eq!(
                split(input),
                (bytes, script_ends),
                "input: {:?}",
                String::from_utf8_lossy(input)
            );
        }
    }

    #[test]
    fn fed_prefix_never_ends_inside_a_multibyte_character() {
        // The held tail is ASCII-only, so the fed part is always complete UTF-8
        // when the input was.
        let input = "héllo <p>wörld</scr";
        let (bytes, _) = split(input.as_bytes());
        assert!(std::str::from_utf8(&input.as_bytes()[..bytes]).is_ok());
        assert_eq!(bytes, 16);
    }

    #[test]
    fn finds_each_script_in_turn() {
        let input = b"<script>1</script><script src=a></script><p>x";
        let (first, ends) = split(input);
        assert!(ends);
        let (second, ends) = split(&input[first..]);
        assert!(ends);
        let (rest, ends) = split(&input[first + second..]);
        assert_eq!(
            (&input[first + second..first + second + rest], ends),
            (&b"<p>x"[..], false)
        );
    }
}
