//! A conversation with a model of its own: what the model server, or an installed agent, is asked
//! for, seen through the service's socket.

use std::sync::{Arc, Mutex};

use super::*;

/// A model server that answers "Hello.", and 404 for the models of `gone`. It keeps the model
/// and the last message of each request.
struct Server {
    url: String,
    gone: Arc<Mutex<Vec<&'static str>>>,
    asked: Arc<Mutex<Vec<(String, String)>>>,
}

impl Server {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (gone, asked) = (Arc::default(), Arc::default());
        let server = Self { url, gone, asked };
        let (gone, asked) = (server.gone.clone(), server.asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let Ok(body) = serde_json::from_slice::<Value>(&body) else {
                    continue;
                };
                let model = body["model"].as_str().unwrap().to_owned();
                let last =
                    body["messages"].as_array().unwrap().last().unwrap()["content"].to_string();
                asked.lock().unwrap().push((model.clone(), last));
                let (status, kind, text) = if gone.lock().unwrap().contains(&model.as_str()) {
                    let error = format!("The model `{model}` does not exist");
                    let error = json!({"error": {"message": error}});
                    ("404 Not Found", "application/json", error.to_string())
                } else {
                    let delta = json!({"choices": [{"index": 0, "delta": {"content": "Hello."}}]});
                    let text = format!("data: {delta}\n\ndata: [DONE]\n\n");
                    ("200 OK", "text/event-stream", text)
                };
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\nconnection: close\r\n\r\n{text}"
                )
                .unwrap();
            }
        });
        server
    }

    /// The models asked with a last message that has `text`, in order.
    fn models(&self, text: &str) -> Vec<String> {
        (self.asked.lock().unwrap().iter())
            .filter(|(_, last)| last.contains(text))
            .map(|(model, _)| model.clone())
            .collect()
    }

    fn service(&self, home: &Path) -> Service {
        Service::start_with(home, |c| {
            c.env_remove("APPD_ENGINE")
                .env_remove("BATE_MODEL_API_KEY")
                .env("BATE_MODEL_BASE_URL", &self.url);
        })
    }
}

fn ended(w: &mut Window) {
    let end = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    assert_eq!(end["entry"]["reason"], "done", "{end}");
}

fn say(w: &mut Window, bot: &str, conversation: &str, text: &str) {
    w.ok(
        "prompt",
        json!({"bot": bot, "conversation": conversation, "nonce": text, "text": text}),
    );
}

fn current(w: &mut Window, bot: &str) -> String {
    let open = w.ok("open_bot", json!({"bot": bot}));
    open["conversation"].as_str().unwrap().to_owned()
}

fn another(w: &mut Window, bot: &str) -> String {
    w.ok("new_conversation", json!({"bot": bot}));
    current(w, bot)
}

fn choose(w: &mut Window, bot: &str, conversation: &str, model: &str) {
    w.ok(
        "set_model",
        json!({"bot": bot, "conversation": conversation, "model": model}),
    );
}

fn routine(w: &mut Window, bot: &str) {
    let routine = json!({"name": "R", "prompt": "routine-run", "enabled": false, "webhook": true});
    let made = w.ok("set_routine", json!({"bot": bot, "routine": routine}));
    w.ok(
        "run_routine",
        json!({"bot": bot, "routineId": made["routine"]["id"]}),
    );
    ended(w);
}

fn notices(w: &mut Window, bot: &str, conversation: &str) -> Vec<String> {
    let open = w.ok(
        "open_bot",
        json!({"bot": bot, "conversation": conversation}),
    );
    (open["history"].as_array().unwrap().iter())
        .filter(|e| e["entry"]["type"] == "notice")
        .map(|e| e["entry"]["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn each_conversation_runs_on_its_own_model_and_what_nobody_asked_there_on_the_bots() {
    build_engine();
    let server = Server::start();
    let home = home("chat-model");
    let service = server.service(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    w.ok("set_model", json!({"bot": bot, "model": "bots"}));
    let first = current(&mut w, &bot);
    let second = another(&mut w, &bot);
    let plain = another(&mut w, &bot);
    choose(&mut w, &bot, &first, "one");
    choose(&mut w, &bot, &second, "two");

    // Together: the later ones wait for the bot, and each keeps its model.
    for (conversation, text) in [(&first, "a1"), (&second, "b1"), (&plain, "c1")] {
        say(&mut w, &bot, conversation, text);
    }
    for _ in 0..3 {
        ended(&mut w);
    }
    for (text, model) in [("a1", "one"), ("b1", "two"), ("c1", "bots")] {
        assert_eq!(server.models(text), [model], "{text}");
    }

    // A switch of one, and of the bot, while the engine is on a conversation's own.
    choose(&mut w, &bot, &first, "three");
    say(&mut w, &bot, &first, "a2");
    ended(&mut w);
    w.ok("set_model", json!({"bot": bot, "model": "bots2"}));
    say(&mut w, &bot, &first, "a3");
    ended(&mut w);
    assert_eq!(server.models("a2"), ["three"]);
    assert_eq!(server.models("a3"), ["three"]);

    // The routine runs in the conversation used last, which has a model of its own.
    assert_eq!(current(&mut w, &bot), first);
    routine(&mut w, &bot);
    assert_eq!(server.models("routine-run"), ["bots2"]);

    // A question aside takes the model of the conversation it is about, whatever the engine is on.
    for (conversation, text, model) in [(&second, "q1", "two"), (&plain, "q2", "bots2")] {
        w.ok(
            "ask_aside",
            json!({"bot": bot, "conversation": conversation, "text": text}),
        );
        assert_eq!(server.models(text), [model]);
    }

    let fork = json!({"bot": bot, "conversation": first, "entry": "a3", "fork": true});
    let fork = w.ok("rewind", fork)["conversation"].clone();
    drop(w);
    drop(service);
    let _service = server.service(&home);
    let mut w = Window::connect(&home);
    let fork = fork.as_str().unwrap();
    for (conversation, text, model) in [
        (fork, "d1", "three"),
        (&second, "b2", "two"),
        (&plain, "c2", "bots2"),
        (&first, "a4", "three"),
    ] {
        say(&mut w, &bot, conversation, text);
        ended(&mut w);
        assert_eq!(server.models(text), [model], "{text}");
    }

    // The server has one of them no more: the turn goes on with the bot's, which is said once.
    server.gone.lock().unwrap().push("two");
    for (text, models) in [("b3", &["two", "bots2"][..]), ("b4", &["bots2"])] {
        say(&mut w, &bot, &second, text);
        ended(&mut w);
        assert_eq!(server.models(text), models, "{text}");
        let said = notices(&mut w, &bot, &second);
        assert!(said.len() == 1 && said[0].contains("two"), "{said:?}");
    }
    // Back to the bot's by choice, and with nothing to say.
    choose(&mut w, &bot, &first, "");
    say(&mut w, &bot, &first, "a5");
    ended(&mut w);
    assert_eq!(server.models("a5"), ["bots2"]);
    assert_eq!(notices(&mut w, &bot, &first), Vec::<String>::new());
}

/// An agent with two models that keeps what it is sent, and refuses a model once `gone` is there.
const CHOOSING_AGENT: &str = r#"#!/bin/sh
W="${BATE_WORK_DIR:-.}"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | /usr/bin/sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  result() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
  case "$line" in
    *'"method":"initialize"'*) result '{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}' ;;
    *'"method":"session/new"'*) n=$((n + 1)); result '{"sessionId":"s'$n'","configOptions":[{"id":"model","category":"model","currentValue":"m1","options":[{"value":"m1","name":"M One"},{"value":"m2","name":"M Two"}]}]}' ;;
    *'"method":"session/set_config_option"'*)
      value=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"value":"\([^"]*\)".*/\1/p')
      if [ -e "$W/gone" ] && [ "$value" = m2 ]; then
        printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32602,"message":"no"}}\n' "$id"
      else
        printf '%s\n' "$value" >> "$W/did.log"; result '{}'
      fi ;;
    *'"method":"session/prompt"'*) printf 'prompt\n' >> "$W/did.log"; result '{"stopReason":"end_turn"}' ;;
    *'"id"'*) result '{}' ;;
  esac
done
"#;

#[test]
fn an_installed_agent_is_put_on_the_conversations_model_and_back() {
    build_engine();
    let home = home("chat-model-agent");
    let bin = self::home("chat-model-agent-bin");
    let agent = bin.join("agent.sh");
    fs::write(&agent, CHOOSING_AGENT).unwrap();
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
    let _service = real_engine(&home);
    let mut w = Window::connect(&home);
    let bot = working_bot(&mut w, &home, &agent, "Ada", &[]);
    let dir = home.join("bots").join(&bot);
    let conversation = current(&mut w, &bot);
    say(&mut w, &bot, &conversation, "p1");
    ended(&mut w);
    choose(&mut w, &bot, &conversation, "m2");
    say(&mut w, &bot, &conversation, "p2");
    ended(&mut w);
    // Nothing is chosen for the bot: it is on what the agent was on by itself.
    routine(&mut w, &bot);
    say(&mut w, &bot, &conversation, "p3");
    ended(&mut w);
    assert_eq!(
        complete_lines(&dir.join("did.log")),
        ["prompt", "m2", "prompt", "m1", "prompt", "m2", "prompt"]
    );

    routine(&mut w, &bot);
    fs::write(dir.join("gone"), "").unwrap();
    for text in ["p4", "p5"] {
        say(&mut w, &bot, &conversation, text);
        ended(&mut w);
        let said = notices(&mut w, &bot, &conversation);
        assert!(said.len() == 1 && said[0].contains("M Two"), "{said:?}");
    }
    let did = complete_lines(&dir.join("did.log"));
    assert!(!did[7..].contains(&"m2".to_owned()), "{did:?}");
}
