//! AD12 editor session supervisor (#52), image 0 of `test_ad12_editor.py`'s `/Modern/Run.TXT`,
//! with the arguments `<size> <crc>` of image 1 (`tools/apps/edit.rs`). It installs image 1 as
//! the application `Edit` (an install already there is kept) and writes the workspace project
//! `w`: `a.txt`, `b.txt`, `hits.txt` (two `grep -n` results) and `build.txt` (a rustc
//! diagnostic), then reports `ready editor`. It serves the panel's launcher once: it starts the
//! queued name with `app_spawn`, logs `launched <name>`, waits for it and logs `edit exit
//! <status>`, then checks that `a.txt` holds what the session saved (`edit.saved`) and `b.txt`
//! is unchanged (`edit.discarded`). Then it launches `Edit hits.txt:2` with the current
//! directory `/w` (call 22), logs `launched Edit hits.txt:2` and, with that editor left open
//! for the screen dump, logs the screen's hash a while apart until the run ends. A third
//! argument `overwrite` or `find` selects the other boots of the scenario instead.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use tos::*;

const EDIT: u64 = 1;
const A: &[u8] = b"alpha\nbeta\ngamma\n";
const B: &[u8] = b"line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\n";
const HITS: &[u8] = b"a.txt:1:alpha\nb.txt:3:line 3\n";
const BUILD: &[u8] = b"error[E0425]: cannot find value `y` in this scope\n --> /w/b.txt:7:5\n";
/// The find scenario's file; it stays unchanged, and `g.txt` gets it after a typed tab.
const FIND: &[u8] = b"cat dog cat\nbird cat\n";
/// `a.txt` after the session: `alpha` pasted at its end, a typed `!` undone.
const SAVED: &[u8] = b"alpha\nbeta\ngamma\nalpha";

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    write(h, data) == data.len() as i64 && close(h) == 0
}

fn get(name: &[u8]) -> Vec<u8> {
    read_file(name, FILE_MAX).unwrap_or_default()
}

fn verdict(name: &[u8], ok: bool) {
    let v: &[u8] = if ok { b" pass" } else { b" fail" };
    debug(&[b"test ", name, v].concat());
}

fn num(v: i64) -> Vec<u8> {
    alloc::format!("{v}").into_bytes()
}

/// In the overwrite scenario, launcher requests signal a competing writer while
/// Edit has its Replace prompt open. Leave the editor running until it exits.
fn overwrite() -> u32 {
    for path in [b"w/ok".as_slice(), b"w/change", b"w/gone"] {
        if !put(path, b"") {
            return 1;
        }
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0a.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, 0, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready overwrite");
    let mut name = [0; 64];
    if shell_take(&mut name) != 4 || !put(b"w/change", b"other") {
        return 1;
    }
    verdict(b"edit.empty", get(b"w/ok") == b"one");
    debug(b"target replaced");
    if shell_take(&mut name) != 4 || remove(b"w/gone") != 0 {
        return 1;
    }
    debug(b"target deleted");
    verdict(b"edit.exit", wait(out[0]) == 0);
    verdict(b"edit.replaced", get(b"w/change") == b"other");
    verdict(
        b"edit.deleted",
        read_file(b"w/gone", FILE_MAX) == Err(E_NOENT),
    );
    verdict(
        b"edit.prompt",
        get(b"w/ok") == b"onex" && get(b"w/a.txt") == A,
    );
    debug(b"overwrite done");
    loop {
        yield_now();
    }
}

/// In the find scenario (GUI35), Edit opens `f.txt`, finds, replaces all, undoes and redoes,
/// types a tab and saves it as `g.txt`, which exists, after refusing once to replace it.
fn find() -> u32 {
    if !put(b"w/f.txt", FIND) || !put(b"w/g.txt", b"keep") {
        return 1;
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0f.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, 0, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready find");
    verdict(b"edit.find.exit", wait(out[0]) == 0);
    verdict(b"edit.find.source", get(b"w/f.txt") == FIND);
    verdict(
        b"edit.find.saved",
        get(b"w/g.txt") == [b"\t", FIND].concat(),
    );
    debug(b"find done");
    loop {
        yield_now();
    }
}

fn project() -> u32 {
    let mut source = b"// project search\r\nfn main() {\r\n    let needle = 42;\r\n}\r\n".to_vec();
    source.resize(65536, b' ');
    if project_create(b"w/src") != 0
        || !put(b"w/src/main.rs", &source)
        || !put(b"w/first.rs", b"// needle\n")
        || !put(b"Edit/first.rs", b"// needle outside w\n")
    {
        return 1;
    }
    let req = [&2u32.to_le_bytes()[..], b"Edit\0a.txt\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, LAUNCH_CONFINE, &mut out) != 0 {
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"ready project");
    let mut name = [0; 64];
    if shell_take(&mut name) != 4 || !put(b"w/first.rs", b"\n// needle\n") {
        return 1;
    }
    debug(b"result shifted");
    // Trigger the wide scan only after verifying the ordinary, complete results.
    if shell_take(&mut name) != 4 || project_create(b"w/wide") != 0 {
        return 1;
    }
    let child = |i| alloc::format!("w/wide/item{i}");
    // 16 KiB each, so reading and searching them outlasts the delivery of the key that must find the
    // scan still active; one-byte files let the scan finish first on a fast run.
    let filler = alloc::vec![b'x'; 16 << 10];
    if !(0..129).all(|i| put(child(i).as_bytes(), &filler)) {
        return 1;
    }
    debug(b"wide ready");
    verdict(b"edit.project.exit", wait(out[0]) == 0);
    verdict(b"edit.project.bytes", get(b"w/src/main.rs") == source);
    verdict(
        b"edit.project.draft",
        get(b"w/first.rs") == b"x\n// needle\n",
    );
    verdict(
        b"edit.project.cleanup",
        (0..129).all(|i| remove(child(i).as_bytes()) == 0)
            && remove(b"w/wide") == 0
            && remove(b"Edit/first.rs") == 0
            && remove(b"w/src/main.rs") == 0
            && remove(b"w/src") == 0
            && remove(b"w/first.rs") == 0,
    );
    debug(b"project done");
    loop {
        yield_now();
    }
}

/// Drafts in the initialized store. Legacy probes check the root separately.
fn drafts() -> Vec<Vec<u8>> {
    let mut buf = alloc::vec![0; 64 * 1024];
    let n = dir_list(b"EditDrafts", &mut buf).max(0) as usize;
    buf[..n]
        .split(|&c| c == 0)
        .filter(|e| e.starts_with(b"fEditDraft-"))
        .map(|e| [b"EditDrafts/", &e[1..]].concat())
        .collect()
}

/// The single draft's bytes, or nothing when there are none or several.
fn draft() -> Vec<u8> {
    match &drafts()[..] {
        [one] => get(one),
        _ => Vec::new(),
    }
}

/// Launches `Edit <file>` in `/w`; its process handle.
fn edit(file: &[u8]) -> Option<u64> {
    let req = [&2u32.to_le_bytes()[..], b"Edit\0", file, b"\0/w\0"].concat();
    let mut out = [0; 4];
    if launch(&req, 0, &mut out) != 0 {
        return None;
    }
    close(out[1]);
    close(out[2]);
    Some(out[0])
}

/// Waits for the host's next launcher request, its signal to go on.
fn signal() -> bool {
    shell_take(&mut [0; 64]) == 4
}

/// Ends the editor as a crash would: no exit path of its own runs.
fn crash(p: u64) -> bool {
    let ended = cancel(p) == 0;
    wait(p);
    ended && close(p) == 0
}

/// Removes the filler files of the low-space step and their project.
fn unfill() -> bool {
    let mut buf = alloc::vec![0; 64 * 1024];
    let n = dir_list(b"fill", &mut buf);
    if n == E_NOENT {
        return true;
    }
    n >= 0
        && buf[..n as usize]
            .split(|&c| c == 0)
            .filter(|e| e.len() > 1)
            .all(|e| remove(&[b"fill/", &e[1..]].concat()) == 0)
        && remove(b"fill") == 0
}

/// Fills drive C: 4 MiB files until one is refused, then 64 KiB files until one is refused,
/// so no run of 129 free blocks remains. The count of files written.
fn fill() -> Option<usize> {
    if project_create(b"fill") != 0 {
        return None;
    }
    let mut n = 0;
    for size in [FILE_MAX, 64 << 10] {
        let data = alloc::vec![b'f'; size];
        while n < 1000 && put(alloc::format!("fill/f{n}").as_bytes(), &data) {
            n += 1;
        }
    }
    Some(n)
}

/// Hold every file slot until the host sees the idle draft check fail.
fn busy_files() -> bool {
    let mut slots = Vec::new();
    for _ in 0..16 {
        let Ok(h) = open(b"w/a.txt", OPEN_READ) else {
            return false;
        };
        slots.push(h);
    }
    debug(b"file slots full");
    signal() && slots.into_iter().all(|h| close(h) == 0)
}

/// The recovery scenario (GUI71): drafts written by autosave, a crash, an external change, a
/// restore and save, a refused save over an external change, discard and keep, and a draft
/// refused on a full drive while the saved file stays intact.
fn recover() -> u32 {
    const R0: &[u8] = b"one\ntwo\n";
    const R1: &[u8] = b"one\ntwo\nthree\n";
    let big: Vec<u8> = (0..65_500)
        .map(|i| if i % 64 == 63 { b'\n' } else { b'b' })
        .collect();
    let stale = drafts().iter().all(|d| remove(d) == 0);
    if !stale || !unfill() || !put(b"w/r.txt", R0) || !put(b"w/big.txt", &big) {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    debug(b"ready recover");
    // The host typed X and autosave wrote the draft: crash, then change the file outside.
    if !signal() {
        return 1;
    }
    let d = draft();
    let [name] = &drafts()[..] else { return 1 };
    verdict(
        b"edit.recover.draft",
        get(b"w/r.txt") == R0
            && d.starts_with(b"edit-draft 1\npath /w/r.txt\n")
            && d.ends_with(b"\nXone\ntwo\n"),
    );
    // Simulate a second editor discarding the same bytes while the first is idle.
    if remove(name) != 0 {
        return 1;
    }
    debug(b"draft removed elsewhere");
    if !signal() {
        return 1;
    }
    verdict(b"edit.recover.recreated", draft() == d);
    if !crash(p) || !put(b"w/r.txt", R1) {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    debug(b"crashed");
    // Restored, compared by undo and redo, saved: the draft is gone and the file holds it.
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.restored",
        get(b"w/r.txt") == b"Xone\ntwo\n" && drafts().is_empty(),
    );
    // Y typed; the file changes outside; the host's Save is refused once.
    if !signal() || !put(b"w/r.txt", b"external\n") {
        return 1;
    }
    debug(b"changed");
    if !signal() {
        return 1;
    }
    verdict(b"edit.recover.asked", get(b"w/r.txt") == b"external\n");
    debug(b"asked");
    // Same length, but a different version from the one in Replace.
    if !signal() || !put(b"w/r.txt", b"competed\n") {
        return 1;
    }
    debug(b"changed again");
    if !signal() {
        return 1;
    }
    verdict(b"edit.recover.save_race", get(b"w/r.txt") == b"competed\n");
    debug(b"retry save");
    // Replaced after the question; then Z typed and drafted: crash, and Discard on reopening.
    if !signal() {
        return 1;
    }
    verdict(b"edit.recover.replaced", get(b"w/r.txt") == b"Xone\ntwoY\n");
    if !signal() || !crash(p) {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    debug(b"crashed again");
    // Discarded; W typed and drafted: crash, and Cancel keeps the draft on reopening.
    if !signal() || !crash(p) {
        return 1;
    }
    let kept = draft();
    let Some(p) = edit(b"r.txt") else { return 1 };
    debug(b"crashed once more");
    // Cancel kept it, V typed, Esc and Discard: the kept draft is still there, untouched.
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.kept",
        ended
            && kept.ends_with(b"\nWXone\ntwoY\n")
            && draft() == kept
            && get(b"w/r.txt") == b"Xone\ntwoY\n",
    );
    // Restored, undone to the file and closed: the draft is the only copy, so it stays.
    let Some(p) = edit(b"r.txt") else { return 1 };
    debug(b"redo step");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.redo",
        ended && draft() == kept && get(b"w/r.txt") == b"Xone\ntwoY\n",
    );
    if !drafts().iter().all(|d| remove(d) == 0) {
        return 1;
    }
    let Some(p) = edit(b"big.txt") else { return 1 };
    debug(b"big");
    // A draft of the typed `!` exists; fill the drive.
    if !signal() {
        return 1;
    }
    let first = draft();
    let Some(n) = fill() else { return 1 };
    debug(&[b"full ", &num(n as i64)[..]].concat());
    // Rewriting the draft failed: the old draft and the file are intact.
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.full",
        get(b"w/big.txt") == big
            && first.ends_with(&[&b"\n!"[..], &big].concat())
            && draft() == first,
    );
    debug(b"draft intact");
    // Refusal must leave the last committed draft intact, even if Edit dies now.
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.refused",
        get(b"w/big.txt") == big && draft() == first,
    );
    if !unfill() {
        return 1;
    }
    debug(b"freed");
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.retry",
        get(b"w/big.txt") == [&b"!q"[..], &big].concat() && drafts().is_empty(),
    );
    if fill().is_none() {
        return 1;
    }
    debug(b"full again");
    if !signal() || !unfill() {
        return 1;
    }
    debug(b"space again");
    let ended = wait(p) == 0;
    close(p);
    let saved = [&b"!qzy"[..], &big].concat();
    verdict(
        b"edit.recover.saved",
        ended && get(b"w/big.txt") == saved && drafts().is_empty(),
    );
    // Restore over changed bytes, edit, interrupt again and cancel Replace.
    if !put(b"w/r.txt", R1) || !put(name, &d) {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !crash(p) {
        return 1;
    }
    let again = draft();
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !crash(p) {
        return 1;
    }
    verdict(
        b"edit.recover.again",
        get(b"w/r.txt") == R1 && again.ends_with(b"\nQ") && draft() == again,
    );
    if remove(b"w/r.txt") != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.missing",
        open(b"w/r.txt", OPEN_READ) == Err(E_NOENT) && draft() == again,
    );
    debug(b"still missing");
    // An empty file created while the question waits is not absence.
    if !signal() || !put(b"w/r.txt", b"") {
        return 1;
    }
    debug(b"occupied");
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.create_race",
        read_file(b"w/r.txt", FILE_MAX).is_ok_and(|b| b.is_empty()) && draft() == again,
    );
    if remove(b"w/r.txt") != 0 {
        return 1;
    }
    debug(b"missing again");
    // A new autosave and interruption must not turn the missing file into a
    // trusted base. No file exists until Replace is explicitly accepted.
    if !signal() || !crash(p) {
        return 1;
    }
    verdict(
        b"edit.recover.missing_again",
        open(b"w/r.txt", OPEN_READ) == Err(E_NOENT) && draft().ends_with(b"\nR"),
    );
    let Some(p) = edit(b"r.txt") else { return 1 };
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.created",
        ended && get(b"w/r.txt") == b"R" && drafts().is_empty(),
    );
    // Clear the saved text and open Unsaved changes immediately. Interrupt
    // with the dialog still up, allowing the host to capture it first.
    let Some(p) = edit(b"r.txt") else { return 1 };
    for _ in 0..200 {
        if !draft().is_empty() {
            break;
        }
        if wait_timeout(&[p], 100) != 1 {
            return 1;
        }
    }
    let empty = draft();
    if wait_timeout(&[p], 5000) != 1 || !crash(p) {
        return 1;
    }
    verdict(
        b"edit.recover.modal",
        get(b"w/r.txt") == b"R"
            && empty.ends_with(b"\ntext 0 cbf29ce484222325\n")
            && draft() == empty,
    );
    if remove(b"w/r.txt") != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !crash(p) {
        return 1;
    }
    verdict(
        b"edit.recover.empty_cancel",
        open(b"w/r.txt", OPEN_READ) == Err(E_NOENT)
            && draft().ends_with(b"\nbase -\ntext 0 cbf29ce484222325\n"),
    );
    let Some(p) = edit(b"r.txt") else { return 1 };
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.empty_saved",
        ended && read_file(b"w/r.txt", FILE_MAX).is_ok_and(|b| b.is_empty()) && drafts().is_empty(),
    );
    // A competing writer replaces the offered draft while Recover has focus.
    if !put(name, &d) {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &again) {
        return 1;
    }
    debug(b"draft replaced elsewhere");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.stale",
        ended && draft() == again && read_file(b"w/r.txt", FILE_MAX).is_ok_and(|b| b.is_empty()),
    );
    // Discard must compare the bytes offered, not whatever now occupies the name.
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &d) {
        return 1;
    }
    debug(b"competing discard");
    let ended = wait(p) == 0;
    close(p);
    verdict(b"edit.recover.discard_race", ended && draft() == d);
    // The same condition applies to autosave after Restore, and to cleanup
    // when leaving a buffer that lost ownership.
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || remove(name) != 0 || !put(name, &again) {
        return 1;
    }
    debug(b"competing draft");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.draft_race",
        ended && draft() == again && read_file(b"w/r.txt", FILE_MAX).is_ok_and(|b| b.is_empty()),
    );
    // Save can succeed while removal of the old draft correctly loses the race.
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &d) {
        return 1;
    }
    debug(b"competing cleanup");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.cleanup_race",
        ended && draft() == d && get(b"w/r.txt") == b"Q",
    );
    // Remove the first draft just before the next key, then the replacement
    // just before Save. Both events must leave autosave enabled.
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || remove(name) != 0 {
        return 1;
    }
    debug(b"removed before typing");
    if !signal() {
        return 1;
    }
    verdict(b"edit.recover.busy_missing", draft().ends_with(b"\nabQ"));
    if remove(name) != 0 {
        return 1;
    }
    debug(b"removed before save");
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.missing_cleanup",
        get(b"w/r.txt") == b"abQ" && draft().ends_with(b"\nabcQ"),
    );
    // The host is in Unsaved changes. Save succeeds but must explain
    // why the other writer's draft survives before the window closes.
    if !put(name, &d) {
        return 1;
    }
    debug(b"close conflict");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.close_kept",
        ended && draft() == d && get(b"w/r.txt") == b"abcQ",
    );
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &again) {
        return 1;
    }
    debug(b"open conflict");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.open_kept",
        ended && draft() == again && get(b"w/r.txt") == b"abcQ" && get(b"w/a.txt") == A,
    );
    // Detect the competing draft before opening another document. Save
    // must still report it, even after more keys replace the status line.
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &d) {
        return 1;
    }
    debug(b"early open conflict");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.early_open",
        ended && draft() == d && get(b"w/r.txt") == b"xyzabcQ" && get(b"w/a.txt") == A,
    );
    // A directory at the draft name is not an absent file. Exercise the
    // deletion mismatch while leaving and the replacement mismatch on typing.
    if remove(name) != 0 {
        return 1;
    }
    for (step, test) in [
        (
            b"folder on discard".as_slice(),
            b"edit.recover.folder_discard".as_slice(),
        ),
        (
            b"folder on typing".as_slice(),
            b"edit.recover.folder_typing".as_slice(),
        ),
    ] {
        let Some(p) = edit(b"r.txt") else { return 1 };
        if !signal() || remove(name) != 0 || project_create(name) != 0 {
            return 1;
        }
        debug(step);
        let ended = wait(p) == 0;
        close(p);
        verdict(
            test,
            ended && dir_list(name, &mut [0; 128]) == 0 && get(b"w/r.txt") == b"xyzabcQ",
        );
        if remove(name) != 0 {
            return 1;
        }
    }
    // The editor cannot read an oversized occupant to establish ownership.
    let Some(p) = edit(b"r.txt") else { return 1 };
    let oversized = alloc::vec![b'o'; 70_000];
    if !signal() || !put(name, &oversized) {
        return 1;
    }
    debug(b"oversized occupant");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.unchecked",
        ended && draft() == oversized && get(b"w/r.txt") == b"xyzabcQ",
    );
    // Save directly before the idle check, then edit again. The competing
    // draft must survive both Discard on close and Save on navigation.
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &d) {
        return 1;
    }
    debug(b"direct close competitor");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.direct_close",
        ended && draft() == d && get(b"w/r.txt") == b"axyzabcQ",
    );
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !put(name, &again) {
        return 1;
    }
    debug(b"direct open competitor");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.direct_open",
        ended && draft() == again && get(b"w/r.txt") == b"bcaxyzabcQ" && get(b"w/a.txt") == A,
    );
    if remove(name) != 0 {
        return 1;
    }
    let Some(p) = edit(b"r.txt") else { return 1 };
    if !signal() || !busy_files() {
        return 1;
    }
    debug(b"retry verify");
    if !signal() || !busy_files() {
        return 1;
    }
    debug(b"retry owned");
    if !signal() {
        return 1;
    }
    verdict(
        b"edit.recover.idle_retry",
        draft().ends_with(b"\nxybcaxyzabcQ"),
    );
    if !busy_files() || !put(name, &d) {
        return 1;
    }
    debug(b"retry competing");
    let ended = wait(p) == 0;
    close(p);
    verdict(
        b"edit.recover.idle_competing",
        ended && draft() == d && get(b"w/r.txt") == b"bcaxyzabcQ",
    );
    verdict(
        b"edit.recover.cleanup",
        remove(name) == 0 && remove(b"w/big.txt") == 0 && remove(b"w/r.txt") == 0,
    );
    debug(b"recover done");
    loop {
        yield_now();
    }
}

const MARKER: &[u8] = b"EditDrafts/Format";
const FORMAT: &[u8] = b"Eve Edit drafts v1";

fn initialization_controls() -> bool {
    let raw = |ptr, len: u64| {
        sc(
            59,
            MARKER.as_ptr() as u64,
            MARKER.len() as u64,
            ptr,
            6 | (len << 8),
        )
    };
    let valid = dir_list(b"EditDrafts", &mut [0; 128]) == E_NOENT
        && raw(0, 0) == E_INVAL
        && raw(0, 513) == E_INVAL
        && raw(0, u64::MAX >> 8) == E_INVAL
        && raw(0, 1) == E_FAULT
        && directory_init(b"EditDrafts", FORMAT) == E_INVAL
        && directory_init(b"EditDrafts/..", FORMAT) == E_INVAL
        && directory_init(b"EditDrafts/a/b/c/d/e/f/g/h", FORMAT) == E_INVAL
        && directory_init(&[b'a'; 76], FORMAT) == E_INVAL
        && directory_init(b"Missing/Sub/File", FORMAT) == E_NOENT
        && directory_init(b"Pad/Format", FORMAT) == E_EXIST
        && get(b"Pad") == b"full"
        && dir_list(b"EditDrafts", &mut [0; 128]) == E_NOENT;
    if !valid {
        return false;
    }
    debug(b"invalid initialization refused");
    // Substitute an ordinary directory after the absence check.
    let preserved = project_create(b"Other") == 0
        && put(b"Other/Keep", b"mine")
        && rename(b"Other", b"EditDrafts") == 0
        && directory_init(MARKER, FORMAT) == E_EXIST
        && read_file(MARKER, FILE_MAX) == Err(E_NOENT)
        && get(b"EditDrafts/Keep") == b"mine"
        && rename(b"EditDrafts", b"Other") == 0;
    if !preserved {
        return false;
    }
    debug(b"substituted directory preserved");
    directory_init(MARKER, FORMAT) == 0
        && directory_init(MARKER, b"loser") == E_EXIST
        && directory_init(b"EditDrafts/Extra", b"x") == E_EXIST
        && read_file(b"EditDrafts/Extra", FILE_MAX) == Err(E_NOENT)
        && get(MARKER) == FORMAT
        && directory_init(b"Other/Sub/Max", &[7; 512]) == 0
        && get(b"Other/Sub/Max") == [7; 512]
        && get(b"Other/Keep") == b"mine"
}

fn draft_cases(mode: &[u8]) -> u32 {
    let draft_path = |p: &[u8], legacy: bool| {
        let h = p.iter().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ *b as u64).wrapping_mul(0x100000001b3)
        });
        if legacy {
            alloc::format!("EditDraft-{h:016x}.TXT").into_bytes()
        } else {
            alloc::format!("EditDrafts/EditDraft-{:02x}.TXT", h & 255).into_bytes()
        }
    };
    let slot = draft_path(b"/w/a.txt", false);
    let legacy = draft_path(b"/w/a.txt", true);
    let bad = b"EditDrafts/EditDraft-00.TXT";
    let large = b"EditDrafts/EditDraft-01.TXT";
    debug(b"ready drafts");
    match mode {
        b"cut" => {
            // First transaction of this boot. The injected cut must stop it.
            debug(b"initializing store");
            directory_init(MARKER, FORMAT);
            return 1;
        }
        b"absent" => {
            if !initialization_controls() {
                return 1;
            }
        }
        b"replay" => {
            if get(MARKER) != FORMAT
                || directory_init(MARKER, b"loser") != E_EXIST
                || get(MARKER) != FORMAT
                || get(b"Pad") != b"full"
                || get(b"w/a.txt") != A
                || file_change(b"w/build.txt", Some(BUILD), Some(b"after")) != 0
                || get(b"w/build.txt") != b"after"
            {
                return 1;
            }
        }
        b"collision" => {
            // Damage a real draft for a.txt, then edit another path in its slot.
            let mut damaged = get(&slot);
            if damaged.is_empty() || draft_path(b"/w/56.txt", false) != slot {
                return 1;
            }
            damaged[0] = b'?';
            if !put(&slot, &damaged) || !put(b"w/56.txt", b"text") {
                return 1;
            }
            let Some(p) = edit(b"56.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || get(&slot) != damaged
                || get(b"w/56.txt") != b"Xtext"
                || !put(&legacy, b"unknown")
            {
                return 1;
            }
            let Some(p) = edit(b"a.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || read_file(&legacy, FILE_MAX) != Err(E_NOENT)
                || get(&slot) != damaged
                || get(b"w/a.txt") != A
            {
                return 1;
            }
        }
        b"prepare" => {
            if !put(b"Pad", b"full") {
                return 1;
            }
        }
        b"fragment" => {
            let Some(p) = edit(b"a.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || get(b"w/a.txt") != A
                || get(b"Pad") != b"full"
                || dir_list(b"EditDrafts", &mut [0; 128]) != E_NOENT
                // Keep w at four leaves. Replacing a fifth leaf would
                // itself need a two-block directory relocation.
                || file_change(b"w/build.txt", Some(BUILD), Some(b"after")) != 0
                || get(b"w/build.txt") != b"after"
                || get(b"w/a.txt") != A
            {
                return 1;
            }
        }
        b"seed" => {
            let Some(p) = edit(b"a.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || !get(&slot).ends_with(&[&b"X"[..], A].concat())
                || get(b"w/a.txt") != A
                || get(b"EditDrafts/Format") != b"Eve Edit drafts v1"
            {
                return 1;
            }
        }
        b"orphans" => {
            let bytes = get(&slot);
            if bytes.is_empty() || get(b"w/a.txt") != A {
                return 1;
            }
            let Some(p) = edit(b"a.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || get(&slot) != bytes
                || !put(&legacy, &bytes)
                || remove(&slot) != 0
            {
                return 1;
            }
            debug(b"legacy ready");
            let Some(p) = edit(b"a.txt") else { return 1 };
            if !signal()
                || !crash(p)
                || get(&legacy) != bytes
                || remove(b"w/a.txt") != 0
                || !put(bad, b"not a draft")
                || !put(large, &alloc::vec![42;70000])
            {
                return 1;
            }
            debug(b"orphan ready");
            let Some(p) = edit(b"b.txt") else { return 1 };
            if !signal() || get(&legacy) != bytes || !put(b"w/a.txt", b"returned") {
                return 1;
            }
            debug(b"saved returned");
            if !signal() || get(&legacy) != bytes || remove(b"w/a.txt") != 0 {
                return 1;
            }
            debug(b"missing again");
            if !signal() || !put(&legacy, b"competing") {
                return 1;
            }
            debug(b"orphan replaced");
            if !signal() || get(&legacy) != b"competing" || !put(&legacy, &bytes) {
                return 1;
            }
            debug(b"orphan reset");
            if !signal() || read_file(&legacy, FILE_MAX) != Err(E_NOENT) || !put(&slot, &bytes) {
                return 1;
            }
            debug(b"new orphan ready");
            if !signal() || !put(b"EditDrafts/Format", b"unknown") {
                return 1;
            }
            debug(b"marker replaced");
            if !signal() || get(&slot) != bytes || !put(b"EditDrafts/Format", b"Eve Edit drafts v1")
            {
                return 1;
            }
            debug(b"marker restored");
            if wait(p) != 0
                || close(p) != 0
                || read_file(&slot, FILE_MAX) != Err(E_NOENT)
                || get(bad) != b"not a draft"
                || get(large) != alloc::vec![42;70000]
                || get(b"w/b.txt") != B
            {
                return 1;
            }
        }
        _ => return 1,
    }
    debug(b"draft cases passed");
    loop {
        yield_now();
    }
}

fn main() -> u32 {
    let mut a = args();
    let (Some(size), Some(crc)) = (a.next(), a.next()) else {
        return 1;
    };
    let m = [
        b"name=Edit\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
    ]
    .concat();
    let mode = a.next();
    if let Some(
        mode @ (b"fragment" | b"seed" | b"orphans" | b"cut" | b"absent" | b"replay" | b"collision"),
    ) = mode
    {
        return draft_cases(mode);
    }
    // AD7 deliberately marks Zip.TXT compressed. Guarded mkdir refuses
    // that incompatible root, so normalize this unrelated fixture first.
    let installed = put(b"Zip.TXT", b"zip")
        && matches!(project_create(b"Edit"), 0 | E_EXIST)
        && put(b"Edit/App.TXT", &m)
        && matches!(app_install(b"Edit", EDIT), 0 | E_EXIST);
    let files = matches!(project_create(b"w"), 0 | E_EXIST)
        && [
            (&b"w/a.txt"[..], A),
            (b"w/b.txt", B),
            (b"w/hits.txt", HITS),
            (b"w/build.txt", BUILD),
        ]
        .iter()
        .all(|(n, d)| put(n, d));
    let clean = matches!(remove(b"w/copy.txt"), 0 | E_NOENT);
    verdict(b"edit.setup", installed && files && clean);
    match mode {
        Some(b"prepare") if installed && files => return draft_cases(b"prepare"),
        Some(b"overwrite") => return overwrite(),
        Some(b"find") => return find(),
        Some(b"project") => return project(),
        Some(b"recover") => return recover(),
        _ => {}
    }
    // A stage name no earlier line holds: before the first event the runner counts plain text.
    debug(b"ready editor");
    let mut name = [0u8; 64];
    let n = loop {
        let n = shell_take(&mut name);
        if n > 0 {
            break n as usize;
        }
        yield_now();
    };
    let mut out = [0u64; 4];
    if app_spawn(&name[..n], 0, &mut out) != 0 {
        debug(b"launch failed");
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(&[b"launched ", &name[..n]].concat());
    debug(&[b"edit exit ", &num(wait(out[0]))[..]].concat());
    verdict(b"edit.saved", get(b"w/a.txt") == SAVED);
    verdict(b"edit.discarded", get(b"w/b.txt") == B);
    let expected = [&B[..46], b"xy", &B[47..]].concat();
    verdict(b"edit.copy", get(b"w/copy.txt") == expected);
    // Exercise the same AD7 stale read and AD11 dead child errors the editor must refuse.
    if let Ok(file) = open(b"w/copy.txt", OPEN_READ) {
        verdict(
            b"edit.stale",
            put(b"w/copy.txt", &expected) && read_at(file, 0, &mut [0]) == E_IO,
        );
        close(file);
    }
    if let Ok(parent) = window_create(160, 100) {
        if let Ok(child) = window_child(parent, WS_MODAL, [0, 0, 120, 80]) {
            close(parent);
            verdict(
                b"edit.closed",
                window_event(child) == Err(E_BADHANDLE)
                    && window_child(parent, WS_MODAL, [0, 0, 120, 80]) == Err(E_BADHANDLE),
            );
            close(child);
        } else {
            close(parent);
        }
    }
    // The editor started with a location argument, resolved against its current directory.
    let req = [&2u32.to_le_bytes()[..], b"Edit\0hits.txt:2\0/w\0"].concat();
    if launch(&req, 0, &mut out) != 0 {
        debug(b"launch failed");
        return 1;
    }
    close(out[1]);
    close(out[2]);
    debug(b"launched Edit hits.txt:2");
    // The host's keys still reach that editor: the hash is logged until the run ends, and the
    // last one stands.
    loop {
        for _ in 0..50_000 {
            yield_now();
        }
        debug(b"screen");
    }
}
