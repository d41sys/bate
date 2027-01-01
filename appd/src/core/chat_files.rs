//! Files a bot sends to the chat its turn came from, or a routine to the chat its reply goes to.
//! See "Files to a chat" in `PROTOCOL.md`.

use super::*;
use crate::channels::files::{FileTo, most_bytes, send_file};
use crate::outgoing;
use crate::store::{NewDelivery, OutboxRow, SentFile};
use proto::tooldefs::SEND_FILE_TARGET;

/// The files one turn may send.
const MOST: u32 = 10;

/// The chat a file goes to.
#[derive(Clone, PartialEq, Eq)]
pub struct Place {
    kind: &'static str,
    chat: String,
    reply_to: Option<String>,
    /// The routine that sends it; empty when it is a chat's own turn.
    routine: String,
    group: bool,
    /// The turn that sends it.
    turn: Option<String>,
    conversation: Option<String>,
}

/// What came of looking at a file: the one to send, or why it is not sent.
pub type Looked = Result<SentFile, String>;

/// The name of the file at `path`, as a chat shows it.
pub(super) fn shown_name(path: &str) -> String {
    let name = path.trim_end_matches('/').rsplit('/').next();
    let name: String = name.unwrap_or_default().chars().take(100).collect();
    proto::reveal::mark_plain(&name)
}

impl Core {
    /// The chat the running turn of `bot` may send a file to.
    fn file_place(&self, bot: &str) -> Option<Place> {
        let r = self.engines.get(bot)?;
        let run = r.routine.as_ref().map(|r| r.routine.clone());
        let place = match r.call.as_ref().map(|c| &c.caller) {
            Some(Caller::Chat {
                kind,
                chat,
                reply_to,
                routine,
                group,
                ..
            }) => Place {
                kind,
                chat: chat.clone(),
                reply_to: reply_to.clone(),
                routine: (routine.as_ref().map(|r| r.routine.clone()))
                    .or(run)
                    .unwrap_or_default(),
                group: *group,
                turn: r.turn_id.clone(),
                conversation: Some(r.conversation.clone()),
            },
            Some(_) => return None,
            None => {
                let routine = run?;
                let (kind, chat) = self.routine_delivery(bot, &routine)?;
                Place {
                    kind,
                    chat,
                    reply_to: None,
                    routine,
                    group: false,
                    turn: r.turn_id.clone(),
                    conversation: Some(r.conversation.clone()),
                }
            }
        };
        // A chat may be let go while its turn runs.
        let there = place.group || self.paired(bot, place.kind, &place.chat);
        (there && place.kind != "imessage").then_some(place)
    }

    /// Whether the person already said that the running turn may send a file: they asked in
    /// their own chat, or they let this routine send files to its chat.
    fn file_allowed(&self, bot: &str) -> bool {
        let Some(place) = self.file_place(bot) else {
            return false;
        };
        let call = self.engines.get(bot).and_then(|r| r.call.as_ref());
        let asked_there = call.is_some_and(|c| {
            matches!(
                &c.caller,
                Caller::Chat {
                    group: false,
                    routine: None,
                    due: None,
                    ..
                }
            )
        });
        if asked_there {
            return true;
        }
        let routines = self.store.routines_without_tokens(bot).unwrap_or_default();
        routines.iter().any(|r| {
            r.deliver_files
                && r.id.as_deref() == Some(&place.routine)
                && r.deliver_channel.as_deref() == Some(place.kind)
                && r.deliver_chat.as_deref() == Some(&place.chat)
        })
    }

    /// What the permissions say of sending a file. A grant covers none: what is asked about is
    /// this file, to this chat.
    pub(super) fn decide_file(&self, bot: &str) -> rusqlite::Result<Option<&'static str>> {
        let level = self
            .store
            .level_for(bot, Kind::Connector, SEND_FILE_TARGET)?;
        Ok(match level {
            Level::Never => Some(DENY),
            // With no chat nothing is sent, which the bot is told: there is nothing to ask.
            _ if self.file_place(bot).is_none() => Some(APPROVE),
            _ => self.file_allowed(bot).then_some(APPROVE),
        })
    }

    /// One `send_file` call of a bot, which the permissions allow. The file is read on a thread
    /// of its own.
    pub(super) fn on_send_file(
        &mut self,
        bot: &str,
        args: &serde_json::Map<String, Value>,
        asker: CallAsker,
    ) {
        let asked = args
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let place = if asked.is_empty() {
            Err("`path` must name the file")
        } else if let Some(why) = self.read_only_turn(bot) {
            Err(why)
        } else {
            self.file_place(bot).ok_or(
                "No chat waits for this turn, so there is nowhere to send a file. The person is \
                 in Bate: tell them where the file is.",
            )
        };
        let place = match place {
            Ok(place) => place,
            Err(why) => return self.answer_file(bot, asker, Err(why.to_owned())),
        };
        let Some(r) = self.engines.get_mut(bot) else {
            return;
        };
        r.files += 1;
        let (name, files) = (shown_name(asked), r.files);
        if files > MOST {
            if files == MOST + 1 {
                let text = format!("{name} was not sent: one turn sends at most {MOST} files.");
                self.tell_chat(bot, &place, &text, None);
            }
            let why = format!("Not sent: one turn sends at most {MOST} files.");
            return self.answer_file(bot, asker, Err(why));
        }
        // Their values are then known where a file is searched for them.
        let token = self.secrets_of(bot).and_then(|_| {
            (self
                .store
                .channel(bot, place.kind)
                .map_err(|e| e.to_string()))?
            .ok_or_else(|| "the chat app is not connected any more".to_owned())
        });
        let token = match token {
            Ok(token) => token,
            Err(why) => return self.refuse_file(bot, asker, &place, &name, &why),
        };
        let (folders, asked) = (self.file_folders(bot), asked.to_owned());
        let (bot, tx) = (bot.to_owned(), self.tx.clone());
        thread::spawn(move || {
            let most = most_bytes(place.kind);
            let looked = outgoing::take(&asked, &folders, most).and_then(|file| {
                let (one, other) = channels::slack_tokens(&token);
                if outgoing::holds_secret(&file, &[one, other], &engine_program()) {
                    return Err("it holds a stored secret".into());
                }
                Ok(SentFile {
                    path: file.path,
                    sum: file.sum,
                    group: place.group,
                })
            });
            let _ = tx.send(Msg::FileLooked {
                bot,
                asker,
                place,
                name,
                looked,
            });
        });
    }

    /// The folders a file may be sent from, the one the bot works in first.
    fn file_folders(&self, bot: &str) -> Vec<PathBuf> {
        vec![PathBuf::from(self.work_folder(bot)), paths::bot_dir(bot)]
    }

    pub(super) fn on_file_looked(
        &mut self,
        bot: &str,
        asker: CallAsker,
        place: Place,
        name: &str,
        looked: Looked,
    ) {
        let file = match looked {
            Ok(file) => file,
            Err(why) => return self.refuse_file(bot, asker, &place, name, &why),
        };
        // The turn may have been stopped while the file was read.
        let stopped = self.engines.get(bot).is_none_or(|r| r.aborted);
        if stopped || self.file_place(bot).as_ref() != Some(&place) {
            return self.answer_file(bot, asker, Err("Not sent: the turn was stopped.".into()));
        }
        let result = match self.queue_delivery(bot, &place, "", Some(&file), None) {
            Ok(()) => Ok(format!(
                "{name} is on its way to the chat. If it cannot go there, the chat is told why."
            )),
            Err(e) => Err(format!("Not sent: {e}")),
        };
        self.answer_file(bot, asker, result);
    }

    fn queue_delivery(
        &mut self,
        bot: &str,
        place: &Place,
        text: &str,
        file: Option<&SentFile>,
        note_of: Option<i64>,
    ) -> rusqlite::Result<()> {
        let delivery = NewDelivery {
            bot,
            routine_id: &place.routine,
            kind: place.kind,
            chat: &place.chat,
            reply_to: place.reply_to.as_deref(),
            text,
            file,
            conversation: place.conversation.as_deref(),
            note_of,
        };
        let (_, made_room) = self.store.deliver(&delivery, now_ms())?;
        self.delivery_stored(made_room);
        Ok(())
    }

    /// Says in the chat and to the bot why a file is not sent.
    fn refuse_file(&mut self, bot: &str, asker: CallAsker, place: &Place, name: &str, why: &str) {
        self.tell_chat(bot, place, &format!("{name} was not sent: {why}."), None);
        self.answer_file(
            bot,
            asker,
            Err(format!("Not sent, and the chat was told so: {why}.")),
        );
    }

    /// `note_of`: the delivery of the file `text` says was not sent, if it got as far as that.
    fn tell_chat(&mut self, bot: &str, place: &Place, text: &str, note_of: Option<i64>) {
        // The outbox sends texts to paired chats, which a group is not.
        if place.group {
            return self.say_in_thread(
                bot,
                place.kind,
                &place.chat,
                text,
                place.reply_to.as_deref(),
            );
        }
        let mut text = self.scrub_outbound_for_bot(bot, text).0;
        if let Ok(Some(token)) = self.store.channel(bot, place.kind) {
            text = channels::scrub_token(text, &token);
        }
        if let Err(e) = self.queue_delivery(bot, place, &text, None, note_of) {
            log!("bot {bot}: a note for a chat not stored: {e}");
        }
    }

    fn answer_file(&mut self, bot: &str, asker: CallAsker, result: Result<String, String>) {
        match asker {
            CallAsker::Engine {
                generation,
                request,
            } => {
                if self.engines.get(bot).map(|r| r.generation) != Some(generation) {
                    return;
                }
                let (output, error) = match result {
                    Ok(output) => (Some(output), None),
                    Err(error) => (None, Some(error)),
                };
                let op = Op::SendFileResult {
                    request,
                    output,
                    error,
                };
                if let Err((_, e)) = self.send_op(bot, op, Waiter::Quiet) {
                    log!("bot {bot}: send_file result not sent: {e}");
                }
            }
            CallAsker::Bridge {
                conversation,
                call_id,
                reply,
            } => {
                let _ = self.tx.send(Msg::McpBridgeDone {
                    bot: bot.to_owned(),
                    conversation,
                    call_id,
                    result,
                    reply,
                    window: None,
                });
            }
        }
    }

    /// Whether the outbox may send `row`: its chat is paired, or it is a file for a group and the
    /// bot still answers in groups.
    pub(super) fn may_deliver(
        &self,
        row: &OutboxRow,
        kind: &'static str,
    ) -> rusqlite::Result<bool> {
        if row.file.as_ref().is_some_and(|f| f.group) {
            return self.store.channel_allow_groups(&row.bot, kind);
        }
        let chats = self.store.chats(&row.bot, kind)?;
        Ok(chats.iter().any(|(known, _)| known == &row.chat))
    }

    /// Hands a file of the outbox to a thread, which looks at it again and sends it.
    pub(super) fn deliver_file(&self, row: &OutboxRow, kind: &'static str, token: &str) {
        let Some(SentFile { path, sum, .. }) = row.file.clone() else {
            return;
        };
        let folders = self.file_folders(&row.bot);
        let load = move || {
            let asked = path.to_str().ok_or("its name is not text")?;
            let file = outgoing::take(asked, &folders, most_bytes(kind))?;
            if file.sum != sum {
                return Err("it changed after the bot sent it".into());
            }
            Ok(file)
        };
        let to = FileTo {
            chat: row.chat.clone(),
            reply_to: row.reply_to.clone(),
            nonce: format!("{:x}-{:x}", row.created_at, row.id),
        };
        send_file(row.id, kind, token, to, load, self.tx.clone());
    }

    /// Says in the chat that the file of `row` is given up, and why.
    pub(super) fn file_given_up(&mut self, row: OutboxRow, why: &str) {
        let Some(file) = &row.file else { return };
        let Some(kind) = channels::KINDS.into_iter().find(|k| *k == row.kind) else {
            return;
        };
        let name = shown_name(&file.path.to_string_lossy());
        let place = Place {
            kind,
            group: file.group,
            turn: None,
            conversation: row.conversation,
            chat: row.chat,
            reply_to: row.reply_to,
            routine: row.routine_id,
        };
        let what = match row.unsure || channels::answer_lost(why) {
            true => "may not have arrived",
            false => "was not sent",
        };
        let text = format!("{name} {what}: {why}.");
        self.tell_chat(&row.bot, &place, &text, Some(row.id));
    }
}
