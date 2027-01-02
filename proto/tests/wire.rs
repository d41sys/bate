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
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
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
            fork: true,
            keep_lesson: false,
        }
    );
    let with_lesson = Request {
        id: "10".into(),
        op: Op::Rewind {
            entry: "e3".into(),
            fork: false,
            keep_lesson: true,
        },
    };
    let encoded_lesson = serde_json::to_value(&with_lesson).unwrap();
    assert_eq!(
        encoded_lesson,
        json!({"id": "10", "type": "rewind", "entry": "e3", "fork": false, "keepLesson": true})
    );
    assert_eq!(
        serde_json::from_value::<Request>(encoded_lesson).unwrap(),
        with_lesson
    );
    let ev: Event =
        serde_json::from_value(json!({"type": "rewind_lesson", "lesson": "Tried A; use B."}))
            .unwrap();
    assert_eq!(
        ev,
        Event::RewindLesson {
            lesson: "Tried A; use B.".into()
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
    let ev: Event = serde_json::from_value(json!({"type": "keep", "operation": "k1", "copies": [
        {"id": "k1", "path": "/w/a.txt", "earlier": null, "after": "ab"},
        {"id": "k2", "path": "/w/b.txt", "earlier": "eA==", "after": null},
    ]}))
    .unwrap();
    let copy =
        |id: &str, path: &str, earlier: Option<&str>, after: Option<&str>| proto::undo::Copy {
            id: id.into(),
            path: path.into(),
            earlier: earlier.map(Into::into),
            after: after.map(Into::into),
        };
    assert_eq!(
        ev,
        Event::Keep {
            operation: "k1".into(),
            copies: vec![
                copy("k1", "/w/a.txt", None, Some("ab")),
                copy("k2", "/w/b.txt", Some("x"), None),
            ],
        }
    );
    let ev: Event = serde_json::from_value(json!({"type": "changed", "operation": "k1", "files": [
        {"id": "k1", "state": "done"}, {"id": "k2", "state": "not_done"},
    ]}))
    .unwrap();
    let outcome = |id: &str, state| proto::undo::Outcome {
        id: id.into(),
        state,
    };
    assert_eq!(
        ev,
        Event::Changed {
            operation: "k1".into(),
            files: vec![
                outcome("k1", proto::undo::State::Done),
                outcome("k2", proto::undo::State::NotDone),
            ],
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
    write_frame(&mut wire, &Op::Compact { ephemeral: true }, MAX_OP_FRAME).unwrap();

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
        Some(Op::Compact { ephemeral: true })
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
            active_profile: None,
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
            active_profile: None,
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

#[test]
fn prompt_ephemeral_omits_when_false_and_round_trips_when_true() {
    let normal = Request {
        id: "12".into(),
        op: Op::Prompt {
            nonce: "n2".into(),
            text: "hello".into(),
            check: false,
            check_back: false,
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: false,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
        },
    };
    let normal_json = serde_json::to_value(&normal).unwrap();
    assert_eq!(
        normal_json,
        json!({"id": "12", "type": "prompt", "nonce": "n2", "text": "hello"})
    );
    assert_eq!(
        serde_json::from_value::<Request>(normal_json).unwrap(),
        normal
    );

    let off_record = Request {
        id: "13".into(),
        op: Op::Prompt {
            nonce: "n3".into(),
            text: "off the record".into(),
            check: false,
            check_back: false,
            routine: false,
            mode: proto::TurnMode::Act,
            ephemeral: true,
            output_schema: None,
            pictures: proto::pictures::Maker::Nobody,
            search: proto::sources::Searcher::Nobody,
        },
    };
    let off_json = serde_json::to_value(&off_record).unwrap();
    assert_eq!(
        off_json,
        json!({"id": "13", "type": "prompt", "nonce": "n3", "text": "off the record", "ephemeral": true})
    );
    assert_eq!(
        serde_json::from_value::<Request>(off_json).unwrap(),
        off_record
    );
}
