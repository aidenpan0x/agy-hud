use crate::sanitize::sanitize_display_text;
use crate::types::{
    AgentEntry, AgentStatus, OpenTask, OpenTaskKind, SessionTokenUsage, TodoItem, TodoStatus,
    ToolEntry, ToolStatus, TranscriptData,
};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const CACHE_MIN_BYTES: u64 = 65_536;
const CACHE_ADVANCE_BYTES: u64 = 16_384;
const HEAD_FINGERPRINT_BYTES: usize = 512;

#[derive(Debug, Clone)]
struct PendingAgyCall {
    tool_idx: usize,
    agent_idx: Option<usize>,
    open_task_idx: Option<usize>,
    mcp_server: Option<String>,
    planner_created_ms: Option<i64>,
    planner_output_tokens: u64,
    is_first_in_batch: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ParseTokenState {
    session_tokens: SessionTokenUsage,
    has_any_tokens: bool,
    turn_tokens: SessionTokenUsage,
    has_turn_tokens: bool,
    prev_step_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct TransientQueues {
    pending_agy: VecDeque<PendingAgyCall>,
    claude_tool_by_id: HashMap<String, usize>,
    claude_agent_by_id: HashMap<String, usize>,
    claude_open_by_id: HashMap<String, usize>,
    claude_mcp_by_id: HashMap<String, String>,
}

impl TransientQueues {
    fn is_clean(&self) -> bool {
        self.pending_agy.is_empty() && self.claude_tool_by_id.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TranscriptCacheFile {
    head_hash: u64,
    safe_offset: u64,
    file_len: u64,
    data: TranscriptData,
    tokens: ParseTokenState,
}

/// Parse a session `transcript.jsonl` file, seamlessly handling both Antigravity (`agy`)
/// step-based logs (`PLANNER_RESPONSE` / `GENERIC` / `USER_INPUT`) and Claude Code logs.
pub fn parse_transcript(transcript_path: &Path, resolve_agent_efforts: bool) -> TranscriptData {
    parse_transcript_cached(transcript_path, resolve_agent_efforts, None)
}

/// Parse a session `transcript.jsonl` file with `> 64 KiB` incremental byte-offset caching.
pub fn parse_transcript_cached(
    transcript_path: &Path,
    resolve_agent_efforts: bool,
    cache_dir: Option<&Path>,
) -> TranscriptData {
    let mut file = match File::open(transcript_path) {
        Ok(f) => f,
        Err(_) => return TranscriptData::default(),
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let head_hash = compute_head_fingerprint(&mut file, transcript_path);

    let cache_file_path = cache_dir
        .filter(|_| file_len >= CACHE_MIN_BYTES)
        .map(|dir| {
            dir.join(format!(
                "{:016x}.json",
                fnv1a_64(transcript_path.to_string_lossy().as_bytes())
            ))
        });

    let mut data = TranscriptData::default();
    let mut tok = ParseTokenState::default();
    let mut start_offset = 0u64;

    if let Some(cpath) = &cache_file_path
        && let Some(cached) = read_transcript_cache(cpath, head_hash, file_len)
    {
        data = cached.data;
        tok = cached.tokens;
        start_offset = cached.safe_offset;
    }

    if file.seek(SeekFrom::Start(start_offset)).is_err() {
        data = TranscriptData::default();
        tok = ParseTokenState::default();
        start_offset = 0;
        let _ = file.seek(SeekFrom::Start(0));
    }

    let mut reader = BufReader::new(file);
    let mut queues = TransientQueues::default();
    let mut cur_offset = start_offset;
    let mut best_checkpoint: Option<(u64, TranscriptData, ParseTokenState)> = None;
    let mut raw_line = String::new();

    loop {
        raw_line.clear();
        let bytes_read = match reader.read_line(&mut raw_line) {
            Ok(0) | Err(_) => break,
            Ok(n) => n as u64,
        };
        cur_offset = cur_offset.saturating_add(bytes_read);
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        if record.get("step_index").is_some() || record.get("source").is_some() {
            process_agy_record(&record, &mut data, &mut tok, &mut queues.pending_agy);
        } else {
            process_claude_record(&record, &mut data, &mut tok, &mut queues);
        }

        if cache_file_path.is_some()
            && raw_line.ends_with('\n')
            && queues.is_clean()
            && cur_offset >= CACHE_MIN_BYTES
        {
            best_checkpoint = Some((cur_offset, data.clone(), tok.clone()));
        }
    }

    if let (Some(cpath), Some((safe_off, snap_data, snap_tok))) = (cache_file_path, best_checkpoint)
        && (start_offset == 0 || safe_off.saturating_sub(start_offset) >= CACHE_ADVANCE_BYTES)
    {
        write_transcript_cache(
            &cpath,
            &TranscriptCacheFile {
                head_hash,
                safe_offset: safe_off,
                file_len,
                data: snap_data,
                tokens: snap_tok,
            },
        );
    }

    finalize_token_metrics(&mut data, &tok);

    if resolve_agent_efforts {
        populate_subagent_efforts(transcript_path, &mut data.agents);
    }

    data
}

fn finalize_token_metrics(data: &mut TranscriptData, tok: &ParseTokenState) {
    if tok.has_any_tokens {
        data.session_tokens = Some(tok.session_tokens);
        let denom = tok
            .session_tokens
            .input_tokens
            .saturating_add(tok.session_tokens.cache_creation_tokens)
            .saturating_add(tok.session_tokens.cache_read_tokens);
        if denom > 0 && tok.session_tokens.cache_read_tokens > 0 {
            data.derived_cache_hit_ratio =
                Some(tok.session_tokens.cache_read_tokens as f64 / denom as f64);
        }
    }
    if tok.has_turn_tokens {
        data.last_turn_tokens = Some(tok.turn_tokens);
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn compute_head_fingerprint(file: &mut File, path: &Path) -> u64 {
    let _ = file.seek(SeekFrom::Start(0));
    let mut head = [0u8; HEAD_FINGERPRINT_BYTES];
    let n = file.read(&mut head).unwrap_or(0);
    let mut combined = Vec::with_capacity(n + 64);
    combined.extend_from_slice(path.to_string_lossy().as_bytes());
    combined.push(0);
    combined.extend_from_slice(&head[..n]);
    fnv1a_64(&combined)
}

fn read_transcript_cache(
    path: &Path,
    head_hash: u64,
    file_len: u64,
) -> Option<TranscriptCacheFile> {
    let raw = fs::read_to_string(path).ok()?;
    let cached: TranscriptCacheFile = serde_json::from_str(&raw).ok()?;
    if cached.head_hash != head_hash || cached.safe_offset == 0 || cached.safe_offset > file_len {
        return None;
    }
    Some(cached)
}

fn write_transcript_cache(path: &Path, payload: &TranscriptCacheFile) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(serialized) = serde_json::to_string(payload) else {
        return;
    };
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if fs::write(&tmp, serialized).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

fn process_agy_record(
    record: &Value,
    data: &mut TranscriptData,
    tok: &mut ParseTokenState,
    pending_agy: &mut VecDeque<PendingAgyCall>,
) {
    let created_ms = record
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms);

    if data.session_start_ms.is_none() && created_ms.is_some() {
        data.session_start_ms = created_ms;
    }

    let step_type = record.get("type").and_then(Value::as_str).unwrap_or("");
    let source = record.get("source").and_then(Value::as_str).unwrap_or("");

    if step_type == "USER_INPUT" || source == "USER_EXPLICIT" {
        tok.turn_tokens = SessionTokenUsage::default();
        tok.has_turn_tokens = false;
        if let Some(content) = record.get("content").and_then(Value::as_str)
            && content.to_ascii_lowercase().contains("ultracode")
        {
            data.ultracode_active = true;
        }
        tok.prev_step_ms = created_ms.or(tok.prev_step_ms);
        return;
    }

    if step_type.contains("COMPACT")
        || record
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|c| c.contains("Conversation compacted"))
    {
        data.compaction_count = data.compaction_count.saturating_add(1);
    }

    if step_type == "PLANNER_RESPONSE" {
        if let Some(ts) = created_ms {
            data.last_assistant_response_ms = Some(ts);
        }
        if let Some(model) = record.get("model").and_then(Value::as_str)
            && !model.trim().is_empty()
        {
            data.last_assistant_model = Some(model.trim().to_owned());
        }

        let in_tok = record
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let out_tok = record
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_read = record
            .get("cache_read_tokens")
            .or_else(|| record.get("cache_read_input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_create = record
            .get("cache_creation_tokens")
            .or_else(|| record.get("cache_creation_input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);

        if in_tok > 0 || out_tok > 0 || cache_read > 0 || cache_create > 0 {
            let model = record
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let day = created_ms
                .map(crate::metrics::local_date_key)
                .unwrap_or_default();
            let usage = data
                .agy_tokens_by_day
                .entry(day)
                .or_default()
                .entry(model.to_owned())
                .or_default();
            usage.input_tokens = usage.input_tokens.saturating_add(in_tok);
            usage.output_tokens = usage.output_tokens.saturating_add(out_tok);
            usage.cache_read_tokens = usage.cache_read_tokens.saturating_add(cache_read);
            usage.cache_creation_tokens = usage.cache_creation_tokens.saturating_add(cache_create);
            tok.has_any_tokens = true;
            tok.has_turn_tokens = true;
            tok.session_tokens.input_tokens =
                tok.session_tokens.input_tokens.saturating_add(in_tok);
            tok.session_tokens.output_tokens =
                tok.session_tokens.output_tokens.saturating_add(out_tok);
            tok.session_tokens.cache_read_tokens = tok
                .session_tokens
                .cache_read_tokens
                .saturating_add(cache_read);
            tok.session_tokens.cache_creation_tokens = tok
                .session_tokens
                .cache_creation_tokens
                .saturating_add(cache_create);

            tok.turn_tokens.input_tokens = tok.turn_tokens.input_tokens.saturating_add(in_tok);
            tok.turn_tokens.output_tokens = tok.turn_tokens.output_tokens.saturating_add(out_tok);
            tok.turn_tokens.cache_read_tokens =
                tok.turn_tokens.cache_read_tokens.saturating_add(cache_read);
            tok.turn_tokens.cache_creation_tokens = tok
                .turn_tokens
                .cache_creation_tokens
                .saturating_add(cache_create);

            let ctx = in_tok
                .saturating_add(cache_read)
                .saturating_add(cache_create);
            if ctx > 0 {
                data.context_tokens = Some(ctx);
            }
        }

        if let (Some(prev_ms), Some(cur_ms)) = (tok.prev_step_ms, created_ms) {
            let delta_ms = cur_ms.saturating_sub(prev_ms);
            if out_tok > 0 && delta_ms >= 250 {
                data.derived_output_speed = Some(out_tok as f64 / (delta_ms as f64 / 1000.0));
            }
        }

        if let Some(calls) = record.get("tool_calls").and_then(Value::as_array) {
            let start_ms = created_ms.unwrap_or(0);
            let step_idx = record
                .get("step_index")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            for (idx, call) in calls.iter().enumerate() {
                let raw_name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .trim();
                let args = unwrap_agy_args(call.get("args"));

                handle_agy_special_tool(raw_name, &args, data);

                let (agent_idx, open_task_idx) =
                    register_agy_task_if_any(raw_name, &args, start_ms, step_idx, idx, data);

                let mcp_server = extract_mcp_server(raw_name, &args);
                if let Some(srv) = &mcp_server {
                    push_unique(&mut data.mcp_servers, srv);
                }

                let target = extract_tool_target(raw_name, &args);
                if raw_name == "read_file"
                    && let Some(t) = &target
                    && let Some(skill) = extract_skill_from_path(t)
                {
                    push_unique(&mut data.skills, &skill);
                }

                let tool_idx = data.tools.len();
                data.tools.push(ToolEntry {
                    id: format!("agy_{step_idx}_{idx}"),
                    name: raw_name.to_owned(),
                    target,
                    status: ToolStatus::Running,
                    start_ms,
                    end_ms: None,
                });

                pending_agy.push_back(PendingAgyCall {
                    tool_idx,
                    agent_idx,
                    open_task_idx,
                    mcp_server,
                    planner_created_ms: created_ms,
                    planner_output_tokens: out_tok,
                    is_first_in_batch: idx == 0,
                });
            }
        }

        tok.prev_step_ms = created_ms.or(tok.prev_step_ms);
        return;
    }

    if step_type == "GENERIC"
        && let Some(pending) = pending_agy.pop_front()
    {
        let status_str = record
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("DONE");
        let content_str = record.get("content").and_then(Value::as_str).unwrap_or("");
        let completed_ms = extract_completed_at_ms(content_str).or(created_ms);

        if pending.is_first_in_batch
            && pending.planner_output_tokens > 0
            && let (Some(p_ms), Some(c_ms)) = (pending.planner_created_ms, created_ms)
        {
            let delta = c_ms.saturating_sub(p_ms);
            if delta >= 250 {
                data.derived_output_speed =
                    Some(pending.planner_output_tokens as f64 / (delta as f64 / 1000.0));
            }
        }

        let is_done = status_str == "DONE" || status_str == "ERROR";
        let is_err = status_str == "ERROR"
            || record
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0);

        if is_done && let Some(tool) = data.tools.get_mut(pending.tool_idx) {
            tool.status = if is_err {
                ToolStatus::Error
            } else {
                ToolStatus::Completed
            };
            tool.end_ms = completed_ms;
        }

        if status_str == "ERROR"
            && let Some(srv) = pending.mcp_server
        {
            push_unique(&mut data.mcp_errors, &srv);
        }

        if let Some(a_idx) = pending.agent_idx
            && let Some(agent) = data.agents.get_mut(a_idx)
        {
            if let Some(conv_id) = extract_conversation_id(content_str) {
                agent.agent_id = Some(conv_id);
            }
            if status_str == "ERROR" {
                agent.status = AgentStatus::Completed;
                agent.end_ms = completed_ms;
                if let Some(ot_idx) = pending.open_task_idx {
                    mark_open_task_closed(&mut data.open_tasks, ot_idx);
                }
            }
        }
    }

    // Subagent / workflow completion message delivered via messaging system
    if (source == "SYSTEM_SDK" || step_type == "SYSTEM_MESSAGE" || step_type == "USER_INPUT")
        && let Some(content) = record.get("content").and_then(Value::as_str)
    {
        reconcile_background_completions(content, created_ms, data);
    }

    tok.prev_step_ms = created_ms.or(tok.prev_step_ms);
}

/// Unwrap Antigravity's `args` map where string values may themselves be JSON-encoded literals.
fn unwrap_agy_args(raw: Option<&Value>) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let Some(obj) = raw.and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in obj {
        if let Value::String(s) = v {
            let trimmed = s.trim();
            if ((trimmed.starts_with('"') && trimmed.ends_with('"'))
                || (trimmed.starts_with('[') && trimmed.ends_with(']'))
                || (trimmed.starts_with('{') && trimmed.ends_with('}')))
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
            {
                out.insert(k.clone(), parsed);
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

fn handle_agy_special_tool(
    name: &str,
    args: &serde_json::Map<String, Value>,
    data: &mut TranscriptData,
) {
    if name == "update_steps"
        && let Some(steps) = args.get("steps").and_then(Value::as_array)
    {
        let mut todos = Vec::with_capacity(steps.len());
        for step in steps {
            let title = step
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() {
                continue;
            }
            let status_raw = step
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            let status = match status_raw {
                "done" | "completed" | "skipped" => TodoStatus::Completed,
                "in_progress" => TodoStatus::InProgress,
                _ => TodoStatus::Pending,
            };
            todos.push(TodoItem {
                content: title.to_owned(),
                status,
            });
        }
        data.todos = todos;
    } else if name == "manage_subagents"
        && let Some(action) = args.get("Action").and_then(Value::as_str)
        && matches!(action, "kill" | "kill_all")
    {
        if action == "kill_all" {
            for agent in &mut data.agents {
                agent.status = AgentStatus::Completed;
            }
            data.open_tasks.retain(|t| t.kind != OpenTaskKind::Agent);
        } else if let Some(ids) = args.get("ConversationIds").and_then(Value::as_array) {
            for id_val in ids {
                if let Some(cid) = id_val.as_str() {
                    for agent in &mut data.agents {
                        if agent.agent_id.as_deref() == Some(cid) {
                            agent.status = AgentStatus::Completed;
                        }
                    }
                }
            }
        }
    }
}

fn register_agy_task_if_any(
    name: &str,
    args: &serde_json::Map<String, Value>,
    start_ms: i64,
    step_idx: u64,
    call_idx: usize,
    data: &mut TranscriptData,
) -> (Option<usize>, Option<usize>) {
    if name == "invoke_subagent" {
        let role = args
            .get("Role")
            .or_else(|| args.get("TypeName"))
            .and_then(Value::as_str)
            .unwrap_or("subagent");
        let model = args
            .get("Model")
            .and_then(Value::as_str)
            .filter(|m| *m != "inherit")
            .map(ToOwned::to_owned);
        let prompt = args
            .get("Prompt")
            .and_then(Value::as_str)
            .map(|p| p.lines().next().unwrap_or(p).to_owned());

        let agent_idx = data.agents.len();
        data.agents.push(AgentEntry {
            id: format!("sub_{step_idx}_{call_idx}"),
            agent_type: role.to_owned(),
            model,
            description: prompt,
            status: AgentStatus::Running,
            start_ms,
            end_ms: None,
            agent_id: None,
            effort: None,
        });
        let ot_idx = data.open_tasks.len();
        data.open_tasks.push(OpenTask {
            kind: OpenTaskKind::Agent,
            start_ms,
        });
        return (Some(agent_idx), Some(ot_idx));
    }

    if name == "run_workflow" {
        let ot_idx = data.open_tasks.len();
        data.open_tasks.push(OpenTask {
            kind: OpenTaskKind::Workflow,
            start_ms,
        });
        return (None, Some(ot_idx));
    }

    (None, None)
}

fn reconcile_background_completions(
    content: &str,
    event_ms: Option<i64>,
    data: &mut TranscriptData,
) {
    for agent in &mut data.agents {
        if agent.status == AgentStatus::Running
            && let Some(cid) = &agent.agent_id
            && content.contains(cid)
        {
            agent.status = AgentStatus::Completed;
            agent.end_ms = event_ms;
            if let Some(pos) = data
                .open_tasks
                .iter()
                .position(|t| t.kind == OpenTaskKind::Agent && t.start_ms == agent.start_ms)
            {
                data.open_tasks.remove(pos);
            }
        }
    }
}

fn mark_open_task_closed(tasks: &mut Vec<OpenTask>, idx: usize) {
    if idx < tasks.len() {
        tasks.remove(idx);
    }
}

fn process_claude_record(
    record: &Value,
    data: &mut TranscriptData,
    tok: &mut ParseTokenState,
    queues: &mut TransientQueues,
) {
    if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return;
    }

    let ts_ms = record
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms);
    if data.session_start_ms.is_none() && ts_ms.is_some() {
        data.session_start_ms = ts_ms;
    }

    let rec_type = record.get("type").and_then(Value::as_str).unwrap_or("");
    if rec_type == "custom-title" {
        if let Some(title) = record.get("customTitle").and_then(Value::as_str)
            && !title.trim().is_empty()
        {
            data.custom_title = Some(title.trim().to_owned());
        }
        return;
    }

    if rec_type == "system" {
        if record.get("subtype").and_then(Value::as_str) == Some("compact_boundary") {
            data.compaction_count = data.compaction_count.saturating_add(1);
        }
        return;
    }

    if rec_type == "user" {
        let is_human_prompt = record
            .get("message")
            .and_then(|m| m.get("content"))
            .is_some_and(Value::is_string);
        if is_human_prompt {
            tok.turn_tokens = SessionTokenUsage::default();
            tok.has_turn_tokens = false;
            if let Some(txt) = record
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
                && txt.to_ascii_lowercase().contains("ultracode")
            {
                data.ultracode_active = true;
            }
        }

        if let Some(items) = record
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        {
            let resolved_model = record
                .get("toolUseResult")
                .and_then(|r| r.get("resolvedModel"))
                .and_then(Value::as_str);

            for item in items {
                if item.get("type").and_then(Value::as_str) != Some("tool_result") {
                    continue;
                }
                let Some(use_id) = item.get("tool_use_id").and_then(Value::as_str) else {
                    continue;
                };
                let is_err = item
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                if let Some(t_idx) = queues.claude_tool_by_id.remove(use_id)
                    && let Some(tool) = data.tools.get_mut(t_idx)
                {
                    tool.status = if is_err {
                        ToolStatus::Error
                    } else {
                        ToolStatus::Completed
                    };
                    tool.end_ms = ts_ms;
                }

                if is_err && let Some(srv) = queues.claude_mcp_by_id.remove(use_id) {
                    push_unique(&mut data.mcp_errors, &srv);
                }

                if let Some(a_idx) = queues.claude_agent_by_id.remove(use_id)
                    && let Some(agent) = data.agents.get_mut(a_idx)
                {
                    agent.status = AgentStatus::Completed;
                    agent.end_ms = ts_ms;
                    if let Some(rm) = resolved_model {
                        agent.model = Some(rm.to_owned());
                    }
                }
                if let Some(ot_idx) = queues.claude_open_by_id.remove(use_id)
                    && let Some(task) = data.open_tasks.get_mut(ot_idx)
                {
                    task.start_ms = -1;
                }
            }
            data.open_tasks.retain(|t| t.start_ms >= 0);
        }
        return;
    }

    if rec_type == "assistant" {
        if let Some(ts) = ts_ms {
            data.last_assistant_response_ms = Some(ts);
        }
        if let Some(adv) = record.get("advisorModel").and_then(Value::as_str)
            && !adv.trim().is_empty()
        {
            data.advisor_model = Some(adv.trim().to_owned());
        }
        let Some(msg) = record.get("message") else {
            return;
        };
        if let Some(model) = msg.get("model").and_then(Value::as_str)
            && !model.trim().is_empty()
        {
            data.last_assistant_model = Some(model.trim().to_owned());
        }

        if let Some(usage) = msg.get("usage") {
            let in_tok = usage
                .get("input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let out_tok = usage
                .get("output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cc_tok = usage
                .get("cache_creation_input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cr_tok = usage
                .get("cache_read_input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);

            if in_tok > 0 || out_tok > 0 || cc_tok > 0 || cr_tok > 0 {
                tok.has_any_tokens = true;
                tok.has_turn_tokens = true;
                tok.session_tokens.input_tokens =
                    tok.session_tokens.input_tokens.saturating_add(in_tok);
                tok.session_tokens.output_tokens =
                    tok.session_tokens.output_tokens.saturating_add(out_tok);
                tok.session_tokens.cache_creation_tokens = tok
                    .session_tokens
                    .cache_creation_tokens
                    .saturating_add(cc_tok);
                tok.session_tokens.cache_read_tokens =
                    tok.session_tokens.cache_read_tokens.saturating_add(cr_tok);

                tok.turn_tokens.input_tokens = tok.turn_tokens.input_tokens.saturating_add(in_tok);
                tok.turn_tokens.output_tokens =
                    tok.turn_tokens.output_tokens.saturating_add(out_tok);
                tok.turn_tokens.cache_creation_tokens =
                    tok.turn_tokens.cache_creation_tokens.saturating_add(cc_tok);
                tok.turn_tokens.cache_read_tokens =
                    tok.turn_tokens.cache_read_tokens.saturating_add(cr_tok);

                let ctx = in_tok.saturating_add(cc_tok).saturating_add(cr_tok);
                if ctx > 0 {
                    data.context_tokens = Some(ctx);
                }
            }
        }

        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            let start_ms = ts_ms.unwrap_or(0);
            for block in blocks {
                if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let empty_map = serde_json::Map::new();
                let input = block
                    .get("input")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty_map);

                if name == "TodoWrite" {
                    if let Some(todos_arr) = input.get("todos").and_then(Value::as_array) {
                        data.todos = todos_arr
                            .iter()
                            .filter_map(|td| {
                                let c = td.get("content").and_then(Value::as_str)?.trim();
                                if c.is_empty() {
                                    return None;
                                }
                                let st = match td.get("status").and_then(Value::as_str) {
                                    Some("completed" | "done") => TodoStatus::Completed,
                                    Some("in_progress") => TodoStatus::InProgress,
                                    _ => TodoStatus::Pending,
                                };
                                Some(TodoItem {
                                    content: c.to_owned(),
                                    status: st,
                                })
                            })
                            .collect();
                    }
                    continue;
                }

                if name == "Task" || name == "Agent" {
                    let sub_type = input
                        .get("subagent_type")
                        .and_then(Value::as_str)
                        .unwrap_or("agent");
                    let desc = input
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let model = input
                        .get("model")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let a_idx = data.agents.len();
                    data.agents.push(AgentEntry {
                        id: id.clone(),
                        agent_type: sub_type.to_owned(),
                        model,
                        description: desc,
                        status: AgentStatus::Running,
                        start_ms,
                        end_ms: None,
                        agent_id: None,
                        effort: None,
                    });
                    let ot_idx = data.open_tasks.len();
                    data.open_tasks.push(OpenTask {
                        kind: OpenTaskKind::Agent,
                        start_ms,
                    });
                    if !id.is_empty() {
                        queues.claude_agent_by_id.insert(id.clone(), a_idx);
                        queues.claude_open_by_id.insert(id, ot_idx);
                    }
                    continue;
                }

                if name == "Skill"
                    && let Some(sk) = input.get("skill").and_then(Value::as_str)
                {
                    push_unique(&mut data.skills, sk);
                }

                if let Some(srv) = extract_mcp_server(name, input) {
                    push_unique(&mut data.mcp_servers, &srv);
                    if !id.is_empty() {
                        queues.claude_mcp_by_id.insert(id.clone(), srv);
                    }
                }

                let target = extract_tool_target(name, input);
                let t_idx = data.tools.len();
                data.tools.push(ToolEntry {
                    id: id.clone(),
                    name: name.to_owned(),
                    target,
                    status: ToolStatus::Running,
                    start_ms,
                    end_ms: None,
                });
                if !id.is_empty() {
                    queues.claude_tool_by_id.insert(id, t_idx);
                }
            }
        }
    }
}

fn extract_mcp_server(name: &str, args: &serde_json::Map<String, Value>) -> Option<String> {
    if matches!(name, "call_mcp_tool" | "list_resources" | "read_resource")
        && let Some(srv) = args.get("ServerName").and_then(Value::as_str)
        && !srv.trim().is_empty()
    {
        return Some(srv.trim().to_owned());
    }
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
        && !server.is_empty()
        && !tool.is_empty()
    {
        return Some(server.to_owned());
    }
    None
}

fn extract_tool_target(name: &str, args: &serde_json::Map<String, Value>) -> Option<String> {
    let candidate = match name {
        "read_file" | "write_file" | "edit_file" => args.get("Path").and_then(Value::as_str),
        "run_command" => args
            .get("CommandLine")
            .or_else(|| args.get("toolSummary"))
            .and_then(Value::as_str),
        "search_web" => args.get("query").and_then(Value::as_str),
        "call_mcp_tool" => args.get("ToolName").and_then(Value::as_str),
        "Read" | "Edit" | "Write" | "MultiEdit" => args.get("file_path").and_then(Value::as_str),
        "Bash" => args.get("command").and_then(Value::as_str),
        "Grep" | "Glob" => args
            .get("pattern")
            .or_else(|| args.get("path"))
            .and_then(Value::as_str),
        "Skill" => args.get("skill").and_then(Value::as_str),
        _ => None,
    }?;
    let cleaned = sanitize_display_text(candidate).trim().to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn extract_skill_from_path(path_str: &str) -> Option<String> {
    let norm = path_str.replace('\\', "/");
    let suffix = norm.strip_suffix("/SKILL.md")?;
    let (_, skill_name) = suffix.rsplit_once("/skills/")?;
    let trimmed = skill_name.trim_matches('/');
    (!trimmed.is_empty() && !trimmed.contains('/')).then(|| trimmed.to_owned())
}

fn extract_conversation_id(content: &str) -> Option<String> {
    if let Some(idx) = content.find("conversationId") {
        let tail = &content[idx + "conversationId".len()..];
        for token in tail.split(|c: char| !c.is_ascii_hexdigit() && c != '-') {
            if token.len() >= 16 && token.contains('-') {
                return Some(token.to_owned());
            }
        }
    }
    None
}

fn extract_completed_at_ms(content: &str) -> Option<i64> {
    for line in content.lines().take(4) {
        if let Some(rest) = line.strip_prefix("Completed At:") {
            return parse_iso_ms(rest.trim());
        }
    }
    None
}

fn parse_iso_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn push_unique(vec: &mut Vec<String>, item: &str) {
    let cleaned = sanitize_display_text(item).trim().to_owned();
    if !cleaned.is_empty() && !vec.iter().any(|existing| existing == &cleaned) {
        vec.push(cleaned);
    }
}

fn populate_subagent_efforts(main_transcript: &Path, agents: &mut [AgentEntry]) {
    // Antigravity stores transcripts under <brain>/<conv_id>/.system_generated/logs/transcript.jsonl
    let brain_root: Option<PathBuf> = main_transcript
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf);

    for agent in agents {
        if agent.effort.is_some() {
            continue;
        }
        let Some(cid) = &agent.agent_id else {
            continue;
        };
        let Some(root) = &brain_root else {
            continue;
        };
        let sub_path = root
            .join(cid)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let Ok(file) = File::open(sub_path) else {
            continue;
        };
        let reader = BufReader::new(file);
        for line_res in reader.lines().take(25) {
            let Ok(line) = line_res else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(model) = val.get("model").and_then(Value::as_str) {
                if agent.model.is_none() {
                    agent.model = Some(model.to_owned());
                }
                if let Some(eff) = infer_effort_suffix(model) {
                    agent.effort = Some(eff);
                    break;
                }
            }
        }
    }
}

fn infer_effort_suffix(model_id: &str) -> Option<String> {
    let lower = model_id.to_lowercase();
    for suffix in ["xhigh", "high", "medium", "low", "max"] {
        if lower.ends_with(&format!("-{suffix}")) {
            return Some(suffix.to_owned());
        }
    }
    None
}
