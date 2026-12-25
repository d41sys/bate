//! The processes an agent started. It may run a command in a process group, or a session, of its
//! own (Claude Code and Codex do), where ending the agent's group does not reach it.

use crate::tools::kill_group;

/// A running process. Its start tells it from a later one with the same number.
pub struct Process {
    pid: i32,
    started: (u64, u64),
}

/// What runs under the process `agent` now, itself left out.
pub fn under(agent: i32) -> Vec<Process> {
    let mut found = vec![agent];
    let mut next = 0;
    while let Some(&pid) = found.get(next) {
        add_children(pid, &mut found);
        next += 1;
    }
    found[1..]
        .iter()
        .filter_map(|&pid| started(pid).map(|started| Process { pid, started }))
        .collect()
}

/// Ends the process `agent`, which leads its process group, with everything that runs under it.
/// Of `before`, seen under it earlier, what still runs is ended too: it may have lost the
/// parent that led to it.
pub fn end(agent: i32, before: &[Process]) {
    let mut found = vec![agent];
    found.extend(
        before
            .iter()
            .filter(|p| started(p.pid) == Some(p.started))
            .map(|p| p.pid),
    );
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
    let mut groups = vec![agent];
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
