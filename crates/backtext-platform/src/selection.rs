//! Selected text of the focused field, read for voice editing.

use crate::traits::{is_browser_bundle_id, title_indicates_private_browsing};
use serde::Deserialize;

/// Longest selection that may be edited, in UTF-16 units.
pub const MAX_SELECTION_UTF16_UNITS: usize = 8_000;

/// The privacy flags have no serde default: a sensor answer without them is not usable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SelectionSnapshot {
    pub pid: i32,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub is_secure_field: bool,
    pub is_private_browsing: bool,
    pub selected_text: String,
    /// `selected_text` is only the beginning of the selection.
    pub truncated: bool,
}

impl SelectionSnapshot {
    /// A browser window without a readable address cannot be checked against website rules.
    pub fn is_unidentified_website(&self) -> bool {
        is_browser_bundle_id(&self.app_bundle_id) && self.browser_url.is_none()
    }
}

/// Returns `None` for incomplete sensor answers and drops all text from password fields and
/// private windows.
pub fn parse_selection_snapshot(value: serde_json::Value) -> Option<SelectionSnapshot> {
    let mut snap: SelectionSnapshot = match serde_json::from_value(value) {
        Ok(snap) => snap,
        Err(err) => {
            tracing::warn!("read-selection answer is not usable: {err}");
            return None;
        }
    };
    snap.browser_url = snap.browser_url.filter(|url| !url.trim().is_empty());
    if title_indicates_private_browsing(&snap.app_bundle_id, &snap.window_title) {
        snap.is_private_browsing = true;
    }
    if snap.is_secure_field || snap.is_private_browsing {
        snap.browser_url = None;
        snap.selected_text.clear();
    }
    if snap.selected_text.encode_utf16().count() > MAX_SELECTION_UTF16_UNITS {
        snap.truncated = true;
    }
    Some(snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer() -> serde_json::Value {
        json!({
            "pid": 7,
            "app_bundle_id": "com.apple.Notes",
            "app_name": "Notes",
            "window_title": "Notiz",
            "browser_url": null,
            "is_secure_field": false,
            "is_private_browsing": false,
            "selected_text": " Grüße 👋🏽 aus Köln\n",
            "truncated": false
        })
    }

    #[test]
    fn keeps_the_selection_exactly_and_marks_oversized_text() {
        let snap = parse_selection_snapshot(answer()).unwrap();
        assert_eq!(snap.selected_text, " Grüße 👋🏽 aus Köln\n");
        assert!(!snap.truncated && !snap.is_unidentified_website());

        // Two UTF-16 units per emoji: the limit counts units, not characters.
        for (emojis, truncated) in [(4_000, false), (4_001, true)] {
            let mut long = answer();
            long["selected_text"] = json!("👋".repeat(emojis));
            assert_eq!(parse_selection_snapshot(long).unwrap().truncated, truncated);
        }
    }

    #[test]
    fn unknown_or_protected_state_never_carries_text() {
        for flag in ["is_secure_field", "is_private_browsing", "truncated"] {
            let mut missing = answer();
            missing.as_object_mut().unwrap().remove(flag);
            assert_eq!(parse_selection_snapshot(missing), None, "{flag}");
        }
        assert_eq!(parse_selection_snapshot(json!({})), None);

        for flag in ["is_secure_field", "is_private_browsing"] {
            let mut protected = answer();
            protected[flag] = json!(true);
            let snap = parse_selection_snapshot(protected).unwrap();
            assert!(snap.selected_text.is_empty(), "{flag}");
        }
        let mut incognito = answer();
        incognito["app_bundle_id"] = json!("com.google.Chrome");
        incognito["window_title"] = json!("Bank – Inkognito");
        let snap = parse_selection_snapshot(incognito).unwrap();
        assert!(snap.is_private_browsing && snap.selected_text.is_empty());
    }

    #[test]
    fn browser_without_address_is_unidentified() {
        let mut page = answer();
        page["app_bundle_id"] = json!("com.google.Chrome");
        page["browser_url"] = json!(" ");
        assert!(parse_selection_snapshot(page.clone())
            .unwrap()
            .is_unidentified_website());
        page["browser_url"] = json!("https://example.com/");
        assert!(!parse_selection_snapshot(page)
            .unwrap()
            .is_unidentified_website());
    }
}
