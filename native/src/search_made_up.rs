//! A made-up world with much to search in: conversations of four bots over two years, one of them
//! archived and one with more than a page of hits, and a few notes. It answers `search` and
//! `search_memory` by the service's rules, and refuses what has "offline" in it. Nothing here is
//! the service.

use crate::app::picture_now;
use crate::fixture::{Data, Fixture, Reply, numbered, talks_of};
use crate::nav;
use proto::fold::fold;
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// A bot's conversation: its id, its title, how long ago it was, and what was said in turn.
type Talk = (
    &'static str,
    &'static str,
    &'static str,
    i64,
    &'static [&'static str],
);

const TALKS: [Talk; 7] = [
    (
        "b1",
        "c-b1-graft",
        "Grafting the old apple trees",
        2 * HOUR,
        &[
            "Which of the old trees in the orchard can still be grafted?",
            "The three by the wall. Their wood is sound, and the orchard keeps them out of the wind. The two at the gate are hollow.",
            "And when is the best week for it?",
            "Late in March, when the buds swell. Graft the orchard from the south side, so that the last trees are still asleep when you reach them.",
            "Put the dates for the orchard in the calendar.",
            "Done: four mornings in the last week of March, one for each row of the orchard.",
        ],
    ),
    (
        "b2",
        "c-b2-sensors",
        "Soil sensors, first readings",
        DAY + 3 * HOUR,
        &[
            "Read the sensors in the orchard and tell me which row is driest.",
            "Row four. It holds 11% where the rest of the orchard holds 18%, and it has lost water for six days without a break.",
        ],
    ),
    (
        "b4",
        "c-b4-market",
        "Saturday market, what to bring",
        9 * DAY,
        &[
            "How many crates from the orchard can we sell on Saturday?",
            "Twelve, if the weather holds. Last year the stall sold ten by noon and turned people away after that.",
        ],
    ),
    (
        "b1",
        "c-b1-coffee",
        "Quán cà phê trong vườn",
        26 * DAY,
        &[
            "Mình muốn mở một quán cà phê nhỏ trong vườn, bắt đầu từ đâu?",
            "Bắt đầu từ chỗ ngồi: cà phê ngon mà không có bóng mát thì khách không ở lại. Hàng mận phía tây là chỗ tốt nhất.",
        ],
    ),
    (
        "b6",
        "c-b6-report",
        "",
        70 * DAY,
        &[
            "Write the yearly report about the orchard in one page.",
            "Here it is. The orchard gave 3.4 tonnes, a third more than the year before.",
        ],
    ),
    (
        "b1",
        "c-b1-old",
        "Last year's harvest",
        400 * DAY,
        &[
            "What did the orchard give last year?",
            "2.6 tonnes in all, most of it apples. The frost in April took the early pears.",
        ],
    ),
    ("b2", "c-b2-log", "Watering log", 500 * DAY, &[]),
];

/// A note: whose, its name, its text and how long ago it changed.
const NOTES: [(&str, &str, &str, i64); 4] = [
    (
        "b1",
        "orchard-rows.md",
        "The orchard has four rows. Row four is the dry one and gets water first.",
        3 * HOUR,
    ),
    (
        "b1",
        "people.md",
        "Ask at the gate for the key of the orchard shed.",
        12 * DAY,
    ),
    (
        "p1",
        "picking.md",
        "Pick the orchard from the south wall on, never after rain.",
        40 * DAY,
    ),
    (
        "b4",
        "market.md",
        "The stall at the market opens at eight. Bring change.",
        90 * DAY,
    ),
];

/// The service answers from a world like that.
pub fn install(service: &Fixture) {
    service.change(fill);
    service.answer_with("search", search);
    service.answer_with("search_memory", notes);
    service.answer_with("list_memory", |_, request| {
        let notes: Vec<Value> = (NOTES.iter())
            .filter(|n| whose(request) == n.0)
            .map(|(_, name, text, ago)| {
                json!({"name": name, "bytes": text.len(), "modifiedMs": picture_now() - ago,
                    "first": crate::memory::first_line(text)})
            })
            .collect();
        json!({"notes": notes})
    });
    service.answer_with("read_memory", |_, request| {
        let note = (NOTES.iter()).find(|n| whose(request) == n.0 && request["name"] == n.1);
        json!({"text": note.map_or("", |n| n.2)})
    });
}

fn whose(request: &Value) -> &str {
    let named = |name: &str| request[name].as_str();
    named("projectId").or(named("bot")).unwrap_or_default()
}

fn fill(data: &mut Data) {
    for (bot, id, title, ago, said) in TALKS {
        let at = picture_now() - ago;
        let mut entries = Vec::new();
        for (n, pair) in said.chunks(2).enumerate() {
            let nonce = format!("{id}-{n}");
            entries.push(json!({"type": "prompt", "nonce": nonce, "text": pair[0]}));
            entries.push(json!({"type": "turn_start", "nonce": nonce}));
            entries.push(json!({"type": "text", "delta": pair.get(1)}));
            entries.push(json!({"type": "turn_end", "reason": "done"}));
        }
        if said.is_empty() {
            entries.extend((1..=230).map(|n| {
                json!({"type": "prompt", "nonce": format!("{id}-{n}"),
                    "text": format!("Day {n}: {} litres in the orchard.", 40 + n * 7 % 60)})
            }));
        }
        data.older.insert(id.to_owned(), numbered(entries, at));
        let talks = talks_of(data, bot, picture_now());
        talks.retain(|t| t["id"] != id);
        talks.push(json!({"id": id, "bot": bot, "createdAt": at, "touchedAt": at,
            "title": title, "name": "", "pinned": false, "archived": id == "c-b1-old", "busy": false}));
    }
}

fn refused() -> Reply {
    Reply::refused("internal", "The search index could not be read.")
}

/// Whether `bot` is where the request looks.
fn here(data: &Data, request: &Value, bot: &str) -> bool {
    let project =
        |id: &Value| (data.bots.iter()).any(|b| b["id"] == bot && b["project"]["id"] == *id);
    (request["bot"].is_null() || request["bot"] == bot)
        && (request["projectId"].is_null() || project(&request["projectId"]))
}

fn has(text: &str, needles: &[String]) -> bool {
    let text = fold(text);
    !needles.is_empty() && needles.iter().all(|n| text.contains(n.as_str()))
}

pub fn search(data: &mut Data, request: &Value) -> Reply {
    let words = request["text"].as_str().unwrap_or_default();
    if words.contains("offline") {
        return refused();
    }
    let needles = nav::needles(words);
    let since = request["since"].as_i64().unwrap_or(i64::MIN);
    let until = request["until"].as_i64().unwrap_or(i64::MAX);
    let from: Option<(i64, i64)> = (request["next"].as_str())
        .and_then(|next| next.split_once('-'))
        .and_then(|(at, seq)| Some((at.parse().ok()?, seq.parse().ok()?)));
    let mut hits = Vec::new();
    for (bot, talks) in &data.talks {
        for talk in talks.iter().filter(|_| here(data, request, bot)) {
            let id = talk["id"].as_str().unwrap_or_default();
            let archived = talk["archived"] == true;
            if archived && request["archived"] == false
                || request["conversation"].as_str().is_some_and(|c| c != id)
            {
                continue;
            }
            for row in data.older.get(id).into_iter().flatten() {
                let (seq, at) = (row["seq"].as_i64(), row["at"].as_i64());
                let (seq, at) = (seq.unwrap_or(0), at.unwrap_or(0));
                let (kind, text) = match row["entry"]["type"].as_str() {
                    Some("prompt") => ("user", &row["entry"]["text"]),
                    Some("text") => ("reply", &row["entry"]["delta"]),
                    _ => continue,
                };
                let text = text.as_str().unwrap_or_default();
                let chosen = request["kind"].as_str().is_none_or(|k| k == kind);
                let after = from.is_none_or(|from| (at, seq) < from);
                if chosen && after && (since..until).contains(&at) && has(text, &needles) {
                    let sentence = (text.split_inclusive(". "))
                        .find(|s| has(s, &needles[..1]))
                        .unwrap_or(text);
                    hits.push(
                        json!({"bot": bot, "conversation": id, "seq": seq, "atMs": at,
                        "kind": kind, "archived": archived, "title": talk["title"],
                        "snippet": sentence.trim()}),
                    );
                }
            }
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse((h["atMs"].as_i64(), h["seq"].as_i64())));
    let limit = request["limit"].as_u64().unwrap_or(50) as usize;
    let more = hits.len() > limit;
    hits.truncate(limit);
    let last = hits.last().filter(|_| more);
    let next = last.map(|h| format!("{}-{}", h["atMs"], h["seq"]));
    json!({"hits": hits, "next": next}).into()
}

fn notes(data: &mut Data, request: &Value) -> Reply {
    let words = request["text"].as_str().unwrap_or_default();
    if words.contains("offline") {
        return refused();
    }
    let needles = nav::needles(words);
    let hits: Vec<Value> = (NOTES.iter())
        .filter(|(of, ..)| match of.starts_with('p') {
            true => {
                request["bot"].is_null()
                    && (request["projectId"].is_null() || request["projectId"] == *of)
            }
            // Of a project only its own notes, not its bots'.
            false => request["projectId"].is_null() && here(data, request, of),
        })
        .filter(|(_, _, text, _)| has(text, &needles))
        .map(|(of, name, text, ago)| {
            let owner = if of.starts_with('p') {
                "project"
            } else {
                "bot"
            };
            json!({owner: of, "name": name, "modifiedMs": picture_now() - ago, "snippet": text,
                "matchKind": "lexical"})
        })
        .collect();
    json!({"hits": hits}).into()
}
