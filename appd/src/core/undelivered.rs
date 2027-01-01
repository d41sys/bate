//! What was given up after its tries to reach a chat, as Today shows it, with why in plain words.

use super::*;
use crate::store::OutboxRow;

impl Core {
    /// The deliveries that were given up and those the person is having tried again, newest first.
    pub(super) fn undelivered(
        &self,
        routines: &HashMap<(String, String), Routine>,
    ) -> Result<Vec<Value>, Refusal> {
        let mut out = Vec::new();
        for row in self.store.undelivered().map_err(internal)? {
            let chats = self.store.chats(&row.bot, &row.kind).map_err(internal)?;
            let chat = chats.into_iter().find(|(chat, _)| *chat == row.chat);
            let name = |text: String| proto::reveal::mark_plain(&text);
            let file =
                (row.file.as_ref()).map(|f| chat_files::shown_name(&f.path.to_string_lossy()));
            let mut why = plain_why(&row);
            if row.pieces_sent > 0 {
                why += " The start of the message is in the chat: Try again sends only the rest.";
            }
            let routine = routines.get(&(row.bot.clone(), row.routine_id.clone()));
            out.push(json!({
                "id": row.id,
                "bot": row.bot,
                "channel": row.kind,
                "chatName": chat.map(|(_, n)| name(n)).filter(|n| !n.is_empty()),
                "routine": row.routine_id,
                "name": routine.map(|r| &r.name),
                "file": file,
                "why": why,
                "atMs": row.created_at,
                "sending": !row.dead_lettered,
            }));
        }
        Ok(out)
    }

    /// Gives `id` up at once: no try can send it as things stand.
    pub(super) fn give_up_delivery(&mut self, id: i64, why: &str) {
        match self.store.dead_letter_outbox(id, why) {
            Ok(()) => self.undelivered_changed(),
            Err(e) => log!("delivery outbox {id} not updated: {e}"),
        }
    }

    /// A delivery is in the outbox: it goes when it is its turn. `made_room`: one that was given
    /// up went for it.
    pub(super) fn delivery_stored(&mut self, made_room: bool) {
        if made_room {
            self.undelivered_changed();
        }
        self.outbox_due = 0;
        let _ = self.run_due_outbox();
    }

    pub(super) fn undelivered_changed(&mut self) {
        self.broadcast(&json!({"type": "outbox_changed"}));
    }
}

/// The last error of `row` for the person: what `channels` and `run_due_outbox` are known to say
/// in plain words with what helps, anything else as it came, hidden characters marked.
fn plain_why(row: &OutboxRow) -> String {
    let app = match row.kind.as_str() {
        "telegram" => "Telegram",
        "discord" => "Discord",
        "slack" => "Slack",
        "imessage" => "Messages",
        other => other,
    };
    let raw = row.last_error.trim();
    let any = |words: &[&str]| words.iter().any(|w| raw.contains(w));
    match raw {
        "chat is no longer paired" if row.file.as_ref().is_some_and(|f| f.group) => {
            return format!("The bot no longer answers in groups on {app}.");
        }
        "chat is no longer paired" => {
            return "This chat is no longer paired. Pair it again in the bot's Channels first."
                .into();
        }
        "channel token is missing" => {
            return format!(
                "{app} is no longer connected. Connect it again in the bot's Channels first."
            );
        }
        _ => {}
    }
    let lost = || {
        format!(
            "{app} did not answer, so it may have arrived. Look in the chat before you try again."
        )
    };
    if raw.starts_with("no answer") {
        return lost();
    }
    if raw.starts_with("no connection") {
        return format!("{app} could not be reached. Is this Mac online?");
    }
    // What `channels::answer_classed` says: `refused (403 Forbidden): <the chat app's words>`.
    let refused = raw
        .strip_prefix("refused (")
        .and_then(|r| r.split_once(')'));
    let Some((status, said)) = refused else {
        // The reasons of `outgoing` start with "it", the file.
        let said = match (raw.strip_prefix("it "), row.file.is_some()) {
            (Some(rest), true) => format!("The file could not be sent: it {rest}"),
            _ => raw.to_owned(),
        };
        return sentence(&said);
    };
    let status = status.split(' ').next().unwrap_or_default();
    let said = said.trim_start_matches(':').trim();
    let token = [
        "invalid_auth",
        "not_authed",
        "token_revoked",
        "token_expired",
        "account_inactive",
    ];
    // Telegram answers 404 and no more for a token it does not know.
    if status == "401" || any(&token) || (row.kind == "telegram" && status == "404") {
        return format!(
            "{app} no longer accepts the bot's token. Save a new one in the bot's Channels first."
        );
    }
    // A time-out on the way, or a yes that could not be read.
    let unread = status.starts_with('2') && said.is_empty();
    if unread || matches!(status, "408" | "504") || any(&["request_timeout"]) {
        return lost();
    }
    if any(&["blocked by the user"]) {
        return format!("The bot is blocked in this chat. Unblock it in {app} first.");
    }
    if any(&["chat not found", "channel_not_found", "Unknown Channel"]) {
        return format!("{app} does not find this chat any more.");
    }
    if status == "429" || any(&["ratelimited"]) {
        return format!("{app} asked to wait: too many messages at once. Try again in a while.");
    }
    if status.starts_with('5') || any(&["internal_error", "fatal_error", "service_unavailable"]) {
        return format!("{app} had a problem of its own. Try again later.");
    }
    match said {
        "" => format!("{app} refused it."),
        said => sentence(&format!("{app} refused it: {said}")),
    }
}

/// `text` from a capital to a full stop.
fn sentence(text: &str) -> String {
    let text = proto::reveal::mark_plain(text);
    let mut rest = text.chars();
    let Some(first) = rest.next() else {
        return "No reason was given.".into();
    };
    let stop = if text.ends_with(['.', '!', '?', '…']) {
        ""
    } else {
        "."
    };
    format!("{}{}{stop}", first.to_uppercase(), rest.as_str())
}
