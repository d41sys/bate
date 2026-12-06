# channel-slack Workplace

`channel-slack` is a Tier-1 out-of-process Slack Socket Mode workplace for Bate. Bate runs `server.py` once per project over the Unix domain socket in `BATE_MCP_SOCKET` and stops it when standard input closes.

## Architecture

- **Transport**: MCP JSON-RPC 2.0 (`protocolVersion: "2025-11-25"`) over HTTP on `BATE_MCP_SOCKET`, using only the Python standard library.
- **Network boundary**: Declared in `workplace.json` (`needs.hosts`: `slack.com`, `wss-primary.slack.com`). Bate holds the program to those hosts.
- **Inbound events**: Socket Mode envelopes are acknowledged with `{"envelope_id": ...}` and normalized into `notifications/bate/event` notifications on topic `channel.slack.message` (source `channel-slack`), strictly bounded to `<= 64 KiB` UTF-8 with no secret or header fields.
- **Status surface**: Exposed as an MCP resource at `slack://status` (`application/vnd.bate.table+json`) showing connection state, bot user ID, group gating, and event counters with zero secrets.

## Secrets

Secret values are never stored on disk, logged, or returned in tool responses or surfaces. Outbound requests build scoped `bate/resolve_secret` JSON-RPC calls:

- `slack_bot_token` (scoped to `slack.com`) for Web API actions (`chat.postMessage`)
- `slack_app_token` (scoped to `slack.com` / `wss-primary.slack.com`) for Socket Mode connections

Requests for any host outside `slack.com` and `wss-primary.slack.com`, or containing `bot`/`botId` fields, are rejected.

## Group Mention Gating and Bot-Loop Suppression

- **Bot-loop suppression**: Inbound events with `bot_id`, `bot_profile`, `subtype == "bot_message"`, or `user == bot_user_id` are acknowledged and dropped.
- **Direct messages**: Messages in direct-message channels (`channel_type == "im"`) are emitted.
- **Group and public channels**: Dropped by default (`allow_groups = False`). When opted in (`BATE_SLACK_ALLOW_GROUPS=1` / `allow_groups = True`), a message is emitted only when `event.type == "app_mention"` or the message text explicitly mentions `<@BOT_USER_ID>`.

## Tools

| Tool | Read-only mark | Purpose |
|---|---|---|
| `slack_channel_status` | `readOnlyHint: true` | Connection state, `allow_groups`, bot user ID, event counts, and secret-free config summary |
| `slack_list_channels` | `readOnlyHint: true` | Bounded list of tracked channels |
| `slack_post_message` | `openWorldHint: true` | Validate and post a bounded message (`<= 4000` chars) to a channel |
| `slack_reply_thread` | `openWorldHint: true` | Validate and reply inside a thread (`channel`, `thread_ts`, `text`) |

## Verification

```sh
python3 -B -W error -m unittest -v plugins/test_channel_slack.py
```
