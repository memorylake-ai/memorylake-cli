//! `memorylake agent card|send|task`: talking to a bound agent over A2A.
//!
//! `send` is the conversation itself; `task` is the bookkeeping around it. Both
//! address the agent inside a workspace, so they take `--workspace` with the
//! same default as `agent bind`.
//!
//! Output is split so a script can pipe it: the agent's words go to stdout,
//! the ids needed to continue (task, context) go to stderr. `--raw` turns
//! that off and prints the protocol response as JSON.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use memorylake_core::Client;
use memorylake_core::api::agents::a2a::{
    FEEDBACK_COMMENT_MAX_CHARS, ListTasksParams, MemorylakeExtension, Message, ROLE_USER, Rating,
    RefToResolve, ResolveRefsRequest, SendConfiguration, SendMessageRequest, SendMetadata,
    TASK_STATE_COMPLETED, TASK_STATE_INPUT_REQUIRED, TaskFeedbackRequest, cancel_task,
    get_agent_card, get_task, is_terminal_state, list_tasks, resolve_refs, send_message,
    stream_message, submit_task_feedback, subscribe_task, text_part,
};
use serde_json::{Map, Value};

use super::super::print_json;

/// Arguments of `agent send`.
#[derive(Debug, Args)]
pub struct SendArgs {
    /// Agent to talk to (must be bound to the workspace).
    pub agent_id: String,
    /// Message text. Repeat for several text parts.
    #[arg(long, value_name = "TEXT")]
    pub text: Vec<String>,
    /// Full A2A message parts as an inline JSON array, for non-text parts.
    #[arg(long, value_name = "JSON")]
    pub message_json: Option<String>,
    /// Full A2A message parts read from a JSON file.
    #[arg(long, value_name = "PATH")]
    pub message_file: Option<PathBuf>,
    /// Continue an existing conversation thread.
    #[arg(long, value_name = "CONTEXT_ID")]
    pub context: Option<String>,
    /// Reply to a task that stopped in `TASK_STATE_INPUT_REQUIRED`.
    ///
    /// Needs the task's `--context` too, and the same `--actor` as the
    /// message that started it: the server reads a `taskId` without its
    /// `contextId` as a new conversation and rejects it.
    #[arg(long, value_name = "TASK_ID", requires = "context")]
    pub task: Option<String>,
    /// Print the agent's reply as it is produced.
    #[arg(long, conflicts_with = "no_wait")]
    pub stream: bool,
    /// Return as soon as the task exists instead of waiting for the answer.
    ///
    /// Prints the task as JSON. `agent task subscribe` then follows it and
    /// prints the reply (replaying it if the task already finished);
    /// `agent task get` reports its state only.
    #[arg(long)]
    pub no_wait: bool,
    /// Print the protocol response as JSON instead of the reply text.
    #[arg(long)]
    pub raw: bool,
    /// Actor the message is attributed to (`metadata.memorylake.actorId`).
    #[arg(long, value_name = "ACTOR_ID")]
    pub actor: Option<String>,
    /// Project the agent reads from and writes memories to. Repeatable
    /// (a conversation holds up to 5); the first is the primary project.
    #[arg(long, value_name = "PROJECT_ID")]
    pub project: Vec<String>,
    /// Project the agent may read but not write. Repeatable.
    #[arg(long = "read-only-project", value_name = "PROJECT_ID")]
    pub read_only_projects: Vec<String>,
    /// Project attached Library files and inline content are imported into.
    ///
    /// Defaults to the primary `--project`. Must be one of this message's
    /// `--project` or `--read-only-project` values.
    #[arg(long, value_name = "PROJECT_ID")]
    pub file_import_project: Option<String>,
    /// Run without memory: no memories or project documents are searched and
    /// nothing is remembered.
    ///
    /// Don't combine it with attached files or `document://` references: the
    /// agent can't read them without a project, and the task fails.
    #[arg(long)]
    pub skip_memory: bool,
    /// Keep this conversation out of memory: the agent still answers from
    /// memory and documents, but nothing new is remembered (`extractFacts:
    /// false`).
    ///
    /// Fixed by the message that starts the conversation: continuing one
    /// with a different setting is refused, so repeat the flag on every
    /// message of the conversation. Attached files are still imported.
    #[arg(long)]
    pub no_extract_facts: bool,
    /// Agent version a new conversation runs on (default: the latest).
    ///
    /// Takes effect on the message that starts the conversation, which keeps
    /// that version afterwards; a later message must omit it or name the
    /// same version.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub agent_version: Option<u32>,
    /// How the result names its files: 1 download links that expire
    /// (default), 2 stable references too.
    ///
    /// Exchange a reference for a fresh link with `agent resolve-refs`. An
    /// agent that only supports 1 refuses 2.
    #[arg(long, value_name = "1|2", value_parser = clap::value_parser!(u8).range(1..=2))]
    pub artifact_contract: Option<u8>,
    /// Which citation nodes the result carries (default: all).
    #[arg(long, value_enum, value_name = "WHICH")]
    pub citation_nodes: Option<CitationNodesArg>,
    /// Turn a capability on for this message only. Repeatable.
    ///
    /// Sent as `overrides.capabilitiesOverride` with default settings; for
    /// settings such as `web_search`'s `open_datasets`, pass the whole
    /// override through `--metadata-json` instead. Capabilities can only be
    /// turned on, not off. `vega` charts are returned as citations, so it
    /// needs `citations` too. `hitl` lets the agent stop and ask a question;
    /// it lasts for the whole task, so a `--task` reply doesn't repeat it.
    #[arg(long = "capability", value_enum, value_name = "NAME")]
    pub capabilities: Vec<CapabilityArg>,
    /// Extra `metadata.memorylake` keys as a JSON object (e.g. `overrides`).
    ///
    /// Merged under the flags above; a key set both ways is rejected.
    #[arg(long, value_name = "JSON")]
    pub metadata_json: Option<String>,
    /// Workspace the agent is bound in.
    ///
    /// Defaults to the workspace remembered by `workspace use`.
    #[arg(long)]
    pub workspace: Option<String>,
}

/// `agent task` subcommands.
#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// List an agent's tasks, newest first.
    ///
    /// Reports each task's state, not its reply: the server does not keep
    /// history or artifacts yet, so those come back empty even with
    /// `--history-length` and `--artifacts`. Use `agent task subscribe` to
    /// replay a finished task's reply.
    List {
        /// Agent whose tasks to list.
        agent_id: String,
        /// Only tasks in this conversation thread.
        #[arg(long, value_name = "CONTEXT_ID")]
        context: Option<String>,
        /// Only tasks in this state (e.g. `TASK_STATE_WORKING`).
        #[arg(long, value_name = "STATE")]
        status: Option<String>,
        /// Tasks per page (1–100).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        page_size: Option<u32>,
        /// `nextPageToken` from the previous page.
        #[arg(long)]
        page_token: Option<String>,
        /// Only tasks whose status changed after this ISO 8601 instant.
        #[arg(long, value_name = "TIMESTAMP")]
        after: Option<String>,
        /// History messages to include per task. Currently always empty.
        #[arg(long)]
        history_length: Option<u32>,
        /// Include each task's artifacts. Currently always empty.
        #[arg(long)]
        artifacts: bool,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Get one task's state.
    ///
    /// Not its reply: the server does not keep history or artifacts yet, so
    /// `--history-length` has no effect. Use `agent task subscribe` to replay
    /// a finished task's reply.
    Get {
        /// Agent that owns the task.
        agent_id: String,
        /// Task id.
        task_id: String,
        /// History messages to include. Currently has no effect.
        #[arg(long)]
        history_length: Option<u32>,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Cancel a task that is running or waiting for your reply.
    Cancel {
        /// Agent that owns the task.
        agent_id: String,
        /// Task id.
        task_id: String,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Follow a task's events and print its reply as it is produced.
    ///
    /// The output matches `agent send --stream`: the reply text on stdout,
    /// task, context and final state on stderr, or one JSON event per line
    /// with `--raw`. Use it to re-attach to a task started with
    /// `send --no-wait`. A task that already finished is replayed from the
    /// start.
    Subscribe {
        /// Agent that owns the task.
        agent_id: String,
        /// Task id.
        task_id: String,
        /// Print each protocol event as one line of JSON instead of the text.
        #[arg(long)]
        raw: bool,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Rate a task's result.
    Feedback {
        /// Agent that owns the task.
        agent_id: String,
        /// Task id.
        task_id: String,
        /// Thumbs up or down.
        #[arg(long, value_enum)]
        rating: RatingArg,
        /// Free-text comment (at most 2000 characters).
        #[arg(long)]
        comment: Option<String>,
        /// Workspace the agent is bound in.
        ///
        /// Defaults to the workspace remembered by `workspace use`.
        #[arg(long)]
        workspace: Option<String>,
    },
}

/// A capability `--capability` turns on, spelled as the server names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CapabilityArg {
    /// Search the web.
    #[value(name = "web_search")]
    WebSearch,
    /// Read a web page by URL.
    #[value(name = "web_fetch")]
    WebFetch,
    /// Let the agent stop and ask you a question (human in the loop).
    #[value(name = "hitl")]
    Hitl,
    /// Mask personal information before it reaches the model.
    #[value(name = "pii")]
    Pii,
    /// Draw charts (returned as citations, so it needs `citations`).
    #[value(name = "vega")]
    Vega,
    /// Name the sources behind the answer.
    #[value(name = "citations")]
    Citations,
}

impl CapabilityArg {
    /// Key under `capabilitiesOverride`.
    fn wire_name(self) -> &'static str {
        match self {
            Self::WebSearch => "web_search",
            Self::WebFetch => "web_fetch",
            Self::Hitl => "hitl",
            Self::Pii => "pii",
            Self::Vega => "vega",
            Self::Citations => "citations",
        }
    }
}

/// `--citation-nodes` as spelled on the command line and on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CitationNodesArg {
    /// Every citation node.
    All,
    /// Only the nodes the answer cites, and everything they derive from.
    Cited,
}

impl CitationNodesArg {
    /// Value of `citationNodes`.
    fn wire_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Cited => "cited",
        }
    }
}

/// `--rating` as spelled on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RatingArg {
    /// The result was good.
    Up,
    /// The result was bad.
    Down,
}

impl From<RatingArg> for Rating {
    fn from(rating: RatingArg) -> Self {
        match rating {
            RatingArg::Up => Self::Up,
            RatingArg::Down => Self::Down,
        }
    }
}

/// `agent card`.
pub fn run_card(client: &Client, workspace: &str, agent_id: &str) -> Result<()> {
    let card = get_agent_card(client, workspace, agent_id)
        .with_context(|| format!("get agent card of `{agent_id}` in workspace `{workspace}`"))?;
    print_json(&card)
}

/// `agent resolve-refs`: trade stable file references for fresh links.
///
/// `content_hashes`, when given, pair with `refs` by position.
pub fn run_resolve_refs(
    client: &Client,
    workspace: &str,
    agent_id: &str,
    refs: Vec<String>,
    content_hashes: Vec<String>,
) -> Result<()> {
    let request = build_resolve_refs_request(refs, content_hashes)?;
    let data = resolve_refs(client, workspace, agent_id, &request)
        .with_context(|| format!("resolve file references with agent `{agent_id}`"))?;
    print_json(&data)
}

/// Pair each reference with its `--content-hash`, if hashes were given.
fn build_resolve_refs_request(
    refs: Vec<String>,
    content_hashes: Vec<String>,
) -> Result<ResolveRefsRequest> {
    if !content_hashes.is_empty() && content_hashes.len() != refs.len() {
        bail!(
            "got {} --content-hash value(s) for {} reference(s); pass one per reference, \
             in the same order, or none",
            content_hashes.len(),
            refs.len()
        );
    }
    let mut hashes = content_hashes.into_iter();
    let refs = refs
        .into_iter()
        .map(|uri| RefToResolve {
            uri,
            content_hash: hashes.next(),
        })
        .collect();
    Ok(ResolveRefsRequest { refs })
}

/// `agent send`.
pub fn run_send(client: &Client, workspace: &str, args: SendArgs) -> Result<()> {
    let request = build_request(&args)?;
    let agent_id = &args.agent_id;

    if args.stream {
        let events = stream_message(client, workspace, agent_id, &request)
            .with_context(|| format!("stream message to agent `{agent_id}`"))?;
        return print_stream(events, args.raw, agent_id);
    }

    let response = send_message(client, workspace, agent_id, &request)
        .with_context(|| format!("send message to agent `{agent_id}`"))?;
    if args.raw || args.no_wait {
        return print_json(&response);
    }
    print_reply(&response)?;
    let task = response.get("task").unwrap_or(&response);
    ensure_not_failed(task_state(task), task_id(task))
}

/// `agent task ...`.
pub fn run_task(client: &Client, workspace: &str, command: TaskCommand) -> Result<()> {
    match command {
        TaskCommand::List {
            agent_id,
            context,
            status,
            page_size,
            page_token,
            after,
            history_length,
            artifacts,
            workspace: _,
        } => {
            let params = ListTasksParams {
                context_id: context,
                status,
                page_size,
                page_token,
                history_length,
                status_timestamp_after: after,
                include_artifacts: artifacts.then_some(true),
            };
            let data = list_tasks(client, workspace, &agent_id, &params)
                .with_context(|| format!("list tasks of agent `{agent_id}`"))?;
            print_json(&data)
        }
        TaskCommand::Get {
            agent_id,
            task_id,
            history_length,
            workspace: _,
        } => {
            let data = get_task(client, workspace, &agent_id, &task_id, history_length)
                .with_context(|| format!("get task `{task_id}` of agent `{agent_id}`"))?;
            print_json(&data)
        }
        TaskCommand::Cancel {
            agent_id,
            task_id,
            workspace: _,
        } => {
            let data = cancel_task(client, workspace, &agent_id, &task_id).map_err(|err| {
                let context = match settled_state_name(&err.to_string()) {
                    Some(state) => format!(
                        "cancel task `{task_id}` of agent `{agent_id}` (its state is `{state}`; \
                         only a task still running or waiting for a reply can be cancelled)"
                    ),
                    None => format!("cancel task `{task_id}` of agent `{agent_id}`"),
                };
                anyhow::Error::new(err).context(context)
            })?;
            print_json(&data)
        }
        TaskCommand::Subscribe {
            agent_id,
            task_id,
            raw,
            workspace: _,
        } => {
            let events = subscribe_task(client, workspace, &agent_id, &task_id)
                .with_context(|| format!("subscribe to task `{task_id}` of agent `{agent_id}`"))?;
            print_stream(events, raw, &agent_id)
        }
        TaskCommand::Feedback {
            agent_id,
            task_id,
            rating,
            comment,
            workspace: _,
        } => {
            if let Some(comment) = &comment {
                let chars = comment.chars().count();
                if chars > FEEDBACK_COMMENT_MAX_CHARS {
                    bail!(
                        "--comment is {chars} characters; the limit is {FEEDBACK_COMMENT_MAX_CHARS}"
                    );
                }
            }
            let request = TaskFeedbackRequest {
                rating: rating.into(),
                comment,
            };
            let data = submit_task_feedback(client, workspace, &agent_id, &task_id, &request)
                .with_context(|| format!("rate task `{task_id}` of agent `{agent_id}`"))?;
            print_json(&data)
        }
    }
}

/// The task state named by a refused cancel.
///
/// The server words it `Task cannot be canceled - current state: 3`, with the
/// protocol enum's number where every other response spells the name.
fn settled_state_name(message: &str) -> Option<&'static str> {
    let (_, rest) = message.split_once("current state: ")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let name = match digits.parse::<u8>().ok()? {
        0 => "TASK_STATE_UNSPECIFIED",
        1 => "TASK_STATE_SUBMITTED",
        2 => "TASK_STATE_WORKING",
        3 => "TASK_STATE_COMPLETED",
        4 => "TASK_STATE_FAILED",
        5 => "TASK_STATE_CANCELED",
        6 => "TASK_STATE_INPUT_REQUIRED",
        7 => "TASK_STATE_REJECTED",
        8 => "TASK_STATE_AUTH_REQUIRED",
        _ => return None,
    };
    Some(name)
}

/// The `--workspace` flag of a `task` subcommand, for the shared resolver.
pub fn task_workspace_flag(command: &TaskCommand) -> Option<String> {
    match command {
        TaskCommand::List { workspace, .. }
        | TaskCommand::Get { workspace, .. }
        | TaskCommand::Cancel { workspace, .. }
        | TaskCommand::Subscribe { workspace, .. }
        | TaskCommand::Feedback { workspace, .. } => workspace.clone(),
    }
}

/// Turn `send` flags into the request body.
pub fn build_request(args: &SendArgs) -> Result<SendMessageRequest> {
    let parts = build_parts(
        &args.text,
        args.message_json.as_deref(),
        args.message_file.as_deref(),
    )?;

    let configuration = SendConfiguration {
        return_immediately: args.no_wait.then_some(true),
        history_length: None,
    };

    let mut memorylake = MemorylakeExtension {
        actor_id: args.actor.clone(),
        read_write_project_ids: args.project.clone(),
        read_only_project_ids: args.read_only_projects.clone(),
        file_import_project_id: args.file_import_project.clone(),
        skip_memory: args.skip_memory.then_some(true),
        extract_facts: args.no_extract_facts.then_some(false),
        agent_version: args.agent_version,
        artifact_contract: args.artifact_contract,
        citation_nodes: args
            .citation_nodes
            .map(|which| which.wire_name().to_string()),
        extra: Map::new(),
    };
    if let Some(json) = &args.metadata_json {
        memorylake.extra = parse_extra_metadata(json, &memorylake)?;
    }
    // The server refuses a message without `metadata.memorylake` (HTTP 400),
    // continued conversations included; say which flags fix it before the
    // round trip.
    if memorylake.is_empty() {
        bail!(
            "say where the agent's memory comes from: pass --project <PROJECT_ID> \
             (read and write), --read-only-project <PROJECT_ID>, or --skip-memory"
        );
    }
    apply_capabilities(&mut memorylake.extra, &args.capabilities)?;

    Ok(SendMessageRequest {
        message: Message {
            role: ROLE_USER.into(),
            message_id: new_message_id(),
            parts,
            context_id: args.context.clone(),
            task_id: args.task.clone(),
        },
        configuration: (!configuration.is_empty()).then_some(configuration),
        metadata: (!memorylake.is_empty()).then_some(SendMetadata { memorylake }),
    })
}

/// A message id unique enough for the server to tell messages apart.
///
/// A2A only needs the id to be unique within its context; time, process and a
/// counter cover that without pulling in a UUID dependency.
fn new_message_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!(
        "cli-{nanos:x}-{:x}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Build message parts from the mutually exclusive content flags.
///
/// Same rule as `conversation message append`: `--text` for the common case,
/// a JSON source for anything else, never both.
fn build_parts(
    texts: &[String],
    message_json: Option<&str>,
    message_file: Option<&Path>,
) -> Result<Vec<Value>> {
    let json_source = match (message_json, message_file) {
        (Some(_), Some(_)) => bail!("pass --message-json or --message-file, not both"),
        (Some(inline), None) => Some((inline.to_string(), "--message-json".to_string())),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("read message file {}", path.display()))?;
            Some((text, format!("message file {}", path.display())))
        }
        (None, None) => None,
    };

    match (texts.is_empty(), json_source) {
        (false, Some((_, source))) => {
            bail!("--text and {source} both set the message; pass only one")
        }
        (true, None) => bail!(
            "a message is required: pass --text <TEXT>, \
             or --message-json / --message-file for non-text parts"
        ),
        (false, None) => Ok(texts.iter().map(text_part).collect()),
        (true, Some((json, source))) => parse_parts(&json, &source),
    }
}

/// Parse a JSON array of A2A parts. Each must be an object; what is inside is
/// the server's business.
fn parse_parts(json: &str, source: &str) -> Result<Vec<Value>> {
    let value: Value =
        serde_json::from_str(json).with_context(|| format!("parse JSON from {source}"))?;
    let Value::Array(items) = value else {
        bail!(
            "{source} must hold a JSON array of message parts\n\
             example: [{{\"text\": \"hello\"}}]"
        );
    };
    if items.is_empty() {
        bail!("{source} holds an empty array; a message needs at least one part");
    }
    for (index, item) in items.iter().enumerate() {
        if !item.is_object() {
            bail!("{source}: part {index} must be a JSON object");
        }
    }
    Ok(items)
}

/// Parse `--metadata-json` and refuse keys the dedicated flags already own.
fn parse_extra_metadata(json: &str, flags: &MemorylakeExtension) -> Result<Map<String, Value>> {
    let value: Value =
        serde_json::from_str(json).with_context(|| "parse JSON from --metadata-json")?;
    let Value::Object(extra) = value else {
        bail!(
            "--metadata-json must hold a JSON object, e.g. {{\"overrides\": {{\"model\": \"...\"}}}}"
        );
    };
    let owned = [
        ("actorId", flags.actor_id.is_some(), "--actor"),
        (
            "readWriteProjectIds",
            !flags.read_write_project_ids.is_empty(),
            "--project",
        ),
        (
            "readWriteProjectId",
            !flags.read_write_project_ids.is_empty(),
            "--project",
        ),
        (
            "readOnlyProjectIds",
            !flags.read_only_project_ids.is_empty(),
            "--read-only-project",
        ),
        (
            "fileImportProjectId",
            flags.file_import_project_id.is_some(),
            "--file-import-project",
        ),
        ("skipMemory", flags.skip_memory.is_some(), "--skip-memory"),
        (
            "extractFacts",
            flags.extract_facts.is_some(),
            "--no-extract-facts",
        ),
        (
            "agentVersion",
            flags.agent_version.is_some(),
            "--agent-version",
        ),
        (
            "artifactContract",
            flags.artifact_contract.is_some(),
            "--artifact-contract",
        ),
        (
            "citationNodes",
            flags.citation_nodes.is_some(),
            "--citation-nodes",
        ),
    ];
    for (key, set_by_flag, flag) in owned {
        if extra.contains_key(key) {
            if set_by_flag {
                bail!("`{key}` is set both by {flag} and in --metadata-json; pass only one");
            }
            bail!("set `{key}` with {flag} rather than in --metadata-json");
        }
    }
    Ok(extra)
}

/// Put `--capability` values under `overrides.capabilitiesOverride`.
///
/// Each capability is sent with its default settings, `{}`. An
/// `overrides` object from `--metadata-json` is kept and extended, but one
/// that already carries `capabilitiesOverride` is refused rather than merged
/// field by field: the server replaces a capability's whole configuration
/// anyway, so a half-merged object would only mislead.
fn apply_capabilities(
    extra: &mut Map<String, Value>,
    capabilities: &[CapabilityArg],
) -> Result<()> {
    if capabilities.is_empty() {
        return Ok(());
    }
    if capabilities.contains(&CapabilityArg::Vega)
        && !capabilities.contains(&CapabilityArg::Citations)
    {
        bail!(
            "--capability vega needs --capability citations too: charts are returned as \
             citations, so without it you don't receive them"
        );
    }
    let overrides = extra
        .entry("overrides")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(overrides) = overrides else {
        bail!("`overrides` in --metadata-json must be a JSON object to combine with --capability");
    };
    if overrides.contains_key("capabilitiesOverride") {
        bail!(
            "capabilities are set both by --capability and by `overrides.capabilitiesOverride` \
             in --metadata-json; pass only one"
        );
    }
    let enabled: Map<String, Value> = capabilities
        .iter()
        .map(|capability| {
            (
                capability.wire_name().to_string(),
                Value::Object(Map::new()),
            )
        })
        .collect();
    overrides.insert("capabilitiesOverride".into(), Value::Object(enabled));
    Ok(())
}

/// Print a blocking `send` response: the reply text, then where to continue.
///
/// A task waiting for input carries its question in an `ask_user_question`
/// tool call in `history`, not in its status, so the question is printed in
/// place of a reply. Citations, when the agent gave any, follow the reply.
fn print_reply(response: &Value) -> Result<()> {
    let task = response.get("task").unwrap_or(response);
    let text = reply_text(task);
    let history_parts = history_parts(task);
    let questions = if task_state(task) == Some(TASK_STATE_INPUT_REQUIRED) {
        pending_questions(history_parts.iter().copied())
    } else {
        Vec::new()
    };
    let sources = citation_lines(history_parts.iter().copied());

    if text.is_empty() && questions.is_empty() {
        // Nothing the CLI knows how to read as words; show everything rather
        // than nothing.
        print_json(response)?;
    } else {
        if !text.is_empty() {
            println!("{text}");
        }
        for question in &questions {
            println!("{question}");
        }
        print_sources(&mut std::io::stdout().lock(), &sources)?;
    }
    print_continuation(task);
    Ok(())
}

/// Every part of every message in a task's `history`, in order.
fn history_parts(task: &Value) -> Vec<&Value> {
    task.get("history")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|message| message.get("parts").and_then(Value::as_array))
        .flatten()
        .collect()
}

/// Whether `part` is a `data` part tagged with `metadata.adk_type == kind`.
fn is_adk_part(part: &Value, kind: &str) -> bool {
    part.pointer("/metadata/adk_type").and_then(Value::as_str) == Some(kind)
}

/// The questions of the last `ask_user_question` call among `parts`, one line
/// each: `Header: question [option | option]`.
///
/// Only the last call counts: an earlier one has already been answered.
fn pending_questions<'a>(parts: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let Some(call) = parts
        .filter(|part| is_adk_part(part, "function_call"))
        .filter_map(|part| part.get("data"))
        .filter(|data| data.get("name").and_then(Value::as_str) == Some("ask_user_question"))
        .last()
    else {
        return Vec::new();
    };
    call.pointer("/args/questions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(format_question)
        .collect()
}

fn format_question(question: &Value) -> Option<String> {
    let text = question.get("question").and_then(Value::as_str)?;
    let mut line = match question.get("header").and_then(Value::as_str) {
        Some(header) if !header.is_empty() => format!("{header}: {text}"),
        _ => text.to_string(),
    };
    let options: Vec<&str> = question
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !options.is_empty() {
        line.push_str(&format!(" [{}]", options.join(" | ")));
        if question.get("select").and_then(Value::as_str) == Some("multiple") {
            line.push_str(" (pick any)");
        }
    }
    Some(line)
}

/// One line per citation number among the `annotation` parts in `parts`,
/// numbered as the server numbers them: `[1] Title <url>`.
///
/// A source cited for several phrases comes back once per phrase under the
/// same number; it is listed once.
fn citation_lines<'a>(parts: impl Iterator<Item = &'a Value>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut lines = Vec::new();
    let annotations = parts
        .filter(|part| is_adk_part(part, "annotation"))
        .filter_map(|part| part.pointer("/data/annotations").and_then(Value::as_array))
        .flatten();
    for annotation in annotations {
        let id = match annotation.get("annotation_id") {
            Some(Value::String(id)) => id.clone(),
            Some(other) => other.to_string(),
            None => continue,
        };
        if seen.contains(&id) {
            continue;
        }
        let source = annotation
            .get("data")
            .map(describe_source)
            .unwrap_or_default();
        // Web page titles arrive as scraped, line breaks and all.
        let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
        lines.push(format!("[{id}] {source}"));
        seen.push(id);
    }
    lines
}

/// A citation's source in a few words, by its `data.type`.
fn describe_source(data: &Value) -> String {
    let field = |name: &str| {
        data.get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    match field("type") {
        Some("url_citation") => match (field("title"), field("url")) {
            (Some(title), Some(url)) => format!("{title} <{url}>"),
            (title, url) => title.or(url).unwrap_or("web page").to_string(),
        },
        Some("chunk_citation") => {
            let mut source = field("source_file_name").unwrap_or("document").to_string();
            if let Some(pages) = chunk_pages(data) {
                source.push_str(", ");
                source.push_str(&pages);
            }
            if field("source_file_mime_type") == Some("chunk/figure") {
                source.push_str(" (figure)");
            }
            source
        }
        Some("file_citation") => field("name").unwrap_or("data table").to_string(),
        Some("quote") => format!("memory: {}", shorten(field("content").unwrap_or(""), 80)),
        Some("chart_citation") => format!(
            "chart: {} (its specification is in the --raw output)",
            field("name").unwrap_or("untitled")
        ),
        Some(other) => other.to_string(),
        None => "source".to_string(),
    }
}

/// The pages a `chunk_citation` passage covers, as `p. 4` or `pp. 4–5`.
///
/// Read from `page_number` (where the passage starts) and the `page_number`
/// of each of its `bounding_boxes`, since a passage can run over a page
/// break. Pages arrive as floating point (`4.0`); either field can be `null`
/// or missing, as it is for sources without pages such as spreadsheets.
fn chunk_pages(data: &Value) -> Option<String> {
    let boxes = data
        .get("bounding_boxes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|bounding_box| bounding_box.get("page_number"));
    let pages: Vec<u64> = data
        .get("page_number")
        .into_iter()
        .chain(boxes)
        .filter_map(Value::as_f64)
        .filter(|page| page.is_finite() && *page >= 1.0)
        .map(|page| page.round() as u64)
        .collect();
    let first = *pages.iter().min()?;
    let last = *pages.iter().max()?;
    Some(if first == last {
        format!("p. {first}")
    } else {
        format!("pp. {first}–{last}")
    })
}

/// `text` cut to at most `max` characters, marked with `…` when cut.
fn shorten(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// Print the `Sources:` block after a reply, if there are any.
fn print_sources(out: &mut impl Write, sources: &[String]) -> Result<()> {
    if sources.is_empty() {
        return Ok(());
    }
    writeln!(out, "\nSources:")?;
    for line in sources {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// The agent's words in a finished task.
///
/// Artifacts hold the result of a completed task; the status message holds
/// what the agent said when it stopped for input. A bare `message` response
/// (no task) is read the same way.
fn reply_text(task: &Value) -> String {
    let mut text = String::new();
    if let Some(artifacts) = task.get("artifacts").and_then(Value::as_array) {
        for artifact in artifacts {
            append_parts_text(&mut text, artifact.get("parts"));
        }
    }
    if text.is_empty() {
        append_parts_text(&mut text, task.pointer("/status/message/parts"));
    }
    if text.is_empty() {
        // `{"message": {...}}` responses, or a task-less reply.
        append_parts_text(&mut text, task.get("parts"));
    }
    text
}

fn append_parts_text(out: &mut String, parts: Option<&Value>) {
    let Some(parts) = parts.and_then(Value::as_array) else {
        return;
    };
    for part in parts {
        // The agent's thinking arrives as text parts too, marked
        // `metadata.adk_thought`; it is not part of the reply.
        if part
            .pointer("/metadata/adk_thought")
            .and_then(Value::as_bool)
            == Some(true)
        {
            continue;
        }
        if let Some(fragment) = part.get("text").and_then(Value::as_str) {
            out.push_str(fragment);
        }
    }
}

/// Tell the caller how to continue, on stderr so stdout stays the reply.
fn print_continuation(task: &Value) {
    let id = task.get("id").and_then(Value::as_str).unwrap_or("?");
    let context = task.get("contextId").and_then(Value::as_str).unwrap_or("?");
    let state = task
        .pointer("/status/state")
        .and_then(Value::as_str)
        .unwrap_or("?");
    eprintln!("task {id}  context {context}  state {state}");
    if state == TASK_STATE_INPUT_REQUIRED {
        eprintln!("the agent needs more input; reply with --task {id} --context {context}");
    }
}

/// Print a `message:stream` as it arrives.
///
/// Text mode writes each fragment the moment it lands and flushes, so a
/// caller watching the terminal sees the reply grow. Raw mode prints one
/// compact JSON document per event.
///
/// Production streams the reply twice: token by token in `statusUpdate`
/// events, then once more in full as the closing `artifactUpdate`. The
/// artifact is only printed when no status text arrived, so an agent that
/// streams nothing still shows its result and one that streams does not
/// repeat itself.
///
/// When the agent stops to ask a question, the question (an
/// `ask_user_question` tool call earlier in the stream) is printed after the
/// text; citations, when the agent gave any, are listed last.
///
/// The stream must end where the task settles. One that closes while the task
/// is still working (a proxy cutting the connection, say) is an error naming
/// how to check and re-attach, not a quiet success; a task that failed, was cancelled or
/// was rejected also exits non-zero. A task waiting for input is a normal end.
fn print_stream<I>(events: I, raw: bool, agent_id: &str) -> Result<()>
where
    I: Iterator<Item = memorylake_core::Result<Value>>,
{
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut last_task: Option<Value> = None;
    // Tracked apart from `last_task`: an `artifactUpdate` names the task but
    // carries no status, and must not erase the state seen before it.
    let mut task: Option<String> = None;
    let mut state: Option<String> = None;
    let mut streamed_status_text = false;
    let mut artifact_text = String::new();
    // Tool calls and citations, kept for the question and sources printed
    // once the stream ends.
    let mut data_parts: Vec<Value> = Vec::new();

    for event in events {
        let event = event.context("read agent reply stream")?;
        if let Some(summary) = event_task_summary(&event) {
            if let Some(id) = task_id(&summary) {
                task = Some(id.to_string());
            }
            if let Some(seen) = task_state(&summary) {
                state = Some(seen.to_string());
            }
            last_task = Some(summary);
        }
        if raw {
            writeln!(out, "{event}")?;
            out.flush()?;
            continue;
        }

        let fragment = status_text(&event);
        if !fragment.is_empty() {
            out.write_all(fragment.as_bytes())?;
            out.flush()?;
            streamed_status_text = true;
        }
        append_parts_text(
            &mut artifact_text,
            event.pointer("/artifactUpdate/artifact/parts"),
        );
        if let Some(parts) = event
            .pointer("/statusUpdate/status/message/parts")
            .and_then(Value::as_array)
        {
            data_parts.extend(
                parts
                    .iter()
                    .filter(|part| {
                        is_adk_part(part, "function_call") || is_adk_part(part, "annotation")
                    })
                    .cloned(),
            );
        }
    }

    if !raw {
        if streamed_status_text {
            writeln!(out)?;
        } else if !artifact_text.is_empty() {
            writeln!(out, "{artifact_text}")?;
        }
        if state.as_deref() == Some(TASK_STATE_INPUT_REQUIRED) {
            for question in pending_questions(data_parts.iter()) {
                writeln!(out, "{question}")?;
            }
        }
        print_sources(&mut out, &citation_lines(data_parts.iter()))?;
        if let Some(mut summary) = last_task {
            // The last event may be an artifact without a status; report the
            // last state the stream actually named.
            if let (Some(state), Some(object)) = (&state, summary.as_object_mut()) {
                object.insert("status".into(), serde_json::json!({ "state": state }));
            }
            print_continuation(&summary);
        }
    }
    drop(out);

    // A stream that named no task (a bare `message` reply) has nothing left
    // to wait for.
    let Some(task) = task else {
        return Ok(());
    };
    match state.as_deref() {
        Some(state) if is_terminal_state(state) || state == TASK_STATE_INPUT_REQUIRED => {
            ensure_not_failed(Some(state), Some(&task))
        }
        last => bail!(
            "the stream closed before task `{task}` settled (last state: {}); check it with \
             `memorylake agent task get {agent_id} {task}`: if it is still running or has \
             completed, re-attach with `memorylake agent task subscribe {agent_id} {task}`; \
             if it was canceled (closing a `--stream` cancels the task), send the message again",
            last.unwrap_or("unknown")
        ),
    }
}

/// Fail when a settled task did not succeed, so scripts can tell from the
/// exit code. Unsettled and input-required tasks pass.
fn ensure_not_failed(state: Option<&str>, task: Option<&str>) -> Result<()> {
    match state {
        Some(state) if is_terminal_state(state) && state != TASK_STATE_COMPLETED => {
            bail!("task `{}` ended in {state}", task.unwrap_or("?"))
        }
        _ => Ok(()),
    }
}

fn task_state(task: &Value) -> Option<&str> {
    task.pointer("/status/state").and_then(Value::as_str)
}

fn task_id(task: &Value) -> Option<&str> {
    task.get("id").and_then(Value::as_str)
}

/// The words a stream event carries as the agent speaks them: the status
/// message of a `statusUpdate`, or a bare `message` response.
fn status_text(event: &Value) -> String {
    let mut text = String::new();
    append_parts_text(
        &mut text,
        event.pointer("/statusUpdate/status/message/parts"),
    );
    append_parts_text(&mut text, event.pointer("/message/parts"));
    text
}

/// The task id, context and state named by one stream event, in the shape
/// [`print_continuation`] reads.
fn event_task_summary(event: &Value) -> Option<Value> {
    if let Some(task) = event.get("task") {
        return Some(task.clone());
    }
    let update = event
        .get("statusUpdate")
        .or_else(|| event.get("artifactUpdate"))?;
    let mut summary = Map::new();
    if let Some(id) = update.get("taskId") {
        summary.insert("id".into(), id.clone());
    }
    if let Some(context) = update.get("contextId") {
        summary.insert("contextId".into(), context.clone());
    }
    if let Some(status) = update.get("status") {
        summary.insert("status".into(), status.clone());
    }
    Some(Value::Object(summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(agent: &str) -> SendArgs {
        SendArgs {
            agent_id: agent.into(),
            text: vec![],
            message_json: None,
            message_file: None,
            context: None,
            task: None,
            stream: false,
            no_wait: false,
            raw: false,
            actor: None,
            project: vec![],
            read_only_projects: vec![],
            file_import_project: None,
            skip_memory: false,
            no_extract_facts: false,
            agent_version: None,
            artifact_contract: None,
            citation_nodes: None,
            capabilities: vec![],
            metadata_json: None,
            workspace: None,
        }
    }

    #[test]
    fn content_hashes_pair_with_references_by_position() {
        let request = build_resolve_refs_request(
            vec!["ref://a".into(), "ref://b".into()],
            vec!["h-a".into(), "h-b".into()],
        )
        .unwrap();
        assert_eq!(request.refs[1].uri, "ref://b");
        assert_eq!(request.refs[1].content_hash.as_deref(), Some("h-b"));

        let request = build_resolve_refs_request(vec!["ref://a".into()], vec![]).unwrap();
        assert_eq!(request.refs[0].content_hash, None);

        let err = build_resolve_refs_request(vec!["ref://a".into()], vec!["h".into(), "i".into()])
            .unwrap_err();
        assert!(err.to_string().contains("2 --content-hash"), "{err}");
    }

    #[test]
    fn no_extract_facts_alone_is_enough_metadata() {
        // A conversation kept out of memory still needs somewhere to read
        // from, but the flag itself must reach the wire as `false`.
        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.no_extract_facts = true;
        let body = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(
            body["metadata"]["memorylake"],
            json!({"extractFacts": false})
        );
    }

    #[test]
    fn capability_flags_land_under_overrides_and_keep_other_override_keys() {
        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.skip_memory = true;
        a.capabilities = vec![CapabilityArg::WebSearch, CapabilityArg::Citations];
        a.metadata_json = Some(r#"{"overrides":{"maxTurns":2}}"#.into());
        let body = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(
            body["metadata"]["memorylake"],
            json!({
                "skipMemory": true,
                "overrides": {
                    "maxTurns": 2,
                    "capabilitiesOverride": {"web_search": {}, "citations": {}}
                }
            })
        );
    }

    #[test]
    fn capability_flags_refuse_a_second_source_and_vega_alone() {
        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.skip_memory = true;
        a.capabilities = vec![CapabilityArg::Citations];
        a.metadata_json = Some(r#"{"overrides":{"capabilitiesOverride":{"pii":{}}}}"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("pass only one"), "{err}");

        a.metadata_json = Some(r#"{"overrides":[]}"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("JSON object"), "{err}");

        a.metadata_json = None;
        a.capabilities = vec![CapabilityArg::Vega];
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("--capability citations"), "{err}");
    }

    #[test]
    fn citations_are_listed_once_per_number_by_source_type() {
        let parts = [
            json!({"data": {"annotations": [
                {"annotation_id": "1", "matcher": {"sentence": "a"}, "data": {"type": "url_citation", "title": "Blog\n      - Site", "url": "https://e.x"}},
                {"annotation_id": "2", "data": {"type": "chunk_citation", "source_file_name": "h.pdf", "source_file_mime_type": "chunk/figure"}},
                {"annotation_id": "1", "matcher": {"sentence": "b"}, "data": {"type": "url_citation", "title": "Blog", "url": "https://e.x"}}
            ]}, "metadata": {"adk_type": "annotation"}}),
            json!({"text": "not a citation"}),
            json!({"data": {"annotations": [
                {"annotation_id": "3", "data": {"type": "quote", "content": "x".repeat(100)}},
                {"annotation_id": "4", "data": {"type": "chart_citation", "name": "Revenue"}},
                {"annotation_id": "5", "data": {"type": "file_citation", "name": "sales.xlsx"}},
                {"annotation_id": "6", "data": {"type": "future_citation"}}
            ]}, "metadata": {"adk_type": "annotation"}}),
        ];
        let lines = citation_lines(parts.iter());
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert_eq!(lines[0], "[1] Blog - Site <https://e.x>");
        assert_eq!(lines[1], "[2] h.pdf (figure)");
        assert!(lines[2].starts_with("[3] memory: x") && lines[2].ends_with('…'));
        assert!(lines[3].starts_with("[4] chart: Revenue"));
        assert_eq!(lines[4], "[5] sales.xlsx");
        assert_eq!(lines[5], "[6] future_citation");
    }

    #[test]
    fn chunk_citations_name_the_pages_the_passage_covers() {
        let citation = |data: Value| {
            json!({"data": {"annotations": [{"annotation_id": "1", "data": data}]},
                   "metadata": {"adk_type": "annotation"}})
        };
        let line = |data: Value| citation_lines([citation(data)].iter()).remove(0);
        assert_eq!(
            line(
                json!({"type": "chunk_citation", "source_file_name": "h.pdf",
                "source_file_mime_type": "chunk/text", "page_number": 4.0,
                "bounding_boxes": [
                    {"page_number": 4.0, "left": 0.1, "top": 0.8, "right": 0.9, "bottom": 0.9},
                    {"page_number": 5.0, "left": 0.1, "top": 0.1, "right": 0.9, "bottom": 0.2}
                ]})
            ),
            "[1] h.pdf, pp. 4–5"
        );
        assert_eq!(
            line(
                json!({"type": "chunk_citation", "source_file_name": "h.pdf",
                        "source_file_mime_type": "chunk/figure", "page_number": 7.0,
                        "bounding_boxes": null})
            ),
            "[1] h.pdf, p. 7 (figure)"
        );
        assert_eq!(
            line(
                json!({"type": "chunk_citation", "source_file_name": "t.xlsx",
                        "page_number": null, "bounding_boxes": null})
            ),
            "[1] t.xlsx"
        );
    }

    #[test]
    fn thinking_text_is_left_out_of_the_reply() {
        let event = json!({"statusUpdate": {"status": {"state": "TASK_STATE_WORKING", "message": {
            "parts": [
                {"text": "**Planning** I should search.", "metadata": {"adk_thought": true}},
                {"text": "The answer.", "metadata": {"adk_thought": false}},
                {"text": " Done."}
            ]
        }}}});
        assert_eq!(status_text(&event), "The answer. Done.");
    }

    #[test]
    fn hitl_is_sent_as_an_empty_capability() {
        let mut a = args("agt-1");
        a.text = vec!["hello".into()];
        a.skip_memory = true;
        a.capabilities = vec![CapabilityArg::Hitl];
        let request = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(
            request.pointer("/metadata/memorylake/overrides/capabilitiesOverride"),
            Some(&json!({"hitl": {}}))
        );
    }

    #[test]
    fn only_the_last_ask_user_question_call_is_pending() {
        let call = |q: Value| {
            json!({"data": {"id": "c", "name": "ask_user_question", "args": {"questions": q}},
                   "metadata": {"adk_type": "function_call"}})
        };
        let parts = [
            call(json!([{"question": "Old?"}])),
            json!({"data": {"name": "web_search", "args": {}}, "metadata": {"adk_type": "function_call"}}),
            call(json!([
                {"header": "Region", "question": "Which region?", "options": ["NA", "EU"], "select": "single"},
                {"question": "Which metrics?", "options": ["a", "b"], "select": "multiple"},
                {"question": "Anything else?"}
            ])),
        ];
        assert_eq!(
            pending_questions(parts.iter()),
            vec![
                "Region: Which region? [NA | EU]".to_string(),
                "Which metrics? [a | b] (pick any)".to_string(),
                "Anything else?".to_string(),
            ]
        );
        assert!(pending_questions([json!({"text": "hi"})].iter()).is_empty());
    }

    #[test]
    fn a_send_without_any_memory_scope_is_refused_locally() {
        let mut a = args("agt-1");
        a.text = vec!["hello".into()];
        a.context = Some("ctx".into());
        let err = build_request(&a).unwrap_err().to_string();
        for flag in ["--project", "--read-only-project", "--skip-memory"] {
            assert!(err.contains(flag), "{err}");
        }
    }

    #[test]
    fn text_flags_become_text_parts_and_nothing_else_is_sent() {
        let mut a = args("agt-1");
        a.text = vec!["hello".into(), "world".into()];
        a.skip_memory = true;
        let request = build_request(&a).unwrap();
        let body = serde_json::to_value(&request).unwrap();
        assert_eq!(body["message"]["role"], "ROLE_USER");
        assert_eq!(
            body["message"]["parts"],
            json!([{"text": "hello"}, {"text": "world"}])
        );
        assert!(
            body["message"]["messageId"]
                .as_str()
                .unwrap()
                .starts_with("cli-")
        );
        assert!(body.get("configuration").is_none(), "{body}");
        assert_eq!(
            body["metadata"],
            json!({"memorylake": {"skipMemory": true}})
        );
    }

    #[test]
    fn message_ids_differ_between_calls() {
        assert_ne!(new_message_id(), new_message_id());
    }

    #[test]
    fn scope_flags_land_under_metadata_memorylake() {
        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.actor = Some("act-1".into());
        a.project = vec!["proj-1".into(), "proj-4".into()];
        a.read_only_projects = vec!["proj-2".into(), "proj-3".into()];
        a.file_import_project = Some("proj-4".into());
        a.skip_memory = true;
        a.context = Some("ctx".into());
        a.task = Some("run-1".into());
        a.no_wait = true;
        let body = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(
            body["metadata"]["memorylake"],
            json!({
                "actorId": "act-1",
                "readWriteProjectIds": ["proj-1", "proj-4"],
                "readOnlyProjectIds": ["proj-2", "proj-3"],
                "fileImportProjectId": "proj-4",
                "skipMemory": true
            })
        );
        assert_eq!(body["configuration"], json!({"returnImmediately": true}));
        assert_eq!(body["message"]["contextId"], "ctx");
        assert_eq!(body["message"]["taskId"], "run-1");
    }

    #[test]
    fn metadata_json_is_merged_but_may_not_shadow_a_flag() {
        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.metadata_json = Some(r#"{"overrides":{"model":"x"}}"#.into());
        let body = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(
            body["metadata"]["memorylake"],
            json!({"overrides": {"model": "x"}})
        );

        a.metadata_json = Some(r#"{"skipMemory":true}"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("--skip-memory"), "{err}");

        a.skip_memory = true;
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("both"), "{err}");

        a.metadata_json = Some("[]".into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("JSON object"), "{err}");
    }

    #[test]
    fn message_content_is_required_and_exclusive() {
        let a = args("agt-1");
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("--text"), "{err}");

        let mut a = args("agt-1");
        a.text = vec!["hi".into()];
        a.message_json = Some(r#"[{"text":"x"}]"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("pass only one"), "{err}");

        let mut a = args("agt-1");
        a.skip_memory = true;
        a.message_json =
            Some(r#"[{"text":"x"},{"url":"https://e/x.png","mediaType":"image/png"}]"#.into());
        let body = serde_json::to_value(build_request(&a).unwrap()).unwrap();
        assert_eq!(body["message"]["parts"].as_array().unwrap().len(), 2);

        a.message_json = Some(r#"{"text":"x"}"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("JSON array"), "{err}");

        a.message_json = Some("[]".into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("empty array"), "{err}");

        a.message_json = Some(r#"["x"]"#.into());
        let err = build_request(&a).unwrap_err().to_string();
        assert!(err.contains("part 0"), "{err}");
    }

    #[test]
    fn a_refused_cancel_names_the_task_state() {
        assert_eq!(
            settled_state_name("Task cannot be canceled - current state: 3 [INVALID_ARGUMENT]"),
            Some("TASK_STATE_COMPLETED")
        );
        assert_eq!(
            settled_state_name("current state: 5"),
            Some("TASK_STATE_CANCELED")
        );
        assert_eq!(settled_state_name("current state: 42"), None);
        assert_eq!(settled_state_name("task not found"), None);
    }

    #[test]
    fn reply_text_prefers_artifacts_then_the_status_message() {
        let completed = json!({
            "id": "run-1",
            "status": {"state": "TASK_STATE_COMPLETED"},
            "artifacts": [{"parts": [{"text": "PO"}, {"text": "NG"}]}],
            "history": [{"role": "ROLE_AGENT", "parts": [{"text": "ignored"}]}]
        });
        assert_eq!(reply_text(&completed), "PONG");

        let input_required = json!({
            "id": "run-2",
            "status": {
                "state": "TASK_STATE_INPUT_REQUIRED",
                "message": {"parts": [{"text": "Which file?"}]}
            },
            "artifacts": []
        });
        assert_eq!(reply_text(&input_required), "Which file?");

        let bare_message = json!({"role": "ROLE_AGENT", "parts": [{"text": "hi"}]});
        assert_eq!(reply_text(&bare_message), "hi");

        assert_eq!(reply_text(&json!({"id": "run-3"})), "");
    }

    #[test]
    fn stream_events_yield_their_text_and_task_summary() {
        let first = json!({"task": {"id": "run-1", "contextId": "ctx", "status": {"state": "TASK_STATE_WORKING"}}});
        assert_eq!(status_text(&first), "");
        assert_eq!(event_task_summary(&first).unwrap()["id"], "run-1");

        let update = json!({"statusUpdate": {
            "taskId": "run-1", "contextId": "ctx",
            "status": {"state": "TASK_STATE_WORKING", "message": {"parts": [{"text": "1"}, {"text": "\n"}]}}
        }});
        assert_eq!(status_text(&update), "1\n");
        let summary = event_task_summary(&update).unwrap();
        assert_eq!(summary["id"], "run-1");
        assert_eq!(summary["contextId"], "ctx");
        assert_eq!(summary["status"]["state"], "TASK_STATE_WORKING");

        let artifact = json!({"artifactUpdate": {"taskId": "run-1", "artifact": {"parts": [{"text": "done"}]}}});
        assert_eq!(
            status_text(&artifact),
            "",
            "artifact text is the consolidated reply, not a streamed fragment"
        );
        assert_eq!(event_task_summary(&artifact).unwrap()["id"], "run-1");

        assert!(event_task_summary(&json!({"unknown": {}})).is_none());
    }
}
