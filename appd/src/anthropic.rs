//! What is asked of Anthropic's API before a Claude key is kept (`check_provider`): the models the
//! key may use, and one request of one token, which says whether its account can be billed. A
//! failure is a code and a sentence with what to do. The key goes to the server in `x-api-key`,
//! to no redirect, and into no message.

use serde_json::{Value, json};
use std::time::Duration;

/// The version of the API the requests are written for.
pub const VERSION: &str = "2023-06-01";

const TIMEOUT: Duration = Duration::from_secs(20);

/// A code of `PROTOCOL.md` and the sentence for the person.
pub type Failure = (&'static str, String);

/// `GET <base>/models` or `POST <base>/messages`, where `<base>` ends in `/v1` or is given it.
fn ask(base: &str, path: &str, key: &str, body: Option<&Value>) -> Result<Value, Failure> {
    if !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err((
            "key_refused",
            "This is not an API key: a key has no spaces and only plain letters, digits and \
             signs. Copy it again from the Claude Console."
                .into(),
        ));
    }
    let base = base.trim_end_matches('/');
    let v1 = if base.ends_with("/v1") { "" } else { "/v1" };
    let url = format!("{base}{v1}/{path}");
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build();
    let agent: ureq::Agent = config.into();
    let request = ureq::http::Request::builder()
        .uri(&url)
        .header("x-api-key", key)
        .header("anthropic-version", VERSION);
    let response = match body {
        Some(body) => request
            .method("POST")
            .header("content-type", "application/json")
            .body(body.to_string().into_bytes()),
        None => request.method("GET").body(Vec::new()),
    }
    .map_err(ureq::Error::from)
    .and_then(|request| agent.run(request));
    let unreachable = || {
        let host = url
            .parse::<ureq::http::Uri>()
            .ok()
            .and_then(|u| u.host().map(str::to_owned));
        (
            "unreachable",
            format!(
                "Bate cannot reach {}. Check your internet connection, then try again.",
                host.as_deref().unwrap_or("the server")
            ),
        )
    };
    let Ok(mut response) = response else {
        return Err(unreachable());
    };
    let status = response.status().as_u16();
    let Ok(text) = response.body_mut().read_to_string() else {
        return Err(unreachable());
    };
    let answer = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    if status == 200 && answer.is_object() {
        return Ok(answer);
    }
    let model = body.and_then(|b| b["model"].as_str());
    Err(refusal(status, &answer, key, model))
}

/// The sentence for an answer that is not 200. `model` is the one the request named, if it named
/// one: only when that is what was refused is another one worth choosing.
fn refusal(status: u16, answer: &Value, key: &str, model: Option<&str>) -> Failure {
    let error = &answer["error"];
    let kind = error["type"].as_str().unwrap_or("");
    let message = error["message"].as_str().unwrap_or("");
    // A spend limit comes as a 400 or a 429; only its words or its code tell it apart.
    let spent = message.contains("API usage limits")
        || error["details"]["error_code"] == "enforced_spend_limit_reached";
    // A key made for a whole organization has to name a workspace with each request.
    let unscoped =
        message.contains("anthropic-workspace-id") || message.contains("scoped to a workspace");
    let the_model = matches!(status, 400 | 403 | 404)
        && model.is_some_and(|m| message.starts_with("model:") || names(message, m));
    // The server's own words: bounded, one line, and never with the key in them.
    let said = || {
        let said: String = message
            .replace(key, "[key]")
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(200)
            .collect();
        match said.trim().trim_end_matches('.') {
            "" => format!("status {status}"),
            said => said.to_owned(),
        }
    };
    match status {
        300..=399 => (
            "redirected",
            "The server answered with a redirect to another address. Bate does not follow \
             redirects with your key, so nothing was sent on."
                .into(),
        ),
        401 => (
            "key_refused",
            "Anthropic does not accept this key. Copy it again from the Claude Console, or make \
             a new one there."
                .into(),
        ),
        _ if unscoped => (
            "needs_workspace",
            "This key works in more than one workspace, and Bate cannot name one. In the Claude \
             Console, make a key scoped to one workspace and use that."
                .into(),
        ),
        _ if spent => (
            "no_credit",
            "The account of this key has reached its spend limit. Raise it under Spend limits in \
             the Claude Console, or wait until the limit resets."
                .into(),
        ),
        _ if status == 402 || kind == "billing_error" || message.contains("credit balance") => (
            "no_credit",
            "The account of this key has no credit. Add credit under Billing in the Claude \
             Console, then try again."
                .into(),
        ),
        _ if the_model => (
            "model_refused",
            format!(
                "Anthropic refused this model: {}. Choose another model.",
                said()
            ),
        ),
        403 => (
            "key_refused",
            "Anthropic does not let this key do that. Check what the key may use in the Claude \
             Console, or make a new one there."
                .into(),
        ),
        429 => (
            "rate_limited",
            "Anthropic says this key has sent too many requests. Wait a minute, then try again."
                .into(),
        ),
        500.. => (
            "server_error",
            format!("Anthropic's server answered with an error ({status}). Try again in a moment."),
        ),
        _ => (
            "request_refused",
            format!(
                "Anthropic refused the request: {}. Check the key and its workspace in the \
                 Claude Console.",
                said()
            ),
        ),
    }
}

/// Whether `message` names `model`, as a word of its own.
fn names(message: &str, model: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
    message.match_indices(model).any(|(at, _)| {
        !message[..at].chars().next_back().is_some_and(part)
            && !message[at + model.len()..].chars().next().is_some_and(part)
    })
}

/// `{models: [{id, name}], preferred}`: the models the key may use that are not being retired
/// (all of them when every one is), the newest first as Anthropic lists them, and the one to start
/// with: the first of the balanced line (`sonnet`), else the first. No model is named here, so
/// none goes stale.
pub fn models(base: &str, key: &str) -> Result<Value, Failure> {
    let answer = ask(base, "models?limit=1000", key, None)?;
    let mut listed: Vec<&Value> = answer["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["id"].is_string())
        .collect();
    let current = |m: &&Value| m["lifecycle"].as_str().is_none_or(|l| l == "active");
    if listed.iter().any(current) {
        listed.retain(current);
    }
    let preferred = listed
        .iter()
        .find(|m| m["line"] == "sonnet")
        .or_else(|| listed.first())
        .map(|m| m["id"].clone());
    let Some(preferred) = preferred else {
        return Err((
            "models_failed",
            "Anthropic lists no model for this key. Type the name of a model it may use.".into(),
        ));
    };
    let models: Vec<Value> = listed
        .iter()
        .map(|m| {
            let name = m["display_name"].as_str().unwrap_or_default();
            let id = m["id"].as_str().unwrap_or_default();
            json!({"id": id, "name": if name.is_empty() { id } else { name }})
        })
        .collect();
    Ok(json!({"models": models, "preferred": preferred}))
}

/// Whether a turn of `model` would be answered and billed: one request for one token.
pub fn check(base: &str, key: &str, model: &str) -> Result<Value, Failure> {
    let body = json!({
        "model": model,
        "max_tokens": 1,
        "messages": [{"role": "user", "content": "Hi"}],
    });
    ask(base, "messages", key, Some(&body)).map(|_| json!({}))
}
