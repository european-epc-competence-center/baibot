//! A directory scripts in this pod can drop a file into, to make the bot answer in a room.
//!
//! The bot does not run the scripts. A `*.trigger` file carries a room id and a prompt.
//! The first thing done with it is a membership check: the model is asked only when
//! the bot has joined that room. The reply is posted there. An empty reply is not posted.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mxlink::MessageResponseType;
use mxlink::matrix_sdk::Room;
use mxlink::matrix_sdk::RoomState;
use mxlink::matrix_sdk::ruma::{OwnedRoomId, RoomId};

use crate::Bot;
use crate::agent::provider::{
    TextGenerationParams, TextGenerationPromptVariables, TextGenerationResult,
};
use crate::agent::utils::{AgentForPurposeDeterminationError, get_effective_agent_for_purpose};
use crate::agent::{AgentPurpose, ControllerTrait};
use crate::conversation::llm::{Author, Conversation, Message, MessageContent};
use crate::entity::RoomConfigContext;

const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Largest trigger file that will be read.
const MAX_BYTES: u64 = 64 * 1024;

/// Watches `trigger.dir` until the process exits. Does nothing when it is unset.
pub(crate) fn spawn(bot: Bot) {
    let Some(dir) = bot.trigger_dir().map(Path::to_path_buf) else {
        tracing::debug!("Trigger directory is unset");
        return;
    };

    tokio::spawn(async move {
        tracing::info!(dir = %dir.display(), "Watching for trigger files");
        let mut reported_read_error = false;
        // Files left in place because the bot is not a member yet. Warned once.
        let mut waiting_for_membership: HashSet<PathBuf> = HashSet::new();

        loop {
            match list_triggers(&dir) {
                Ok(paths) => {
                    reported_read_error = false;
                    waiting_for_membership
                        .retain(|path| paths.iter().any(|candidate| candidate == path));
                    for path in paths {
                        match handle_file(&bot, &path).await {
                            Ok(Outcome::Done) => {
                                waiting_for_membership.remove(&path);
                            }
                            Ok(Outcome::NotMember { room_id }) => {
                                if waiting_for_membership.insert(path.clone()) {
                                    tracing::warn!(
                                        path = %path.display(),
                                        room_id = %room_id,
                                        "Bot is not a member of the trigger room"
                                    );
                                }
                            }
                            Err(err) => {
                                waiting_for_membership.remove(&path);
                                tracing::warn!(path = %path.display(), "{err:#}");
                            }
                        }
                    }
                }
                Err(err) => {
                    if !reported_read_error {
                        tracing::warn!(dir = %dir.display(), "{err}");
                        reported_read_error = true;
                    }
                }
            }

            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
}

fn list_triggers(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();

    for entry in std::fs::read_dir(dir).map_err(|err| format!("failed to read directory: {err}"))? {
        let path = entry
            .map_err(|err| format!("failed to read a directory entry: {err}"))?
            .path();
        if is_trigger_file(&path) {
            paths.push(path);
        }
    }

    paths.sort();
    Ok(paths)
}

fn is_trigger_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };

    path.is_file() && !name.starts_with('.') && name.ends_with(".trigger")
}

enum Outcome {
    Done,
    /// The file is left in place. Nothing else is done for it until the bot has joined.
    NotMember {
        room_id: OwnedRoomId,
    },
}

async fn handle_file(bot: &Bot, path: &Path) -> anyhow::Result<Outcome> {
    let request = match read_request(path) {
        Ok(request) => request,
        Err(err) => {
            let _ = std::fs::remove_file(path);
            return Err(anyhow::anyhow!(err));
        }
    };

    // Membership is the gate. The model is not called for a room the bot has not joined.
    let Some(room) = joined_room(bot, &request.room_id) else {
        return Ok(Outcome::NotMember {
            room_id: request.room_id,
        });
    };

    // Drop the file before the model call, so a slow reply cannot be posted twice.
    std::fs::remove_file(path)
        .map_err(|err| anyhow::anyhow!("failed to remove trigger file: {err}"))?;

    let reply = reply(bot, &room, &request.prompt).await?;
    let reply = reply.trim();
    if reply.is_empty() {
        tracing::debug!(room_id = %room.room_id(), "Trigger produced an empty reply");
        return Ok(Outcome::Done);
    }

    let room_id = room.room_id().to_string();
    let sent = bot
        .messaging()
        .send_text_markdown_no_fail(&room, reply.to_owned(), MessageResponseType::InRoom)
        .await;
    if sent.is_none() {
        return Err(anyhow::anyhow!("failed to send the reply to {room_id}"));
    }

    tracing::info!(room_id, "Posted a trigger reply");
    Ok(Outcome::Done)
}

struct Request {
    room_id: OwnedRoomId,
    prompt: String,
}

fn read_request(path: &Path) -> Result<Request, String> {
    let len = std::fs::metadata(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?
        .len();
    if len > MAX_BYTES {
        return Err(format!(
            "{} is larger than {MAX_BYTES} bytes",
            path.display()
        ));
    }

    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    parse_request(&text)
}

/// First line is the room id. The remainder is the prompt for the model.
fn parse_request(text: &str) -> Result<Request, String> {
    let text = text.trim().trim_start_matches('\u{feff}').replace('\r', "");
    if text.is_empty() {
        return Err("trigger file is empty".to_owned());
    }

    let Some((room, prompt)) = text.split_once('\n') else {
        return Err("expected a room id on the first line and the prompt after it".to_owned());
    };

    let room = room.trim();
    let prompt = prompt.trim();
    if room.is_empty() || prompt.is_empty() {
        return Err("expected a room id on the first line and the prompt after it".to_owned());
    }

    let room_id =
        <OwnedRoomId>::try_from(room).map_err(|_| format!("\"{room}\" is not a room id"))?;

    Ok(Request {
        room_id,
        prompt: prompt.to_owned(),
    })
}

/// Local membership only. No server lookup, and no alias resolution.
fn joined_room(bot: &Bot, room_id: &RoomId) -> Option<Room> {
    match bot.matrix_link().client().get_room(room_id) {
        Some(room) if room.state() == RoomState::Joined => Some(room),
        _ => None,
    }
}

async fn reply(bot: &Bot, room: &Room, prompt: &str) -> anyhow::Result<String> {
    let global_config = bot
        .global_config()
        .await
        .map_err(|err| anyhow::anyhow!("failed to load global configuration: {err}"))?;
    let room_config = bot
        .room_config_manager()
        .lock()
        .await
        .get_or_create_for_room(room)
        .await?;
    let room_config_context = RoomConfigContext::new(global_config, room_config);

    let agent = match get_effective_agent_for_purpose(
        bot.agent_manager(),
        &room_config_context,
        AgentPurpose::TextGeneration,
    )
    .await
    {
        Ok(info) => info.instance,
        Err(err) => {
            return Err(anyhow::anyhow!(
                "room {} has no usable text-generation agent: {}",
                room.room_id(),
                agent_error(err)
            ));
        }
    };

    let now = chrono::Utc::now();
    let conversation = Conversation {
        messages: vec![Message {
            author: Author::User,
            sender_id: None,
            timestamp: now,
            content: MessageContent::Text(prompt.to_owned()),
        }],
    };

    let controller = agent.controller();
    let model_id = controller
        .text_generation_model_id()
        .unwrap_or_else(|| "unknown-model".to_owned());
    let params = TextGenerationParams {
        context_management_enabled: room_config_context
            .text_generation_context_management_enabled(),
        prompt_override: room_config_context.text_generation_prompt_override(),
        temperature_override: room_config_context.text_generation_temperature_override(),
        prompt_variables: TextGenerationPromptVariables::new(bot.name(), &model_id, now, Some(now)),
        ..TextGenerationParams::default()
    };

    let result = controller.generate_text(conversation, params).await?;
    Ok(match result {
        TextGenerationResult::Final { text } => text,
        TextGenerationResult::ToolCalls { text, .. } => text.unwrap_or_default(),
    })
}

fn agent_error(err: AgentForPurposeDeterminationError) -> String {
    match err {
        AgentForPurposeDeterminationError::NoneConfigured => "none is configured".to_owned(),
        AgentForPurposeDeterminationError::ConfiguredButMissing(id) => {
            format!("{} is not available", id.as_string())
        }
        AgentForPurposeDeterminationError::ConfiguredButLacksSupport(id) => {
            format!("{} does not support text generation", id.as_string())
        }
        AgentForPurposeDeterminationError::Unknown(err) => err,
    }
}
