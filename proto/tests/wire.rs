use proto::{
    Event, Image, MAX_EVENT_FRAME, MAX_OP_FRAME, MAX_WINDOW_FRAME, Op, Request, TurnEnd,
    read_frame, write_frame,
};
use serde_json::{Value, json};
use std::io::{Cursor, ErrorKind};

#[test]
fn a_prompt_request_is_one_flat_json_object() {
    let req = Request {
        id: "7".into(),
        op: Op::Prompt {
            nonce: "n1".into(),
            text: "hi".into(),
            check: false,
            check_back: false,
        },
    };
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        json!({"id": "7", "type": "prompt", "nonce": "n1", "text": "hi"})
    );
    let unit = Request {
        id: "8".into(),
        op: Op::Abort,
    };
    assert_eq!(
        serde_json::to_value(&unit).unwrap(),
        json!({"id": "8", "type": "abort"})
    );
    let back: Request =
        serde_json::from_value(json!({"id": "9", "type": "rewind", "entry": "e3", "fork": true}))
            .unwrap();
    assert_eq!(
        back.op,
        Op::Rewind {
            entry: "e3".into(),
            fork: true
        }
    );
}

#[test]
fn engine_events_parse_from_the_documented_json() {
    let ev: Event = serde_json::from_value(
        json!({"type": "tool_end", "call": "c1", "output": "x", "isError": true}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::ToolEnd {
            call: "c1".into(),
            output: "x".into(),
            is_error: true,
            undo: None
        }
    );
    let ev: Event = serde_json::from_value(
        json!({"type": "tool_end", "call": "c2", "output": "x", "isError": false, "undo": "k1"}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::ToolEnd {
            call: "c2".into(),
            output: "x".into(),
            is_error: false,
            undo: Some("k1".into())
        }
    );
    let ev: Event = serde_json::from_value(
        json!({"type": "kept", "id": "k1", "path": "/w/a.txt", "earlier": null, "after": "ab"}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::Kept {
            id: "k1".into(),
            path: "/w/a.txt".into(),
            earlier: None,
            after: Some("ab".into()),
            change: None,
            copies: None,
        }
    );
    let ev: Event = serde_json::from_value(
        json!({"type": "kept", "id": "k2", "path": "/w/b.txt", "earlier": "x", "after": null, "change": "k1"}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::Kept {
            id: "k2".into(),
            path: "/w/b.txt".into(),
            earlier: Some("x".into()),
            after: None,
            change: Some("k1".into()),
            copies: None,
        }
    );
    let ev: Event = serde_json::from_value(
        json!({"type": "kept", "id": "k1", "path": "/w/a.txt", "earlier": "y", "after": "ab", "copies": 3}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::Kept {
            id: "k1".into(),
            path: "/w/a.txt".into(),
            earlier: Some("y".into()),
            after: Some("ab".into()),
            change: None,
            copies: Some(3),
        }
    );
    let ev: Event = serde_json::from_value(
        json!({"type": "turn_end", "reason": "error", "error": "rate limited"}),
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::TurnEnd {
            reason: TurnEnd::Error,
            error: Some("rate limited".into())
        }
    );
}

#[test]
fn an_event_type_outside_the_list_is_refused() {
    assert!(serde_json::from_value::<Event>(json!({"type": "bogus"})).is_err());
    assert!(serde_json::from_value::<Op>(json!({"type": "delete_everything"})).is_err());
}

#[test]
fn bad_lines_are_refused_without_losing_the_stream() {
    let mut input =
        Cursor::new(b"not json\n[1,2]\n{\"type\":\"bogus\"}\n{\"type\":\"abort\"}\n".to_vec());
    let mut buf = Vec::new();
    for _ in 0..3 {
        let e = read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
    }
    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Abort)
    );
    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        None
    );
}

#[test]
fn oversize_frames_are_refused_both_ways() {
    // `{"a":1}` plus newline is 8 bytes: a limit of 8 takes it, 7 refuses it, on both sides.
    let frame = json!({"a": 1});
    assert!(write_frame(&mut Vec::new(), &frame, 8).is_ok());
    assert!(write_frame(&mut Vec::new(), &frame, 7).is_err());
    let read = |limit| {
        read_frame::<serde_json::Value>(
            &mut Cursor::new(b"{\"a\":1}\n".to_vec()),
            limit,
            &mut Vec::new(),
        )
    };
    assert_eq!(read(8).unwrap(), Some(frame));
    assert_eq!(read(7).unwrap_err().kind(), ErrorKind::FileTooLarge);
}

#[test]
fn exact_window_and_event_frame_limits_are_enforced() {
    // Window frame exact boundary (MAX_WINDOW_FRAME) and limit + 1.
    let window_overhead = serde_json::to_vec(&json!({"type": "prompt", "text": ""}))
        .unwrap()
        .len()
        + 1;
    let exact_window = json!({
        "type": "prompt",
        "text": "w".repeat(MAX_WINDOW_FRAME - window_overhead),
    });
    let mut wire = Vec::new();
    write_frame(&mut wire, &exact_window, MAX_WINDOW_FRAME).unwrap();
    assert_eq!(wire.len(), MAX_WINDOW_FRAME);
    let mut buf = Vec::new();
    let parsed = read_frame::<Value>(
        &mut Cursor::new(wire.as_slice()),
        MAX_WINDOW_FRAME,
        &mut buf,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        parsed["text"].as_str().unwrap().len(),
        MAX_WINDOW_FRAME - window_overhead
    );

    let over_window = json!({
        "type": "prompt",
        "text": "w".repeat(MAX_WINDOW_FRAME - window_overhead + 1),
    });
    let err = write_frame(&mut Vec::new(), &over_window, MAX_WINDOW_FRAME).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    wire.clear();
    write_frame(&mut wire, &over_window, MAX_WINDOW_FRAME + 1).unwrap();
    assert_eq!(wire.len(), MAX_WINDOW_FRAME + 1);
    let err = read_frame::<Value>(
        &mut Cursor::new(wire.as_slice()),
        MAX_WINDOW_FRAME,
        &mut buf,
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::FileTooLarge);

    // Event frame exact boundary (MAX_EVENT_FRAME) and limit + 1.
    let event_overhead = serde_json::to_vec(&Event::Text {
        delta: String::new(),
    })
    .unwrap()
    .len()
        + 1;
    let exact_event = Event::Text {
        delta: "e".repeat(MAX_EVENT_FRAME - event_overhead),
    };
    wire.clear();
    write_frame(&mut wire, &exact_event, MAX_EVENT_FRAME).unwrap();
    assert_eq!(wire.len(), MAX_EVENT_FRAME);
    let got =
        read_frame::<Event>(&mut Cursor::new(wire.as_slice()), MAX_EVENT_FRAME, &mut buf).unwrap();
    match got {
        Some(Event::Text { delta }) => assert_eq!(delta.len(), MAX_EVENT_FRAME - event_overhead),
        other => panic!("expected Event::Text at MAX_EVENT_FRAME, got {other:?}"),
    }

    let over_event = Event::Text {
        delta: "e".repeat(MAX_EVENT_FRAME - event_overhead + 1),
    };
    let err = write_frame(&mut Vec::new(), &over_event, MAX_EVENT_FRAME).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    wire.clear();
    write_frame(&mut wire, &over_event, MAX_EVENT_FRAME + 1).unwrap();
    assert_eq!(wire.len(), MAX_EVENT_FRAME + 1);
    let err = read_frame::<Event>(&mut Cursor::new(wire.as_slice()), MAX_EVENT_FRAME, &mut buf)
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::FileTooLarge);
}

#[test]
fn adversarial_wire_inputs_do_not_panic_and_recover_cleanly() {
    let mut buf = Vec::new();

    // Invalid UTF-8 bytes followed by a valid frame.
    let mut invalid_utf8 = Cursor::new(b"\xff\xfe\xfd\n{\"type\":\"abort\"}\n".as_slice());
    let err = read_frame::<Op>(&mut invalid_utf8, MAX_OP_FRAME, &mut buf).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(
        read_frame::<Op>(&mut invalid_utf8, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Abort)
    );

    // Embedded unescaped NUL bytes inside a string and trailing a frame, followed by valid frame.
    let mut nul_stream = Cursor::new(
        b"{\"type\":\"steer\",\"text\":\"a\0b\"}\n{\"type\":\"abort\"}\0\n{\"type\":\"compact\"}\n"
            .as_slice(),
    );
    assert_eq!(
        read_frame::<Op>(&mut nul_stream, MAX_OP_FRAME, &mut buf)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        read_frame::<Op>(&mut nul_stream, MAX_OP_FRAME, &mut buf)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        read_frame::<Op>(&mut nul_stream, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Compact)
    );

    // CRLF line endings parse cleanly; bare CR joining two objects on one line is rejected.
    let mut crlf = Cursor::new(b"{\"type\":\"abort\"}\r\n{\"type\":\"compact\"}\r\n".as_slice());
    assert_eq!(
        read_frame::<Op>(&mut crlf, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Abort)
    );
    assert_eq!(
        read_frame::<Op>(&mut crlf, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Compact)
    );
    assert_eq!(
        read_frame::<Op>(&mut crlf, MAX_OP_FRAME, &mut buf).unwrap(),
        None
    );
    let mut bare_cr = Cursor::new(b"{\"type\":\"abort\"}\r{\"type\":\"compact\"}\n".as_slice());
    assert_eq!(
        read_frame::<Op>(&mut bare_cr, MAX_OP_FRAME, &mut buf)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );

    // Truncated JSON at EOF without trailing newline returns InvalidData, then clean EOF.
    let mut truncated = Cursor::new(b"{\"type\":\"abo".as_slice());
    assert_eq!(
        read_frame::<Op>(&mut truncated, MAX_OP_FRAME, &mut buf)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        read_frame::<Op>(&mut truncated, MAX_OP_FRAME, &mut buf).unwrap(),
        None
    );

    // Empty and whitespace-only lines return InvalidData without losing subsequent frames.
    let mut blanks = Cursor::new(b"\n   \n\t\r\n{\"type\":\"abort\"}\n".as_slice());
    for _ in 0..3 {
        assert_eq!(
            read_frame::<Op>(&mut blanks, MAX_OP_FRAME, &mut buf)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
    }
    assert_eq!(
        read_frame::<Op>(&mut blanks, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Abort)
    );

    // Deeply nested JSON object: 64 levels parses without panicking; 200 levels fails cleanly.
    let build_nested = |depth: usize| {
        let mut s = String::with_capacity(depth * 6 + 2);
        for _ in 0..depth {
            s.push_str("{\"a\":");
        }
        s.push('1');
        for _ in 0..depth {
            s.push('}');
        }
        s.push('\n');
        s
    };
    let nested_64 = build_nested(64);
    assert!(
        read_frame::<Value>(
            &mut Cursor::new(nested_64.as_bytes()),
            MAX_WINDOW_FRAME,
            &mut buf,
        )
        .unwrap()
        .is_some()
    );
    let nested_200 = build_nested(200);
    assert_eq!(
        read_frame::<Value>(
            &mut Cursor::new(nested_200.as_bytes()),
            MAX_WINDOW_FRAME,
            &mut buf,
        )
        .unwrap_err()
        .kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn read_frame_clears_and_reuses_buffer_across_frames() {
    let long_text = "z".repeat(4096);
    let mut wire = Vec::new();
    write_frame(
        &mut wire,
        &Op::Steer {
            text: long_text.clone(),
        },
        MAX_OP_FRAME,
    )
    .unwrap();
    write_frame(&mut wire, &Op::Abort, MAX_OP_FRAME).unwrap();
    wire.extend_from_slice(b"not json at all\n");
    write_frame(&mut wire, &Op::Compact, MAX_OP_FRAME).unwrap();

    let mut input = Cursor::new(wire.as_slice());
    let mut buf = b"stale-prefix-must-be-cleared".to_vec();

    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Steer { text: long_text })
    );
    assert!(buf.len() > 4096);

    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Abort)
    );
    assert!(buf.len() < 64);

    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );

    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        Some(Op::Compact)
    );
    assert!(buf.len() < 64);

    assert_eq!(
        read_frame::<Op>(&mut input, MAX_OP_FRAME, &mut buf).unwrap(),
        None
    );
    assert!(buf.is_empty());
}

#[test]
fn browser_result_omits_empty_images_and_round_trips_inline_images() {
    let plain = Request {
        id: "10".into(),
        op: Op::BrowserResult {
            request: "b1".into(),
            output: Some("Title: Example".into()),
            error: None,
            images: Vec::new(),
        },
    };
    let plain_json = serde_json::to_value(&plain).unwrap();
    assert_eq!(
        plain_json,
        json!({"id": "10", "type": "browser_result", "request": "b1", "output": "Title: Example"})
    );
    assert_eq!(
        serde_json::from_value::<Request>(plain_json).unwrap(),
        plain
    );

    let with_img = Request {
        id: "11".into(),
        op: Op::BrowserResult {
            request: "b2".into(),
            output: Some("Title: Shot".into()),
            error: None,
            images: vec![Image {
                media_type: "image/png".into(),
                data: "iVBORw==".into(),
            }],
        },
    };
    let img_json = serde_json::to_value(&with_img).unwrap();
    assert_eq!(
        img_json,
        json!({
            "id": "11",
            "type": "browser_result",
            "request": "b2",
            "output": "Title: Shot",
            "images": [{"mediaType": "image/png", "data": "iVBORw=="}]
        })
    );
    assert_eq!(
        serde_json::from_value::<Request>(img_json).unwrap(),
        with_img
    );
}
