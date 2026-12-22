//! The session supervisor of the modern profile (GUI24, #375, I106): the kernel starts it from
//! `/Modern/Session.ELF` when no `/Modern/Run.TXT` is read, and starts it again, with the one
//! argument `restart`, when it ends. On its first start it starts each installed application
//! the file `Startup.TXT` of the file service names, one name per line (blank lines and lines
//! starting with `#` skipped), and shows a failure in the panel. Then it serves the panel's
//! launcher for good: it starts each name the launcher queues (`shell_take`) with `app_spawn`
//! and shows a failure. Only the selected image's panel keeps a control connection.
#![no_std]
#![no_main]
extern crate alloc;

mod session_requests;
#[path = "../sdk/tos.rs"]
mod tos;
use alloc::format;
use session_requests::{Action, Binding};
use tos::*;

/// The start-up list of the file service, `C:/Modern/Files/Startup.TXT`.
const STARTUP: &[u8] = b"Startup.TXT";
/// Bytes of the start-up list read at most.
const STARTUP_MAX: usize = 4096;
/// The kernel's fixed image `/Modern/Settings.ELF` (I120 indices, GUI29).
const SETTINGS_IMAGE: u64 = 5;

fn error_name(e: i64) -> &'static [u8] {
    match e {
        E_NOENT => b"not installed",
        E_INVAL => b"damaged",
        E_LIMIT => b"no room",
        E_RIGHTS => b"not allowed",
        _ => b"error",
    }
}

/// Starts the installed application `name`, or shows why not after `what`.
fn start(what: &[u8], name: &[u8], panel: &mut Option<Panel>) {
    if cfg!(session_product) && matches!(name, b"Agent" | b"AgentPanel") {
        if panel.is_some() {
            shell_notice(b"Agent panel already open");
        } else {
            match Panel::open() {
                Ok(p) => *panel = Some(p),
                Err((app, e)) => {
                    let msg = [app, b" unavailable: ", error_name(e), b". Retry Agent"].concat();
                    shell_notice(&msg);
                    debug(&msg);
                }
            }
        }
        return;
    }
    let mut out = [0u64; 4];
    // GUI29: only the fixed image gets the settings right, never a package
    // someone installed under the same name. Without that image (the live
    // session) the installed copy runs without the right.
    if name == b"Settings" && spawn(SETTINGS_IMAGE, 0, &mut out) == 0 {
        let granted = process_grant(out[0], GRANT_SETTINGS);
        for h in &out[..3] {
            close(*h);
        }
        let text = format!(
            "{} Settings grant {granted}",
            core::str::from_utf8(what).unwrap_or("?")
        );
        debug(text.as_bytes());
        if granted != 0 {
            shell_notice(b"Settings cannot save changes. Reopen it");
        }
        return;
    }
    let r = app_spawn(name, 0, &mut out);
    // A file to open follows the name after a NUL (GUI32); show a space.
    let name: alloc::vec::Vec<u8> = name.iter().map(|&c| if c == 0 { b' ' } else { c }).collect();
    let name = &name[..];
    if r == 0 {
        // GUI27: the installed task manager may end other processes; nothing else started
        // here gets the right. Its End task reports `not allowed` when the grant failed.
        if name == b"Tasks" && process_grant(out[0], 1) != 0 {
            debug(b"sup grant Tasks failed");
        }
        for h in &out[..3] {
            close(*h);
        }
        debug(&[what, b" ", name].concat());
    } else {
        let text = [what, b" ", name, b" failed: ", error_name(r)].concat();
        shell_notice(&text);
        debug(&text);
    }
}

#[cfg(distribution)]
const INSTALL_PACKAGE: u64 = 1 << 62; // AD18, klib::sys::INSTALL_PACKAGE

#[cfg(distribution)]
#[derive(PartialEq)]
enum SetupError {
    Full,
    Blocked,
    Service(i64),
}

/// Publish the directory only after close commits the file. A power cut before
/// rename can leave a scratch directory. Never reuse or clean up someone else's.
#[cfg(distribution)]
fn publish(project: &[u8], file: &[u8], bytes: &[u8]) -> Result<(), SetupError> {
    for i in 0..64 {
        let temp = format!("Setup{i}");
        let temp = temp.as_bytes();
        match project_create(temp) {
            E_EXIST => continue,
            0 => (),
            e => return Err(SetupError::Service(e)),
        }
        let path = [temp, b"/", file].concat();
        let result = match open(&path, OPEN_WRITE) {
            Ok(h) => {
                let written = write(h, bytes);
                if close(h) == 0 && written == bytes.len() as i64 {
                    rename(temp, project)
                } else {
                    E_IO
                }
            }
            Err(e) => e,
        };
        if result == 0 {
            return Ok(());
        }
        // No startup apps yet. Only this attempt could have populated temp.
        remove(&path);
        remove(temp);
        return Err(SetupError::Service(result));
    }
    Err(SetupError::Full)
}

#[cfg(distribution)]
fn install_tool(name: &[u8], bytes: &[u8], installed: bool) -> Result<(), SetupError> {
    let project = [b"Base-", name].concat();
    let path = [&project[..], b"/Pending.XFILE"].concat();
    // Only the supervisor runs here, before startup. Never install arbitrary
    // data from drive C, even if it is a valid package with the expected name.
    let mut entries = [0; 64];
    match dir_list(&project, &mut entries) {
        E_NOENT if !installed => publish(&project, b"Pending.XFILE", bytes)?,
        n if n == b"fPending.XFILE\0".len() as i64
            && entries.starts_with(b"fPending.XFILE\0")
            && read_file(&path, bytes.len()).as_deref() == Ok(bytes) =>
        {
            ()
        }
        _ if installed => return Ok(()),
        E_LIMIT | 0.. => return Err(SetupError::Service(E_EXIST)),
        e => return Err(SetupError::Service(e)),
    }
    if !installed {
        if cfg!(session_interrupted) {
            debug(b"setup interrupted before install");
            return Err(SetupError::Service(E_IO));
        }
        let result = app_install(&path, INSTALL_PACKAGE);
        if result != 0 {
            // Nothing is installed here, so the name is taken by a file or directory.
            return Err(match result {
                E_EXIST => SetupError::Blocked,
                e => SetupError::Service(e),
            });
        }
        if cfg!(session_committed) {
            debug(b"setup interrupted after install");
            return Err(SetupError::Service(E_RECOVERY));
        }
    }
    // The only entry was Pending.XFILE. A completed Base project blocks
    // automatic reinstallation after an intentional removal.
    if rename(&path, &[&project[..], b"/App.XFILE"].concat()) != 0 {
        debug(b"installed but package still pending");
    }
    Ok(())
}

#[cfg(distribution)]
fn setup_notice(name: &[u8], error: SetupError) -> alloc::vec::Vec<u8> {
    match error {
        SetupError::Full => [name, b": free a Setup0-63 name"].concat(),
        SetupError::Blocked => [name, b" blocked: check Modern/Apps"].concat(),
        SetupError::Service(E_EXIST) if name == b"Sample" => {
            b"Move Sample aside, then reboot".to_vec()
        }
        SetupError::Service(E_EXIST) => [name, b" missing: move Base-", name, b" aside"].concat(),
        SetupError::Service(E_IO) => [name, b": check drive C and reboot"].concat(),
        SetupError::Service(e) => [name, b": ", error_name(e), b". Reboot to retry"].concat(),
    }
}

#[cfg(session_interrupted)]
fn obstruct_sample() -> bool {
    // Leave just one scratch name available. Two failed renames must not
    // consume it or change either the obstruction or a neighbouring project.
    for i in 0..64 {
        if project_create(format!("Setup{i}").as_bytes()) != 0 {
            return false;
        }
    }
    if files_write(&[(b"Sample", b"private"), (b"Setup0/keep", b"original")]) != 2
        || publish(b"Sample", b"hello.txt", b"test") != Err(SetupError::Full)
        || remove(b"Setup63") != 0
    {
        return false;
    }
    for _ in 0..2 {
        if publish(b"Sample", b"hello.txt", b"test") != Err(SetupError::Service(E_EXIST))
            || dir_list(b"Setup63", &mut [0; 64]) != E_NOENT
        {
            return false;
        }
    }
    rename(b"Sample", b"Original") == 0
        && publish(b"Sample", b"hello.txt", b"keep me").is_ok()
        && publish(b"Base-Logs", b"App.XFILE", b"private").is_ok()
}

/// Test builds only (`--cfg session_modules`, `test_ad26_eve.py`, never the image builder's): no
/// shipped command updates or removes a package yet (#572). The file `Hook/do` names one step. It is
/// removed first, so a step runs once: a repeated upgrade would undo the return to version 1.
#[cfg(session_modules)]
fn module_hook() {
    let step = read_file(b"Hook/do", 16).unwrap_or_default();
    if step.is_empty() || remove(b"Hook/do") != 0 {
        return;
    }
    let result = match step.trim_ascii() {
        b"upgrade" => match publish(b"Upgrade", b"tool.XFILE", include_bytes!(env!("TOS_UPGRADE"))) {
            Ok(()) => app_install(b"Upgrade/tool.XFILE", INSTALL_PACKAGE),
            Err(SetupError::Service(e)) => e,
            Err(SetupError::Full) => E_LIMIT,
            Err(SetupError::Blocked) => E_EXIST,
        },
        b"remove" => app_remove(b"tool"),
        _ => E_INVAL,
    };
    debug(&[b"module hook ", step.trim_ascii(), format!(" {result}").as_bytes()].concat());
}

/// Distribution images carry binary packages in the supervisor.
#[cfg(distribution)]
fn provision() -> Option<alloc::vec::Vec<u8>> {
    const PACKAGES: &[(&[u8], &[u8])] = include!(env!("TOS_PACKAGES"));
    let desktop = !cfg!(session_live) && PACKAGES.iter().any(|p| p.0 == b"Edit");
    let mut notice = None;
    let mut essential = None;
    #[cfg(session_interrupted)]
    if obstruct_sample() {
        debug(b"setup scratch controls passed");
    }
    #[cfg(session_removed)]
    if app_remove(b"shell") == 0 {
        debug(b"setup removed shell");
    }
    if desktop && dir_list(b"Sample", &mut [0; 64]) == E_NOENT {
        match publish(
            b"Sample",
            b"hello.txt",
            b"Welcome to Eve! Try Edit notes.txt\n",
        ) {
            Ok(()) => notice = Some(b"Try: cd Sample then Edit hello.txt".to_vec()),
            Err(e) => notice = Some(setup_notice(b"Sample", e)),
        }
    }
    for &(name, bytes) in PACKAGES {
        let req = [&1u32.to_le_bytes()[..], name, b"\0/\0"].concat();
        let result = match launch(&req, LAUNCH_CHECK, &mut [0; 4]) {
            0 => install_tool(name, bytes, true),
            E_NOENT => install_tool(name, bytes, false),
            e => Err(SetupError::Service(e)),
        };
        if let Err(e) = result {
            let msg = setup_notice(name, e);
            debug(&msg);
            if matches!(name, b"Term" | b"shell" | b"Edit") {
                essential.get_or_insert(msg);
            } else {
                notice = Some(msg);
            }
            #[cfg(any(session_interrupted, session_committed))]
            break;
        }
    }
    essential.or(notice)
}

fn source(app: &[u8]) -> Option<(alloc::vec::Vec<u8>, u64)> {
    let mut buf = [0; 256];
    let n = usize::try_from(app_source(app, &mut buf)).ok()?;
    let mut lines = buf[..n].split(|&c| c == b'\n');
    if lines.next()? != b"source 1" {
        return None;
    }
    let project = lines.next()?.strip_prefix(b"project ")?;
    if !session_requests::name(project) {
        return None;
    }
    let rev = lines.find_map(|l| l.strip_prefix(b"revision "))?;
    let rev = core::str::from_utf8(rev).ok()?.parse::<u32>().ok()?;
    (rev > 0).then(|| (project.to_vec(), u64::from(rev)))
}

fn desktop(op: &[u8], app: &[u8]) -> alloc::string::String {
    let (a, n) = (app.as_ptr() as u64, app.len() as u64);
    if op == b"export" {
        let path = session_requests::export_path(app);
        let r = sc(52, a, n, path.as_ptr() as u64, path.len() as u64);
        return if r > 0 {
            format!(
                "exported {} ({r} bytes)",
                core::str::from_utf8(&path).unwrap_or("?")
            )
        } else if r == E_EXIST {
            format!(
                "export refused: {} already exists",
                core::str::from_utf8(&path).unwrap_or("?")
            )
        } else {
            format!("export failed ({r}); check app and free space")
        };
    }
    let mut version = alloc::string::String::new();
    if op == b"previous" {
        let v = sc(51, a, n, 0, 0);
        if v < 0 {
            return format!("previous failed ({v}); check for an older version");
        }
        version = format!("version {v} active; ");
    }
    let Some((project, rev)) = source(app) else {
        return format!("{version}source restore failed: no valid revision");
    };
    let r = restore(&project, rev);
    if r < 0 {
        format!("{version}source restore failed ({r}); retry restore APP")
    } else {
        format!(
            "{version}restored {} revision {rev}",
            core::str::from_utf8(&project).unwrap_or("?")
        )
    }
}

struct Panel {
    h: [u64; 4],
    binding: Binding,
    build: Option<alloc::vec::Vec<u8>>,
    // Keep the consumed approval across bounded pump passes. Diagnostic
    // messages can delay admission but cannot authorize or reject it.
    pending: Option<(u64, u64, alloc::vec::Vec<u8>)>,
}

fn build_record(p: &[u8]) -> Option<alloc::vec::Vec<u8>> {
    read_file(&[p, b"/Build.REC"].concat(), 8192).ok()
}

impl Panel {
    fn open() -> Result<Self, (&'static [u8], i64)> {
        for (index, app) in [b"Agent".as_slice(), b"AgentPanel", b"wasi", b"build"]
            .into_iter()
            .enumerate()
        {
            match app_install(app, index as u64 + 1) {
                0 | E_EXIST => (),
                e => return Err((app, e)),
            }
            #[cfg(session_partial)]
            if index == 1 {
                debug(b"sup partial provisioning");
                // The runner cuts power before the next package starts.
                loop {
                    shell_take(&mut [0; 64]);
                }
            }
        }
        let mut h = [0; 4];
        // A user-installed app with the same name never gets this channel.
        let r = spawn(2, 0, &mut h);
        if r < 0 {
            return Err((b"AgentPanel", r));
        }
        debug(b"sup started AgentPanel");
        Ok(Self {
            h,
            binding: Binding::default(),
            build: None,
            pending: None,
        })
    }

    fn pump(&mut self) -> bool {
        self.pump_with(|request, deadline| {
            #[cfg(session_commit_expiry)]
            let deadline = clock_time().unwrap_or(0);
            sc(19, request.as_ptr() as u64, request.len() as u64, 0, deadline)
        })
    }

    fn pump_with(&mut self, mut install: impl FnMut(&[u8], u64) -> i64) -> bool {
        let [proc, to, from, _] = self.h;
        let mut buf = [0; CHUNK];
        for _ in 0..16 {
            if wait_poll(&[from]) != 0 { break; }
            let n = recv(from, &mut buf);
            if n < 0 {
                self.pending = None;
                if wait_poll(&[proc]) != 0 {
                    return true;
                }
                let code = wait(proc);
                for h in &self.h[..3] {
                    close(*h);
                }
                debug(format!("sup AgentPanel exit {code}").as_bytes());
                return false;
            }
            let data = &buf[..n as usize];
            if data.starts_with(b"panel ") {
                debug(data);
                continue;
            }
            if wait_poll(&[proc]) == 0 {
                self.pending = None;
                continue;
            }
            if let Some((id, _, _)) = self.pending.take() {
                debug(b"sup install superseded");
                self.install_reply(id, E_INVAL);
            }
            let armed = self.build.take();
            let reply = match self.binding.request(data) {
                Action::None => continue,
                Action::Arm(p) => {
                    // The disconnect test cuts the channel with a question outstanding.
                    if cfg!(session_disconnect) {
                        exit(4);
                    }
                    self.build = build_record(p);
                    continue;
                }
                Action::Reject => {
                    debug(b"sup rejected panel request");
                    // Consume a rejected submission too. The child may be
                    // waiting for its receipt before it can acknowledge lock.
                    if let Some(id) = data.strip_prefix(b"install ")
                        .and_then(|rest| rest.split(|&c| c == b' ').nth(1))
                        .and_then(|field| core::str::from_utf8(field).ok())
                        .and_then(|field| field.parse::<u64>().ok()) {
                        format!("install {id} {E_INVAL}\n")
                    } else {
                        continue;
                    }
                }
                Action::Install(p, id, deadline) => {
                    // Pass the original bytes. The kernel compares them with the
                    // record it validates and publishes, without a userspace reread.
                    match armed {
                        Some(record) if !record.is_empty() => {
                            let request = [p, b"\0", &record].concat();
                            #[cfg(session_record_mismatch)]
                            let request = {
                                let mut changed = request;
                                changed[p.len() + 1] ^= 1;
                                changed
                            };
                            self.pending = Some((id, deadline, request));
                        }
                        _ => self.install_reply(id, E_INVAL),
                    }
                    continue;
                }
                Action::Launch(p, app, deadline, ticket) => {
                    // Agent retains the confined child's streams, cancellation and lifetime.
                    let ok = source(app).is_some_and(|(project, _)| project == p);
                    if !ok {
                        debug(b"sup launch refused: workspace mismatch");
                    }
                    let live = clock_time().is_some_and(|now| now < deadline);
                    let r = if ok && live { 0 } else { E_RIGHTS };
                    format!(
                        "launch {} {r}\n",
                        core::str::from_utf8(ticket).unwrap_or("")
                    )
                }
                Action::Desktop(op, app) => format!("desktop {}\n", desktop(op, app)),
            };
            if wait_poll(&[to]) != 0 || send(to, reply.as_bytes()) < 0 {
                cancel(proc);
            }
        }
        // Admission is the empty-queue observation. A newly queued control
        // after that point waits for the real transaction receipt.
        if self.pending.is_some() && wait_poll(&[from, proc]) == 2
            && let Some((id, deadline, request)) = self.pending.take() {
            let r = if clock_time().is_none_or(|now| now >= deadline) {
                debug(b"sup install expired");
                E_INVAL
            } else {
                install(&request, deadline)
            };
            self.install_reply(id, r);
        }
        true
    }

    fn install_reply(&self, id: u64, r: i64) {
        debug(format!("sup install {r}").as_bytes());
        let reply = if r == E_RECOVERY {
            shell_notice(b"Install recovery pending. Reboot and check the version.");
            format!("install {id} recovery\n")
        } else {
            format!("install {id} {r}\n")
        };
        if wait_poll(&[self.h[1]]) != 0 || send(self.h[1], reply.as_bytes()) < 0 {
            cancel(self.h[0]);
        }
    }
}

// Only the copy launched here gets a reply channel. A shell launch of Install,
// a startup file or another application cannot submit an install request.
#[cfg(session_live)]
fn installer(h: [u64; 4], panel: &mut Option<Panel>) {
    let mut rows = alloc::vec::Vec::new();
    for disk in 0..9 {
        let mut row = [0u8; 96];
        let n = system_install(0, disk, &mut row);
        if n <= 0 {
            break;
        }
        rows.extend_from_slice(&row[..n as usize]);
        rows.push(b'\n');
    }
    if rows.is_empty() {
        rows.extend_from_slice(b"No NVMe disks available");
    }
    let mut request = [0; 2];
    let sent = send(h[1], &rows) == 0;
    if sent {
        // Keep other launcher entries responsive while the user decides.
        while wait_any(&[h[2], u64::MAX]) == 1 {
            let mut name = [0; ENTRY_MAX];
            if let Ok(n) = usize::try_from(shell_poll(&mut name))
                && n > 0
                && &name[..n] != b"Install"
            {
                start(b"launch", &name[..n], panel);
            }
        }
    }
    if sent && recv(h[2], &mut request) == 2 {
        let [disk, profile] = request;
        if matches!(profile, 1 | 2) {
            let result = system_install(profile.into(), disk.into(), &mut []);
            let reply = match result {
                0 => 1,
                E_RECOVERY => 2,
                _ => 0,
            };
            send(h[1], &[reply]);
        }
    }
    for handle in &h[..3] {
        close(*handle);
    }
}

#[cfg(vault_settlement)]
#[path = "../fixtures/ad15/settlement.rs"]
mod settlement;

fn main() -> u32 {
    #[cfg(vault_settlement)]
    if let Some(mode) = args().next() {
        return settlement::run(mode);
    }
    let mut panel = None;
    let restarted = args().next().is_some_and(|a| a == b"restart");
    #[cfg(session_partial)]
    if !restarted {
        // Seed a real listing beyond the old 4 KiB panel limit on the test disk.
        if project_create(b"Large") != 0 {
            return 3;
        }
        for i in 0..120 {
            let path = format!("Large/WorkspaceDocument{i:014}.txt");
            if files_write(&[(path.as_bytes(), b"preserve")]) != 1 {
                return 3;
            }
        }
        if dir_list(b"Large", &mut [0; 4096]) != E_LIMIT {
            return 3;
        }
        debug(b"sup large workspace ready");
    }
    if !restarted {
        // First, so that this boot's provisioning already meets the removed package.
        #[cfg(session_modules)]
        module_hook();
        #[cfg(distribution)]
        let notice = provision();
        // A user list takes precedence over distribution defaults, even if empty.
        let startup = read_file(STARTUP, STARTUP_MAX);
        #[cfg(distribution)]
        if startup == Err(E_NOENT) {
            start(b"start-up", b"Term", &mut panel);
        }
        if let Ok(list) = startup {
            for line in list.split(|&c| c == b'\n') {
                let name = line.trim_ascii();
                if !name.is_empty() && name[0] != b'#' {
                    start(b"start-up", name, &mut panel);
                }
            }
        }
        #[cfg(distribution)]
        if let Some(msg) = notice {
            shell_notice(&msg);
        }
    }
    // Take the baseline after the first heap allocation has mapped its page tables.
    debug(format!("sup session pid {}", block().pid).as_bytes());
    debug(b"ready session");
    debug(b"counts session");
    let mut name = [0u8; ENTRY_MAX];
    loop {
        if panel.as_mut().is_some_and(|p| !p.pump()) {
            panel = None;
            debug(b"counts idle");
        }
        let n = if let Some(p) = &panel {
            // The fixed session's launcher sentinel shares the blocking wait with
            // panel output and exit. Poll the launcher once even under a flood.
            wait_any(&[u64::MAX, p.h[2], p.h[0]]);
            shell_poll(&mut name)
        } else {
            shell_take(&mut name)
        };
        if n <= 0 {
            continue;
        }
        // Test builds only (`--cfg session_test`, never the image builder's): the first session
        // ends at its first launch request, so a test reaches the kernel's restart (#467).
        if cfg!(session_test) && !restarted {
            return 4;
        }
        // GUI20: the power menu's choice. The call returns only when it failed.
        if let Some(kind) = power_request(&name[..n as usize]) {
            let e = power(kind);
            debug(format!("sup power {kind} {e}").as_bytes());
            // The code names the cause: E_IO also covers a full or failing drive C.
            shell_notice(format!("Power request {kind} failed: error {e}").as_bytes());
            continue;
        }
        #[cfg(session_live)]
        if &name[..n as usize] == b"Install" {
            let mut h = [0; 4];
            if app_spawn(b"Install", 0, &mut h) == 0 {
                installer(h, &mut panel);
            } else {
                shell_notice(b"Cannot start Install");
            }
            continue;
        }
        start(b"launch", &name[..n as usize], &mut panel);
    }
}
