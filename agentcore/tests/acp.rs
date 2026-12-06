//! `agentcore acp`: the engine protocol on one side, an ACP agent on the other. The agent
//! here is a shell script that speaks enough ACP for these tests.

use proto::permissions::Kind;
use proto::{Engine, Event, Op, Tokens, TurnEnd};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Requests and their ids arrive as `{"id":N,"jsonrpc":"2.0","method":…}`. What the agent is
/// sent goes to `agent.log` in its folder. Prompts: `use a tool` asks for permission (request
/// id 900) and goes on when answered (when the request is called off, it ends its turn as if
/// done, leaving the call unfinished); `make a plan` sends a plan and then an emptied one;
/// `hang` works until cancelled; `stop early` runs out of tokens; `count tokens` says what it used; `die` exits; anything else
/// is answered with a thought and two pieces of text.
/// With a file `signed-out` in the folder, no conversation is opened; with `no-load`, none is
/// reopened; with `slow-load`, reopening takes a while.
const AGENT: &str = r#"#!/bin/sh
session=s1
late_ask=0
say() { printf '%s\n' "$1"; }
result() { say "{\"jsonrpc\":\"2.0\",\"id\":$1,\"result\":$2}"; }
update() { say "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":$1}}"; }
chunk() { update "{\"sessionUpdate\":\"$1\",\"content\":{\"type\":\"text\",\"text\":\"$2\"}}"; }
echo "not json: a banner"
while IFS= read -r line; do
  printf '%s\n' "$line" >> agent.log
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      if [ -e null-error ]; then
        say "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":true}},\"error\":null}"
      else
        result "$id" '{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[{"id":"login","name":"Login","description":"run `agent login` in a terminal"}]}'
      fi ;;
    *'"method":"session/new"'*)
      if [ -e signed-out ]; then
        say "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32000,\"message\":\"Authentication required\"}}"
      else
        session=s1
        result "$id" '{"sessionId":"s1"}'
      fi ;;
    *'"method":"session/load"'*)
      if [ -e no-load ]; then
        say "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32002,\"message\":\"Resource not found\"}}"
      else
        [ -e slow-load ] && sleep 0.3
        session=$(printf '%s' "$line" | sed -n 's/.*"sessionId":"\([^"]*\)".*/\1/p')
        chunk agent_message_chunk "words from before"
        result "$id" null
      fi ;;
    *'"method":"session/prompt"'*)
      prompt=$id
      case "$line" in
        *'use a tool'*)
          update '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"List files","kind":"execute","status":"pending","rawInput":{"command":"ls -la"}}'
          say '{"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"List files","kind":"execute","rawInput":{"command":"ls -la"}},"options":[{"optionId":"ever","name":"Always allow","kind":"allow_always"},{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"no","name":"Reject","kind":"reject_once"}]}}' ;;
        *'edit two files'*)
          say "{\"jsonrpc\":\"2.0\",\"id\":902,\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"$session\",\"toolCall\":{\"toolCallId\":\"t2\",\"title\":\"Edit two files\",\"kind\":\"edit\",\"locations\":[{\"path\":\"a.txt\"},{\"path\":\"b.txt\"}]},\"options\":[{\"optionId\":\"ever\",\"name\":\"Always allow\",\"kind\":\"allow_always\"},{\"optionId\":\"no\",\"name\":\"Reject\",\"kind\":\"reject_once\"}]}}" ;;
        *'late ask'*)
          late_ask=1
          chunk agent_message_chunk "started" ;;
        *'wrong session'*)
          say '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"leaked"}}}}'
          chunk agent_message_chunk "mine"
          result "$id" '{"stopReason":"end_turn"}' ;;
        *'big tool'*)
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"tool_call","toolCallId":"tbig","title":"Big write","kind":"edit","rawInput":{"content":"' "$session"
          dd if=/dev/zero bs=1024 count=300 2>/dev/null | LC_ALL=C tr '\0' 'a'
          printf '"}}}}\n'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"tbig","status":"completed","content":[{"type":"text","text":"ok"}]}'
          result "$id" '{"stopReason":"end_turn"}' ;;
        *'spawn child'*)
          sleep 60 </dev/null >/dev/null 2>&1 &
          gpid=$!
          printf '%s\n' "$gpid" > grandchild.pid.tmp
          mv grandchild.pid.tmp grandchild.pid
          chunk agent_message_chunk "spawned"
          result "$id" '{"stopReason":"end_turn"}' ;;
        *'make a plan'*)
          update '{"sessionUpdate":"plan","entries":[{"content":"Read the file","priority":"high","status":"completed"},{"content":"Fix it","priority":"medium","status":"in_progress"},{"content":"Test it","priority":"low","status":"pending"}]}'
          update '{"sessionUpdate":"plan","entries":[]}'
          result "$id" '{"stopReason":"end_turn"}' ;;
        *'hang'*) chunk agent_message_chunk "working" ;;
        *'stop early'*) result "$id" '{"stopReason":"max_tokens"}' ;;
        *'count tokens'*) result "$id" '{"stopReason":"end_turn","usage":{"inputTokens":100,"outputTokens":20,"cachedReadTokens":40}}' ;;
        *'die'*) chunk agent_message_chunk "oh"; exit 3 ;;
        *)
          say '{"jsonrpc":"2.0","id":901,"method":"fs/read_text_file","params":{"sessionId":"s1","path":"/etc/hosts"}}'
          update '{"sessionUpdate":"available_commands_update","availableCommands":[]}'
          chunk agent_thought_chunk "Thinking."
          chunk agent_message_chunk "Hello"
          chunk agent_message_chunk " there"
          result "$id" '{"stopReason":"end_turn"}' ;;
      esac ;;
    *'"method":"session/cancel"'*)
      if [ "$late_ask" = 1 ]; then
        late_ask=0
        say "{\"jsonrpc\":\"2.0\",\"id\":903,\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"$session\",\"toolCall\":{\"toolCallId\":\"t3\",\"title\":\"Late tool\",\"kind\":\"execute\",\"rawInput\":{\"command\":\"echo hi\"}},\"options\":[{\"optionId\":\"yes\",\"name\":\"Allow\",\"kind\":\"allow_once\"},{\"optionId\":\"no\",\"name\":\"Reject\",\"kind\":\"reject_once\"}]}}"
      else
        result "$prompt" '{"stopReason":"cancelled"}'
      fi ;;
    '{"id":900,'*)
      case "$line" in
        *'"optionId":"yes"'*)
          update '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"in_progress"}'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"notes.txt"}}]}'
          chunk agent_message_chunk "One file." ;;
        *'"cancelled"'*) ;;
        *)
          update '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"failed","rawOutput":"not allowed"}' ;;
      esac
      result "$prompt" '{"stopReason":"end_turn"}' ;;
    '{"id":902,'*)
      result "$prompt" '{"stopReason":"end_turn"}' ;;
    '{"id":903,'*)
      result "$prompt" '{"stopReason":"cancelled"}' ;;
  esac
done
"#;

struct Bridge {
    engine: Engine,
    dir: PathBuf,
    sent: u32,
    /// The `usage` events `rest` took out of the turns, in order.
    usage: Vec<Event>,
}

impl Bridge {
    /// The engine in a fresh folder, with the agent of these tests; waits until it is ready.
    fn start(name: &str) -> Bridge {
        Bridge::start_in(name, |_| {})
    }

    fn start_in(name: &str, prepare: impl FnOnce(&Path)) -> Bridge {
        let dir = std::env::temp_dir().join(format!("bate-acp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("agent.sh"), AGENT).unwrap();
        prepare(&dir);
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentcore"));
        command
            .args(["acp", "/bin/sh", "agent.sh"])
            .current_dir(&dir);
        let mut bridge = Bridge {
            engine: Engine::run(command).unwrap(),
            dir,
            sent: 0,
            usage: Vec::new(),
        };
        assert_eq!(
            bridge.next(),
            Event::Ready {
                protocol: proto::PROTOCOL
            }
        );
        bridge
    }

    fn next(&mut self) -> Event {
        self.engine
            .output
            .recv()
            .unwrap()
            .expect("the engine stopped")
    }

    /// Sends `op`; the next event must be its response. Gives the error, if it was refused.
    fn request(&mut self, op: Op) -> Option<String> {
        self.sent += 1;
        let id = format!("r{}", self.sent);
        self.engine.input.send(&id, &op).unwrap();
        match self.next() {
            Event::Response { id: of, error } if of == id => error,
            other => panic!("expected the response to {id}, got {other:?}"),
        }
    }

    /// Starts a conversation and a turn with `text`.
    fn prompt(&mut self, text: &str) {
        assert_eq!(self.request(Op::Start { bot: "b".into() }), None);
        assert_eq!(
            self.next(),
            Event::Session {
                session: "s1".into()
            }
        );
        self.turn(text);
    }

    fn turn(&mut self, text: &str) {
        let (nonce, text) = ("n".to_owned(), text.to_owned());
        assert_eq!(
            self.request(Op::Prompt {
                nonce,
                text,
                check: false,
                check_back: false
            }),
            None
        );
        assert_eq!(self.next(), Event::TurnStart { nonce: "n".into() });
    }

    /// The events up to and with the end of the turn.
    fn rest(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            match self.next() {
                usage @ Event::Usage { .. } => self.usage.push(usage),
                event => events.push(event),
            }
            if matches!(events.last(), Some(Event::TurnEnd { .. })) {
                return events;
            }
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.join("agent.log")).unwrap()
    }
}

fn text(delta: &str) -> Event {
    Event::Text {
        delta: delta.into(),
    }
}

fn end(reason: TurnEnd, error: Option<&str>) -> Event {
    Event::TurnEnd {
        reason,
        error: error.map(str::to_owned),
    }
}

#[test]
fn what_the_agent_says_it_used_is_reported_and_its_silence_is_said_so() {
    let mut bridge = Bridge::start("usage");
    bridge.prompt("count tokens");
    bridge.rest();
    bridge.turn("hello");
    bridge.rest();
    let used = Tokens {
        input: 100,
        cached: 40,
        output: 20,
    };
    assert_eq!(
        bridge.usage,
        [
            Event::Usage {
                reported: true,
                tokens: used
            },
            Event::Usage {
                reported: false,
                tokens: Tokens::default()
            }
        ]
    );
}

#[test]
fn a_turn_is_the_agents_words_and_thoughts() {
    let mut bridge = Bridge::start("turn");
    bridge.prompt("hello");
    assert_eq!(
        bridge.rest(),
        [
            Event::Thinking {
                delta: "Thinking.".into()
            },
            text("Hello"),
            text(" there"),
            end(TurnEnd::Done, None)
        ]
    );
    let log = bridge.log();
    let dir = bridge.dir.canonicalize().unwrap();
    assert!(
        log.contains(&format!("\"cwd\":\"{}\"", dir.display())),
        "{log}"
    );
    assert!(
        log.contains(r#""prompt":[{"text":"hello","type":"text"}],"sessionId":"s1""#),
        "{log}"
    );
    // The agent asked to read a file through us: not offered, and told so. It reads that
    // answer in its own time.
    let told = r#"{"error":{"code":-32601,"message":"fs/read_text_file is not offered"},"id":901"#;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !bridge.log().contains(told) {
        assert!(std::time::Instant::now() < deadline, "{}", bridge.log());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // A second turn in the same conversation.
    bridge.turn("again");
    assert_eq!(bridge.rest().last(), Some(&end(TurnEnd::Done, None)));
    assert_eq!(bridge.request(Op::Stop), None);
}

#[test]
fn the_agents_plan_is_shown_as_the_plan_tool_is() {
    let mut bridge = Bridge::start("plan");
    bridge.prompt("make a plan");
    let events = bridge.rest();
    let steps = json!({"steps": [
        {"step": "Read the file", "status": "done"},
        {"step": "Fix it", "status": "in_progress"},
        {"step": "Test it", "status": "pending"}]});
    // One call for the plan; the emptied one shows nothing.
    assert!(
        matches!(&events[..], [
            Event::ToolStart { call, tool, args },
            Event::ToolEnd { call: ended, is_error: false, .. },
            last,
        ] if tool == "plan" && call == ended && Value::Object(args.clone()) == steps
            && *last == end(TurnEnd::Done, None)),
        "{events:?}"
    );
}

#[test]
fn the_agents_permission_request_is_a_question_the_service_decides() {
    for (choice, option) in [("Approve", "yes"), ("Deny", "no")] {
        let mut bridge = Bridge::start(&format!("ask-{option}"));
        bridge.prompt("use a tool");
        let Event::ToolStart { call, tool, args } = bridge.next() else {
            panic!("no tool start");
        };
        assert_eq!((call.as_str(), tool.as_str()), ("t1", "execute"));
        assert_eq!(args["title"], "List files");
        assert_eq!(args["rawInput"]["command"], "ls -la");
        // What it is and what it acts on, in Bate's terms, so that the bot's levels apply.
        let question = Event::Question {
            question: "q1".into(),
            title: "List files".into(),
            options: vec!["Approve".into(), "Deny".into()],
            kind: Some(Kind::Run),
            target: Some("ls -la".into()),
            secret: None,
        };
        assert_eq!(bridge.next(), question);
        let wrong = Op::Answer {
            question: "q1".into(),
            choice: "Always allow".into(),
        };
        assert!(bridge.request(wrong).is_some());
        let answer = Op::Answer {
            question: "q1".into(),
            choice: choice.into(),
        };
        assert_eq!(bridge.request(answer.clone()), None);
        // This once: what is to be remembered, Bate remembers, not the agent.
        let events = bridge.rest();
        let log = bridge.log();
        assert!(
            log.contains(&format!(r#""optionId":"{option}","outcome":"selected""#)),
            "{log}"
        );
        let approved = choice == "Approve";
        let output = if approved { "notes.txt" } else { "not allowed" };
        let tool_end = Event::ToolEnd {
            call: "t1".into(),
            output: output.into(),
            is_error: !approved,
            undo: None,
        };
        assert_eq!(events[0], tool_end, "{events:?}");
        assert_eq!(events.len(), if approved { 3 } else { 2 }, "{events:?}");
        assert!(bridge.request(answer).is_some(), "answered twice");
    }
}

#[test]
fn abort_cancels_the_agents_turn_and_what_it_asked() {
    let mut bridge = Bridge::start("abort");
    bridge.prompt("hang");
    assert_eq!(bridge.next(), text("working"));
    let busy = Op::Prompt {
        nonce: "n2".into(),
        text: "more".into(),
        check: false,
        check_back: false,
    };
    assert!(bridge.request(busy).is_some());
    assert_eq!(bridge.request(Op::Abort), None);
    assert_eq!(bridge.rest(), [end(TurnEnd::Aborted, None)]);
    assert!(
        bridge
            .log()
            .contains(r#""method":"session/cancel","params":{"sessionId":"s1"}"#)
    );

    // An open permission request is called off with the turn.
    bridge.turn("use a tool");
    bridge.next();
    assert!(matches!(bridge.next(), Event::Question { .. }));
    assert_eq!(bridge.request(Op::Abort), None);
    // The agent finishes its turn as if nothing happened: it is still the aborted one, and the
    // call it never finished is ended with it.
    let unfinished = Event::ToolEnd {
        call: "t1".into(),
        output: "the turn ended before this call did".into(),
        is_error: true,
        undo: None,
    };
    assert_eq!(bridge.rest(), [unfinished, end(TurnEnd::Aborted, None)]);
    assert!(
        bridge
            .log()
            .contains(r#"{"id":900,"jsonrpc":"2.0","result":{"outcome":{"outcome":"cancelled"}}}"#)
    );
    let late = Op::Answer {
        question: "q1".into(),
        choice: "Approve".into(),
    };
    assert!(bridge.request(late).is_some());
}

#[test]
fn an_earlier_conversation_is_reopened_without_its_words_coming_again() {
    let mut bridge = Bridge::start("reopen");
    let open = Op::Open {
        bot: "b".into(),
        session: "s7".into(),
    };
    assert_eq!(bridge.request(open), None);
    assert_eq!(
        bridge.next(),
        Event::Session {
            session: "s7".into()
        }
    );
    bridge.turn("hello");
    // The first event of the turn is the turn's own: nothing of what the agent replayed.
    assert_eq!(
        bridge.next(),
        Event::Thinking {
            delta: "Thinking.".into()
        }
    );
    let log = bridge.log();
    assert!(
        log.contains(r#""method":"session/load""#) && log.contains(r#""sessionId":"s7"}"#),
        "{log}"
    );
}

#[test]
fn what_the_agent_cannot_do_is_refused_or_ends_the_turn_with_the_reason() {
    let mut bridge = Bridge::start("limits");
    bridge.prompt("stop early");
    assert_eq!(
        bridge.rest(),
        [end(TurnEnd::Error, Some("the agent stopped: max tokens"))]
    );
    assert!(bridge.request(Op::Steer { text: "x".into() }).is_some());
    assert!(bridge.request(Op::Compact).is_some());
    assert!(
        bridge
            .request(Op::Rewind {
                entry: "e1".into(),
                fork: false
            })
            .is_some()
    );
    // The agent's own model stays: the service's choice is taken and not used.
    assert_eq!(
        bridge.request(Op::SetModel {
            model: "m".into(),
            effort: None
        }),
        None
    );

    // The agent going away mid-turn ends the turn, and the engine with it.
    bridge.turn("die");
    assert_eq!(
        bridge.rest(),
        [text("oh"), end(TurnEnd::Error, Some("the agent stopped"))]
    );
    assert_eq!(bridge.engine.output.recv().unwrap(), None);
}

#[test]
fn an_agent_that_is_not_signed_in_says_how_to() {
    let mut bridge = Bridge::start_in("signed-out", |dir| {
        fs::write(dir.join("signed-out"), "").unwrap()
    });
    let error = bridge.request(Op::Start { bot: "b".into() }).unwrap();
    assert!(
        error.contains("Authentication required") && error.contains("agent login"),
        "{error}"
    );
    let (nonce, text) = ("n".to_owned(), "hi".to_owned());
    assert!(
        bridge
            .request(Op::Prompt {
                nonce,
                text,
                check: false,
                check_back: false
            })
            .is_some()
    );
}

#[test]
fn the_bots_connectors_are_given_to_the_agent() {
    use proto::connectors::{Connector, Transport};
    let mut bridge = Bridge::start("servers");
    let stdio = Transport::Stdio {
        command: "/bin/notes".into(),
        args: vec!["--all".into()],
        env: [("KEY".to_owned(), "v".to_owned())].into(),
    };
    let http = Transport::Http {
        url: "https://mcp.example.com/".into(),
        headers: Default::default(),
    };
    let make = |name: &str, enabled, transport| Connector {
        name: name.into(),
        enabled,
        transport,
        oauth: false,
        client_id: None,
        signed_in: None,
    };
    let connectors = vec![
        make("notes", true, stdio.clone()),
        make("off", false, stdio),
        // This agent takes no servers over http.
        make("web", true, http),
    ];
    assert_eq!(bridge.request(Op::Connectors { connectors }), None);
    bridge.prompt("hello");
    let log = bridge.log();
    assert!(
        log.contains(r#""mcpServers":[{"args":["--all"],"command":"/bin/notes","env":[{"name":"KEY","value":"v"}],"name":"notes"}]"#),
        "{log}"
    );
}

/// Sends `op` without waiting for its response: gives its id.
fn send(bridge: &mut Bridge, op: Op) -> String {
    bridge.sent += 1;
    let id = format!("r{}", bridge.sent);
    bridge.engine.input.send(&id, &op).unwrap();
    id
}

#[test]
fn a_prompt_that_comes_before_the_agent_has_opened_the_conversation_is_refused() {
    let mut bridge = Bridge::start_in("opening", |dir| {
        fs::write(dir.join("slow-load"), "").unwrap()
    });
    assert_eq!(bridge.request(Op::Start { bot: "b".into() }), None);
    assert_eq!(
        bridge.next(),
        Event::Session {
            session: "s1".into()
        }
    );
    let open = send(
        &mut bridge,
        Op::Open {
            bot: "b".into(),
            session: "s7".into(),
        },
    );
    let (nonce, text) = ("n".to_owned(), "hello".to_owned());
    let prompt = send(
        &mut bridge,
        Op::Prompt {
            nonce,
            text,
            check: false,
            check_back: false,
        },
    );
    // The agent still holds the first conversation: the prompt is not run in it.
    match bridge.next() {
        Event::Response { id, error } if id == prompt => {
            assert!(error.unwrap().contains("being opened"))
        }
        other => panic!("expected the refusal of the prompt, got {other:?}"),
    }
    assert_eq!(
        bridge.next(),
        Event::Response {
            id: open,
            error: None
        }
    );
    assert_eq!(
        bridge.next(),
        Event::Session {
            session: "s7".into()
        }
    );
    assert!(!bridge.log().contains("session/prompt"), "{}", bridge.log());
    // Opened, it takes the prompt, into its own conversation.
    bridge.turn("hello");
    bridge.rest();
    let log = bridge.log();
    let prompted = log.lines().find(|l| l.contains("session/prompt")).unwrap();
    assert!(prompted.contains(r#""sessionId":"s7""#), "{prompted}");
}

#[test]
fn a_conversation_the_agent_cannot_reopen_leaves_no_conversation_open() {
    let mut bridge = Bridge::start_in("no-reopen", |dir| {
        fs::write(dir.join("no-load"), "").unwrap()
    });
    assert_eq!(bridge.request(Op::Start { bot: "b".into() }), None);
    assert_eq!(
        bridge.next(),
        Event::Session {
            session: "s1".into()
        }
    );
    let open = Op::Open {
        bot: "b".into(),
        session: "s7".into(),
    };
    let error = bridge.request(open).unwrap();
    assert!(error.contains("Resource not found"), "{error}");
    // Not the first conversation either: a prompt would be run in the wrong one.
    let (nonce, text) = ("n".to_owned(), "hello".to_owned());
    let error = bridge
        .request(Op::Prompt {
            nonce,
            text,
            check: false,
            check_back: false,
        })
        .unwrap();
    assert!(error.contains("no conversation is open"), "{error}");
    assert!(!bridge.log().contains("session/prompt"), "{}", bridge.log());
}

#[test]
fn multi_location_edit_prompts_with_all_paths_and_never_falls_back_to_allow_always() {
    let mut bridge = Bridge::start("multi-loc");
    bridge.prompt("edit two files");
    assert!(matches!(bridge.next(), Event::ToolStart { ref call, .. } if call == "t2"));
    let Event::Question {
        question,
        title,
        options,
        kind,
        target,
        secret,
    } = bridge.next()
    else {
        panic!("expected a permission question");
    };
    assert_eq!(title, "Edit two files");
    assert_eq!(options, vec!["Approve", "Deny"]);
    assert_eq!(kind, None, "multi-location edit must never auto-approve");
    let target = target.expect("every path must be shown in target");
    assert!(
        target.contains("a.txt") && target.contains("b.txt"),
        "{target}"
    );
    assert_eq!(secret, None);

    // One-time Approve must not silently escalate to `allow_always` when `allow_once` is absent.
    let answer = Op::Answer {
        question,
        choice: "Approve".into(),
    };
    assert_eq!(bridge.request(answer), None);
    bridge.rest();
    let log = bridge.log();
    assert!(
        log.contains(r#"{"id":902,"jsonrpc":"2.0","result":{"outcome":{"outcome":"cancelled"}}}"#),
        "{log}"
    );
    assert!(!log.contains(r#""optionId":"ever""#), "{log}");
}

#[test]
fn initialize_with_null_error_succeeds() {
    let mut bridge = Bridge::start_in("null-error", |dir| {
        fs::write(dir.join("null-error"), "").unwrap()
    });
    bridge.prompt("hello");
    assert_eq!(bridge.rest().last(), Some(&end(TurnEnd::Done, None)));
}

#[test]
fn post_abort_permission_request_is_cancelled_immediately() {
    let mut bridge = Bridge::start("late-ask");
    bridge.prompt("late ask");
    assert_eq!(bridge.next(), text("started"));
    assert_eq!(bridge.request(Op::Abort), None);
    // The in-flight permission request after abort must be cancelled without emitting Question.
    assert_eq!(bridge.rest(), [end(TurnEnd::Aborted, None)]);
    let log = bridge.log();
    assert!(
        log.contains(r#"{"id":903,"jsonrpc":"2.0","result":{"outcome":{"outcome":"cancelled"}}}"#),
        "{log}"
    );
}

#[test]
fn updates_for_another_session_are_ignored() {
    let mut bridge = Bridge::start("other-session");
    bridge.prompt("wrong session");
    assert_eq!(bridge.rest(), [text("mine"), end(TurnEnd::Done, None)]);
}

#[test]
fn oversized_tool_call_args_are_truncated_without_crashing() {
    let mut bridge = Bridge::start("big-tool");
    bridge.prompt("big tool");
    let Event::ToolStart { call, tool, args } = bridge.next() else {
        panic!("expected ToolStart");
    };
    assert_eq!((call.as_str(), tool.as_str()), ("tbig", "edit"));
    assert_eq!(args["title"], "Big write");
    let raw = args["rawInput"]
        .as_str()
        .expect("oversized rawInput should be replaced by truncation placeholder");
    assert!(raw.contains("truncated"), "{raw}");
    let events = bridge.rest();
    assert_eq!(
        events,
        [
            Event::ToolEnd {
                call: "tbig".into(),
                output: "ok".into(),
                is_error: false,
                undo: None,
            },
            end(TurnEnd::Done, None),
        ]
    );
}

#[cfg(unix)]
#[test]
fn stopping_the_bridge_terminates_grandchild_processes() {
    let mut bridge = Bridge::start("grandchild");
    bridge.prompt("spawn child");
    assert_eq!(bridge.rest(), [text("spawned"), end(TurnEnd::Done, None)]);

    let gpid: i32 = fs::read_to_string(bridge.dir.join("grandchild.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only checks whether the process exists.
    assert_eq!(
        unsafe { libc::kill(gpid, 0) },
        0,
        "grandchild {gpid} should be running before stop"
    );

    assert_eq!(bridge.request(Op::Stop), None);
    let _ = bridge.engine.child.wait();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        // SAFETY: signal 0 only checks whether the process still exists.
        if unsafe { libc::kill(gpid, 0) } != 0 {
            break;
        }
        if std::time::Instant::now() >= deadline {
            // SAFETY: clean up leaked test process before failing.
            unsafe { libc::kill(gpid, libc::SIGKILL) };
            panic!("grandchild process {gpid} survived stopping acp bridge");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
