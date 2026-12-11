//! Reads the user's Messages history, `~/Library/Messages/chat.db`, which only a program with
//! Full Disk Access may open. That program is this one: the service must never hold the
//! permission, since every program it starts would inherit it. The file is opened read-only.

use rusqlite::{Connection, OpenFlags, Row, Rows, params};
use std::collections::HashSet;
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const NO_ACCESS: &str = "Bate Helper is not allowed to read Messages. The user must allow it in System Settings > Privacy & Security > Full Disk Access (add Bate Helper with + if it is not listed).";
/// Newest `attributedBody`-only messages a search decodes. Plaintext `m.text` rows are searched
/// across the full table via SQL `LIKE`.
const SCAN: i64 = 20_000;
/// Longest text shown for one message, in characters.
const MAX_TEXT: usize = 1000;

const SELECT_COLS: &str = "SELECT m.ROWID,
        m.date,
        datetime(
            CASE WHEN m.date > 1000000000000 THEN m.date / 1000000000 ELSE m.date END + 978307200,
            'unixepoch',
            'localtime'
        ),
        m.is_from_me,
        h.id,
        c.chat_identifier,
        c.display_name,
        m.text,
        m.attributedBody
 FROM message m
 LEFT JOIN handle h ON h.ROWID = m.handle_id
 LEFT JOIN chat_message_join j ON j.message_id = m.ROWID
 LEFT JOIN chat c ON c.ROWID = j.chat_id";

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn chat_db() -> PathBuf {
    home().join("Library/Messages/chat.db")
}

/// Whether this program has Full Disk Access: it can open the TCC database, which exists on
/// every Mac, and no other permission lets a program do that.
pub fn full_disk_access() -> bool {
    File::open(home().join("Library/Application Support/com.apple.TCC/TCC.db")).is_ok()
}

/// The text of a message's `attributedBody`, a typedstream: the first `NSString` is followed
/// by `+`, the text's length (one byte, or `0x81` and two bytes, or `0x82` and four, little
/// endian) and the UTF-8 text.
fn attributed_text(blob: &[u8]) -> Option<String> {
    const NS_STRING: &[u8] = b"NSString";
    let after = blob.windows(NS_STRING.len()).position(|w| w == NS_STRING)? + NS_STRING.len();
    let plus = after + blob[after..].iter().take(16).position(|b| *b == b'+')?;
    let rest = &blob[plus + 1..];
    let (len, rest) = match *rest.first()? {
        0x81 => (
            u16::from_le_bytes(rest.get(1..3)?.try_into().ok()?) as usize,
            &rest[3..],
        ),
        0x82 => (
            u32::from_le_bytes(rest.get(1..5)?.try_into().ok()?) as usize,
            &rest[5..],
        ),
        n if n < 0x80 => (n as usize, &rest[1..]),
        _ => return None,
    };
    Some(String::from_utf8_lossy(rest.get(..len)?).into_owned())
}

/// What the user wrote, whichever column holds it; an attachment shows as `[attachment]`.
fn text_of(text: Option<String>, body: Option<Vec<u8>>) -> Option<String> {
    let text = text
        .filter(|t| !t.is_empty())
        .or_else(|| attributed_text(&body?))?;
    let text = text.replace('\u{fffc}', "[attachment]");
    let text = text.trim();
    let mut shown: String = text.chars().take(MAX_TEXT).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    (!shown.is_empty()).then_some(shown)
}

/// A parsed Messages handle: an email address, a phone number, or an opaque identifier
/// (such as a group chat id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NormalizedHandle {
    Email(String),
    Phone { digits: String, has_plus: bool },
    Other(String),
}

fn is_phone_punct(c: char) -> bool {
    matches!(c, '+' | '-' | '(' | ')' | '.' | ' ' | '\u{00a0}')
}

/// Normalizes a Messages handle into an email, a phone number (ASCII digits plus whether a
/// leading `+` was present), or a lowercased fallback identifier.
pub fn normalize_handle(raw: &str) -> NormalizedHandle {
    let trimmed = raw.trim();
    if trimmed.contains('@') {
        return NormalizedHandle::Email(trimmed.to_ascii_lowercase());
    }
    if !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || is_phone_punct(c))
    {
        let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
        if digits.len() >= 7 {
            return NormalizedHandle::Phone {
                digits,
                has_plus: trimmed.starts_with('+'),
            };
        }
    }
    NormalizedHandle::Other(trimmed.to_ascii_lowercase())
}

fn strip_other(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, ' ' | '-')).collect()
}

fn phones_match(a: &str, a_plus: bool, b: &str, b_plus: bool) -> bool {
    if a == b {
        return true;
    }
    let (long, long_plus, short, short_plus) = if a.len() >= b.len() {
        (a, a_plus, b, b_plus)
    } else {
        (b, b_plus, a, a_plus)
    };
    short.len() == 10
        && long.len() > 10
        && !short_plus
        && (long_plus || (long.len() == 11 && long.starts_with('1')))
        && long.ends_with(short)
}

/// Whether `query_with` matches `candidate` after phone/email handle normalization.
pub fn handles_match(query_with: &str, candidate: &str) -> bool {
    match (normalize_handle(query_with), normalize_handle(candidate)) {
        (NormalizedHandle::Email(a), NormalizedHandle::Email(b)) => a == b,
        (
            NormalizedHandle::Phone {
                digits: a,
                has_plus: a_plus,
            },
            NormalizedHandle::Phone {
                digits: b,
                has_plus: b_plus,
            },
        ) => phones_match(&a, a_plus, &b, b_plus),
        (NormalizedHandle::Other(a), NormalizedHandle::Other(b)) => {
            !a.is_empty() && strip_other(&a) == strip_other(&b)
        }
        _ => false,
    }
}

/// A `LIKE` pattern (for `LOWER(text)`, `ESCAPE '\'`) that every text holding `query` in any
/// case matches. SQLite's `LOWER` folds only ASCII, so a letter that is not ASCII matches any
/// one character there; the rows it finds are checked again with Unicode case folding.
fn like_candidates(query: &str) -> String {
    query
        .chars()
        .map(|c| match c {
            // Letters other than ASCII ones lowercase to these two: the Kelvin sign to `k`,
            // `İ` to `i` and a dot.
            'k' | 'K' | 'i' | 'I' => "_".to_owned(),
            c if c.is_ascii() => escape_like(&c.to_ascii_lowercase().to_string()),
            _ => "_".to_owned(),
        })
        .collect()
}

/// Escapes SQL `LIKE` wildcards (`%`, `_`) and the escape character (`\`) for `ESCAPE '\'`.
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Matches a row's conversation against `with`: prefers `chat_identifier` (so a group chat
/// does not bleed into a 1-on-1 lookup), falling back to `handle_id` when unjoined.
fn matches_with(with: &str, chat_identifier: Option<&str>, handle_id: Option<&str>) -> bool {
    if let Some(chat_id) = chat_identifier.filter(|s| !s.is_empty()) {
        handles_match(with, chat_id)
    } else {
        handle_id
            .filter(|s| !s.is_empty())
            .is_some_and(|h| handles_match(with, h))
    }
}

struct MessageRow {
    rowid: i64,
    date: i64,
    timestamp: String,
    who: String,
    chat: Option<String>,
    text: String,
}

fn extract_message(
    row: &Row<'_>,
    with: Option<&str>,
    needle: Option<&str>,
) -> Result<Option<MessageRow>, rusqlite::Error> {
    let rowid = row.get::<_, i64>(0)?;
    let handle_id = row.get::<_, Option<String>>(4).ok().flatten();
    let chat_identifier = row.get::<_, Option<String>>(5).ok().flatten();
    if with.is_some_and(|w| !matches_with(w, chat_identifier.as_deref(), handle_id.as_deref())) {
        return Ok(None);
    }
    let Some(text) = text_of(row.get(7).ok().flatten(), row.get(8).ok().flatten()) else {
        return Ok(None);
    };
    if needle.is_some_and(|n| !text.to_lowercase().contains(n)) {
        return Ok(None);
    }
    let date = row.get::<_, Option<i64>>(1).ok().flatten().unwrap_or(0);
    let timestamp = row
        .get::<_, Option<String>>(2)
        .ok()
        .flatten()
        .unwrap_or_default();
    let who = if row.get::<_, i64>(3).unwrap_or(0) != 0 {
        "me".to_owned()
    } else {
        handle_id.unwrap_or_else(|| "unknown".into())
    };
    let display_name = row.get::<_, Option<String>>(6).ok().flatten();
    let chat = display_name.filter(|n| !n.is_empty()).or(chat_identifier);
    Ok(Some(MessageRow {
        rowid,
        date,
        timestamp,
        who,
        chat,
        text,
    }))
}

fn collect_rows(
    rows: &mut Rows<'_>,
    with: Option<&str>,
    needle: Option<&str>,
    limit: usize,
) -> Result<Vec<MessageRow>, String> {
    let failed = |e: rusqlite::Error| format!("Messages' history cannot be read: {e}");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    while out.len() < limit {
        let Some(row) = rows.next().map_err(failed)? else {
            break;
        };
        let Some(msg) = extract_message(row, with, needle).map_err(failed)? else {
            continue;
        };
        if seen.insert(msg.rowid) {
            out.push(msg);
        }
    }
    Ok(out)
}

/// The newest `limit` messages, those with `query` in their text (any case) if given, and of
/// the conversation `with` (a phone number in any common format, an email address, or a chat
/// identifier) if given. One per line, newest first.
pub fn read(
    db: &Path,
    query: Option<&str>,
    with: Option<&str>,
    limit: u32,
) -> Result<String, String> {
    read_with_scan(db, query, with, limit, SCAN)
}

fn read_with_scan(
    db: &Path,
    query: Option<&str>,
    with: Option<&str>,
    limit: u32,
    scan_limit: i64,
) -> Result<String, String> {
    match File::open(db) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(NO_ACCESS.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(format!(
                "There is no Messages history on this Mac: {} does not exist.",
                db.display()
            ));
        }
        Err(e) => return Err(format!("Messages' history cannot be opened: {e}")),
    }
    let failed = |e: rusqlite::Error| format!("Messages' history cannot be read: {e}");
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(failed)?;

    let limit_usize = limit as usize;
    // Dates are nanoseconds since 2001-01-01 (or seconds on pre-macOS-10.13 databases).
    let results = if let Some(q) = query {
        let needle = q.to_lowercase();
        let like_pattern = format!("%{}%", like_candidates(q));

        let mut text_stmt = conn
            .prepare(&format!(
                "{SELECT_COLS} WHERE LOWER(m.text) LIKE ?1 ESCAPE '\\' ORDER BY m.date DESC, m.ROWID DESC"
            ))
            .map_err(failed)?;
        let mut text_rows = text_stmt.query(params![like_pattern]).map_err(failed)?;
        let mut merged = collect_rows(&mut text_rows, with, Some(&needle), limit_usize)?;

        let mut body_stmt = conn
            .prepare(&format!(
                "{SELECT_COLS} WHERE (m.text IS NULL OR m.text = '') AND m.attributedBody IS NOT NULL ORDER BY m.date DESC, m.ROWID DESC LIMIT ?1"
            ))
            .map_err(failed)?;
        let mut body_rows = body_stmt.query(params![scan_limit]).map_err(failed)?;
        let extra = collect_rows(&mut body_rows, with, Some(&needle), limit_usize)?;

        let mut seen: HashSet<i64> = merged.iter().map(|m| m.rowid).collect();
        for msg in extra {
            if seen.insert(msg.rowid) {
                merged.push(msg);
            }
        }
        merged.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.rowid.cmp(&a.rowid)));
        merged.truncate(limit_usize);
        merged
    } else {
        let mut stmt = conn
            .prepare(&format!("{SELECT_COLS} ORDER BY m.date DESC, m.ROWID DESC"))
            .map_err(failed)?;
        let mut rows = stmt.query(params![]).map_err(failed)?;
        collect_rows(&mut rows, with, None, limit_usize)?
    };

    let mut out = String::new();
    for msg in results {
        // A conversation asked for need not be named on each line.
        let chat = msg
            .chat
            .filter(|_| with.is_none())
            .map(|c| format!("[{c}] "))
            .unwrap_or_default();
        out.push_str(&format!(
            "{} {chat}{}: {}\n",
            msg.timestamp,
            msg.who,
            msg.text.replace('\n', "\n  ")
        ));
    }
    Ok(if out.is_empty() {
        "No messages found.".into()
    } else {
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// An `attributedBody` as Messages writes it, around `text` with its length written as `len`.
    fn typedstream(len: &[u8], text: &str) -> Vec<u8> {
        let mut b = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\0\x84\x84\x08NSObject\0\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+".to_vec();
        b.extend(len);
        b.extend(text.as_bytes());
        b.extend(b"\x86\x84\x84\x84\x0cNSDictionary\0\x84\x84\x84\x0bNSDictionary");
        b
    }

    fn blob(text: &str) -> Vec<u8> {
        match text.len() {
            n if n < 0x80 => typedstream(&[n as u8], text),
            n => typedstream(&[&[0x81][..], &(n as u16).to_le_bytes()].concat(), text),
        }
    }

    /// A history of the shape Messages keeps: a text, an `attributedBody` only, a long one, an
    /// attachment, a group, and an older one with another person.
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("helper-chatdb-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
             CREATE TABLE chat(ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, display_name TEXT);
             CREATE TABLE message(ROWID INTEGER PRIMARY KEY, date INTEGER, is_from_me INTEGER,
                                  handle_id INTEGER, text TEXT, attributedBody BLOB);
             CREATE TABLE chat_message_join(chat_id INTEGER, message_id INTEGER);
             INSERT INTO handle VALUES (1, '+4915112345678'), (2, 'anna@example.com');
             INSERT INTO chat VALUES (1, '+4915112345678', ''), (2, 'anna@example.com', ''),
                                     (3, 'chat123', 'Climbing');",
        )
        .unwrap();
        let long = "Ä".repeat(200);
        let rows = [
            (1_i64, 0, 2, Some("old news from Anna"), None, 2),
            (2, 0, 1, Some("Lunch at noon?"), None, 1),
            (3, 1, 1, None, Some(blob("Sounds good, LUNCH it is")), 1),
            (4, 0, 1, None, Some(blob(&long)), 1),
            (5, 0, 1, None, Some(blob("\u{fffc}")), 1),
            (6, 0, 2, Some("see you at the wall"), None, 3),
            (7, 1, 0, Some("line one\nline two"), None, 3),
        ];
        for (id, from_me, handle, text, body, chat) in rows {
            db.execute(
                "INSERT INTO message VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, id * 1_000_000_000 * 3600, from_me, handle, text, body],
            )
            .unwrap();
            db.execute(
                "INSERT INTO chat_message_join VALUES (?1, ?2)",
                params![chat, id],
            )
            .unwrap();
        }
        path
    }

    fn lines(out: &str) -> Vec<&str> {
        out.lines().collect()
    }

    #[test]
    fn the_text_of_an_attributed_body_is_found_whatever_its_length() {
        assert_eq!(attributed_text(&blob("hi")).as_deref(), Some("hi"));
        assert_eq!(
            attributed_text(&blob("grüße 👋")).as_deref(),
            Some("grüße 👋")
        );
        let long = "x".repeat(300);
        assert_eq!(attributed_text(&blob(&long)), Some(long));
        assert_eq!(
            attributed_text(&typedstream(&[0x82, 3, 0, 0, 0], "abc")).as_deref(),
            Some("abc")
        );
        // Not a typedstream, or a cut one: nothing, not a panic.
        assert_eq!(attributed_text(b"plain"), None);
        assert_eq!(attributed_text(&blob("hello")[..70]), None);
    }

    #[test]
    fn the_newest_messages_come_first_from_text_and_attributed_body_alike() {
        let db = fixture("recent");
        let out = read(&db, None, None, 4).unwrap();
        let got = lines(&out);
        // Message 7 spans two lines; the attachment-only message 5 shows as one.
        assert_eq!(got.len(), 5, "{out}");
        assert!(got[0].ends_with("[Climbing] me: line one"), "{out}");
        assert_eq!(got[1], "  line two");
        assert!(
            got[2].ends_with("[Climbing] anna@example.com: see you at the wall"),
            "{out}"
        );
        assert!(
            got[3].ends_with("[+4915112345678] +4915112345678: [attachment]"),
            "{out}"
        );
        assert!(got[4].ends_with(&format!(": {}", "Ä".repeat(200))), "{out}");
        let all = read(&db, None, None, 50).unwrap();
        assert!(all.contains("me: Sounds good, LUNCH it is"), "{all}");
        assert_eq!(lines(&all).len(), 8, "{all}");
        // A long message is cut.
        let cut = text_of(Some("x".repeat(MAX_TEXT + 1)), None).unwrap();
        assert_eq!(cut.chars().count(), MAX_TEXT + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn a_conversation_and_a_search_narrow_it_down() {
        let db = fixture("narrow");
        let with = read(&db, None, Some("+49 151-1234 5678"), 50).unwrap();
        assert_eq!(lines(&with).len(), 4, "{with}");
        assert!(!with.contains("[+49"), "{with}");
        let anna = read(&db, None, Some("ANNA@example.com"), 50).unwrap();
        assert_eq!(lines(&anna).len(), 1, "{anna}");
        // Found in `text` and in `attributedBody`, in any case, only where asked.
        let found = read(&db, Some("lunch"), None, 50).unwrap();
        assert_eq!(lines(&found).len(), 2, "{found}");
        assert!(
            found.contains("Lunch at noon?") && found.contains("Sounds good"),
            "{found}"
        );
        let found = read(&db, Some("lunch"), Some("anna@example.com"), 50).unwrap();
        assert_eq!(found, "No messages found.");
        assert_eq!(
            read(&db, Some("lunch"), None, 1).unwrap().lines().count(),
            1
        );
    }

    #[test]
    fn search_matches_plaintext_and_attributed_messages_regardless_of_unicode_case() {
        let path = fixture("unicode-search");
        let db = Connection::open(&path).unwrap();
        // Plain text is searched in the whole history; the one body to decode is the newest,
        // inside a scan of one. The Kelvin sign (U+212A) lowercases to an ASCII `k`.
        db.execute(
            "INSERT INTO message VALUES (8, 8, 1, 0, 'Meet at the CAFÉ?', NULL),
                                        (9, 9, 1, 0, 'See you at the café.', NULL),
                                        (10, ?2, 1, 0, NULL, ?1),
                                        (11, 11, 1, 0, ?3, NULL)",
            params![
                blob("Leaving the Café now"),
                1_000_000_000_000_000_000_i64,
                "Bring the \u{212A}ey."
            ],
        )
        .unwrap();
        drop(db);

        for query in ["café", "CAFÉ"] {
            let found = read_with_scan(&path, Some(query), None, 10, 1).unwrap();
            assert!(found.contains("Leaving the Café now"), "{found}");
            assert!(found.contains("See you at the café."), "{found}");
            assert!(found.contains("Meet at the CAFÉ?"), "{found}");
            assert_eq!(found.lines().count(), 3, "{found}");
        }
        let found = read(&path, Some("key"), None, 10).unwrap();
        assert!(found.contains("Bring the \u{212A}ey."), "{found}");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_history_is_opened_read_only_and_its_absence_or_refusal_is_told() {
        let db = fixture("guard");
        let before = fs::read(&db).unwrap();
        read(&db, Some("x"), None, 5).unwrap();
        assert_eq!(fs::read(&db).unwrap(), before);
        let none = db.with_file_name("none.db");
        let e = read(&none, None, None, 5).unwrap_err();
        assert!(e.contains("no Messages history"), "{e}");
        // Without Full Disk Access the open fails with a refusal, not a missing file.
        fs::set_permissions(&db, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(read(&db, None, None, 5).unwrap_err(), NO_ACCESS);
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
        let junk = db.with_file_name("junk.db");
        fs::write(&junk, "not a database").unwrap();
        assert!(
            read(&junk, None, None, 5)
                .unwrap_err()
                .contains("cannot be read")
        );
    }

    #[test]
    fn normalize_handle_and_handles_match_cover_e164_national_email_and_non_matches() {
        assert_eq!(
            normalize_handle(" Anna@Example.COM "),
            NormalizedHandle::Email("anna@example.com".into())
        );
        assert_eq!(
            normalize_handle("+1 (415)\u{00a0}555-0199"),
            NormalizedHandle::Phone {
                digits: "14155550199".into(),
                has_plus: true,
            }
        );
        assert_eq!(
            normalize_handle("415.555.0199"),
            NormalizedHandle::Phone {
                digits: "4155550199".into(),
                has_plus: false,
            }
        );
        assert_eq!(
            normalize_handle("chat123"),
            NormalizedHandle::Other("chat123".into())
        );
        assert_eq!(
            normalize_handle("12345"),
            NormalizedHandle::Other("12345".into())
        );

        // US/NANP variations
        assert!(handles_match("+1 (415) 555-0199", "+14155550199"));
        assert!(handles_match("+1 (415) 555-0199", "415-555-0199"));
        assert!(handles_match("415-555-0199", "+14155550199"));
        assert!(handles_match("+1 (415) 555-0199", "14155550199"));
        assert!(handles_match("1-415-555-0199", "415.555.0199"));

        // International E.164 & 10-digit national suffix
        assert!(handles_match("+49 151 12345678", "+4915112345678"));
        assert!(handles_match("+44 20 7946 0958", "20 7946 0958"));

        // Emails & fallback identifiers
        assert!(handles_match("Anna@Example.COM", "anna@example.com"));
        assert!(!handles_match("anna@example.com", "bob@example.com"));
        assert!(handles_match("CHAT-123", "chat 123"));

        // Non-matches: short numbers, differing digits, differing country codes, mixed kinds
        assert!(!handles_match("555-0199", "555-0198"));
        assert!(!handles_match("555-0199", "+1 (415) 555-0199"));
        assert!(!handles_match("+1 (415) 555-0199", "+44 (415) 555-0199"));
        assert!(!handles_match("+1 (415) 555-0199", "212-555-0199"));
        assert!(!handles_match("+41 5555 0199", "+1 415 555 0199"));
        assert!(!handles_match("+14155550199", "anna@example.com"));
        assert!(!handles_match("", ""));
    }

    #[test]
    fn escape_like_escapes_wildcards_and_escape_char() {
        assert_eq!(escape_like("plain"), "plain");
        assert_eq!(escape_like("100%"), r"100\%");
        assert_eq!(escape_like("foo_bar"), r"foo\_bar");
        assert_eq!(escape_like(r"c:\tmp%1_2"), r"c:\\tmp\%1\_2");
    }

    #[test]
    fn hybrid_search_finds_old_text_beyond_scan_escapes_like_dedups_and_normalizes_handles() {
        let dir = std::env::temp_dir().join(format!("helper-chatdb-hybrid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
             CREATE TABLE chat(ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, display_name TEXT);
             CREATE TABLE message(ROWID INTEGER PRIMARY KEY, date INTEGER, is_from_me INTEGER,
                                  handle_id INTEGER, text TEXT, attributedBody BLOB);
             CREATE TABLE chat_message_join(chat_id INTEGER, message_id INTEGER);
             INSERT INTO handle VALUES (1, '+14155550199'), (2, '+12125550100');
             INSERT INTO chat VALUES (1, '+14155550199', ''), (2, '+12125550100', '');",
        )
        .unwrap();

        let rows = [
            (
                1_i64,
                0_i64,
                1_i64,
                Some("budget 100% approved"),
                None,
                Some(1_i64),
            ),
            (2, 0, 1, Some("budget 1000 pending"), None, Some(1)),
            (3, 0, 1, Some("file_name check"), None, Some(1)),
            (4, 0, 1, Some("fileXname check"), None, Some(1)),
            (5, 0, 1, None, Some(blob("noise one")), Some(1)),
            (
                6,
                1,
                1,
                None,
                Some(blob("budget 100% from attributed body")),
                Some(1),
            ),
            (7, 0, 2, None, Some(blob("noise two")), Some(2)),
            (
                8,
                0,
                2,
                None,
                Some(blob("budget 100% from other chat")),
                Some(2),
            ),
            (9, 0, 1, Some("budget 100% unjoined"), None, None),
        ];
        for (id, from_me, handle, text, body, chat) in rows {
            db.execute(
                "INSERT INTO message VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, id * 1_000_000_000 * 3600, from_me, handle, text, body],
            )
            .unwrap();
            if let Some(chat_id) = chat {
                db.execute(
                    "INSERT INTO chat_message_join VALUES (?1, ?2)",
                    params![chat_id, id],
                )
                .unwrap();
            }
        }
        // Duplicate join row for message 1 to verify deduplication by ROWID.
        db.execute("INSERT INTO chat_message_join VALUES (1, 1)", params![])
            .unwrap();
        drop(db);

        // `scan_limit = 3` only covers the 3 newest `attributedBody`-only rows (8, 7, 6);
        // older `m.text` row 1 is still found via SQL LIKE, deduplicated, and sorted newest-first.
        let out =
            read_with_scan(&path, Some("budget 100%"), Some("(415) 555-0199"), 10, 3).unwrap();
        let got = lines(&out);
        assert_eq!(got.len(), 3, "{out}");
        assert!(
            got[0].ends_with("+14155550199: budget 100% unjoined"),
            "{out}"
        );
        assert!(
            got[1].ends_with("me: budget 100% from attributed body"),
            "{out}"
        );
        assert!(
            got[2].ends_with("+14155550199: budget 100% approved"),
            "{out}"
        );

        // `_` wildcard is escaped so `file_name` does not match `fileXname`.
        let underscore =
            read_with_scan(&path, Some("file_name"), Some("415-555-0199"), 10, 3).unwrap();
        let got = lines(&underscore);
        assert_eq!(got.len(), 1, "{underscore}");
        assert!(
            got[0].ends_with("+14155550199: file_name check"),
            "{underscore}"
        );

        // Recent query without search still normalizes `with`.
        let recent = read(&path, None, Some("415-555-0199"), 2).unwrap();
        let got = lines(&recent);
        assert_eq!(got.len(), 2, "{recent}");
        assert!(
            got[0].ends_with("+14155550199: budget 100% unjoined"),
            "{recent}"
        );
        assert!(
            got[1].ends_with("me: budget 100% from attributed body"),
            "{recent}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_text_rows_at_the_top_do_not_starve_readable_messages() {
        let dir =
            std::env::temp_dir().join(format!("helper-chatdb-nontext-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
             CREATE TABLE chat(ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, display_name TEXT);
             CREATE TABLE message(ROWID INTEGER PRIMARY KEY, date INTEGER, is_from_me INTEGER,
                                  handle_id INTEGER, text TEXT, attributedBody BLOB);
             CREATE TABLE chat_message_join(chat_id INTEGER, message_id INTEGER);
             INSERT INTO handle VALUES (1, '+4915112345678');
             INSERT INTO chat VALUES (1, '+4915112345678', '');",
        )
        .unwrap();
        let rows: [(i64, Option<&str>); 5] = [
            (1, Some("first readable")),
            (2, Some("second readable")),
            (3, None),
            (4, Some("")),
            (5, Some("   ")),
        ];
        for (id, text) in rows {
            db.execute(
                "INSERT INTO message VALUES (?1, ?2, 0, 1, ?3, NULL)",
                params![id, id * 1_000_000_000 * 3600, text],
            )
            .unwrap();
            db.execute("INSERT INTO chat_message_join VALUES (1, ?1)", params![id])
                .unwrap();
        }
        let out = read(&path, None, None, 2).unwrap();
        let got = lines(&out);
        assert_eq!(got.len(), 2, "{out}");
        assert!(got[0].ends_with("second readable"), "{out}");
        assert!(got[1].ends_with("first readable"), "{out}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_second_granularity_timestamps_format_correctly() {
        let dir =
            std::env::temp_dir().join(format!("helper-chatdb-legacy-ts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE handle(ROWID INTEGER PRIMARY KEY, id TEXT);
             CREATE TABLE chat(ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, display_name TEXT);
             CREATE TABLE message(ROWID INTEGER PRIMARY KEY, date INTEGER, is_from_me INTEGER,
                                  handle_id INTEGER, text TEXT, attributedBody BLOB);
             CREATE TABLE chat_message_join(chat_id INTEGER, message_id INTEGER);
             INSERT INTO handle VALUES (1, 'anna@example.com');
             INSERT INTO chat VALUES (1, 'anna@example.com', '');",
        )
        .unwrap();
        // 2016-06-15 12:00:00 UTC in seconds since Apple's 2001-01-01 epoch (pre-macOS 10.13).
        let legacy_seconds: i64 = 487_684_800;
        db.execute(
            "INSERT INTO message VALUES (1, ?1, 0, 1, 'from 2016', NULL)",
            params![legacy_seconds],
        )
        .unwrap();
        db.execute("INSERT INTO chat_message_join VALUES (1, 1)", [])
            .unwrap();
        let out = read(&path, None, None, 5).unwrap();
        assert!(out.starts_with("2016-06-"), "{out}");
        assert!(!out.starts_with("2001-"), "{out}");
        assert!(out.contains("from 2016"), "{out}");
        let _ = fs::remove_dir_all(&dir);
    }
}
