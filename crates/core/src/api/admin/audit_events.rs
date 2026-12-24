//! The team's audit log (`audit-events` on the platform API).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::client::Client;
use crate::error::Result;

use super::path;
use super::team::get_team;
use super::types::{Page, push_opt, push_page_query};

/// Longest window one audit query may span, in seconds (92 days).
pub const MAX_AUDIT_WINDOW_SECS: i64 = 92 * 24 * 60 * 60;

/// Most actions one listing may filter on.
pub const MAX_AUDIT_ACTIONS: usize = 20;

/// Most actors one listing may filter on.
pub const MAX_AUDIT_ACTORS: usize = 20;

/// Longest target type a listing may filter on, in characters.
pub const MAX_AUDIT_TARGET_TYPE: usize = 32;

/// Longest target id a listing may filter on, in characters.
pub const MAX_AUDIT_TARGET_ID: usize = 128;

/// One audit event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Event id.
    pub id: String,
    /// When it happened, Unix seconds.
    pub occurred_at: i64,
    /// `management` or `system`.
    pub category: String,
    /// What happened, as `resource:verb`, e.g. `member:change_role`.
    pub action: String,
    /// Who did it: `type` is `user`, `api_key` (with `api_key_id`), `app`,
    /// `platform`, or `system`.
    pub actor: Value,
    /// `succeeded`, `failed`, or `partial`.
    pub result: String,
    /// What it was done to; empty when nothing.
    #[serde(default)]
    pub targets: Vec<Value>,
    /// Fields the CLI does not model yet (reason, source, and the `context`
    /// carrying the IP and request id).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Query parameters for listing audit events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListAuditEventsParams {
    /// Page size, 1–100.
    pub page_size: Option<u32>,
    /// Continuation token from a previous page. Send the same filters with
    /// it.
    pub continuation_token: Option<String>,
    /// `management` or `system`; both when absent.
    pub category: Option<String>,
    /// Only these actions.
    pub actions: Vec<String>,
    /// Only events performed by these members.
    pub actor_ids: Vec<String>,
    /// Only events on this kind of target, e.g. `principal`.
    pub target_type: Option<String>,
    /// Only events on this target.
    pub target_id: Option<String>,
    /// `succeeded`, `failed`, or `partial`.
    pub result: Option<String>,
    /// Earliest event time, Unix seconds (inclusive). The server defaults it
    /// to 7 days before `end_time`.
    pub start_time: Option<i64>,
    /// Latest event time, Unix seconds (exclusive). Defaults to now.
    pub end_time: Option<i64>,
}

/// List audit events, newest first. There is no total: page with the
/// continuation token until it is absent. Rate-limited separately (20 a
/// minute per key by default).
///
/// The platform API names the team in the path, so the key's team is read
/// first.
pub fn list_audit_events(
    client: &Client,
    params: &ListAuditEventsParams,
) -> Result<Page<AuditEvent>> {
    // Several values share one comma-separated parameter here.
    let joined = |values: &[String]| (!values.is_empty()).then(|| values.join(","));
    let mut query = Vec::new();
    push_page_query(
        &mut query,
        params.page_size,
        params.continuation_token.as_deref(),
    );
    push_opt(&mut query, "category", params.category.as_ref());
    push_opt(&mut query, "action", joined(&params.actions).as_ref());
    push_opt(&mut query, "actor_id", joined(&params.actor_ids).as_ref());
    push_opt(&mut query, "target_type", params.target_type.as_ref());
    push_opt(&mut query, "target_id", params.target_id.as_ref());
    push_opt(&mut query, "result", params.result.as_ref());
    push_opt(&mut query, "start_time", params.start_time.as_ref());
    push_opt(&mut query, "end_time", params.end_time.as_ref());
    let team = get_team(client)?;
    client
        .platform()
        .get_data(&path::audit_events(&team.id), &query)
}
