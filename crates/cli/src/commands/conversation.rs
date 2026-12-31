//! `memorylake conversation` / `conv` commands.
//!
//! A conversation belongs to a workspace and writes what it learns into
//! exactly one project, so `create`, `get`, `list`, `delete`, `cook-status`
//! and the memory audit pair `fact-actions` / `consumed-messages` all take
//! `--workspace`. The message subcommands deliberately do not: the API
//! addresses messages by conversation id alone.

mod input;
mod wait;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use memorylake_core::api::conversations::{
    AppendMessageRequest, BATCH_GET_MAX_MESSAGES, BatchGetMessagesRequest, ConversationKind,
    CreateConversationRequest, FACT_ACTIONS_MAX_PAGE_SIZE, FactOwner, ListConversationsParams,
    ListFactActionsParams, ListMessagesParams, append_message, batch_get_messages,
    create_conversation, delete_conversation, get_conversation, get_conversation_by_custom_id,
    get_cook_status, get_cook_status_by_custom_id, list_consumed_messages, list_conversations,
    list_fact_actions, list_messages,
};
use memorylake_core::{Client, Paths, ResolveOverrides, resolve};

use super::require_workspace;
use super::search::{IdList, parse_id_list};
use input::{build_content, collect_metadata, parse_metadata_pair};
use wait::{ApiCookPoller, DEFAULT_WAIT_TIMEOUT_SECS, WaitOutcome, wait_for_cook};

/// Conversation kind as spelled on the command line.
///
/// Spelled as the API spells it, and closed and case-sensitive like
/// `actor --type`: a typo is worth rejecting here rather than paying a round
/// trip for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    /// A conversation between two participants.
    #[value(name = "DIRECT")]
    Direct,
    /// A conversation with several participants.
    #[value(name = "GROUP")]
    Group,
}

impl From<KindArg> for ConversationKind {
    fn from(kind: KindArg) -> Self {
        match kind {
            KindArg::Direct => Self::Direct,
            KindArg::Group => Self::Group,
        }
    }
}

/// `conversation` subcommands.
#[derive(Debug, Subcommand)]
pub enum ConversationCommand {
    /// Create a conversation.
    ///
    /// `--project` is the scope the conversation may read context from and
    /// write to; the caller needs `mem_add` and `doc_add` on each. Repeat it
    /// for more than one (up to 5 by default); the first is the primary
    /// project. It does not decide where the
    /// facts extracted from the conversation end up — the server attributes
    /// each of those to an actor or a project on its own.
    Create {
        /// Workspace id to create the conversation in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Caller-defined id. Must be unique within the project.
        #[arg(long)]
        custom_id: String,
        /// Project scope this conversation may read from and write to.
        /// Repeatable; the first is the primary project.
        #[arg(long, required = true)]
        project: Vec<String>,
        /// Conversation title.
        #[arg(long)]
        name: Option<String>,
        /// Whether the conversation is DIRECT or GROUP.
        #[arg(long, value_enum, default_value = "DIRECT")]
        kind: KindArg,
        /// Actors participating in the conversation (comma-separated).
        ///
        /// Required: the API rejects a conversation with no actors.
        #[arg(long, value_name = "IDS", value_parser = parse_id_list)]
        actors: IdList,
        /// Metadata entry, repeatable (`--metadata key=value`).
        #[arg(long = "metadata", value_name = "KEY=VALUE", value_parser = parse_metadata_pair)]
        metadata: Vec<(String, String)>,
        /// Keep the messages but remember nothing from them: no facts or
        /// memories are extracted. Fixed once the conversation exists.
        #[arg(long)]
        no_extract_facts: bool,
    },
    /// List conversations in a workspace.
    ///
    /// The API offers no server-side filter here — not by project, not by
    /// actor — so this returns the workspace's conversations as they come.
    List {
        /// Workspace id that owns the conversations.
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
    },
    /// Get a single conversation.
    Get {
        /// Workspace id that owns the conversation.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Conversation id (or custom_id when `--by-custom-id` is set).
        id: String,
        /// Treat the positional argument as a caller-defined custom_id.
        #[arg(long)]
        by_custom_id: bool,
    },
    /// Permanently delete a conversation and every message in it.
    ///
    /// This cannot be undone, and the command does not ask for confirmation.
    /// The endpoint takes a conversation id only; resolve a custom_id with
    /// `conversation get --by-custom-id` first.
    Delete {
        /// Workspace id that owns the conversation.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Conversation id.
        id: String,
    },
    /// Report whether a conversation's memory has finished building.
    ///
    /// Messages are stored immediately but turned into memory in the
    /// background, so a conversation is not searchable the moment it is
    /// appended to. Poll this to find out when it is — with a timeout of your
    /// own, because not every conversation reaches a finished state.
    CookStatus {
        /// Workspace id that owns the conversation.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Conversation id (or custom_id when `--by-custom-id` is set).
        id: String,
        /// Treat the positional argument as a caller-defined custom_id.
        #[arg(long)]
        by_custom_id: bool,
    },
    /// List the facts a conversation added, updated or forgot, newest first.
    ///
    /// Answers for one memory at a time: a project's (`--project`) or an
    /// actor's (`--actor`). An agent's memory is the actor's that backs it,
    /// so pass the agent's `actor_id`. Memory is built in the background; an
    /// empty list can simply mean nothing has been processed yet.
    FactActions {
        /// Workspace id that owns the conversation.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Conversation id (or custom_id when `--by-custom-id` is set).
        id: String,
        /// Report changes to this project's memory.
        #[arg(
            long,
            value_name = "PROJECT_ID",
            conflicts_with = "actor",
            required_unless_present = "actor"
        )]
        project: Option<String>,
        /// Report changes to this actor's memory.
        #[arg(long, value_name = "ACTOR_ID", required_unless_present = "project")]
        actor: Option<String>,
        /// Only the changes drawn from this message (a message id, never a
        /// custom_id).
        #[arg(long, value_name = "MESSAGE_ID")]
        message: Option<String>,
        /// Treat the positional argument as the conversation's custom_id.
        #[arg(long)]
        by_custom_id: bool,
        /// Number of changes per page (1–100).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i64::from(FACT_ACTIONS_MAX_PAGE_SIZE)))]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
    },
    /// List the messages read in the same extraction batch as one message.
    ///
    /// Facts are drawn from batches of messages, not one message at a time;
    /// this shows the context a message's facts came from, the message
    /// itself included, in reading order. Empty until the message is read.
    #[command(visible_alias = "consumed")]
    ConsumedMessages {
        /// Workspace id that owns the conversation.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
        /// Conversation id (or custom_id when `--by-custom-id` is set).
        id: String,
        /// The message to look up (a message id, never a custom_id).
        #[arg(long, value_name = "MESSAGE_ID")]
        message: String,
        /// Treat the positional argument as the conversation's custom_id.
        #[arg(long)]
        by_custom_id: bool,
    },
    /// Append and list the messages of a conversation.
    #[command(visible_alias = "msg")]
    Message {
        #[command(subcommand)]
        command: MessageCommand,
    },
}

/// `conversation message` subcommands.
///
/// No `--workspace`: the messages endpoints are addressed by conversation id
/// alone. `append --wait` is the one exception, because the status it polls
/// lives on the workspace-scoped `cook-status` endpoint.
#[derive(Debug, Subcommand)]
pub enum MessageCommand {
    /// Append a message to a conversation.
    ///
    /// Content comes either from one or more `--text` flags, one `TEXT` block
    /// each, or from a JSON array of blocks (`--content-json` /
    /// `--content-file`) for the types `--text` cannot express: `FILE`,
    /// `IMAGE`, `THINKING`, `TOOL_USE`, `TOOL_RESULT`.
    ///
    /// Appends to one conversation are serialized server-side, so two at once
    /// leave one caller with a 409. Retrying is safe: the same `--custom-id`
    /// returns the message created the first time instead of duplicating it.
    /// After a 409, re-read `message list` and retry with `--parent` set to
    /// the current last message.
    ///
    /// The message is stored the moment this returns, but the facts drawn from
    /// it are extracted in the background. Pass `--wait` (with `--workspace`)
    /// to keep polling until the conversation reports its memory finished.
    Append {
        /// Conversation id to append to.
        conversation: String,
        /// Actor sending the message.
        #[arg(long)]
        actor: String,
        /// Caller-defined id. Must be unique within the conversation, and
        /// makes a retry idempotent.
        #[arg(long)]
        custom_id: String,
        /// Text content, repeatable; each becomes one TEXT block.
        #[arg(long = "text", value_name = "TEXT")]
        texts: Vec<String>,
        /// Content blocks as an inline JSON array.
        #[arg(long, value_name = "JSON")]
        content_json: Option<String>,
        /// Content blocks read from a JSON file.
        #[arg(long, value_name = "PATH")]
        content_file: Option<PathBuf>,
        /// Message this one replies to. Defaults to the conversation's latest.
        #[arg(long = "parent", value_name = "MESSAGE_ID")]
        parent_message_id: Option<String>,
        /// Message timestamp (ISO 8601). Defaults to server time.
        #[arg(long)]
        timestamp: Option<String>,
        /// Metadata entry, repeatable (`--metadata key=value`).
        #[arg(long = "metadata", value_name = "KEY=VALUE", value_parser = parse_metadata_pair)]
        metadata: Vec<(String, String)>,
        /// Poll until the conversation's memory finishes building.
        ///
        /// Needs a workspace, unlike the append itself: the status lives on a
        /// workspace-scoped endpoint. `--workspace`, a remembered one from
        /// `workspace use`, or MEMORYLAKE_WORKSPACE all satisfy it.
        ///
        /// The wait covers the whole conversation, not this message alone, so
        /// a concurrent writer can keep it unfinished.
        #[arg(long)]
        wait: bool,
        /// Workspace that owns the conversation. Only needed with --wait.
        #[arg(long)]
        workspace: Option<String>,
        /// Seconds to keep polling. Only meaningful with `--wait`.
        ///
        /// Giving up does not undo the append or stop the processing; both
        /// carry on server-side.
        #[arg(long, default_value_t = DEFAULT_WAIT_TIMEOUT_SECS, value_name = "SECS")]
        timeout: u64,
    },
    /// List the messages in a conversation.
    List {
        /// Conversation id to list.
        conversation: String,
        /// Number of items per page.
        #[arg(long)]
        page_size: Option<u32>,
        /// Continuation token from a previous response.
        #[arg(long)]
        continuation_token: Option<String>,
    },
    /// Fetch messages by id.
    ///
    /// Prints them in the order given; a repeated id is returned once. Every
    /// id must belong to the conversation, or the whole request fails.
    Get {
        /// Conversation the messages belong to.
        conversation: String,
        /// Message ids (1–100).
        #[arg(
            required = true,
            num_args = 1..=BATCH_GET_MAX_MESSAGES,
            value_name = "MESSAGE_ID",
            value_parser = super::parse_non_blank
        )]
        message_ids: Vec<String>,
    },
}

/// Execute a `conversation` subcommand.
pub fn run(
    command: ConversationCommand,
    profile: Option<String>,
    base_url: Option<String>,
) -> Result<()> {
    let paths = Paths::default_home().context("resolve MemoryLake config paths")?;
    let runtime = resolve(&paths, &ResolveOverrides { profile, base_url })
        .context("resolve API credentials")?;
    let client = Client::new(&runtime.base_url, &runtime.api_key).context("build API client")?;

    match command {
        ConversationCommand::Create {
            workspace,
            custom_id,
            project,
            name,
            kind,
            actors,
            metadata,
            no_extract_facts,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let request = CreateConversationRequest {
                custom_id,
                kind: kind.into(),
                rw_project_ids: project,
                name,
                actor_ids: actors.0,
                metadata: collect_metadata(metadata),
                extract_facts: no_extract_facts.then_some(false),
            };
            let data = create_conversation(&client, &workspace, &request)
                .context("create conversation")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::List {
            workspace,
            page_size,
            continuation_token,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let params = ListConversationsParams {
                page_size,
                continuation_token,
            };
            let data =
                list_conversations(&client, &workspace, &params).context("list conversations")?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::Get {
            workspace,
            id,
            by_custom_id,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let data = if by_custom_id {
                get_conversation_by_custom_id(&client, &workspace, &id)
            } else {
                get_conversation(&client, &workspace, &id)
            }
            .with_context(|| format!("get conversation `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::Delete { workspace, id } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            delete_conversation(&client, &workspace, &id)
                .with_context(|| format!("delete conversation `{id}`"))?;
            println!("deleted conversation {id}");
        }
        ConversationCommand::CookStatus {
            workspace,
            id,
            by_custom_id,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let data = if by_custom_id {
                get_cook_status_by_custom_id(&client, &workspace, &id)
            } else {
                get_cook_status(&client, &workspace, &id)
            }
            .with_context(|| format!("get cook status of conversation `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::FactActions {
            workspace,
            id,
            project,
            actor,
            message,
            by_custom_id,
            page_size,
            continuation_token,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let owner = match (project, actor) {
                (Some(project), _) => FactOwner::Project(project),
                (None, Some(actor)) => FactOwner::Actor(actor),
                (None, None) => unreachable!("clap requires --project or --actor"),
            };
            let params = ListFactActionsParams {
                owner,
                message_id: message,
                by_custom_id,
                page_size,
                continuation_token,
            };
            let data = list_fact_actions(&client, &workspace, &id, &params)
                .with_context(|| format!("list fact changes of conversation `{id}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::ConsumedMessages {
            workspace,
            id,
            message,
            by_custom_id,
        } => {
            let workspace = require_workspace(&paths, &runtime.profile, workspace)?;
            let data = list_consumed_messages(&client, &workspace, &id, &message, by_custom_id)
                .with_context(|| {
                    format!("list messages read with `{message}` in conversation `{id}`")
                })?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        ConversationCommand::Message { command } => {
            run_message(&client, &paths, &runtime.profile, command)?
        }
    }

    Ok(())
}

/// Execute a `conversation message` subcommand.
fn run_message(
    client: &Client,
    paths: &Paths,
    profile: &str,
    command: MessageCommand,
) -> Result<()> {
    match command {
        MessageCommand::Append {
            conversation,
            actor,
            custom_id,
            texts,
            content_json,
            content_file,
            parent_message_id,
            timestamp,
            metadata,
            wait,
            workspace,
            timeout,
        } => {
            let content = build_content(texts, content_json, content_file.as_deref())?;

            // A workspace is needed for two things here, and both must be
            // settled before the append: it is not idempotent from the caller's
            // point of view, so failing afterwards would leave the message
            // stored and the command failed.
            //
            //  * `--wait` polls the workspace-scoped cook-status endpoint.
            //  * Without `--parent`, the conversation's head has to be looked
            //    up, and it is only reported by the workspace-scoped get.
            //
            // A plain append that names its parent needs no workspace at all,
            // which is why this is resolved on demand rather than up front.
            let needs_workspace = wait || parent_message_id.is_none();
            let workspace = if needs_workspace {
                Some(require_workspace(paths, profile, workspace).context(
                    "appending after the conversation's latest message needs a workspace to \
                     look that message up; name it with --parent <MESSAGE_ID> to skip the lookup",
                )?)
            } else {
                None
            };

            // The API requires `parent_message_id` and accepts a null only for
            // the very first message, so resolve the head rather than leaving
            // it out: appending to a conversation that already has messages
            // without naming its head is a 409.
            let parent_message_id = match parent_message_id {
                Some(parent) => Some(parent),
                None => {
                    let workspace = workspace
                        .as_deref()
                        .expect("a workspace is resolved whenever --parent is absent");
                    get_conversation(client, workspace, &conversation)
                        .with_context(|| {
                            format!("look up the latest message in conversation `{conversation}`")
                        })?
                        .current_message_id
                }
            };

            let request = AppendMessageRequest {
                actor_id: actor,
                custom_id,
                content,
                parent_message_id,
                timestamp,
                metadata: collect_metadata(metadata),
            };
            let data = append_message(client, &conversation, &request)
                .with_context(|| format!("append message to conversation `{conversation}`"))?;
            // Printed before any wait: the message is already stored, and the
            // caller must not have to choose between seeing it and seeing a
            // timeout.
            println!("{}", serde_json::to_string_pretty(&data)?);

            if wait {
                let workspace = workspace
                    .as_deref()
                    .expect("a workspace is resolved whenever --wait is given");
                let poller = ApiCookPoller::new(client, workspace, &conversation);
                let outcome = wait_for_cook(&poller, Duration::from_secs(timeout))?;
                if outcome == WaitOutcome::TimedOut {
                    bail!(
                        "conversation `{conversation}` was still building its memory when \
                         --timeout elapsed ({timeout}s); the message was appended and \
                         processing continues on the server"
                    );
                }
            }
        }
        MessageCommand::List {
            conversation,
            page_size,
            continuation_token,
        } => {
            let params = ListMessagesParams {
                page_size,
                continuation_token,
            };
            let data = list_messages(client, &conversation, &params)
                .with_context(|| format!("list messages of conversation `{conversation}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
        MessageCommand::Get {
            conversation,
            message_ids,
        } => {
            let request = BatchGetMessagesRequest {
                entry_ids: message_ids,
            };
            let data = batch_get_messages(client, &conversation, &request)
                .with_context(|| format!("get messages of conversation `{conversation}`"))?;
            println!("{}", serde_json::to_string_pretty(&data)?);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_args_map_onto_the_wire_values() {
        assert_eq!(ConversationKind::from(KindArg::Direct).as_wire(), "DIRECT");
        assert_eq!(ConversationKind::from(KindArg::Group).as_wire(), "GROUP");
    }
}
