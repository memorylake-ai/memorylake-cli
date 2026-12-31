//! Search everything a boundary holds
//! (`POST /api/v3/boundaries/{id}/memories/search`).

use serde::Serialize;

use crate::api::search::{MemoryType, SearchEffort, SearchResults};
use crate::client::Client;
use crate::error::Result;

use super::boundary_path;

/// `/api/v3/boundaries/{id}/memories/search`
fn boundary_search_path(id: &str) -> String {
    format!("{}/memories/search", boundary_path(id))
}

/// Request body for a boundary search.
///
/// Unlike a workspace search there are no project or actor filters: the
/// server always searches the whole boundary — its read-write and read-only
/// projects, its human actor and its agent — and refuses to narrow it. Unset
/// fields are omitted so the server applies its own defaults (every memory
/// type, `top_k` 10, its default effort).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoundarySearchRequest {
    /// Natural language query.
    pub query: String,
    /// Limit to these source types. Omitted means every type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_types: Option<Vec<MemoryType>>,
    /// Maximum results in total, shared by every searched memory type. The
    /// API accepts 1 to 1000 and defaults to 10.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// How deep the search goes. Omitted means the server's default level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_effort: Option<SearchEffort>,
}

impl BoundarySearchRequest {
    /// A request carrying only the query, with every option left unset.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            memory_types: None,
            top_k: None,
            search_effort: None,
        }
    }
}

/// Search documents, facts and databases across everything one boundary
/// holds.
///
/// A boundary that names no actor and no agent searches only its projects;
/// the caller's own memories are not added. The server refuses boundaries
/// with more than 50 projects, actors and agents.
pub fn search_boundary(
    client: &Client,
    id: &str,
    request: &BoundarySearchRequest,
) -> Result<SearchResults> {
    client.post_data(&boundary_search_path(id), request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_path_hangs_off_the_boundary() {
        assert_eq!(
            boundary_search_path("bnd-1"),
            "/api/v3/boundaries/bnd-1/memories/search"
        );
        assert_eq!(
            boundary_search_path("a/b?c"),
            "/api/v3/boundaries/a%2Fb%3Fc/memories/search"
        );
    }

    #[test]
    fn query_only_request_sends_just_the_query() {
        let body = serde_json::to_value(BoundarySearchRequest::new("q")).expect("serialize");
        assert_eq!(body, serde_json::json!({"query": "q"}));
    }

    #[test]
    fn every_option_serializes_with_its_documented_name() {
        let body = serde_json::to_value(BoundarySearchRequest {
            query: "q".into(),
            memory_types: Some(vec![MemoryType::Fact]),
            top_k: Some(3),
            search_effort: Some(SearchEffort::High),
        })
        .expect("serialize");
        assert_eq!(
            body,
            serde_json::json!({
                "query": "q",
                "memory_types": ["fact"],
                "top_k": 3,
                "search_effort": "high"
            })
        );
    }
}
