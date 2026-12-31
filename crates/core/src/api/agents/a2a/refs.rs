//! Exchange stable file references for download links
//! (`POST .../a2a/refs:resolve`, MemoryLake extension, A2A v1.0).
//!
//! A run started with `artifactContract` 2 names its files by stable
//! references (`metadata.ref`, a citation's `uri` / `chunk_uri`) next to
//! links that expire. This trades references for fresh links when they are
//! needed.

use serde::Serialize;
use serde_json::Value;

use crate::client::Client;
use crate::error::{Error, Result};

use super::{describe_a2a_error, refs_resolve_path};

/// Most references one call accepts.
pub const RESOLVE_REFS_MAX: usize = 100;

/// One reference to exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefToResolve {
    /// The reference exactly as the run gave it; not to be parsed or rebuilt.
    pub uri: String,
    /// The content hash that came with the reference, if any. When sent, the
    /// answer's `stale` tells whether the file changed since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

/// Request body of `refs:resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolveRefsRequest {
    /// The references, 1 to [`RESOLVE_REFS_MAX`].
    pub refs: Vec<RefToResolve>,
}

/// Exchange file references for short-lived download links.
///
/// The answer is A2A-shaped and undocumented as a schema, so it comes back as
/// JSON: `results`, one per reference in the order sent, each with `uri`,
/// `status` (`ok`, `forbidden`, `not_found`, `unsupported`, `error`) and,
/// when `ok`, `presignUrl` plus any `headers` the download must carry. One
/// bad reference does not fail the others. A list outside 1 to
/// [`RESOLVE_REFS_MAX`] is refused before any request.
pub fn resolve_refs(
    client: &Client,
    workspace_id: &str,
    agent_id: &str,
    request: &ResolveRefsRequest,
) -> Result<Value> {
    let count = request.refs.len();
    if count == 0 || count > RESOLVE_REFS_MAX {
        return Err(Error::Api {
            message: format!(
                "refs:resolve takes 1 to {RESOLVE_REFS_MAX} references per call, got {count}"
            ),
            code: None,
        });
    }
    client
        .post_json_with_headers(&refs_resolve_path(workspace_id, agent_id), request, &[])
        .map_err(describe_a2a_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_uses_the_documented_camel_case_names() {
        let request = ResolveRefsRequest {
            refs: vec![
                RefToResolve {
                    uri: "ref://a".into(),
                    content_hash: Some("h1".into()),
                },
                RefToResolve {
                    uri: "ref://b".into(),
                    content_hash: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"refs": [{"uri": "ref://a", "contentHash": "h1"}, {"uri": "ref://b"}]})
        );
    }

    #[test]
    fn an_empty_or_oversized_list_is_refused_before_any_request() {
        // No server: a request going out would fail with a connection error
        // rather than the count message.
        let client = Client::new("http://unused.invalid", "sk-test").unwrap();
        let empty = ResolveRefsRequest { refs: Vec::new() };
        let err = resolve_refs(&client, "ws-1", "agt-1", &empty).expect_err("empty");
        assert!(err.to_string().contains("got 0"), "{err}");

        let many = ResolveRefsRequest {
            refs: (0..=RESOLVE_REFS_MAX)
                .map(|i| RefToResolve {
                    uri: format!("ref://{i}"),
                    content_hash: None,
                })
                .collect(),
        };
        let err = resolve_refs(&client, "ws-1", "agt-1", &many).expect_err("too many");
        assert!(err.to_string().contains("got 101"), "{err}");
    }
}
