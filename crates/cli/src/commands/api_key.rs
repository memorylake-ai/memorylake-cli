//! `memorylake api-key` / `key` commands.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use memorylake_core::api::admin::{
    CreateApiKeyRequest, ListApiKeysParams, UpdateApiKeyRequest, create_api_key, get_api_key,
    list_api_keys, revoke_api_key, rotate_api_key, update_api_key,
};

use super::{api_client, canonical_values, parse_non_blank, print_json};

/// API key subcommands.
#[derive(Debug, Subcommand)]
pub enum ApiKeyCommand {
    /// List the team's API keys. The keys themselves are never returned —
    /// only their prefixes and suffixes.
    List {
        /// Number of items per page (1-100).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
        /// Fuzzy filter by key name (partial match).
        #[arg(long = "name")]
        name_fuzzy: Option<String>,
        /// Only keys in this state (`enabled` is accepted for `active`).
        #[arg(long, value_parser = canonical_values(&["active", "disabled", "expired"], &[("enabled", "active")]))]
        status: Option<String>,
        /// Only keys owned by this member (principal id, see `member list`).
        #[arg(long = "owner", value_name = "PRINCIPAL_ID")]
        owner_principal_id: Option<String>,
    },
    /// Get a single API key by id.
    Get {
        /// API key id (from `api-key list`).
        #[arg(value_parser = parse_non_blank)]
        id: String,
    },
    /// Create an API key. The full key is printed exactly once — save it.
    Create {
        /// Display name for the key.
        #[arg(long, value_parser = parse_non_blank)]
        name: String,
        /// Issue the key for this virtual member (see `member create`); the
        /// key then acts as that member. Human members cannot be targeted.
        // Never blank: the server reads "" as "no member" and would issue
        // the key for the caller instead.
        #[arg(long = "member", value_name = "PRINCIPAL_ID", value_parser = parse_non_blank)]
        member_principal_id: Option<String>,
        /// Expiry, Unix seconds, in the future. Omit, or pass 0, for a key
        /// that never expires.
        #[arg(long, value_parser = clap::value_parser!(i64).range(0..))]
        expires_at: Option<i64>,
        /// Only allow requests from this IP or CIDR range. Repeat, or
        /// separate with commas, for several. Omit for no restriction.
        #[arg(long = "allowed-ip", value_name = "IP_OR_CIDR", value_delimiter = ',')]
        allowed_ips: Vec<String>,
        /// Model-routing group: a public group or the owner's own.
        #[arg(long)]
        group: Option<String>,
        /// Fallback model-routing group, same rule as --group.
        #[arg(long)]
        backup_group: Option<String>,
        /// Issue a read-only key: requests that create, change or delete
        /// anything are refused with 403 API_KEY_READ_ONLY.
        #[arg(long)]
        read_only: bool,
        /// Retrying with the same value replays the first result instead of
        /// creating a second key. A replay does not carry the key itself.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
    /// Change a key's name, status, expiry, IP restriction, or routing
    /// groups. Only the flags given change. The key making the request
    /// cannot disable itself: `auth status` shows its last four characters,
    /// which `api-key list` reports as `key_suffix`.
    Update {
        /// API key id (from `api-key list`).
        #[arg(value_parser = parse_non_blank)]
        id: String,
        /// New display name. Usage records keep the name each request was
        /// made under, so renaming splits the key's history.
        #[arg(long)]
        name: Option<String>,
        /// Turn the key on (`active`, or `enabled`) or off. An expired key
        /// can be turned on only together with a future --expires-at.
        #[arg(long, value_parser = canonical_values(&["active", "disabled"], &[("enabled", "active")]))]
        status: Option<String>,
        /// New expiry, Unix seconds; 0 means the key never expires.
        #[arg(long, value_parser = clap::value_parser!(i64).range(0..))]
        expires_at: Option<i64>,
        /// Replace the IP restriction with these IPs or CIDR ranges. Repeat,
        /// or separate with commas, for several.
        #[arg(
            long = "allowed-ip",
            value_name = "IP_OR_CIDR",
            value_delimiter = ',',
            conflicts_with = "no_ip_restriction"
        )]
        allowed_ips: Vec<String>,
        /// Remove the IP restriction.
        #[arg(long)]
        no_ip_restriction: bool,
        /// Model-routing group; "" clears it.
        #[arg(long)]
        group: Option<String>,
        /// Fallback model-routing group; "" clears it.
        #[arg(long)]
        backup_group: Option<String>,
        /// true makes the key read-only (writes are refused with 403
        /// API_KEY_READ_ONLY); false gives it full access. The key making the
        /// request cannot make itself read-only.
        #[arg(long, value_name = "BOOL")]
        read_only: Option<bool>,
    },
    /// Replace a key's material and print the new value once. The previous
    /// value stops working immediately unless --old-key-expires-in keeps it
    /// for a while.
    Rotate {
        /// API key id (from `api-key list`).
        #[arg(value_parser = parse_non_blank)]
        id: String,
        /// When the replaced key stops working: now (default), or 1h / 24h /
        /// 7d during which both keys work. Rotating again ends a replaced
        /// key at once.
        #[arg(long, value_parser = ["now", "1h", "24h", "7d"])]
        old_key_expires_in: Option<String>,
        /// Retrying with the same value replays the first result instead of
        /// minting a second key. A replay does not carry the key itself.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
    /// Delete an API key. The key making the request cannot revoke itself
    /// (`auth status` shows its last four characters, `key_suffix` in
    /// `api-key list`). There is no confirmation prompt.
    #[command(visible_alias = "delete")]
    Revoke {
        /// API key id (from `api-key list`).
        #[arg(value_parser = parse_non_blank)]
        id: String,
        /// Retrying with the same value replays the first result.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
}

/// Execute an `api-key` subcommand.
pub fn run(
    command: ApiKeyCommand,
    profile: Option<String>,
    base_url: Option<String>,
) -> Result<()> {
    // An empty update is a caller mistake; say so before asking for
    // credentials.
    if let ApiKeyCommand::Update {
        name: None,
        status: None,
        expires_at: None,
        allowed_ips,
        no_ip_restriction: false,
        group: None,
        backup_group: None,
        read_only: None,
        ..
    } = &command
        && allowed_ips.is_empty()
    {
        bail!(
            "nothing to update; pass --name, --status, --expires-at, --allowed-ip, \
             --no-ip-restriction, --group, --backup-group or --read-only"
        );
    }

    if let ApiKeyCommand::Create {
        expires_at: Some(expires_at),
        ..
    } = &command
    {
        check_future_expiry(*expires_at)?;
    }

    let client = api_client(profile, base_url)?;

    match command {
        ApiKeyCommand::List {
            page_size,
            continuation_token,
            name_fuzzy,
            status,
            owner_principal_id,
        } => {
            let data = list_api_keys(
                &client,
                &ListApiKeysParams {
                    page_size,
                    continuation_token,
                    name_fuzzy,
                    status,
                    owner_principal_id,
                },
            )
            .context("list API keys")?;
            print_json(&data)
        }
        ApiKeyCommand::Get { id } => {
            let data = get_api_key(&client, &id).with_context(|| format!("get API key `{id}`"))?;
            print_json(&data)
        }
        ApiKeyCommand::Create {
            name,
            member_principal_id,
            expires_at,
            allowed_ips,
            group,
            backup_group,
            read_only,
            idempotency_key,
        } => {
            let data = create_api_key(
                &client,
                &CreateApiKeyRequest {
                    name,
                    member_principal_id,
                    expires_at,
                    allowed_cidrs: (!allowed_ips.is_empty()).then_some(allowed_ips),
                    group,
                    backup_group,
                    read_only: read_only.then_some(true),
                },
                idempotency_key.as_deref(),
            )
            .context("create API key")?;
            print_json(&data)?;
            warn_if_key_withheld(
                data.key.as_deref(),
                &format!("rotate it with `api-key rotate {}`", data.id),
            );
            Ok(())
        }
        ApiKeyCommand::Update {
            id,
            name,
            status,
            expires_at,
            allowed_ips,
            no_ip_restriction,
            group,
            backup_group,
            read_only,
        } => {
            let allowed_cidrs = if no_ip_restriction {
                Some(Vec::new())
            } else {
                (!allowed_ips.is_empty()).then_some(allowed_ips)
            };
            let data = update_api_key(
                &client,
                &id,
                &UpdateApiKeyRequest {
                    name,
                    status,
                    expires_at,
                    allowed_cidrs,
                    group,
                    backup_group,
                    read_only,
                },
            )
            .with_context(|| format!("update API key `{id}`"))?;
            print_json(&data)
        }
        ApiKeyCommand::Rotate {
            id,
            old_key_expires_in,
            idempotency_key,
        } => {
            let data = rotate_api_key(
                &client,
                &id,
                old_key_expires_in.as_deref(),
                idempotency_key.as_deref(),
            )
            .with_context(|| format!("rotate API key `{id}`"))?;
            print_json(&data)?;
            warn_if_key_withheld(
                data.key.as_deref(),
                &format!("rotate it again with `api-key rotate {id}`"),
            );
            Ok(())
        }
        ApiKeyCommand::Revoke {
            id,
            idempotency_key,
        } => {
            revoke_api_key(&client, &id, idempotency_key.as_deref())
                .with_context(|| format!("revoke API key `{id}`"))?;
            println!("Revoked API key `{id}`");
            Ok(())
        }
    }
}

/// A create expiry must be 0 (never) or in the future: the server would
/// otherwise mint a key that is expired from the start.
fn check_future_expiry(expires_at: i64) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    if expires_at != 0 && expires_at <= now {
        bail!(
            "--expires-at {expires_at} is not in the future (now is {now}); omit it or pass 0 for a key that never expires"
        );
    }
    Ok(())
}

/// Say so on standard error when a create or rotate answered without the
/// key: an idempotent replay never carries it, and nothing can fetch it
/// later, so retrying with the same idempotency key cannot recover it.
/// `recover` says what to do instead.
fn warn_if_key_withheld(key: Option<&str>, recover: &str) {
    if key.is_none_or(str::is_empty) {
        eprintln!(
            "note: the response carries no key; it is only sent on the first, \
             non-replayed response. If it was lost, {recover}."
        );
    }
}
