//! The blob URL store: what `URL.createObjectURL` put under a `blob:` URL.
//!
//! One realm has one store, and it goes with the realm. A URL a page made
//! is unknown to every other page, and to whatever loads in the same tab
//! after it: a browser removes a document's blob URLs when it unloads.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

/// What a blob URL was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    /// The `Blob`'s type, lower-case, or empty.
    pub kind: String,
    pub bytes: Vec<u8>,
}

impl Blob {
    /// The headers a page reads for it, as `fetch` lists them.
    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        if !self.kind.is_empty() {
            headers.push(("content-type".to_owned(), self.kind.clone()));
        }
        headers.push(("content-length".to_owned(), self.bytes.len().to_string()));
        headers
    }

    /// Its bytes as the request bridge carries text, as a server's body
    /// would be.
    pub fn text(&self) -> String {
        let bytes = self
            .bytes
            .strip_prefix(&[0xEF, 0xBB, 0xBF])
            .unwrap_or(&self.bytes);
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[derive(Debug, Default)]
pub struct Store {
    entries: HashMap<String, Blob>,
    /// How many URLs have been made, so that no two keys are alike
    /// whatever the clock says.
    serial: u64,
}

impl Store {
    /// `URL.createObjectURL`: a URL for `blob`, under `origin`, which is
    /// the page's origin as the URL Standard serializes it, or `null`.
    pub fn insert(&mut self, origin: &str, blob: Blob) -> String {
        self.serial += 1;
        let url = format!("blob:{origin}/{}", key(self.serial, self));
        self.entries.insert(url.clone(), blob);
        url
    }

    /// What `url` was made from, by the string `createObjectURL` answered.
    pub fn get(&self, url: &str) -> Option<&Blob> {
        self.entries.get(url)
    }

    /// `URL.revokeObjectURL`. Whether there was one.
    pub fn remove(&mut self, url: &str) -> bool {
        self.entries.remove(url).is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The blob a `blob:` URL names, as a request names it: the fragment
    /// is not part of it. `None` for any other scheme.
    pub fn resolve(&self, url: &str) -> Option<&Blob> {
        let mut parsed = url::Url::parse(url).ok()?;
        (parsed.scheme() == "blob")
            .then(|| {
                parsed.set_fragment(None);
                self.get(parsed.as_str())
            })
            .flatten()
    }
}

/// A version 4 UUID, the form browsers give blob URLs: 32 hex digits in
/// five groups, 122 bits that vary. They come from a hash of the clock,
/// the count so far and the store's own address, which is all a blob URL
/// needs: the count alone tells every key in a store apart, and a store
/// is never shared.
fn key(serial: u64, store: &Store) -> String {
    let mut hash = DefaultHasher::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64);
    hash.write_u64(now);
    hash.write_u64(serial);
    hash.write_usize(store as *const Store as usize);
    let first = hash.finish();
    hash.write_u64(first.rotate_left(17) ^ serial);
    let second = hash.finish();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&first.to_le_bytes());
    bytes[8..].copy_from_slice(&second.to_le_bytes());
    // The version, then the variant.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let group = |from: usize, to: usize| -> String {
        bytes[from..to]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    format!(
        "{}-{}-{}-{}-{}",
        group(0, 4),
        group(4, 6),
        group(6, 8),
        group(8, 10),
        group(10, 16)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_url_is_a_fresh_uuid_under_the_origin() {
        let mut store = Store::default();
        let mut seen = std::collections::HashSet::new();
        for origin in ["https://a.test", "https://a.test:8443", "null"] {
            for _ in 0..200 {
                let url = store.insert(
                    origin,
                    Blob {
                        kind: String::new(),
                        bytes: Vec::new(),
                    },
                );
                let (under, key) = url.strip_prefix("blob:").unwrap().rsplit_once('/').unwrap();
                assert_eq!(under, origin);
                let groups: Vec<&str> = key.split('-').collect();
                let widths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
                assert_eq!(widths, [8, 4, 4, 4, 12], "{key}");
                assert!(
                    groups.iter().all(|group| group
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
                    "{key}"
                );
                // Version 4, in the variant that begins with 8, 9, a or b.
                assert!(
                    key.as_bytes()[14] == b'4'
                        && matches!(key.as_bytes()[19], b'8' | b'9' | b'a' | b'b'),
                    "{key}"
                );
                assert!(seen.insert(url), "made twice");
            }
        }
        assert_eq!(store.len(), 600);
    }

    #[test]
    fn a_url_answers_until_it_is_revoked() {
        let mut store = Store::default();
        let blob = Blob {
            kind: "text/plain".to_owned(),
            bytes: b"hi".to_vec(),
        };
        let url = store.insert("https://a.test", blob.clone());
        assert_eq!(store.get(&url), Some(&blob));
        // As a request names it: with a fragment, or in another case.
        assert_eq!(store.resolve(&format!("{url}#part")), Some(&blob));
        assert_eq!(
            store.resolve(&url.replacen("blob:", "BLOB:", 1)),
            Some(&blob)
        );
        assert_eq!(store.resolve("https://a.test/x"), None);
        assert_eq!(store.resolve(&url.replace("a.test", "b.test")), None);
        assert_eq!(store.resolve("not a url"), None);
        assert_eq!(
            blob.headers(),
            [
                ("content-type".to_owned(), "text/plain".to_owned()),
                ("content-length".to_owned(), "2".to_owned())
            ]
        );
        assert_eq!(blob.text(), "hi");
        // Revoking is by the whole string that was made.
        assert!(!store.remove(&format!("{url}#part")));
        assert!(store.remove(&url));
        assert!(!store.remove(&url));
        assert_eq!(store.resolve(&url), None);
        assert!(store.is_empty());
    }

    #[test]
    fn a_blob_answers_as_text_and_names_its_length() {
        let plain = Blob {
            kind: String::new(),
            bytes: b"\xEF\xBB\xBFcaf\xC3\xA9\xFF".to_vec(),
        };
        // The byte order mark goes, as it does from a server's body, and
        // what is not UTF-8 is replaced.
        assert_eq!(plain.text(), "caf\u{e9}\u{fffd}");
        assert_eq!(
            plain.headers(),
            [("content-length".to_owned(), "9".to_owned())]
        );
    }
}
