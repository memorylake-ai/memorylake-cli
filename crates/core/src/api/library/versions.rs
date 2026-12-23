//! List a file's versions (`GET /api/v1/drives/items/{item_id}/versions`).

use serde::{Deserialize, Serialize};

use crate::client::Client;
use crate::error::Result;

use super::paths::versions_path;

/// One version of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemVersion {
    /// The version as the file's storage names it: a number on the built-in
    /// storage, a revision id elsewhere. Pass it back as it is; never parse
    /// or build one.
    #[serde(default, deserialize_with = "crate::api::lenient::version")]
    pub version: Option<String>,
    /// Size of this version in bytes. Absent when the storage does not tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The name the file had when this version was written; `null` when not
    /// known. Renaming a file adds no version.
    #[serde(default)]
    pub name: Option<String>,
    /// Everything else the server returns for a version.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// One page of a file's versions, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemVersionList {
    /// Versions on this page; the first of the first page is the file as it
    /// is now.
    #[serde(default)]
    pub items: Vec<ItemVersion>,
    /// Token for the next page, if any.
    #[serde(default)]
    pub continuation_token: Option<String>,
}

/// Query parameters for listing versions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListVersionsParams {
    /// Page size, 1-50. The server defaults to 50.
    pub page_size: Option<u32>,
    /// Continuation token from a previous response.
    pub continuation_token: Option<String>,
}

impl ListVersionsParams {
    fn to_query(&self) -> Vec<(&'static str, String)> {
        let mut query = Vec::new();
        if let Some(page_size) = self.page_size {
            query.push(("page_size", page_size.to_string()));
        }
        if let Some(token) = &self.continuation_token {
            query.push(("continuation_token", token.clone()));
        }
        query
    }
}

/// List the versions of a file, newest first.
///
/// Only files have versions, and only some storages keep them; the server
/// answers 400 for a folder, an alias or a storage that does not.
pub fn list_item_versions(
    client: &Client,
    item_id: &str,
    params: &ListVersionsParams,
) -> Result<ItemVersionList> {
    client.get_data(&versions_path(item_id), &params.to_query())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_send_nothing() {
        assert!(ListVersionsParams::default().to_query().is_empty());
    }

    #[test]
    fn params_are_sent_as_query() {
        let params = ListVersionsParams {
            page_size: Some(5),
            continuation_token: Some("tok".into()),
        };
        assert_eq!(
            params.to_query(),
            vec![
                ("page_size", "5".to_string()),
                ("continuation_token", "tok".to_string())
            ]
        );
    }

    #[test]
    fn versions_decode_from_numbers_and_strings() {
        let list: ItemVersionList = serde_json::from_str(
            r#"{"items":[{"version":3,"size":10,"name":"a.pdf"},{"version":"rev-1","name":null}],
                "continuation_token":"next"}"#,
        )
        .expect("decode");
        assert_eq!(list.items[0].version.as_deref(), Some("3"));
        assert_eq!(list.items[0].size, Some(10));
        assert_eq!(list.items[1].version.as_deref(), Some("rev-1"));
        assert!(list.items[1].name.is_none());
        assert_eq!(list.continuation_token.as_deref(), Some("next"));
    }
}
