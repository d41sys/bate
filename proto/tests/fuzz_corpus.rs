//! Deterministic, zero-dependency fuzz corpus and property tests for `proto`'s
//! untrusted-input boundaries: wire framing (`read_frame` / `write_frame`),
//! hidden-character detection (`reveal`), skill front matter (`skills`),
//! secrets/memory/shortcut/QR/undo validators, Apple app argument parsing,
//! permission/wire serde schemas, and (on macOS) desktop helper calls.

use proto::apple::{self, APPS};
use proto::connectors::{Connector, Transport};
use proto::memory;
use proto::permissions::{Grant, Kind, Level};
use proto::projects::{Peer, Project};
use proto::qr;
use proto::quick::Shortcut;
use proto::reveal::{Piece, has_hidden, mark_plain, reveal};
use proto::routines::{Routine, RoutineRun, Schedule, Watch};
use proto::secrets::{self, Wanted};
use proto::skills::{self, Skill};
use proto::undo;
use proto::{Event, MAX_OP_FRAME, MAX_WINDOW_FRAME, Op, Request, TurnEnd, read_frame, write_frame};
use serde_json::{Map, Value, json};
use std::io::{BufReader, Cursor, ErrorKind};

/// Compact deterministic seeded PRNG (xorshift64*).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn next_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn next_byte(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }

    fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) != 0
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next_usize(items.len())]
    }

    fn adversarial_bytes(&mut self, max_len: usize) -> Vec<u8> {
        const TOKENS: &[&[u8]] = &[
            b"\x00",
            b"\r",
            b"\r\n",
            b"\n",
            b"\x7f",
            b"\x80",
            b"\xc0\xaf",
            b"\xc1\xbf",
            b"\xed\xa0\x80",
            b"\xf0\x9f\x92",
            b"\xf4\x90\x80\x80",
            b"\xff\xfe",
            b"\"",
            b"\\",
            b"{",
            b"}",
            b"[",
            b"]",
            b":",
            b",",
            b"null",
            b"true",
            b"false",
            b"../",
            b"\"type\":",
            b"\"abort\"",
            b"\"prompt\"",
            b"\"turn_end\"",
        ];
        let target = self.next_usize(max_len + 1);
        let mut out = Vec::with_capacity(target);
        while out.len() < target {
            if self.next_usize(3) == 0 {
                let tok = *self.pick(TOKENS);
                let take = tok.len().min(target - out.len());
                out.extend_from_slice(&tok[..take]);
            } else {
                out.push(self.next_byte());
            }
        }
        out
    }

    fn adversarial_string(&mut self, max_parts: usize) -> String {
        const PARTS: &[&str] = &[
            "",
            "a",
            "Z",
            "0",
            "-",
            "_",
            ".",
            "..",
            "../",
            "/etc/passwd",
            "a\\b",
            "\"",
            "'",
            ":",
            "---",
            "+",
            " ",
            "\t",
            "\n",
            "\r",
            "\r\n",
            "\0",
            "\x07",
            "\x1b",
            "\x7f",
            "\u{00A0}",
            "\u{00AD}",
            "\u{034F}",
            "\u{061C}",
            "\u{200B}",
            "\u{200D}",
            "\u{200E}",
            "\u{200F}",
            "\u{2028}",
            "\u{2029}",
            "\u{202A}",
            "\u{202E}",
            "\u{2066}",
            "\u{2069}",
            "\u{2800}",
            "\u{3000}",
            "\u{3164}",
            "\u{FE0F}",
            "\u{FEFF}",
            "\u{E0001}",
            "\u{E0041}",
            "café",
            "日本語",
            "🚀",
            "а",
            "Ctrl",
            "Alt",
            "Shift",
            "Cmd",
            "Space",
            "F12",
            ".md",
            "http://",
            "https://",
            "file://",
            "user@example.com",
            "example.com:8443/path?q=1#h",
            "[::1]",
        ];
        let count = self.next_usize(max_parts + 1);
        let mut out = String::new();
        for _ in 0..count {
            if self.next_usize(4) == 0 {
                let raw = (self.next_u64() as u32) & 0x0010_FFFF;
                if let Some(ch) = char::from_u32(raw) {
                    out.push(ch);
                }
            } else {
                let part = *self.pick(PARTS);
                out.push_str(part);
            }
        }
        out
    }

    fn json_value(&mut self, depth: usize) -> Value {
        if depth == 0 {
            return match self.next_usize(5) {
                0 => Value::Null,
                1 => Value::Bool(self.next_bool()),
                2 => json!(self.next_u64() as i64),
                3 => json!(self.next_u64()),
                _ => Value::String(self.adversarial_string(6)),
            };
        }
        match self.next_usize(7) {
            0 => Value::Null,
            1 => Value::Bool(self.next_bool()),
            2 => json!(self.next_u64() as i64),
            3 => json!(self.next_u64()),
            4 => Value::String(self.adversarial_string(8)),
            5 => {
                let len = self.next_usize(5);
                Value::Array((0..len).map(|_| self.json_value(depth - 1)).collect())
            }
            _ => {
                let len = self.next_usize(5);
                let mut map = Map::new();
                const KEYS: &[&str] = &[
                    "type",
                    "id",
                    "action",
                    "name",
                    "bot",
                    "text",
                    "to",
                    "query",
                    "limit",
                    "app",
                    "element",
                    "value",
                    "window",
                    "kind",
                    "target",
                    "enabled",
                    "url",
                    "command",
                    "frequency",
                    "time",
                    "reason",
                    "error",
                ];
                for _ in 0..len {
                    let key = if self.next_bool() {
                        (*self.pick(KEYS)).to_owned()
                    } else {
                        self.adversarial_string(3)
                    };
                    map.insert(key, self.json_value(depth - 1));
                }
                Value::Object(map)
            }
        }
    }
}

#[test]
fn fuzz_read_frame_op_event_and_request_adversarial_corpus() {
    let handcrafted: &[&[u8]] = &[
        b"\xff\xfe\xfd\n",
        b"\xc0\xaf\n",
        b"\xed\xa0\x80\n",
        b"\xf0\x9f\x92\n",
        b"{\"type\":\"abort\x80\"}\n",
        b"\r\n",
        b"\r",
        b"\n",
        b"   \t  \n",
        b"\x00\n",
        b"{\"type\":\"abort\"}\x00\n",
        b"{\"type\":\"ab\rort\"}\n",
        b"{\"type\":\"abort\"",
        b"{\"type\":\"unknown_op_xyz\"}\n",
        b"{\"type\":\"prompt\",\"nonce\":123,\"text\":null}\n",
        b"{\"type\":\"turn_end\",\"reason\":\"bogus\"}\n",
        b"{\"type\":\"tool_end\",\"call\":\"c\",\"output\":\"o\",\"isError\":\"yes\"}\n",
        b"{\"type\":\"step_limit\",\"steps\":-1}\n",
        b"{\"id\":\"bad\",\"type\":\"prompt\"}\n",
        b"[1,2,3]\n",
        b"\"just a string\"\n",
        b"null\n",
    ];
    let mut buf = Vec::new();
    for &sample in handcrafted {
        for chunk_cap in [1usize, 7, 64] {
            let mut r = BufReader::with_capacity(chunk_cap, Cursor::new(sample));
            let res = read_frame::<Op>(&mut r, 1024, &mut buf);
            assert!(res.is_err(), "handcrafted Op sample must error: {sample:?}");
            assert!(
                matches!(
                    res.unwrap_err().kind(),
                    ErrorKind::InvalidData | ErrorKind::FileTooLarge
                ),
                "unexpected error kind for {sample:?}"
            );

            let mut r = BufReader::with_capacity(chunk_cap, Cursor::new(sample));
            let res = read_frame::<Event>(&mut r, 1024, &mut buf);
            assert!(
                res.is_err(),
                "handcrafted Event sample must error: {sample:?}"
            );
            assert!(matches!(
                res.unwrap_err().kind(),
                ErrorKind::InvalidData | ErrorKind::FileTooLarge
            ));

            let mut r = BufReader::with_capacity(chunk_cap, Cursor::new(sample));
            let res = read_frame::<Request>(&mut r, 1024, &mut buf);
            assert!(
                res.is_err(),
                "handcrafted Request sample must error: {sample:?}"
            );
            assert!(matches!(
                res.unwrap_err().kind(),
                ErrorKind::InvalidData | ErrorKind::FileTooLarge
            ));
        }
    }

    // Deeply nested JSON (arrays and objects) must fail cleanly at serde_json's recursion limit.
    let deep_array = format!("{}{}\n", "[".repeat(512), "]".repeat(512));
    let deep_object = format!("{}1{}\n", "{\"a\":".repeat(512), "}".repeat(512));
    for deep in [deep_array.as_bytes(), deep_object.as_bytes()] {
        let mut r = BufReader::with_capacity(32, Cursor::new(deep));
        let err = read_frame::<Value>(&mut r, 64 * 1024, &mut buf).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    // Oversized frames against production limits (`MAX_OP_FRAME` and `MAX_WINDOW_FRAME`).
    let over_op = vec![b'a'; MAX_OP_FRAME + 16];
    let mut r = BufReader::with_capacity(8192, Cursor::new(over_op));
    let err = read_frame::<Op>(&mut r, MAX_OP_FRAME, &mut buf).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::FileTooLarge);
    assert!(buf.len() <= MAX_OP_FRAME + 8192);

    let over_win = vec![b'x'; MAX_WINDOW_FRAME + 16];
    let mut r = BufReader::with_capacity(8192, Cursor::new(over_win));
    let err = read_frame::<Value>(&mut r, MAX_WINDOW_FRAME, &mut buf).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::FileTooLarge);
    assert!(buf.len() <= MAX_WINDOW_FRAME + 8192);

    // Valid round-trip check for Op, Event, and Request.
    let valid_req = Request {
        id: "r-1".into(),
        op: Op::Prompt {
            nonce: "n-1".into(),
            text: "hello\u{202E}world".into(),
            check: true,
            check_back: false,
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
        },
    };
    let mut wire = Vec::new();
    write_frame(&mut wire, &valid_req, MAX_OP_FRAME).unwrap();
    let got: Option<Request> = read_frame(
        &mut BufReader::with_capacity(5, Cursor::new(wire)),
        MAX_OP_FRAME,
        &mut buf,
    )
    .unwrap();
    assert_eq!(got, Some(valid_req));

    let valid_ev = Event::TurnEnd {
        reason: TurnEnd::Done,
        error: None,
    };
    let mut wire = Vec::new();
    write_frame(&mut wire, &valid_ev, MAX_OP_FRAME).unwrap();
    let got: Option<Event> = read_frame(
        &mut BufReader::with_capacity(3, Cursor::new(wire)),
        MAX_OP_FRAME,
        &mut buf,
    )
    .unwrap();
    assert_eq!(got, Some(valid_ev));

    // 1,200 seeded adversarial fuzz cases covering random bytes, chunk splits, and recovery.
    let mut rng = Rng::new(0x0483_F001);
    for _ in 0..1_200 {
        let mut raw = rng.adversarial_bytes(512);
        let limit = 64 + rng.next_usize(384);
        let cap = 1 + rng.next_usize(32);

        // Ensure at most one line before appending a valid recovery frame on half the cases.
        let test_recovery = rng.next_bool();
        if test_recovery {
            raw.retain(|&b| b != b'\n');
            raw.push(b'\n');
            raw.extend_from_slice(b"{\"type\":\"abort\"}\n");
        }

        let mut reader = BufReader::with_capacity(cap, Cursor::new(raw.as_slice()));
        let first = read_frame::<Op>(&mut reader, limit, &mut buf);
        match first {
            Ok(_) => {}
            Err(e) => {
                assert!(
                    matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::FileTooLarge),
                    "unexpected error kind: {e:?}"
                );
                assert!(buf.len() <= limit + cap);
                if test_recovery && e.kind() == ErrorKind::InvalidData {
                    let recovered = read_frame::<Op>(&mut reader, MAX_OP_FRAME, &mut buf).unwrap();
                    assert_eq!(recovered, Some(Op::Abort));
                }
            }
        }

        let mut ev_reader = BufReader::with_capacity(cap, Cursor::new(raw.as_slice()));
        if let Err(e) = read_frame::<Event>(&mut ev_reader, limit, &mut buf) {
            assert!(matches!(
                e.kind(),
                ErrorKind::InvalidData | ErrorKind::FileTooLarge
            ));
        }

        let mut req_reader = BufReader::with_capacity(cap, Cursor::new(raw.as_slice()));
        if let Err(e) = read_frame::<Request>(&mut req_reader, limit, &mut buf) {
            assert!(matches!(
                e.kind(),
                ErrorKind::InvalidData | ErrorKind::FileTooLarge
            ));
        }
    }
}

#[test]
fn fuzz_reveal_invariants() {
    // Representative hidden code points across every category must be flagged, while \n and \t are plain.
    let must_flag = [
        '\u{0000}',
        '\u{0007}',
        '\u{000B}',
        '\u{001B}',
        '\u{007F}',
        '\u{0085}',
        '\u{00A0}',
        '\u{00AD}',
        '\u{034F}',
        '\u{061C}',
        '\u{115F}',
        '\u{1680}',
        '\u{17B4}',
        '\u{180E}',
        '\u{2000}',
        '\u{200B}',
        '\u{200D}',
        '\u{200E}',
        '\u{200F}',
        '\u{2028}',
        '\u{2029}',
        '\u{202A}',
        '\u{202E}',
        '\u{202F}',
        '\u{205F}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{206A}',
        '\u{2800}',
        '\u{3000}',
        '\u{3164}',
        '\u{FE0F}',
        '\u{FEFF}',
        '\u{FFA0}',
        '\u{FFF9}',
        '\u{E0001}',
        '\u{E0041}',
        '\u{E0100}',
    ];
    for ch in must_flag {
        let s = format!("pre{ch}post");
        assert!(has_hidden([s.as_str()]), "missed U+{:04X}", ch as u32);
        let code = format!("[U+{:04X}]", ch as u32);
        let marked = mark_plain(&s);
        assert!(
            marked.contains(&code),
            "mark_plain({s:?}) = {marked:?} missing {code}"
        );
        assert!(
            !has_hidden([marked.as_str()]),
            "mark_plain output still had hidden chars for U+{:04X}",
            ch as u32
        );
    }
    assert!(!has_hidden(["plain\n\ttext café 日本語 🚀"]));

    // 1,500 seeded random Unicode strings + huge string check.
    let mut rng = Rng::new(0x0483_F002);
    for i in 0..1_500 {
        let s = if i == 0 {
            "x\u{202E}y".repeat(2_000)
        } else {
            rng.adversarial_string(32)
        };
        let pieces = reveal(&s);
        let has_any = pieces.iter().any(|p| matches!(p, Piece::Hidden { .. }));
        assert_eq!(has_hidden([s.as_str()]), has_any);

        let mut prev_plain = false;
        for piece in &pieces {
            match piece {
                Piece::Plain(p) => {
                    assert!(!p.is_empty(), "empty Plain piece");
                    assert!(!prev_plain, "adjacent Plain pieces must be merged");
                    assert!(!has_hidden([p.as_str()]));
                    prev_plain = true;
                }
                Piece::Hidden { code, kind } => {
                    assert!(code.starts_with("U+"), "bad hidden code: {code}");
                    assert!(!kind.is_empty(), "empty hidden kind");
                    prev_plain = false;
                }
            }
        }

        let marked = mark_plain(&s);
        assert!(
            !has_hidden([marked.as_str()]),
            "mark_plain must neutralize all hidden characters"
        );
        if !has_any {
            assert_eq!(marked, s);
        }
    }
}

#[test]
fn fuzz_skills_parsers() {
    // Explicit path-traversal and control-character rejections.
    let too_long_name = "a".repeat(65);
    for bad_name in [
        "",
        ".",
        "..",
        "../evil",
        "a/b",
        "a\\b",
        "Upper",
        "has space",
        "has\0nul",
        "has\nline",
        "café",
        too_long_name.as_str(),
    ] {
        assert!(
            skills::check_name(bad_name).is_err(),
            "bad skill name accepted: {bad_name:?}"
        );
    }

    let too_long_author = "x".repeat(skills::MAX_AUTHOR + 1);
    for bad_author in [
        "",
        "   ",
        "a\nb",
        "a\rb",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\0b",
        too_long_author.as_str(),
    ] {
        assert!(
            skills::check_author(bad_author).is_err(),
            "bad skill author accepted: {bad_author:?}"
        );
    }

    // 1,500 seeded front-matter documents, names, and authors.
    let mut rng = Rng::new(0x0483_F003);
    for i in 0..1_500 {
        let name = rng.adversarial_string(6);
        let desc = if i == 0 {
            "d".repeat(skills::MAX_DESCRIPTION + 50)
        } else {
            rng.adversarial_string(12)
        };
        let author = rng.adversarial_string(8);

        if skills::check_name(&name).is_ok() {
            assert!((1..=64).contains(&name.len()));
            assert!(!name.contains("..") && !name.contains('/') && !name.contains('\\'));
        }
        if skills::check_author(&author).is_ok() {
            assert!(!author.trim().is_empty());
            assert!(author.chars().count() <= skills::MAX_AUTHOR);
            assert!(
                !author
                    .chars()
                    .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
            );
        }

        let doc = match rng.next_usize(4) {
            0 => rng.adversarial_string(24),
            1 => format!("---\nname: {name}\ndescription: {desc}\n---\nbody"),
            2 => format!(
                "---\r\nname: \"{name}\"\r\ndescription: '{desc}'\r\nauthor: {author}\r\n---\r\n"
            ),
            _ => format!("---\nname: {name}\ndescription: {desc}\nauthor: \"{author}\"\n"),
        };

        if let Ok(skill) = skills::parse(&doc) {
            assert!(skills::check_name(&skill.name).is_ok());
            let dlen = skill.description.chars().count();
            assert!((1..=skills::MAX_DESCRIPTION).contains(&dlen));
            assert!(
                !skill
                    .description
                    .chars()
                    .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
            );
            if let Some(a) = &skill.author {
                assert!(skills::check_author(a).is_ok());
            }
            let encoded = serde_json::to_string(&skill).unwrap();
            let decoded: Skill = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, skill);
        }
    }
}

#[test]
fn fuzz_secrets_memory_quick_qr_and_undo() {
    let too_long_host = format!("{}.com", "a".repeat(255));
    for bad_host in [
        "",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ftp://example.com",
        "https://user:pass@example.com",
        "https://[::1]/",
        "example.com.",
        ".example.com",
        "-bad.example.com",
        "bad-.example.com",
        "ex ample.com",
        "example.com:notaport",
        "example.com\0.evil.com",
        too_long_host.as_str(),
    ] {
        assert_eq!(secrets::host(bad_host), None, "host accepted: {bad_host:?}");
    }

    let too_long_note = format!("{}.md", "a".repeat(98));
    for bad_note in [
        "",
        ".md",
        ".hidden.md",
        "../escape.md",
        "dir/note.md",
        "note\0.md",
        "note\n.md",
        "note.txt",
        too_long_note.as_str(),
    ] {
        assert!(
            !memory::is_note_name(bad_note),
            "note name accepted: {bad_note:?}"
        );
    }

    let mut rng = Rng::new(0x0483_F004);
    for i in 0..1_200 {
        let s = rng.adversarial_string(10);

        if let Some(h) = secrets::host(&s) {
            assert!(!h.is_empty() && h.len() <= 253);
            assert_eq!(h, h.to_ascii_lowercase());
            assert!(
                h.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'.')
            );
            assert!(
                h.split('.')
                    .all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-'))
            );
            assert_eq!(secrets::host(&h).as_deref(), Some(h.as_str()));
        }

        if secrets::name_ok(&s) {
            assert!((1..=secrets::MAX_NAME).contains(&s.len()));
            assert!(
                s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            );
            assert!(secrets::marker(&s).starts_with("[secret "));
        }

        if memory::is_note_name(&s) {
            assert!(s.len() <= 100 && s.len() > 3);
            assert!(s.ends_with(".md") && !s.starts_with('.'));
            assert!(!s.contains('/') && !s.chars().any(char::is_control));
        }

        if let Ok(sc) = Shortcut::parse(&s) {
            let rendered = sc.to_string();
            assert_eq!(Shortcut::parse(&rendered), Ok(sc));
            let (_, mods) = sc.carbon();
            assert_ne!(mods & (4096 | 2048 | 256), 0);
        }

        // QR encoding across empty, valid (1..=213 bytes), and oversized (>213 bytes) inputs.
        if i < 200 {
            let qr_input = match i % 4 {
                0 => String::new(),
                1 => "x".repeat(214 + (i % 50)),
                2 => format!("https://192.168.1.{}:47822/?pair={i:06}", i % 250),
                _ => s.clone(),
            };
            let encoded = qr::encode(&qr_input);
            if qr_input.is_empty() || qr_input.len() > 213 {
                assert!(encoded.is_none());
            } else {
                let q = encoded.expect("valid length must encode");
                assert_eq!(q.modules.len(), q.size * q.size);
                assert!(q.size >= 21 && (q.size - 17).is_multiple_of(4));
                let rows = q.rows();
                assert_eq!(rows.len(), q.size);
                assert!(rows.iter().all(|r| r.len() == q.size));
                let svg = q.to_svg();
                assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
            }

            let raw = rng.adversarial_bytes(128);
            let d1 = undo::digest(&raw);
            let d2 = undo::digest(&raw);
            assert_eq!(d1, d2);
            assert_eq!(d1.len(), 64);
            assert!(
                d1.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert_eq!(undo::hex(&raw).len(), raw.len() * 2);
        }
    }
}

#[test]
fn fuzz_apple_permissions_and_wire_types() {
    // Permission invariants: only AppleChange and HardStop always ask; only Read and
    // BrowserRead default to Always.
    for kind in Kind::ALL {
        assert_eq!(
            kind.always_asks(),
            matches!(kind, Kind::AppleChange | Kind::HardStop)
        );
        let default = kind.default_level();
        if matches!(kind, Kind::Read | Kind::BrowserRead) {
            assert_eq!(default, Level::Always);
        } else {
            assert_eq!(default, Level::Ask);
        }
    }

    let mut rng = Rng::new(0x0483_F005);
    const MULTILINE: [&str; 4] = ["text", "body", "notes", "note"];

    // 1,200 seeded adversarial Apple app call parses.
    for i in 0..1_200 {
        let target_app = rng.pick(&APPS);
        let mut map = Map::new();
        match rng.next_usize(4) {
            0 => {
                map.insert("action".into(), json!(rng.pick(target_app.reads)));
            }
            1 => {
                map.insert("action".into(), json!(rng.pick(target_app.changes)));
            }
            2 => {
                map.insert("action".into(), Value::String(rng.adversarial_string(5)));
            }
            _ => {
                map.insert("action".into(), rng.json_value(1));
            }
        }
        for (field, _) in target_app.fields {
            if i == 0 {
                map.insert((*field).into(), Value::String("x".repeat(100_005)));
            } else if rng.next_bool() {
                map.insert((*field).into(), rng.json_value(1));
            }
        }

        assert!(apple::app(target_app.tool).is_some());
        if let Ok(call) = target_app.parse(&map) {
            assert_eq!(call.argv.len(), target_app.fields.len() + 1);
            assert_eq!(call.argv[0], call.action);
            if call.kind == Kind::AppleChange {
                assert!(call.kind.always_asks());
                assert!(target_app.changes.contains(&call.action));
            } else {
                assert_eq!(call.kind, Kind::AppleRead);
                assert!(!call.kind.always_asks());
                assert!(target_app.reads.contains(&call.action));
            }
            for (idx, (field, _)) in target_app.fields.iter().enumerate() {
                let val = &call.argv[idx + 1];
                assert!(val.len() <= 100_000);
                assert!(!val.contains('\0'));
                if !MULTILINE.contains(field) {
                    assert!(!val.contains(['\n', '\r']));
                }
            }
        }
    }

    // 1,000 seeded JSON deserializations into public wire/domain types.
    for _ in 0..1_000 {
        let v = rng.json_value(3);
        let _ = serde_json::from_value::<Kind>(v.clone());
        let _ = serde_json::from_value::<Level>(v.clone());
        let _ = serde_json::from_value::<Grant>(v.clone());
        let _ = serde_json::from_value::<Wanted>(v.clone());
        let _ = serde_json::from_value::<Transport>(v.clone());
        let _ = serde_json::from_value::<Connector>(v.clone());
        let _ = serde_json::from_value::<Peer>(v.clone());
        let _ = serde_json::from_value::<Schedule>(v.clone());
        let _ = serde_json::from_value::<RoutineRun>(v.clone());
        let _ = serde_json::from_value::<Watch>(v.clone());
        let _ = serde_json::from_value::<Routine>(v.clone());
        if let Ok(project) = serde_json::from_value::<Project>(v) {
            let _ = project.lead_bot();
            let _ = project.connector_name();
            let round = serde_json::to_value(&project).unwrap();
            let back: Project = serde_json::from_value(round).unwrap();
            assert_eq!(back, project);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn fuzz_desktop_call_and_history_parsers() {
    use proto::desktop::{self, Call, Frame, Request as DesktopRequest};

    // Forbidden non-bot actions must always be rejected by `Call::parse`.
    for forbidden in [
        json!({"action": "messages", "limit": 5}),
        json!({"action": "selection"}),
        json!({"action": "field", "pid": 1, "until": 1}),
        json!({"action": "put_in", "text": "hi", "until": 1}),
        json!({"action": "windows"}),
        json!({"action": "screen"}),
        json!({"action": "screen", "window": 1}),
    ] {
        assert!(
            Call::parse(forbidden.as_object().unwrap()).is_err(),
            "forbidden desktop action accepted: {forbidden}"
        );
    }

    let mut rng = Rng::new(0x0483_F006);
    const ACTIONS: &[&str] = &[
        "apps",
        "look",
        "screenshot",
        "press",
        "set_value",
        "type",
        "messages",
        "selection",
        "field",
        "put_in",
        "windows",
        "screen",
        "bogus",
    ];

    for i in 0..1_200 {
        let mut map = Map::new();
        map.insert("action".into(), json!(rng.pick(ACTIONS)));
        if rng.next_bool() {
            map.insert("app".into(), Value::String(rng.adversarial_string(6)));
        }
        if rng.next_bool() {
            map.insert("element".into(), json!(rng.next_u64() % 20_000));
        }
        if rng.next_bool() {
            let text = if i == 0 {
                "t".repeat(desktop::MAX_TEXT + 5)
            } else {
                rng.adversarial_string(10)
            };
            map.insert("text".into(), Value::String(text.clone()));
            map.insert("value".into(), Value::String(text));
        }
        if rng.next_bool() {
            map.insert("window".into(), rng.json_value(1));
        }

        if let Ok(call) = Call::parse(&map) {
            assert!(
                !matches!(
                    call,
                    Call::Messages { .. }
                        | Call::Selection
                        | Call::Field { .. }
                        | Call::PutIn { .. }
                        | Call::Windows
                        | Call::Screen { .. }
                        | Call::Area
                        | Call::AreaStop
                ),
                "forbidden action slipped through Call::parse: {call:?}"
            );
            assert!(!call.target().trim().is_empty());
            assert!(!call.target().chars().any(char::is_control));
            match &call {
                Call::Press { element, .. } => assert!((1..=10_000).contains(element)),
                Call::SetValue { element, value, .. } => {
                    assert!((1..=10_000).contains(element));
                    assert!(value.chars().count() <= desktop::MAX_TEXT);
                }
                Call::Type { text, element, .. } => {
                    assert!(text.chars().count() <= desktop::MAX_TEXT);
                    if let Some(el) = element {
                        assert!((1..=10_000).contains(el));
                    }
                }
                _ => {}
            }
            let req = DesktopRequest {
                id: i as u64,
                reading: Some(i as u64),
                call: call.clone(),
            };
            let encoded = serde_json::to_string(&req).unwrap();
            let decoded: DesktopRequest = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, req);
        }

        let hist_action = *rng.pick(&["read", "search", "send", ""]);
        let with = rng.adversarial_string(6);
        let query = rng.adversarial_string(6);
        let limit = match rng.next_usize(5) {
            0 => String::new(),
            1 => rng.next_usize(100).to_string(),
            2 => "-1".into(),
            3 => "999999999999999999999".into(),
            _ => rng.adversarial_string(4),
        };
        if let Ok(Call::Messages {
            query: q,
            with: w,
            limit: lim,
        }) = Call::history(hist_action, &with, &query, &limit)
        {
            assert!((1..=desktop::MAX_MESSAGES).contains(&lim));
            if let Some(q) = &q {
                assert!(q.chars().count() <= 200 && !q.chars().any(char::is_control));
            }
            if let Some(w) = &w {
                assert!(w.chars().count() <= 200 && !w.chars().any(char::is_control));
            }
            if hist_action == "search" {
                assert!(q.is_some());
            }
            if hist_action == "read" {
                assert!(q.is_none());
            }
        }

        let _ = serde_json::from_value::<Frame>(rng.json_value(2));
    }
}
