//! What the made-up service says to the commands of Settings, for a picture of the screen and for
//! a window run with `--fixture`: a ChatGPT sign-in, no model server, a network that is open with
//! one paired device, a helper that has two of its permissions known, a Quick Ask shortcut and an
//! update that is ready. A test that wants another answer gives it (`Fixture::answer`).

use crate::app::picture_now;
use serde_json::{Value, json};

/// The answer to `command`, or none when it is not a command of Settings.
pub fn answer(command: &str) -> Option<Value> {
    let at = picture_now();
    let update = json!({"state": "ready", "current": "0.9.0", "available": "0.9.1", "error": null});
    Some(match command {
        "get_chatgpt" => json!({"signedIn": true}),
        "sign_in_chatgpt" => json!({"url": "https://auth.example.net/sign-in"}),
        "get_keychain" => json!({"refused": false}),
        "get_provider" => json!({"url": null, "hasKey": false, "fromEnv": false}),
        "list_providers" => json!({"providers": []}),
        "lan_status" => json!({
            "on": true,
            "port": 8443,
            "urls": ["https://192.168.1.20:8443"],
            "tailscaleUrls": [],
            "fingerprint": "AB:12:CD:34:EF:56:AB:12:CD:34:EF:56:AB:12:CD:34",
            "devices": [{"id": "dev1", "name": "Sam's phone",
                "createdAt": at - 12 * 86_400_000, "lastSeen": at - 12 * 60_000}],
        }),
        "pair_device" => json!({"code": "739204", "expiresAt": at + 5 * 60_000}),
        "get_helper" => json!({"installed": true, "path": "/Applications/Bate Helper.app",
            "connected": true, "accessibility": true, "screenRecording": false,
            "fullDiskAccess": null}),
        "get_about_you" => {
            json!({"text": "Call me Sam. I look after an orchard in the valley."})
        }
        "list_saved_prompts" => json!({"prompts": [
            {"name": "customer", "text": "Rewrite this for a customer, short and friendly: {cursor}"},
            {"name": "week", "text": "Look through my notes of this week.\nList what is done, what waits, and what I promised to whom."},
        ]}),
        "get_quick_ask" | "set_quick_ask" => {
            json!({"shortcut": "Ctrl+Alt+Space", "selection": true, "screenshot": false})
        }
        "get_shortcuts_folder" | "set_shortcuts_folder" => json!({"shortcutsFolder": null}),
        "get_notifications" | "set_notifications" => json!({
            "level": "approvals_only",
            "quietStart": "22:00",
            "quietEnd": "08:00",
            "snoozeUntilMs": 0,
            "done": "long"
        }),
        "get_update" | "check_update" => update,
        "install_update" => json!({"state": "waiting", "current": "0.9.0",
            "available": "0.9.1", "error": null}),
        "get_restored" => json!({"at": at - 3 * 3_600_000, "made": at - 86_400_000,
            "aside": "/Users/sam/Library/Application Support/Bate/before-restore-1782900000000",
            "again": ["the connector notes of Maple"], "wentBack": false}),
        "make_backup" => json!({"path": "/Volumes/Orchard/Bate 2026-07-01 at 09.30.05.batebackup",
            "bytes": 48_300_000, "bots": 3, "conversations": 12, "leftOut": 0, "leftOutNames": []}),
        "check_backup" => {
            json!({"id": "b1", "at": at - 86_400_000, "bots": 3, "conversations": 12})
        }
        "restore_backup" | "undo_restore" => json!({}),
        "export_report" => json!({"path": "/exports/report.zip"}),
        "set_lan"
        | "set_provider"
        | "set_provider_profile"
        | "delete_provider_profile"
        | "sign_out_chatgpt"
        | "ask_keychain"
        | "remove_device"
        | "open_helper_settings" => json!({}),
        _ => return None,
    })
}
