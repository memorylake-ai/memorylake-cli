//! `memorylake agent` commands.
//!
//! Agent *identity* (name, description, metadata) changes in place via
//! `agent update`. Agent *configuration* (model, policies, prompt, …) is
//! immutable and changes only by creating a new version. Talking to a bound
//! agent (`card`, `send`, `task`) goes over A2A and lives in [`a2a`].

mod a2a;
mod body;

use anyhow::{Context, Result};
use clap::Subcommand;
use memorylake_core::api::agents::a2a::RESOLVE_REFS_MAX;
use memorylake_core::api::agents::{
    BindAgentRequest, FORK_NAME_MAX_CHARS, ForkAgentRequest, ListAgentVersionsParams,
    ListAgentsParams, bind_agent, create_agent, create_agent_version, delete_agent, fork_agent,
    get_agent, get_agent_by_custom_id, get_agent_version, list_agent_versions, list_agents,
    list_workspace_agents, unbind_agent, update_agent,
};
use memorylake_core::{Client, Paths, ResolveOverrides, resolve};
use std::collections::BTreeMap;
use std::path::PathBuf;

use super::{parse_non_blank, require_workspace};
use a2a::{
    SendArgs, TaskCommand, run_card, run_resolve_refs, run_send, run_task, task_workspace_flag,
};
use body::{FromVersion, load_config_body, reject_config_fields, require_field, set_scalar};

/// Agent subcommands.
#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// List agents.
    List {
        /// Number of items per page.
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
        /// Fuzzy filter by agent name (partial match).
        #[arg(long = "name")]
        name_fuzzy: Option<String>,
    },
    /// Create an agent.
    ///
    /// Nested configuration (`policies`, `output`, `subagents`, `skills`,
    /// `metadata`, `capabilities`, `model_settings`, `runtime_bindings`) is
    /// supplied through `--config`. Scalar flags override same-named keys in
    /// that file, and unrecognized keys are forwarded to the API unchanged.
    Create {
        /// Agent display name.
        #[arg(long)]
        name: Option<String>,
        /// Caller-defined unique external id.
        #[arg(long)]
        custom_id: Option<String>,
        /// Optional description.
        #[arg(long)]
        description: Option<String>,
        /// Model identifier (e.g. `claude-sonnet-4-20250514`).
        #[arg(long)]
        model: Option<String>,
        /// Agent instruction prompt.
        #[arg(long)]
        system_prompt: Option<String>,
        /// JSON file holding the full request body.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
    /// Get a single agent by id.
    Get {
        /// Agent id (or custom_id when `--by-custom-id` is set).
        id: String,
        /// Treat the positional argument as a caller-defined custom_id.
        #[arg(long)]
        by_custom_id: bool,
    },
    /// Update an agent's identity fields.
    ///
    /// Accepts `name`, `description`, and `metadata` only; `metadata` replaces
    /// the stored object outright. Configuration changes require
    /// `agent version create`.
    Update {
        /// Agent id.
        id: String,
        /// New display name.
        #[arg(long)]
        name: Option<String>,
        /// New description.
        #[arg(long)]
        description: Option<String>,
        /// JSON file holding identity fields (use this to set `metadata`).
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
    /// Delete an agent.
    ///
    /// Irreversible: removes the agent and every one of its versions. Its
    /// workspace bindings are kept as INACTIVE (read-only); remove them with
    /// `agent unbind`. There is no confirmation prompt.
    Delete {
        /// Agent id.
        id: String,
    },
    /// Copy an agent into a new, independent agent.
    ///
    /// The copy gets its own id and actor and starts from the source's current
    /// configuration; editing either afterwards does not affect the other.
    /// Workspace bindings and metadata are not copied. `--custom-id` is
    /// required, so running the same fork twice conflicts instead of creating
    /// a second copy. EXTERNAL agents cannot be copied.
    Fork {
        /// Id of the agent to copy.
        id: String,
        /// Caller-defined unique id for the copy.
        #[arg(long, value_parser = super::parse_non_blank)]
        custom_id: String,
        /// Display name of the copy (1–255 characters). Defaults to the
        /// source's name followed by ` (copy)`.
        #[arg(long, value_parser = parse_fork_name)]
        name: Option<String>,
        /// Metadata for the copy as a JSON object of strings,
        /// e.g. '{"team":"core"}'.
        #[arg(long, value_name = "JSON", value_parser = super::parse_string_map)]
        metadata: Option<BTreeMap<String, String>>,
    },
    /// Manage agent configuration versions.
    Version {
        #[command(subcommand)]
        command: VersionCommand,
    },
    /// Bind an agent to a workspace.
    Bind {
        /// Agent id to bind.
        agent_id: String,
        /// Workspace to bind the agent into.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Unbind an agent from a workspace.
    ///
    /// Removes the binding only; the agent definition is left intact.
    Unbind {
        /// Agent id to unbind.
        agent_id: String,
        /// Workspace to remove the agent from.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// List the agents bound to a workspace.
    Bindings {
        /// Workspace whose bindings to list.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Number of items per page.
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
        /// Fuzzy filter by agent name (partial match).
        #[arg(long = "name")]
        name_fuzzy: Option<String>,
    },
    /// Show an agent's A2A card: capabilities, protocol bindings, extensions.
    Card {
        /// Agent id (must be bound to the workspace).
        agent_id: String,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Send a message to an agent and print its reply.
    ///
    /// Waits for the answer by default. The reply text goes to stdout; the
    /// task and context ids needed to continue go to stderr.
    Send(SendArgs),
    /// Exchange file references from a run for fresh download links.
    ///
    /// For runs sent with `--artifact-contract 2`, whose files and citations
    /// carry stable references (`metadata.ref`, a citation's `uri` or
    /// `chunk_uri`) besides links that expire. Prints one result per
    /// reference, in order, with its `status` and, when `ok`, a short-lived
    /// `presignUrl` to use now rather than store.
    ResolveRefs {
        /// Agent the run belongs to (must be bound to the workspace).
        agent_id: String,
        /// References exactly as the run gave them (1-100).
        #[arg(
            required = true,
            num_args = 1..=RESOLVE_REFS_MAX,
            value_name = "REF",
            value_parser = parse_non_blank
        )]
        refs: Vec<String>,
        /// Content hash that came with a reference, so the answer's `stale`
        /// says whether the file changed since. Repeat once per reference,
        /// in the same order.
        #[arg(long = "content-hash", value_name = "HASH", value_parser = parse_non_blank)]
        content_hashes: Vec<String>,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Inspect, follow, cancel and rate the tasks an agent has run.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
}

/// `agent version` subcommands.
#[derive(Debug, Subcommand)]
pub enum VersionCommand {
    /// Create a new configuration version.
    Create {
        /// Agent id.
        id: String,
        /// Model identifier.
        #[arg(long)]
        model: Option<String>,
        /// Agent instruction prompt.
        #[arg(long)]
        system_prompt: Option<String>,
        /// JSON file holding the version configuration.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
        /// Start from an existing version and apply overrides on top.
        ///
        /// Overrides replace whole top-level keys; nested objects are not
        /// merged. Without this flag only the values you supply are sent.
        #[arg(long, value_name = "latest|N")]
        from_version: Option<FromVersion>,
    },
    /// List an agent's versions.
    List {
        /// Agent id.
        id: String,
        /// Number of items per page.
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
    },
    /// Get one version of an agent.
    Get {
        /// Agent id.
        id: String,
        /// Version number.
        version: u64,
    },
}

/// Execute an `agent` subcommand.
pub fn run(command: AgentCommand, profile: Option<String>, base_url: Option<String>) -> Result<()> {
    let paths = Paths::default_home().context("resolve MemoryLake config paths")?;
    let runtime = resolve(&paths, &ResolveOverrides { profile, base_url })
        .context("resolve API credentials")?;
    let client = Client::new(&runtime.base_url, &runtime.api_key).context("build API client")?;

    match command {
        AgentCommand::List {
            page_size,
            continuation_token,
            name_fuzzy,
        } => {
            let data = list_agents(
                &client,
                &ListAgentsParams {
                    page_size,
                    continuation_token,
                    name_fuzzy,
                },
            )
            .context("list agents")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Create {
            name,
            custom_id,
            description,
            model,
            system_prompt,
            config,
        } => {
            let mut body = load_config_body(config.as_deref())?;
            set_scalar(&mut body, "name", name);
            set_scalar(&mut body, "custom_id", custom_id);
            set_scalar(&mut body, "description", description);
            set_scalar(&mut body, "model", model);
            set_scalar(&mut body, "system_prompt", system_prompt);
            require_field(&body, "name", "name")?;
            require_field(&body, "custom_id", "custom-id")?;

            let data = create_agent(&client, &body).context("create agent")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Get { id, by_custom_id } => {
            let data = if by_custom_id {
                get_agent_by_custom_id(&client, &id).context("get agent by custom_id")?
            } else {
                get_agent(&client, &id).context("get agent")?
            };
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Update {
            id,
            name,
            description,
            config,
        } => {
            let mut body = load_config_body(config.as_deref())?;
            set_scalar(&mut body, "name", name);
            set_scalar(&mut body, "description", description);
            reject_config_fields(&body)?;
            if body.is_empty() {
                anyhow::bail!(
                    "nothing to update; pass --name, --description, or a --config file setting `metadata`"
                );
            }

            let data = update_agent(&client, &id, &body).context("update agent")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Delete { id } => {
            delete_agent(&client, &id).context("delete agent")?;
            println!(
                "Deleted agent `{id}` and all of its versions; its workspace bindings remain as INACTIVE until `agent unbind`"
            );
        }
        AgentCommand::Fork {
            id,
            custom_id,
            name,
            metadata,
        } => {
            let data = fork_agent(
                &client,
                &id,
                &ForkAgentRequest {
                    custom_id,
                    name,
                    metadata,
                },
            )
            .with_context(|| format!("fork agent `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Version { command } => run_version(&client, command)?,
        AgentCommand::Bind {
            agent_id,
            workspace,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let data = bind_agent(
                &client,
                &workspace,
                &BindAgentRequest {
                    agent_id: agent_id.clone(),
                },
            )
            .with_context(|| format!("bind agent `{agent_id}` to workspace `{workspace}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Unbind {
            agent_id,
            workspace,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            unbind_agent(&client, &workspace, &agent_id).with_context(|| {
                format!("unbind agent `{agent_id}` from workspace `{workspace}`")
            })?;
            println!("Unbound agent `{agent_id}` from workspace `{workspace}`");
        }
        AgentCommand::Bindings {
            workspace,
            page_size,
            continuation_token,
            name_fuzzy,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let data = list_workspace_agents(
                &client,
                &workspace,
                &ListAgentsParams {
                    page_size,
                    continuation_token,
                    name_fuzzy,
                },
            )
            .with_context(|| format!("list agents bound to workspace `{workspace}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        AgentCommand::Card {
            agent_id,
            workspace,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            run_card(&client, &workspace, &agent_id)?;
        }
        AgentCommand::Send(args) => {
            let workspace = require_workspace(&paths, &runtime.profile, args.workspace.clone())?;
            run_send(&client, &workspace, args)?;
        }
        AgentCommand::ResolveRefs {
            agent_id,
            refs,
            content_hashes,
            workspace,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            run_resolve_refs(&client, &workspace, &agent_id, refs, content_hashes)?;
        }
        AgentCommand::Task { command } => {
            let workspace =
                require_workspace(&paths, &runtime.profile, task_workspace_flag(&command))?;
            run_task(&client, &workspace, command)?;
        }
    }

    Ok(())
}

/// Accept a name the fork endpoint will take: 1–255 characters.
fn parse_fork_name(raw: &str) -> std::result::Result<String, String> {
    let chars = raw.chars().count();
    if chars == 0 || chars > FORK_NAME_MAX_CHARS {
        return Err(format!(
            "must be 1 to {FORK_NAME_MAX_CHARS} characters, got {chars}"
        ));
    }
    Ok(raw.to_string())
}

fn run_version(client: &Client, command: VersionCommand) -> Result<()> {
    match command {
        VersionCommand::Create {
            id,
            model,
            system_prompt,
            config,
            from_version,
        } => {
            let mut body = match &from_version {
                Some(from) => body::version_base_body(client, &id, from)?,
                None => Default::default(),
            };
            // Top-level key replacement: `--config` first, then scalar flags.
            for (key, value) in load_config_body(config.as_deref())? {
                body.insert(key, value);
            }
            set_scalar(&mut body, "model", model);
            set_scalar(&mut body, "system_prompt", system_prompt);

            let data = create_agent_version(client, &id, &body)
                .with_context(|| format!("create version for agent `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        VersionCommand::List {
            id,
            page_size,
            continuation_token,
        } => {
            let data = list_agent_versions(
                client,
                &id,
                &ListAgentVersionsParams {
                    page_size,
                    continuation_token,
                },
            )
            .with_context(|| format!("list versions of agent `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        VersionCommand::Get { id, version } => {
            let data = get_agent_version(client, &id, version)
                .with_context(|| format!("get version {version} of agent `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
    }

    Ok(())
}
