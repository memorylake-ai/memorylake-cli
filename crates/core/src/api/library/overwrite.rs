//! Replace a file's content (`PUT /api/v1/drives/items/{item_id}/content`).

use serde::{Deserialize, Serialize};

use crate::client::Client;
use crate::error::Result;

use super::create::PartETag;
use super::paths::content_path;

/// The file as it is after its content was overwritten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverwrittenItem {
    /// The same file; its id is unchanged.
    #[serde(default)]
    pub item_id: Option<String>,
    /// The file's name now.
    #[serde(default)]
    pub name: Option<String>,
    /// The file's current version: a new one when the content changed, the
    /// one it had when the content was the same.
    #[serde(default, deserialize_with = "crate::api::lenient::version")]
    pub version: Option<String>,
}

#[derive(Debug, Serialize)]
struct UploadSource<'a> {
    upload_id: &'a str,
    part_etags: &'a [PartETag],
}

#[derive(Debug, Serialize)]
struct OverwriteBody<'a> {
    from: UploadSource<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

/// Point `item_id` at previously uploaded bytes, optionally renaming it in
/// the same step. The new content and the new name take effect together, or
/// neither does.
pub fn overwrite_item_content(
    client: &Client,
    item_id: &str,
    upload_id: &str,
    part_etags: &[PartETag],
    name: Option<&str>,
) -> Result<OverwrittenItem> {
    client.put_data_with_headers(
        &content_path(item_id),
        &OverwriteBody {
            from: UploadSource {
                upload_id,
                part_etags,
            },
            name,
        },
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_the_documented_shape() {
        let etags = [PartETag {
            number: 1,
            etag: Some("e1".into()),
        }];
        let body = serde_json::to_value(OverwriteBody {
            from: UploadSource {
                upload_id: "up-1",
                part_etags: &etags,
            },
            name: Some("b.pdf"),
        })
        .unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "from": {"upload_id": "up-1", "part_etags": [{"number": 1, "etag": "e1"}]},
                "name": "b.pdf"
            })
        );
    }

    #[test]
    fn name_is_left_out_when_not_given() {
        let body = serde_json::to_value(OverwriteBody {
            from: UploadSource {
                upload_id: "up-1",
                part_etags: &[],
            },
            name: None,
        })
        .unwrap();
        assert!(body.get("name").is_none());
    }
}
