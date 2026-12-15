//! Freebuff / Manicode CLI chats under `~/.config/manicode/projects/<project>/chats/<id>/`.

use crate::others::OtherChat;
use crate::paths::*;
use crate::providers::{clip, trim_value, Msg};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn manicode_home() -> Option<PathBuf> {
    env_path("FREEBUFF_HOME")
        .or_else(|| env_path("MANICODE_CONFIG_DIR"))
        .or_else(|| config_home().map(|c| c.join("manicode")))
}

/// Folder that holds one directory per project workspace.
pub fn projects_root() -> Option<PathBuf> {
    manicode_home().map(|h| h.join("projects"))
}

fn mtime(p: &Path) -> i64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

/// Parses folder names like `2026-12-12T05-40-29.556Z` into epoch milliseconds.
fn parse_chat_id_ms(id: &str) -> Option<i64> {
    let (date, time_part) = id.split_once('T')?;
    let iso = format!("{date}T{}", time_part.replace('-', ":"));
    chrono::DateTime::parse_from_rfc3339(&iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

pub fn chat_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(root) = projects_root() else { return out };
    for proj in subdirs(&root) {
        for chat_dir in subdirs(&proj.join("chats")) {
            let msg_file = chat_dir.join("chat-messages.json");
            if msg_file.is_file() {
                out.push(msg_file);
            }
        }
    }
    out
}

fn load_recent_projects() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(home) = manicode_home() else { return map };
    let Some(Value::Array(arr)) = read_json(&home.join("recent-projects.json")) else {
        return map;
    };
    for entry in arr {
        if let Some(p) = entry.get("path").and_then(|v| v.as_str()) {
            if let Some(name) = Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()) {
                map.entry(name).or_insert_with(|| p.to_string());
            }
        }
    }
    map
}

fn format_ask_user(block: &Value) -> Option<String> {
    let questions = block.get("questions").and_then(|v| v.as_array())?;
    let answers = block.get("answers").and_then(|v| v.as_array());
    let mut parts = Vec::new();
    for (i, q) in questions.iter().enumerate() {
        let q_text = q
            .get("question")
            .or_else(|| q.get("header"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if q_text.is_empty() {
            continue;
        }
        let ans = answers
            .and_then(|a| a.get(i))
            .and_then(|v| {
                v.as_str()
                    .map(String::from)
                    .or_else(|| v.get("answer").and_then(|x| x.as_str()).map(String::from))
                    .or_else(|| v.get("selectedOption").and_then(|x| x.as_str()).map(String::from))
            })
            .unwrap_or_default();
        if ans.is_empty() {
            parts.push(format!("Question: {q_text}"));
        } else {
            parts.push(format!("Question: {q_text}\nAnswer: {ans}"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

pub fn parse_messages(v: &Value) -> Vec<Msg> {
    let Some(arr) = v.as_array() else { return Vec::new() };
    let mut out = Vec::new();

    for m in arr {
        let variant = m.get("variant").and_then(|x| x.as_str()).unwrap_or("");
        let ts = m.get("timestamp").and_then(|x| x.as_str()).unwrap_or("").to_string();

        if variant == "user" {
            let text = m.get("content").and_then(|x| x.as_str()).unwrap_or("").trim();
            if !text.is_empty() {
                out.push(Msg::new("user", &ts, text.to_string(), "text"));
            }
            continue;
        }

        if variant != "ai" && variant != "assistant" {
            continue;
        }

        if let Some(blocks) = m.get("blocks").and_then(|x| x.as_array()) {
            for b in blocks {
                let kind = b.get("type").and_then(|x| x.as_str()).unwrap_or("");
                match kind {
                    "text" => {
                        let text = b.get("content").and_then(|x| x.as_str()).unwrap_or("");
                        if text.trim().is_empty() {
                            continue;
                        }
                        let is_reasoning = b.get("textType").and_then(|x| x.as_str()) == Some("reasoning");
                        if is_reasoning {
                            out.push(Msg::new("assistant", &ts, clip(text, 6000), "reasoning"));
                        } else {
                            out.push(Msg::new("assistant", &ts, text.to_string(), "text"));
                        }
                    }
                    "tool" => {
                        let name = b
                            .get("toolName")
                            .and_then(|x| x.as_str())
                            .unwrap_or("tool")
                            .to_string();
                        let id = b
                            .get("toolCallId")
                            .and_then(|x| x.as_str())
                            .map(String::from);
                        let mut tool = Msg::new("assistant", &ts, format!("{name}:"), "tool");
                        tool.name = Some(name);
                        tool.id = id.clone();
                        tool.data = b.get("input").map(trim_value);
                        if let Some(output) = b.get("output").and_then(|x| x.as_str()) {
                            if !output.trim().is_empty() {
                                let mut res = Msg::new("assistant", &ts, clip(output, 8000), "result");
                                res.id = id;
                                tool.result = Some(Box::new(res));
                            }
                        }
                        out.push(tool);
                    }
                    "ask-user" => {
                        if let Some(qa) = format_ask_user(b) {
                            out.push(Msg::new("assistant", &ts, qa, "text"));
                        }
                    }
                    _ => {}
                }
            }
        } else {
            let text = m.get("content").and_then(|x| x.as_str()).unwrap_or("").trim();
            if !text.is_empty() {
                out.push(Msg::new("assistant", &ts, text.to_string(), "text"));
            }
        }
    }

    out
}

pub fn messages(path: &Path) -> Vec<Msg> {
    let Some(v) = read_json(path) else { return Vec::new() };
    parse_messages(&v)
}

fn cwd_from_run_state(dir: &Path) -> Option<String> {
    let rs = read_json(&dir.join("run-state.json"))?;
    let fc = rs.get("sessionState").and_then(|s| s.get("fileContext"))?;
    fc.get("projectRoot")
        .or_else(|| fc.get("cwd"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
}

pub fn scan(out: &mut Vec<OtherChat>) {
    let recent_projects = load_recent_projects();
    for p in chat_files() {
        let msgs = messages(&p);
        if msgs.is_empty() {
            continue;
        }
        let dir = p.parent().unwrap_or(&p);
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let project_folder = dir
            .parent()
            .and_then(|c| c.parent())
            .and_then(|proj| proj.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        let meta = read_json(&dir.join("chat-meta.json"));
        let first_prompt = meta
            .as_ref()
            .and_then(|m| m.get("firstPrompt"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let title = fs::read_to_string(dir.join("chat-title.txt"))
            .ok()
            .map(|t| clip(t.trim(), 80))
            .filter(|t| !t.is_empty())
            .or_else(|| first_prompt.as_deref().map(|t| clip(t, 80)))
            .or_else(|| {
                msgs.iter()
                    .find(|m| m.role == "user")
                    .map(|m| clip(m.text.trim(), 80))
            })
            .unwrap_or_else(|| "Chat".into());

        let cwd = cwd_from_run_state(dir)
            .or_else(|| recent_projects.get(&project_folder).cloned())
            .or_else(|| (!project_folder.is_empty()).then_some(project_folder));

        let created_ms = parse_chat_id_ms(&id);
        let last_ms = meta
            .as_ref()
            .and_then(|m| m.get("messagesMtimeMs"))
            .and_then(|v| v.as_f64())
            .map(|ms| ms as i64)
            .filter(|&ms| ms > 0)
            .unwrap_or_else(|| mtime(&p));

        let preview = first_prompt
            .map(|t| clip(&t, 200))
            .or_else(|| msgs.iter().find(|m| m.role == "user").map(|m| clip(m.text.trim(), 200)));

        out.push(OtherChat {
            provider: "freebuff",
            id,
            title,
            cwd,
            created_ms,
            last_ms,
            size: fs::metadata(&p).map(|m| m.len() as i64).unwrap_or(0),
            path: format!("freebuff:{}", p.to_string_lossy()),
            model: None,
            account: None,
            preview,
        });
    }
}

pub fn fingerprint() -> i64 {
    chat_files().into_iter().map(|p| mtime(&p)).max().unwrap_or(0)
}

pub fn deletable(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path.strip_prefix("freebuff:")?);
    let listed = chat_files()
        .into_iter()
        .find(|f| matches!((f.canonicalize(), p.canonicalize()), (Ok(a), Ok(b)) if a == b))?;
    Some(listed.parent().map(Path::to_path_buf).unwrap_or(listed))
}

pub fn real_file(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path.strip_prefix("freebuff:")?);
    p.exists().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_freebuff_user_reasoning_tool_and_text_blocks() {
        let v = serde_json::json!([
            {
                "id": "u1",
                "variant": "user",
                "content": "Check the Cargo config",
                "timestamp": "06:41 AM"
            },
            {
                "id": "a1",
                "variant": "ai",
                "content": "",
                "timestamp": "06:41 AM",
                "blocks": [
                    { "type": "mode-divider", "mode": "DEFAULT" },
                    { "type": "text", "content": "Thinking about Cargo.toml", "textType": "reasoning" },
                    {
                        "type": "tool",
                        "toolCallId": "tc1",
                        "toolName": "read_files",
                        "input": { "paths": ["Cargo.toml"] },
                        "output": "[package]\nname = \"chatvault\""
                    },
                    { "type": "text", "content": "Everything looks good.", "textType": "text" }
                ]
            }
        ]);

        let msgs = parse_messages(&v);
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "Check the Cargo config");
        assert_eq!(msgs[1].kind, "reasoning");
        assert_eq!(msgs[1].text, "Thinking about Cargo.toml");
        assert_eq!(msgs[2].kind, "tool");
        assert_eq!(msgs[2].name.as_deref(), Some("read_files"));
        assert_eq!(
            msgs[2].result.as_ref().map(|r| r.text.as_str()),
            Some("[package]\nname = \"chatvault\"")
        );
        assert_eq!(msgs[3].kind, "text");
        assert_eq!(msgs[3].text, "Everything looks good.");
    }

    #[test]
    fn parses_chat_id_timestamp_format() {
        let ms = parse_chat_id_ms("2026-12-12T05-40-29.556Z").expect("valid timestamp");
        assert!(ms > 1_700_000_000_000);
    }
}
