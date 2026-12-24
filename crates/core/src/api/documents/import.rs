//! Import Library files into a project
//! (`POST /api/v3/workspaces/{workspace_id}/projects/{project_id}/memories/documents`).

use serde::Serialize;

use crate::client::Client;
use crate::error::Result;

use super::path::documents_path;
use super::types::ImportOutcome;

/// Library files to pull into a project's document set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportDocumentsRequest {
    /// Library item ids. Each must reference an existing **file**; the server
    /// rejects a folder id, so callers expand folders themselves.
    ///
    /// Left out of the body when empty, so a request may name its files only
    /// in [`Self::drive_items`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drive_item_ids: Vec<String>,
    /// Files to import at one version of the file, kept at it: the document
    /// is processed from that version and downloading it gives that version.
    /// Take the version from `library versions`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drive_items: Vec<DriveItemSelection>,
}

/// A Library file to import at one version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DriveItemSelection {
    /// File id. Aliases and folders are refused when a version is given.
    pub id: String,
    /// The version, exactly as the file's version listing gives it.
    pub version: String,
}

/// Import Library files into `project_id`.
///
/// Returns as soon as the server accepts the batch. Indexing then runs
/// asynchronously, so a successful call does **not** mean the documents are
/// ready — poll [`get_document`](super::get_document) for that.
///
/// A file already imported into this project comes back as a duplicate rather
/// than an error, and a batch may partially fail: check
/// [`ImportOutcome::failure_count`] instead of relying on the call succeeding.
pub fn import_documents(
    client: &Client,
    workspace_id: &str,
    project_id: &str,
    request: &ImportDocumentsRequest,
) -> Result<ImportOutcome> {
    client.post_data(&documents_path(workspace_id, project_id), request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_serializes_to_the_documented_body() {
        let body = serde_json::to_string(&ImportDocumentsRequest {
            drive_item_ids: vec!["sc-a:inode-1".to_string(), "sc-a:inode-2".to_string()],
            drive_items: Vec::new(),
        })
        .expect("serialize");
        assert_eq!(
            body,
            r#"{"drive_item_ids":["sc-a:inode-1","sc-a:inode-2"]}"#
        );
    }

    #[test]
    fn versioned_items_go_in_drive_items_and_empty_lists_are_left_out() {
        let body = serde_json::to_string(&ImportDocumentsRequest {
            drive_item_ids: Vec::new(),
            drive_items: vec![DriveItemSelection {
                id: "sc-a:inode-1".to_string(),
                version: "2".to_string(),
            }],
        })
        .expect("serialize");
        assert_eq!(
            body,
            r#"{"drive_items":[{"id":"sc-a:inode-1","version":"2"}]}"#
        );
    }
}
