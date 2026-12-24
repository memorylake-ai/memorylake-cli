//! URL paths of the team management API.
//!
//! All of them are fixed except for one trailing id segment, which is
//! percent-encoded because key ids, principal ids, and invitation ids are
//! caller-supplied strings on get/revoke/update calls.

use crate::api::path::encode_segment;

pub(super) const TEAM: &str = "/admin/v1/team";
pub(super) const TEAM_TRANSFER_OWNERSHIP: &str = "/admin/v1/team:transferOwnership";
pub(super) const TEAMS: &str = "/admin/v1/teams";
pub(super) const API_KEYS: &str = "/admin/v1/api-keys";
pub(super) const MEMBERS: &str = "/admin/v1/members";
pub(super) const INVITATIONS: &str = "/admin/v1/invitations";
pub(super) const USAGE: &str = "/admin/v1/usage";
pub(super) const USAGE_SUMMARY: &str = "/admin/v1/usage/summary";
pub(super) const USAGE_RECORDS: &str = "/admin/v1/usage/records";
pub(super) const ACCESS_GROUPS: &str = "/admin/v1/access-groups";
pub(super) const ACCESS: &str = "/admin/v1/access";
pub(super) const MY_PERMISSIONS: &str = "/admin/v1/me/permissions";
pub(super) const PERMISSION_CATALOG: &str = "/admin/v1/permission-catalog";
pub(super) const PERMISSION_RULES: &str = "/admin/v1/permission-rules";
pub(super) const INTEGRATIONS: &str = "/admin/v1/integrations";
pub(super) const CREDIT_BALANCE: &str = "/admin/v1/billing/credit-balance";
pub(super) const BALANCE_ALERT: &str = "/admin/v1/billing/credit-balance/alert";
pub(super) const BALANCE_ALERT_EVENTS: &str = "/admin/v1/billing/credit-balance/alert/events";
pub(super) const AUTO_TOPUP: &str = "/admin/v1/billing/auto-topup";
pub(super) const AUTO_TOPUP_ATTEMPTS: &str = "/admin/v1/billing/auto-topup/attempts";
pub(super) const CREDIT_TRANSACTIONS: &str = "/admin/v1/billing/credit-transactions";
pub(super) const INVOICES: &str = "/admin/v1/billing/invoices";
pub(super) const ORDERS: &str = "/admin/v1/billing/orders";
pub(super) const PAYMENT_METHODS: &str = "/admin/v1/billing/payment-methods";
pub(super) const SUBSCRIPTION: &str = "/admin/v1/billing/subscription";
pub(super) const PLAN_CHANGE_PREVIEW: &str = "/admin/v1/billing/subscription:previewPlanChange";

// Served by the platform API only; see [`crate::Client::platform`].
pub(super) const DEFAULT_APPS: &str = "/me/default-apps";

/// Audit events of a team, on the platform API.
pub(super) fn audit_events(team_id: &str) -> String {
    format!("/teams/{}/audit-events", encode_segment(team_id))
}

/// Levels granted on one resource, on the platform API. `resource_type` is a
/// full name such as `memorylake:project`.
pub(super) fn resource_grants(team_id: &str, resource_type: &str, id: &str) -> String {
    format!(
        "/teams/{}/access/resources/{resource_type}/{}/grants",
        encode_segment(team_id),
        encode_segment(id)
    )
}

pub(super) fn api_key(id: &str) -> String {
    format!("{API_KEYS}/{}", encode_segment(id))
}

pub(super) fn api_key_rotate(id: &str) -> String {
    format!("{}:rotate", api_key(id))
}

pub(super) fn member(principal_id: &str) -> String {
    format!("{MEMBERS}/{}", encode_segment(principal_id))
}

pub(super) fn member_scope(principal_id: &str) -> String {
    format!("{}/access-scope", member(principal_id))
}

pub(super) fn member_effective(principal_id: &str) -> String {
    format!("{}/effective-permissions", member(principal_id))
}

pub(super) fn invitation(id: &str) -> String {
    format!("{INVITATIONS}/{}", encode_segment(id))
}

pub(super) fn access_group(id: &str) -> String {
    format!("{ACCESS_GROUPS}/{}", encode_segment(id))
}

pub(super) fn access_group_members(id: &str) -> String {
    format!("{}/members", access_group(id))
}

pub(super) fn access_group_member(id: &str, principal_id: &str) -> String {
    format!(
        "{}/{}",
        access_group_members(id),
        encode_segment(principal_id)
    )
}

pub(super) fn access_group_permissions(id: &str) -> String {
    format!("{}/permissions", access_group(id))
}

pub(super) fn access_group_scope(id: &str) -> String {
    format!("{}/access-scope", access_group(id))
}

pub(super) fn access_group_effective(id: &str) -> String {
    format!("{}/effective-permissions", access_group(id))
}

pub(super) fn permission_rule(id: &str) -> String {
    format!("{PERMISSION_RULES}/{}", encode_segment(id))
}

pub(super) fn invoice(id: &str) -> String {
    format!("{INVOICES}/{}", encode_segment(id))
}

pub(super) fn invoice_pdf(id: &str) -> String {
    format!("{}/pdf", invoice(id))
}

pub(super) fn invoice_billing_details(id: &str) -> String {
    format!("{}/billing-details", invoice(id))
}

pub(super) fn integration(id: &str) -> String {
    format!("{INTEGRATIONS}/{}", encode_segment(id))
}

pub(super) fn order(id: &str) -> String {
    format!("{ORDERS}/{}", encode_segment(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_paths_take_the_typical_ids_verbatim() {
        assert_eq!(api_key("42"), "/admin/v1/api-keys/42");
        assert_eq!(api_key_rotate("42"), "/admin/v1/api-keys/42:rotate");
        assert_eq!(
            member("prin-b83fa7f09f19487f"),
            "/admin/v1/members/prin-b83fa7f09f19487f"
        );
        assert_eq!(invitation("7"), "/admin/v1/invitations/7");
    }

    #[test]
    fn a_hostile_id_cannot_restructure_the_path() {
        // These ids come from command-line arguments; an embedded `/` or `?`
        // must not address a different endpoint.
        assert_eq!(
            api_key("../members?x=1"),
            "/admin/v1/api-keys/..%2Fmembers%3Fx=1"
        );
    }
}
