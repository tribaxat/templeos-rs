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
    let r = app_spawn(name, 0, &mut out);
    if r == 0 {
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

/// Distribution images carry binary packages in the supervisor. Only create fresh
/// projects. An existing project or an installed app belongs to the user.
#[cfg(distribution)]
fn provision() {
    const INSTALL_PACKAGE: u64 = 1 << 62; // AD18, klib::sys::INSTALL_PACKAGE
    const PACKAGES: &[(&[u8], &[u8])] = include!(env!("TOS_PACKAGES"));
    for &(name, bytes) in PACKAGES {
        let req = [&1u32.to_le_bytes()[..], name, b"\0/\0"].concat();
        if launch(&req, LAUNCH_CHECK, &mut [0; 4]) != E_NOENT {
            continue;
        }
        let project = [b"Base-", name].concat();
        let path = [&project[..], b"/App.XFILE"].concat();
        let installed = project_create(&project) == 0
            && open(&path, OPEN_WRITE).is_ok_and(|h| {
                let written = write(h, bytes);
                close(h) == 0 && written == bytes.len() as i64
            })
            && app_install(&path, INSTALL_PACKAGE) == 0;
        if !installed {
            shell_notice(&[b"Cannot install ", name].concat());
        }
    }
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
        })
    }

    fn pump(&mut self) -> bool {
        let [proc, to, from, _] = self.h;
        let mut buf = [0; CHUNK];
        for _ in 0..16 {
            if wait_poll(&[from]) != 0 {
                return true;
            }
            let n = recv(from, &mut buf);
            if n < 0 {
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
                continue;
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
                    continue;
                }
                Action::Install(p, id, deadline) => {
                    // Pass the original bytes. The kernel compares them with the
                    // record it validates and publishes, without a userspace reread.
                    let r = match armed {
                        Some(record) if !record.is_empty() && wait_poll(&[proc]) != 0 => {
                            let request = [p, b"\0", &record].concat();
                            #[cfg(session_record_mismatch)]
                            let request = {
                                let mut changed = request;
                                changed[p.len() + 1] ^= 1;
                                changed
                            };
                            if clock_time().is_none_or(|now| now >= deadline) {
                                debug(b"sup install expired");
                                E_INVAL
                            } else {
                                // Test only: expire after Session checks and before the
                                // kernel publishes the prepared journal transaction.
                                #[cfg(session_commit_expiry)]
                                let deadline = clock_time().unwrap_or(0);
                                sc(
                                    19,
                                    request.as_ptr() as u64,
                                    request.len() as u64,
                                    0,
                                    deadline,
                                )
                            }
                        }
                        _ => E_INVAL,
                    };
                    debug(format!("sup install {r}").as_bytes());
                    if r == E_RECOVERY {
                        shell_notice(b"Install recovery pending. Reboot and check the version.");
                        format!("install {id} recovery\n")
                    } else {
                        format!("install {id} {r}\n")
                    }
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
        true
    }
}

// Only the copy launched here gets a reply channel. A shell launch of Install,
// a startup file or another application cannot submit an install request.
#[cfg(session_live)]
fn installer(h: [u64; 4], panel: &mut Option<Panel>) {
    let mut rows = alloc::vec::Vec::new();
    for disk in 0..9 {
        let mut row = [0u8; 96];
        let n = sc(53, 0, disk, row.as_mut_ptr() as u64, row.len() as u64);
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
            let mut name = [0; 64];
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
            let result = sc(53, profile.into(), disk.into(), 0, 0);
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

fn main() -> u32 {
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
        #[cfg(distribution)]
        provision();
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
    }
    // Take the baseline after the first heap allocation has mapped its page tables.
    debug(format!("sup session pid {}", block().pid).as_bytes());
    debug(b"ready session");
    debug(b"counts session");
    let mut name = [0u8; 64];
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
