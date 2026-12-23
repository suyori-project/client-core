//! Human-readable display-name helpers for plugin-backed API records.

use suyori_contracts::suyori::api::v1::{SyncConflict, TrackerLinkSummary};

/// Return the human-readable display name for a [`TrackerLinkSummary`].
///
/// Prefers `plugin_display_name` (sourced from `PluginManifest.name`) and falls
/// back to `plugin_id` when older servers omit `plugin_display_name`.
pub fn tracker_link_display_name(link: &TrackerLinkSummary) -> &str {
    display_name(&link.plugin_display_name, &link.plugin_id)
}

/// Return the human-readable display name for a [`SyncConflict`].
///
/// Prefers `plugin_display_name` (sourced from `PluginManifest.name`) and falls
/// back to `plugin_id` when older servers omit `plugin_display_name`.
pub fn sync_conflict_display_name(conflict: &SyncConflict) -> &str {
    display_name(&conflict.plugin_display_name, &conflict.plugin_id)
}

fn display_name<'a>(plugin_display_name: &'a str, plugin_id: &'a str) -> &'a str {
    let preferred = plugin_display_name.trim();
    if !preferred.is_empty() {
        preferred
    } else {
        plugin_id.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_plugin_display_name_and_falls_back_to_plugin_id() {
        let with_name = TrackerLinkSummary {
            plugin_id: "library_example".into(),
            plugin_display_name: " Example Tracker ".into(),
            ..Default::default()
        };
        assert_eq!(tracker_link_display_name(&with_name), "Example Tracker");

        let without_name = TrackerLinkSummary {
            plugin_id: "library_example".into(),
            plugin_display_name: "  ".into(),
            ..Default::default()
        };
        assert_eq!(tracker_link_display_name(&without_name), "library_example");

        let conflict = SyncConflict {
            plugin_id: "library_example".into(),
            plugin_display_name: "Example Tracker".into(),
            ..Default::default()
        };
        assert_eq!(sync_conflict_display_name(&conflict), "Example Tracker");

        let legacy_conflict = SyncConflict {
            plugin_id: "library_example".into(),
            ..Default::default()
        };
        assert_eq!(
            sync_conflict_display_name(&legacy_conflict),
            "library_example"
        );
    }
}
