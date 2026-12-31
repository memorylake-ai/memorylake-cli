//! Which Library items a project already has documents of
//! (`POST .../projects/{project_id}/memories/documents/by-drive-items`).

use serde::{Deserialize, Serialize};

use crate::client::Client;
use crate::error::Result;

use super::path::documents_by_drive_items_path;

/// Most drive item ids one lookup accepts.
pub const BY_DRIVE_ITEMS_MAX: usize = 100;

/// Request body naming the Library items to look for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FindDocumentsByDriveItemsRequest {
    /// Drive item ids as the Library lists them, 1–[`BY_DRIVE_ITEMS_MAX`].
    /// A name standing in for a folder id (such as `MY_SPACE`) is refused
    /// with 400.
    pub drive_item_ids: Vec<String>,
}

/// The project's document of one Library item, or that it has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveItemDocument {
    /// Drive item id, as asked for.
    #[serde(default)]
    pub drive_item_id: String,
    /// True when the project's document list has a document of this file,
    /// whatever its status and version, and whoever asks. Always false for a
    /// folder, and for an id the server does not know.
    #[serde(default)]
    pub imported: bool,
    /// That document's id; present only when `imported` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
}

/// The lookup response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveItemDocuments {
    /// One entry per id asked for, in the order first asked; an id asked for
    /// twice is answered once.
    #[serde(default)]
    pub items: Vec<DriveItemDocument>,
}

/// Tell which of the given Library items one project already has documents
/// of, for example before importing them.
///
/// Read-only: nothing is imported or charged, and no permission on the
/// project is needed.
pub fn find_documents_by_drive_items(
    client: &Client,
    workspace_id: &str,
    project_id: &str,
    request: &FindDocumentsByDriveItemsRequest,
) -> Result<DriveItemDocuments> {
    client.post_data(
        &documents_by_drive_items_path(workspace_id, project_id),
        request,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_serializes_to_the_documented_body() {
        let body = serde_json::to_string(&FindDocumentsByDriveItemsRequest {
            drive_item_ids: vec!["sc-1:a".into(), "sc-1:b".into()],
        })
        .expect("serialize");
        assert_eq!(body, r#"{"drive_item_ids":["sc-1:a","sc-1:b"]}"#);
    }

    #[test]
    fn response_decodes_imported_and_missing_items() {
        let data: DriveItemDocuments = serde_json::from_str(
            r#"{"items":[{"drive_item_id":"sc-1:a","imported":true,"document_id":"doc-1"},
                {"drive_item_id":"sc-1:b","imported":false}]}"#,
        )
        .expect("decode");
        assert_eq!(data.items.len(), 2);
        assert!(data.items[0].imported);
        assert_eq!(data.items[0].document_id.as_deref(), Some("doc-1"));
        assert!(!data.items[1].imported);
        assert_eq!(data.items[1].document_id, None);

        let reprinted = serde_json::to_value(&data.items[1]).expect("serialize");
        assert_eq!(
            reprinted,
            serde_json::json!({"drive_item_id": "sc-1:b", "imported": false})
        );
    }

    #[test]
    fn an_empty_response_decodes() {
        let data: DriveItemDocuments = serde_json::from_str("{}").expect("decode");
        assert!(data.items.is_empty());
    }
}
