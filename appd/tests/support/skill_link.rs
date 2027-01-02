//! A skill from a link, through the service's socket, with a stand-in for GitHub.

use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const SKILL: &str = "---\nname: pdf-forms\ndescription: Fill in PDF forms.\n---\nRun `fill.sh`.\n";
const SCRIPT: &str = "#!/bin/sh\necho filled\n";

/// A GitHub with the repository `ann/tools`, whose files a test may change meanwhile.
struct Repo {
    host: FileHost,
    /// Whole replies by address.
    replies: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Repo {
    /// The branch is `feat/new`, and `files` are its files, each with its mode.
    fn of(files: &[(&str, &str, &str)]) -> Repo {
        let replies: Arc<Mutex<HashMap<String, Vec<u8>>>> = Default::default();
        let served = replies.clone();
        let host = FileHost::start(move |path, _| {
            let known = served.lock().unwrap().get(path).cloned();
            // GitHub's answer for a branch that a repository does not have.
            let unknown = if path.starts_with("/api/repos/ann/tools/commits/") {
                422
            } else {
                404
            };
            known.unwrap_or_else(|| reply(unknown, b"{}"))
        });
        let repo = Repo { host, replies };
        for name in ["HEAD", "feat/new"] {
            let path = format!("/api/repos/ann/tools/commits/{name}");
            repo.serve(&path, reply(200, COMMIT.as_bytes()));
        }
        let mut tree = Vec::new();
        for (path, mode, text) in files {
            tree.push(json!({"path": path, "mode": mode, "type": "blob", "size": text.len()}));
            repo.file(path, text);
        }
        let list = json!({"sha": COMMIT, "truncated": false, "tree": tree}).to_string();
        let path = format!("/api/repos/ann/tools/git/trees/{COMMIT}?recursive=1");
        repo.serve(&path, reply(200, list.as_bytes()));
        repo
    }

    fn serve(&self, path: &str, whole: Vec<u8>) {
        self.replies.lock().unwrap().insert(path.to_owned(), whole);
    }

    /// How the commit stands to the main branch.
    fn stands(&self, status: &str) {
        let path = format!("/api/repos/ann/tools/compare/HEAD...{COMMIT}?per_page=1");
        let said = json!({"status": status}).to_string();
        self.serve(&path, reply(200, said.as_bytes()));
    }

    fn file(&self, path: &str, text: &str) {
        self.serve(&raw(path), reply(200, text.as_bytes()));
    }

    fn service(&self, home: &Path) -> Service {
        Service::start_with(home, |c| {
            c.env("APPD_ENGINE", home.join("fake-engine"))
                .env("BATE_GITHUB", &self.host.base);
        })
    }
}

fn raw(path: &str) -> String {
    format!("/raw/ann/tools/{COMMIT}/{path}")
}

fn two_skills() -> Repo {
    Repo::of(&[
        ("README.md", "100644", "Tools."),
        ("skills/pdf/SKILL.md", "100644", SKILL),
        ("skills/pdf/bin/fill.sh", "100755", SCRIPT),
        (
            "skills/other/SKILL.md",
            "100644",
            "---\nname: other\ndescription: Other.\n---\nHow.\n",
        ),
    ])
}

/// The fields of an install of what `seen` shows.
fn shown(bot: &str, seen: &Value) -> Value {
    json!({"bot": bot, "repository": seen["source"]["repository"], "folder": seen["source"]["folder"],
        "commit": seen["source"]["commit"], "sha256": seen["sha256"]})
}

fn redirect(to: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 -\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        .into_bytes()
}

#[test]
fn a_skill_from_a_link_is_shown_whole_and_installed_off_only_as_it_was_shown() {
    let home = home("skill-link");
    let repo = two_skills();
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let (bot, other) = (w.create_bot(), w.create_bot());

    // A repository with more than one: they are named, and nothing is taken.
    let all = w.ok(
        "preview_skill_link",
        json!({"link": "https://github.com/ann/tools"}),
    );
    assert_eq!(
        all["choices"],
        json!([{"folder": "skills/other"}, {"folder": "skills/pdf"}])
    );
    assert!(all.get("sha256").is_none());

    // The branch of this link has a slash in its name.
    let seen = w.ok(
        "preview_skill_link",
        json!({"link": "https://github.com/ann/tools/tree/feat/new/skills/pdf"}),
    );
    let source = json!({"repository": "ann/tools", "folder": "skills/pdf", "commit": COMMIT});
    assert_eq!(seen["source"], source);
    assert_eq!(
        seen["files"],
        json!([
            {"path": "SKILL.md", "size": SKILL.len(), "text": SKILL},
            {"path": "bin/fill.sh", "size": SCRIPT.len(), "runnable": true, "text": SCRIPT},
        ])
    );
    assert_eq!(
        w.ok("list_skills", json!({"bot": bot}))["skills"],
        json!([])
    );

    w.ok("install_skill_link", shown(&bot, &seen));
    let listed = w.ok("list_skills", json!({"bot": bot}))["skills"].clone();
    assert_eq!(listed[0]["name"], "pdf-forms");
    assert_eq!(listed[0]["enabled"], false);
    assert_eq!(listed[0]["source"], source);
    let folder = home.join("bots").join(&bot).join("skills/pdf-forms");
    assert_eq!(fs::read_to_string(folder.join("SKILL.md")).unwrap(), SKILL);
    assert_eq!(
        fs::read_to_string(folder.join("bin/fill.sh")).unwrap(),
        SCRIPT
    );

    // A file is another one at the install than at the look.
    repo.file("skills/pdf/bin/fill.sh", "#!/bin/sh\necho taken!\n");
    assert_eq!(
        refused(&mut w, "install_skill_link", shown(&other, &seen)),
        "skill_changed"
    );
    assert_eq!(
        w.ok("list_skills", json!({"bot": other}))["skills"],
        json!([])
    );
    staging_is_empty(&home);
}

#[test]
fn a_link_that_leads_to_another_host_or_into_this_mac_is_refused_unasked() {
    let home = home("skill-link-hosts");
    let repo = two_skills();
    let elsewhere = FileHost::start(|_, _| reply(200, COMMIT.as_bytes()));
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let seen = w.ok(
        "preview_skill_link",
        json!({"link": "https://github.com/ann/tools/tree/feat/new/skills/pdf"}),
    );

    let asked = repo.host.hits();
    for link in [
        format!("http://{}/ann/tools", elsewhere.addr()),
        format!("https://{}/ann/tools", elsewhere.addr()),
        format!("https://github.com@{}/ann/tools", elsewhere.addr()),
        "https://localhost/ann/tools".into(),
        "https://192.168.1.1/ann/tools".into(),
        "https://github.com:8443/ann/tools".into(),
        "https://github.com.example.com/ann/tools".into(),
        "http://github.com/ann/tools".into(),
        "https://github.com/ann/tools/tree/main/%2e%2e/%2e%2e".into(),
    ] {
        assert_eq!(
            refused(&mut w, "preview_skill_link", json!({"link": link})),
            "invalid_link",
            "{link}"
        );
    }
    assert_eq!(repo.host.hits(), asked);

    // GitHub itself sends on: for the commit, and for one file at the install.
    repo.serve(
        "/api/repos/ann/tools/commits/HEAD",
        redirect(&elsewhere.url("/commit")),
    );
    assert_eq!(
        refused(
            &mut w,
            "preview_skill_link",
            json!({"link": "https://github.com/ann/tools"})
        ),
        "link_failed"
    );
    repo.serve(
        &raw("skills/pdf/SKILL.md"),
        redirect(&elsewhere.url("/SKILL.md")),
    );
    assert_eq!(
        refused(&mut w, "install_skill_link", shown(&bot, &seen)),
        "link_failed"
    );
    assert_eq!(elsewhere.hits(), 0);
    assert_eq!(
        w.ok("list_skills", json!({"bot": bot}))["skills"],
        json!([])
    );
}

#[test]
fn a_commit_of_someone_elses_copy_is_said_to_be_one_whatever_the_link_calls_it() {
    let home = home("skill-link-fork");
    let repo = two_skills();
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let pull = "/api/repos/ann/tools/commits/pull/7/head";
    let sha = format!("/api/repos/ann/tools/commits/{COMMIT}");
    for path in [pull, &sha] {
        repo.serve(path, reply(200, COMMIT.as_bytes()));
    }
    let branch = json!({"ref": "refs/heads/feat/new"}).to_string();
    repo.serve(
        "/api/repos/ann/tools/git/ref/heads/feat/new",
        reply(200, branch.as_bytes()),
    );
    let mut unverified = |at: &str| {
        let link = format!("https://github.com/ann/tools/tree/{at}");
        w.ok("preview_skill_link", json!({"link": link}))["source"]["unverified"] == true
    };
    // GitHub does not say how it stands.
    assert!(unverified(COMMIT));
    repo.stands("diverged");
    assert!(unverified(COMMIT));
    assert!(unverified(&format!("{COMMIT}/skills/pdf")));
    assert!(unverified("pull/7/head/skills/pdf"));
    // A branch of the repository itself, not in the main one yet.
    assert!(!unverified("feat/new/skills/pdf"));
    repo.stands("behind");
    assert!(!unverified(COMMIT));
}

#[test]
fn a_copy_of_a_skill_from_a_link_stays_off_and_says_the_same_of_where_it_is_from() {
    let home = home("skill-link-copy");
    let repo = two_skills();
    repo.serve(
        &format!("/api/repos/ann/tools/commits/{COMMIT}"),
        reply(200, COMMIT.as_bytes()),
    );
    repo.stands("diverged");
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let (bot, other) = (w.create_bot(), w.create_bot());
    let link = format!("https://github.com/ann/tools/tree/{COMMIT}/skills/pdf");
    let seen = w.ok("preview_skill_link", json!({"link": link}));
    w.ok("install_skill_link", shown(&bot, &seen));
    let copy = json!({"bot": other, "fromBot": bot, "name": "pdf-forms"});
    w.ok("install_skill", copy.clone());
    let source = json!({"repository": "ann/tools", "folder": "skills/pdf", "commit": COMMIT, "unverified": true});
    for of in [&bot, &other] {
        let listed = w.ok("list_skills", json!({"bot": of}))["skills"].clone();
        assert_eq!(listed[0]["source"], source);
        assert_eq!(listed[0]["enabled"], false);
    }

    w.ok(
        "set_skill_enabled",
        json!({"bot": bot, "name": "pdf-forms", "enabled": true}),
    );
    w.ok("install_skill", copy);
    let listed = w.ok("list_skills", json!({"bot": other}))["skills"].clone();
    assert_eq!(listed[0]["enabled"], true);
    assert_eq!(listed[0]["source"], source);

    // The files of a folder on this Mac are not said to be from that link.
    let folder = home.join("bots").join(&bot).join("skills/pdf-forms");
    w.ok("install_skill", json!({"bot": other, "path": folder}));
    let listed = w.ok("list_skills", json!({"bot": other}))["skills"].clone();
    assert!(listed[0].get("source").is_none());
}

#[test]
fn a_skill_with_more_text_than_can_be_shown_is_neither_shown_nor_installed() {
    let home = home("skill-link-long");
    let long = "a".repeat(1 << 20);
    let names: Vec<String> = (1..=8).map(|n| format!("a{n}.txt")).collect();
    let mut files = vec![("SKILL.md", "100644", SKILL)];
    files.extend(names.iter().map(|n| (n.as_str(), "100644", long.as_str())));
    files.push(("run.sh", "100755", SCRIPT));
    let repo = Repo::of(&files);
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    assert_eq!(
        refused(
            &mut w,
            "preview_skill_link",
            json!({"link": "https://github.com/ann/tools"})
        ),
        "invalid_skill"
    );
    let unseen = json!({"bot": bot, "repository": "ann/tools", "folder": "", "commit": COMMIT,
        "sha256": "0".repeat(64)});
    assert_eq!(
        refused(&mut w, "install_skill_link", unseen),
        "invalid_skill"
    );
    assert_eq!(
        w.ok("list_skills", json!({"bot": bot}))["skills"],
        json!([])
    );
    staging_is_empty(&home);
}

#[test]
fn a_repository_without_a_skill_says_so_in_one_sentence() {
    let home = home("skill-link-none");
    let repo = Repo::of(&[("README.md", "100644", "Nothing here.")]);
    let _service = repo.service(&home);
    let mut w = Window::connect(&home);
    let said = w.err(
        "preview_skill_link",
        json!({"link": "https://github.com/ann/tools"}),
    );
    assert_eq!(said["code"], "invalid_skill");
    let words = said["error"].as_str().unwrap();
    assert!(
        words.contains("ann/tools") && !words.contains(". "),
        "{words}"
    );
}
