//! The `list` mode's stdout contract, shared by the Linux and Windows helpers so the app picker's
//! entries cannot drift between them (#564): the JSON object one entry of the array `list` prints
//! was built by hand in each helper, so a diverged key rendered "undefined" in the picker on one
//! platform only, with every per-side test green. The shape lives here once; each helper supplies
//! only its platform's fields. The macOS helper's `runList` mirrors the shape (decided on #274:
//! Swift cannot link this crate), next to its other mirrors.

use serde_json::{json, Value};

/// One entry of the JSON array `list` prints: `bundle_id` is the app id the companion passes
/// around (the id on Linux, the executable on Windows, the bundle id on macOS), `app` the name
/// hive records, `name` the one the window shows, and `in_call` whether the app is using the
/// microphone. The keys are what the companion app reads (`ui/main.js`'s app picker, which gets
/// the helper's JSON through the `list_apps` command).
pub fn entry_json(bundle_id: &str, app: &str, name: &str, in_call: bool) -> Value {
    json!({ "bundle_id": bundle_id, "app": app, "name": name, "in_call": in_call })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_has_exactly_the_keys_the_app_reads() {
        // The exact object, sorted as serde_json prints it (the macOS helper writes sorted keys
        // too): a key added, renamed or dropped here is seen by every platform at once.
        assert_eq!(
            entry_json("zoom.exe", "zoom", "Zoom", true).to_string(),
            r#"{"app":"zoom","bundle_id":"zoom.exe","in_call":true,"name":"Zoom"}"#
        );
        assert_eq!(
            entry_json("slack", "slack", "Slack", false)["in_call"],
            false
        );
    }
}
