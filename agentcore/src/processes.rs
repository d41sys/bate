//! The processes an agent started. It may run a command in a process group, or a session, of its
//! own (Claude Code and Codex do), where ending the agent's group does not reach it.

use crate::tools::kill_group;

/// A running process. Its start tells it from a later one with the same number.
#[derive(PartialEq)]
pub struct Process {
    pid: i32,
    started: (u64, u64),
}

/// Adds what runs under the process `parent` now to `seen`, and leaves out what is over.
pub fn add_under(parent: i32, seen: &mut Vec<Process>) {
    seen.retain(runs);
    for pid in under(parent) {
        if let Some(started) = started(pid) {
            let process = Process { pid, started };
            if !seen.contains(&process) {
                seen.push(process);
            }
        }
    }
}

/// Ends the process `agent`, which leads its process group, with everything that runs under it.
/// Of `before`, seen under it earlier, what still runs is ended too: it may have lost the
/// parent that led to it.
pub fn end(agent: i32, before: &[Process]) {
    end_all(vec![agent], before);
    // One that is over by itself has no group to ask for, and may have left some of it.
    kill_group(agent);
}

/// Ends everything that runs under this process, and what still runs of `before`.
pub fn end_ours(before: &[Process]) {
    end_all(under(std::process::id() as i32), before);
}

fn under(parent: i32) -> Vec<i32> {
    let mut found = vec![parent];
    let mut next = 0;
    while let Some(&pid) = found.get(next) {
        add_children(pid, &mut found);
        next += 1;
    }
    found.remove(0);
    found
}

fn runs(process: &Process) -> bool {
    started(process.pid) == Some(process.started)
}

fn end_all(mut found: Vec<i32>, before: &[Process]) {
    found.extend(before.iter().filter(|p| runs(p)).map(|p| p.pid));
    // A process that is held starts no other. One may have been starting as it was held, so
    // they are looked through until nothing is new.
    loop {
        let known = found.len();
        let mut next = 0;
        while let Some(&pid) = found.get(next) {
            // SAFETY: plain syscall; a process that is gone only returns ESRCH.
            unsafe { libc::kill(pid, libc::SIGSTOP) };
            add_children(pid, &mut found);
            next += 1;
        }
        if found.len() == known {
            break;
        }
    }
    // SAFETY: plain syscall without preconditions.
    let ours = unsafe { libc::getpgrp() };
    let mut groups = Vec::new();
    for &pid in &found {
        // SAFETY: plain syscall; a process that is gone only returns -1.
        let group = unsafe { libc::getpgid(pid) };
        if group > 1 && group != ours && !groups.contains(&group) {
            groups.push(group);
        }
    }
    for group in groups {
        kill_group(group);
    }
    for pid in found {
        // SAFETY: as above; this one is for a process that is in our own group.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// Adds the children of `pid` that are not in `found` yet.
#[cfg(target_os = "macos")]
fn add_children(pid: i32, found: &mut Vec<i32>) {
    let mut children = vec![0i32; 64];
    loop {
        let size = std::mem::size_of_val(&children[..]) as i32;
        // SAFETY: the buffer is `size` bytes long, and the call writes no more than that.
        let count = unsafe { libc::proc_listchildpids(pid, children.as_mut_ptr().cast(), size) };
        let count = usize::try_from(count).unwrap_or(0);
        if count < children.len() {
            children.truncate(count);
            break;
        }
        children.resize(children.len() * 2, 0);
    }
    for child in children {
        if child > 1 && !found.contains(&child) {
            found.push(child);
        }
    }
}

#[cfg(target_os = "macos")]
fn started(pid: i32) -> Option<(u64, u64)> {
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: a plain C struct, for which all zeroes is a value; the call writes at most `size`
    // bytes into it.
    let (info, written) = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let into = (&raw mut info).cast();
        let written = libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, into, size);
        (info, written)
    };
    (written == size).then_some((info.pbi_start_tvsec, info.pbi_start_tvusec))
}

// The service runs on macOS only. Elsewhere the engine ends the agent's group and no more.
#[cfg(not(target_os = "macos"))]
fn add_children(_pid: i32, _found: &mut Vec<i32>) {}

#[cfg(not(target_os = "macos"))]
fn started(_pid: i32) -> Option<(u64, u64)> {
    None
}
