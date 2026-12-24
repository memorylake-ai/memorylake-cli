//! `memorylake role` commands.
//!
//! The API has no roles of its own: a role is a *primary* access group, and
//! its key is that group's id. These commands are the access-group calls
//! narrowed to primary groups.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use memorylake_core::api::admin::{
    CreateAccessGroupRequest, UpdateAccessGroupRequest, create_access_group, delete_access_group,
    get_access_group, get_access_group_scope, list_access_groups, set_access_group_scope,
    update_access_group,
};

use super::scope_input::{SCOPE_SET_HELP, ScopeSetArgs};
use super::{api_client, parse_non_blank, print_json, print_json_with_etag};

/// Role subcommands.
#[derive(Debug, Subcommand)]
pub enum RoleCommand {
    /// List the team's roles: built-ins (`kind` preset) first, then custom
    /// roles. The `group_id` is the role key that `member` and `invitation`
    /// commands accept as `--role`.
    List {
        /// Number of items per page (1–100).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
    },
    /// Get one role, built-in or custom. Its `role_permissions` (each with
    /// where it comes from) appear only for callers who may manage policies.
    Get {
        /// Role key (the `group_id` of `role list`).
        #[arg(value_parser = parse_non_blank)]
        key: String,
    },
    /// Create a custom role. Only the team owner may manage roles. What it
    /// grants is then set with `permission rule create --role <key>`.
    Create {
        /// Display name, unique among the team's roles and access groups.
        /// Also accepted as --label.
        #[arg(long, visible_alias = "label", value_parser = parse_non_blank)]
        name: String,
        /// Description.
        #[arg(long)]
        description: Option<String>,
        /// Start with a copy of this role's permission rules: tenant_admin,
        /// tenant_member, or a custom role key from `role list`. The copy is independent —
        /// later changes to either role do not reach the other.
        #[arg(long = "base-role", value_name = "ROLE_KEY")]
        base_role_key: Option<String>,
        /// Retrying with the same value replays the first result.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
    /// Rename a custom role or change its description. Built-in roles cannot
    /// change.
    Update {
        /// Custom role key.
        #[arg(value_parser = parse_non_blank)]
        key: String,
        /// New display name. Also accepted as --label.
        #[arg(long, visible_alias = "label", value_parser = parse_non_blank)]
        name: Option<String>,
        /// New description; "" clears it.
        #[arg(long)]
        description: Option<String>,
        /// Retrying with the same value replays the first result.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
    /// Delete a custom role with its permission rules and access scope.
    /// Refused while any member holds it. There is no confirmation prompt.
    Delete {
        /// Custom role key.
        #[arg(value_parser = parse_non_blank)]
        key: String,
        /// Retrying with the same value replays the first result.
        #[arg(long, value_parser = parse_non_blank)]
        idempotency_key: Option<String>,
    },
    /// Show or limit which instances holders of a role reach.
    Scope {
        #[command(subcommand)]
        command: ScopeCommand,
    },
}

/// `role scope` subcommands.
#[derive(Debug, Subcommand)]
pub enum ScopeCommand {
    /// Show, per resource type, whether holders reach every instance or only
    /// the listed ones. The owner role has no scope. The ETag (on standard
    /// error) is what `scope set --if-match` takes.
    Get {
        /// Role key.
        #[arg(value_parser = parse_non_blank)]
        key: String,
    },
    /// Replace the scope of each listed resource type for everyone holding
    /// the role. A scope limits; it never grants more than the role allows.
    #[command(after_long_help = SCOPE_SET_HELP)]
    Set {
        /// tenant_admin, tenant_member, or a custom role key.
        #[arg(value_parser = parse_non_blank)]
        key: String,
        #[command(flatten)]
        input: ScopeSetArgs,
    },
}

/// Execute a `role` subcommand.
pub fn run(command: RoleCommand, profile: Option<String>, base_url: Option<String>) -> Result<()> {
    if let RoleCommand::Update {
        name: None,
        description: None,
        ..
    } = &command
    {
        bail!("nothing to update; pass --name or --description");
    }
    let scope_request = match &command {
        RoleCommand::Scope {
            command: ScopeCommand::Set { input, .. },
        } => Some(input.request()?),
        _ => None,
    };

    let client = api_client(profile, base_url)?;

    match command {
        RoleCommand::List {
            page_size,
            continuation_token,
        } => {
            let data = list_access_groups(&client, true, page_size, continuation_token.as_deref())
                .context("list roles")?;
            print_json(&data)
        }
        RoleCommand::Get { key } => {
            let (data, _) =
                get_access_group(&client, &key).with_context(|| format!("get role `{key}`"))?;
            print_json(&data)
        }
        RoleCommand::Create {
            name,
            description,
            base_role_key,
            idempotency_key,
        } => {
            let data = create_access_group(
                &client,
                &CreateAccessGroupRequest {
                    name,
                    description,
                    base_role_key,
                    primary: true,
                    ..Default::default()
                },
                idempotency_key.as_deref(),
            )
            .context("create role")?;
            print_json(&data)
        }
        RoleCommand::Update {
            key,
            name,
            description,
            idempotency_key,
        } => {
            let data = update_access_group(
                &client,
                &key,
                &UpdateAccessGroupRequest { name, description },
                idempotency_key.as_deref(),
            )
            .with_context(|| format!("update role `{key}`"))?;
            print_json(&data)
        }
        RoleCommand::Delete {
            key,
            idempotency_key,
        } => {
            delete_access_group(&client, &key, idempotency_key.as_deref())
                .with_context(|| format!("delete role `{key}`"))?;
            println!("Deleted role `{key}`");
            Ok(())
        }
        RoleCommand::Scope { command } => match command {
            ScopeCommand::Get { key } => {
                let (data, etag) = get_access_group_scope(&client, &key)
                    .with_context(|| format!("get the scope of role `{key}`"))?;
                print_json_with_etag(&data, etag.as_deref())
            }
            ScopeCommand::Set { key, input } => {
                let request = scope_request.expect("parsed above");
                let data = set_access_group_scope(&client, &key, &request, input.if_match())
                    .with_context(|| format!("set the scope of role `{key}`"))?;
                print_json(&data)
            }
        },
    }
}
