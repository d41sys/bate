//! `appd`: the per-user background service. It owns every bot, its engine,
//! the prompt ledger, open questions, routines and connectors, so work goes on
//! while no window is open. The window protocol is in `PROTOCOL.md`.

mod adapters;
mod anthropic;
mod apple;
mod attach;
mod backup;
mod botfile;
mod browser;
mod catalog;
mod changes;
mod channels;
mod chat_export;
mod chatgpt;
mod claude_code;
mod cli;
mod clients;
mod core;
mod cred_proxy;
mod desktop;
mod doctor;
mod download;
mod egress;
mod filmstrip;
mod find_files;
mod from_claude;
mod gate;
mod heartbeat;
mod hooks;
mod keychain;
mod lan;
mod launch;
mod limit;
mod listen;
mod log;
mod login_item;
mod login_path;
mod markdown;
mod mcp_bridge;
mod mcp_server;
mod memory;
mod memory_vec;
mod notify;
mod oauth;
mod outgoing;
mod paths;
mod pdf;
mod plugins;
mod power;
mod precheck;
mod prices;
mod project_server;
mod proxy;
mod push;
mod recipes;
mod report;
mod roles;
mod run_diff;
mod scan;
mod schedule;
mod skill_draft;
mod skill_link;
mod skills;
mod store;
mod surfaces;
mod sys;
mod tokens;
mod turn_files;
mod undo;
mod update;
mod usage;
mod vault;
mod week;
mod workplaces;

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;

use sys::log;

const USAGE: &str = "usage:
  appd              serve (launchd runs this)
  appd status [--json]
                    print whether the service is running, its version and bot count
  appd doctor [--json]
                    run read-only health checks on data folder, socket, database, engine, helper and logs
  appd run --bot <id-or-name> [--json] [--timeout <secs>] [--detach] [--conversation <id>] <prompt>
                    send a prompt to a bot and print its reply (cancels on timeout unless --detach)
  appd browser --bot <id-or-name> <action> [args...] [--json] [--timeout <secs>]
                    drive a bot's browser through its permission and approval rules
  appd mcp [serve] --bot <id-or-name> [--mode all|browser|memory|desktop]
                    serve a bot's local tools over stdio JSON-RPC 2.0 MCP
  appd launch       register this appd with launchd and start it; from Bate.app, as the app's login item
  appd restart      start the service anew, in place of one of another build
  appd unregister   stop the service and remove its registration
  appd gate chatgpt [model]
                    sign in to ChatGPT in the browser, send one request, print the reply
  appd keychain ask <account>
                    read one secret with macOS's questions on; the service starts this itself
  appd update keygen
                    print a new key for signing releases (a private and a public half)
  appd update key   print the public key this app takes updates from, or nothing when it takes none
  appd update sign <archive> <version> [url]
                    print the signed feed.json for a release archive; the private key is in $BATE_UPDATE_KEY";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str);
    let second = args.get(1).map(String::as_str);
    let result = match (first, second) {
        (None, _) => serve(),
        (Some("-h" | "--help"), _) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        (Some("status"), flag) => match (flag, args.get(2)) {
            (None, None) => doctor::status(false),
            (Some("--json"), None) => doctor::status(true),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        (Some("doctor"), flag) => {
            let json = match (flag, args.get(2)) {
                (None, None) => false,
                (Some("--json"), None) => true,
                _ => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            };
            return match doctor::doctor(json) {
                Ok(true) => ExitCode::SUCCESS,
                Ok(false) => ExitCode::FAILURE,
                Err(e) => {
                    log!("appd: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        (Some("run"), _) => return cli::cmd_run(&args[1..]),
        (Some("browser"), _) => return cli::cmd_browser(&args[1..]),
        (Some("mcp"), _) => return cli::cmd_mcp(&args[1..]),
        (Some("gate"), Some("chatgpt")) => gate::chatgpt(args.get(2).cloned()),
        (Some("keychain"), Some("ask")) => match args.get(2) {
            Some(account) => keychain::ask(account).map_err(io::Error::other),
            None => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        },
        (Some("update"), Some("keygen")) => update::keygen(),
        (Some("update"), Some("key")) => {
            update::print_key();
            Ok(())
        }
        (Some("update"), Some("sign")) => update::sign(
            args.get(2).cloned(),
            args.get(3).cloned(),
            args.get(4).cloned(),
        ),
        (Some("launch"), _) => launch::start(),
        (Some("restart"), _) => launch::restart(),
        (Some("unregister"), _) => launch::stop().map(|removed| {
            if !removed {
                println!("not registered");
            }
        }),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log!("appd: {e}");
            ExitCode::FAILURE
        }
    }
}

fn serve() -> io::Result<()> {
    let home = paths::home();
    // The home folder may itself be a link (a folder kept on another disk); the folders Bate
    // makes inside it are not. Private files are never written through a link.
    sys::create_private_dir(&fs::canonicalize(&home).unwrap_or_else(|_| home.clone()))?;
    for dir in [paths::run_dir(), paths::logs()] {
        sys::create_private_dir(&dir)?;
    }
    let Some(_lock) = sys::try_lock(&paths::lock())? else {
        // Exit 0: launchd must not restart a second copy.
        log!("another appd is already serving {}", home.display());
        return Ok(());
    };
    // Only the instance that holds the lock owns (and rotates) the log file.
    log::init(&paths::logs())?;
    login_path::keep_in(home.join("login-path"));
    backup::drop_parts(&home);
    skills::sweep();
    plugins::sweep();
    let (tx, rx) = mpsc::channel();
    // Before anything reads a secret: the service never waits for a question of macOS.
    let ended = tx.clone();
    keychain::serve(move || drop(ended.send(core::Msg::KeychainAsked)));
    // A backup that waits for its place takes it before the data is opened.
    backup::finish(&fs::canonicalize(&home)?, sys::now_ms())?;
    let store = store::Store::open(&paths::db()).map_err(io::Error::other)?;
    botfile::sweep(&store);
    let socket = paths::socket();
    // The lock is ours, so a socket file left here is stale.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let accept_tx = tx.clone();
    thread::spawn(move || clients::accept_loop(listener, accept_tx));
    // The connectors' programs must not outlive the service.
    let stop_tx = tx.clone();
    sys::on_terminate(move || drop(stop_tx.send(core::Msg::Shutdown)))?;
    log!("serving {} (pid {})", home.display(), std::process::id());
    let hook_port = hooks::start(tx.clone())
        .inspect_err(|e| log!("webhooks are off: {e}"))
        .ok();
    let egress = egress::start(tx.clone(), None)
        .inspect_err(|e| log!("the network limit's proxy is off: {e}"))
        .ok();
    let cred_proxy = cred_proxy::CredProxy::start()
        .inspect_err(|e| log!("the credential proxy is off: {e}"))
        .ok();
    let lan = lan::Lan::start();
    let beat = std::sync::Arc::new(heartbeat::Heartbeat::new());
    heartbeat::watch_service(beat.clone());
    core::Core::new(store, tx, hook_port, egress, cred_proxy, lan, beat).run(rx);
    Ok(())
}
