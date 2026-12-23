//! The window service of the modern profile (AD11, #49, docs/AD11-Windows.md): windows reached
//! through process-owned handles, the bytes of the PS/2 keyboard and mouse handed on at the
//! timer tick, and composition onto the screen by damage at most every `PERIOD` ticks. The rules
//! are `desktop::win`'s; this module owns the desk, the devices' bytes and the handles. The kernel
//! runs on one core, and the interrupts it takes during a call touch only the input ring
//! (`kbd::modern_irq`, I107), so the desk is touched by one flow at a time. It also
//! holds the desktop shell's state of AD12 (#50, docs/AD12-Shell.md): the clipboard, the
//! launcher's applications and the launches the session supervisor takes.
use super::{Wait, block, copy_in, copy_out, cur, state, supervisor, writable};
use crate::{display, kbd, log};
use alloc::string::String;
use alloc::vec::Vec;
use desktop::look::Look;
use desktop::ui;
use desktop::win::{
    Chrome, Cursor, Desk, EVENT_SIZE, Indicator, MAX_PIXELS, NOTICE_MAX, Status, TITLE_MAX, Update,
};
use klib::handle::{self, Entry, Kind};
use klib::kbd::{Mouse, Src};
use klib::sys::*;

/// Ticks of 1 ms between two compositions at most.
const PERIOD: u64 = 16;
/// Input bytes handed on in one tick, so a full ring cannot hold the CPU.
const BYTES_PER_TICK: usize = 64;

/// A window's id and geometry as last logged.
type Seen = (u32, i64, i64, usize, usize);

struct Service {
    desk: Desk,
    /// Whether a window was ever opened: until then the status screen stays.
    live: bool,
    ticks: u64,
    utc_offset: i16,
    mouse: Mouse,
    focus: Option<u32>,
    preview: Option<u32>,
    seen: Vec<Seen>,
    /// The shell element with the focus and the task list, as last logged.
    shell: &'static str,
    tasks: Vec<u32>,
    /// The ids of the minimised windows, as last logged (GUI6).
    hidden: Vec<u32>,
    /// The ids of the windows marked not responding, as last logged (GUI4).
    hung: Vec<u32>,
    clip: Vec<u8>,
    /// Whether the processor has halted for an idle desk yet (logged once).
    idled: bool,
    /// The pointer's shape, as last logged (GUI8).
    cursor: Cursor,
    /// The pins and recent projects, and the task area's order, as last logged (GUI56).
    panel: desktop::pins::Panel,
    items: String,
    /// The ids of the windows marked for attention, as last logged (GUI56).
    attention: Vec<u32>,
    /// The status area's states as last logged (GUI18); `None` before the first line.
    status: Option<desktop::win::Status>,
    /// The open drawer's search text and match count as last logged (GUI19).
    drawer: Option<(Vec<u8>, usize)>,
}

/// `b` as text for the log; names and notices are printable ASCII.
fn text(b: &[u8]) -> &str {
    core::str::from_utf8(b).unwrap_or("?")
}

static mut SVC: Option<Service> = None;

fn svc() -> Option<&'static mut Service> {
    // SAFETY: `init` writes it before any process runs; one core uses it, no interrupt handler
    // reaches it (I107), and no caller keeps the reference across a switch.
    unsafe { (&raw mut SVC).as_mut().and_then(Option::as_mut) }
}

/// The desktop's faces from the font files of the boot volume; a face that cannot be used is
/// drawn with the 8x8 font, and the log says why (docs/AD12-Look.md).
fn look() -> Look {
    let files = display::fonts();
    let bytes = files.map(|f| f.ok().flatten().unwrap_or(&[]));
    let look = Look::new(bytes[0], bytes[1]);
    for (i, name) in ["Sans.TTF", "Mono.TTF"].into_iter().enumerate() {
        match (files[i], look.fallback()[i]) {
            (Err(e), _) | (Ok(_), Some(e)) => log!("modern font: {name} {e}; 8x8 fallback"),
            _ => log!("modern font: {name} loaded, {} bytes", bytes[i].len()),
        }
    }
    look
}

/// Sets up the input devices and the desk on the screen the status screen used; without a
/// screen the calls return `E_IO`.
pub fn init(i8042: bool, live: bool) {
    let input = kbd::modern_init(i8042);
    log!(
        "modern input: PS/2 keyboard and mouse {}",
        match input {
            Some(true) => "on interrupts, wheel on",
            Some(false) => "on interrupts, no wheel",
            None => "absent",
        }
    );
    let wheel = input == Some(true);
    let Some(mode) = display::active() else {
        return log!("modern windows: no screen");
    };
    let mut desk = Desk::new(mode.width, mode.height, mode.scale);
    desk.set_look(look());
    desk.set_live_session(live);
    // GUI18: `boot_slot` changes it later.
    let handover = crate::update::handover().map(|h| (h.slot, h.trial));
    desk.set_status(|s| s.update = Update::at_boot(handover));
    // SAFETY: no process runs yet; this is the only write.
    unsafe {
        (&raw mut SVC).write(Some(Service {
            desk,
            live: false,
            ticks: 0,
            utc_offset: 0,
            mouse: Mouse::new(wheel),
            focus: None,
            preview: None,
            seen: Vec::new(),
            shell: "none",
            tasks: Vec::new(),
            hidden: Vec::new(),
            hung: Vec::new(),
            clip: Vec::new(),
            idled: false,
            cursor: Cursor::Arrow,
            panel: Default::default(),
            items: String::new(),
            drawer: None,
            attention: Vec::new(),
            status: None,
        }))
    };
}

/// At boot and after a committed change.
pub fn apply_settings(new: &desktop::settings::Settings, changed: bool) {
    if let Some(s) = svc() {
        let offset = new.offset;
        s.utc_offset = offset;
        s.update_clock();
        log!("desk utc_offset_minutes={offset}");
        let input = new.input;
        s.desk.set_input(input.layout, input.pointer_speed);
        let typematic = klib::hid::typematic_byte(input.repeat_delay, input.repeat_rate);
        if typematic != kbd::typematic() {
            kbd::type_matic(typematic);
        }
        log!(
            "desk input keyboard_layout={} typematic={typematic:#04x} pointer_speed_percent={}",
            input.layout.name(),
            input.pointer_speed
        );
        // The global keys (GUI55): the next key press uses them.
        s.desk.set_keys(&new.keys);
        let keys = new.keys.encode();
        let keys = core::str::from_utf8(&keys).unwrap_or("?").trim_end();
        let keys = if keys.is_empty() {
            "default".into()
        } else {
            keys.replace('\n', " ")
        };
        log!("desk keys {keys}");
        // The desk's palette (GUI33); settings_changed repaints it.
        ui::set_theme(new.theme, new.accent);
        log!(
            "desk theme={} accent={}",
            new.theme.name(),
            new.accent.name()
        );
        if changed {
            s.desk.settings_changed();
        }
    }
}

impl Service {
    fn update_clock(&mut self) {
        if let Some(d) = crate::timer::panel_clock(self.utc_offset) {
            self.desk.set_clock(d);
        }
    }

    fn show_desktop(&mut self) {
        if !self.live {
            self.live = true;
            self.desk.start_toasts();
        }
    }

    /// A mouse byte; `gap` when mouse bytes before it were dropped (`klib::kbd::Mouse`).
    fn mouse(&mut self, b: u8, gap: bool) {
        if let Some((dx, dy, buttons, dz)) = self.mouse.byte(b, gap) {
            self.desk.mouse_report(dx, dy, buttons, dz);
        }
    }

    /// Logs the status area's states (GUI18) on each change, from `set_status`. Its own frame,
    /// called only on a change.
    #[inline(never)]
    fn note_status(&mut self) {
        let status = self.desk.status();
        let l = |i| text(status.label(i));
        log!(
            "desk status net={} update={} agent={}",
            l(Indicator::Net),
            l(Indicator::Update),
            l(Indicator::Agent)
        );
        self.status = Some(status);
    }

    /// Logs the open drawer's search and its first match on each change (GUI19), as
    /// `shell drawer search=<text> shown=<n> <first entry or NO_MATCH>`. Its own frame.
    #[inline(never)]
    fn note_drawer(&mut self) {
        let view = self.desk.drawer_view();
        let same = match (view, &self.drawer) {
            (Some((q, n, _)), Some((lq, ln))) => q == &lq[..] && n == *ln,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.drawer = view.map(|(q, n, _)| (q.to_vec(), n));
        if let Some((q, n, first)) = view {
            let first = first.unwrap_or(desktop::win::NO_MATCH);
            log!("shell drawer search={} shown={n} {}", text(q), shown(first));
        }
    }

    /// Logs a change of the shell's focus, the task list, the pointer's shape, the focus and
    /// each window's geometry, the evidence of the tests.
    fn note(&mut self) {
        let shell = match self.desk.chrome() {
            Some(Chrome::Panel(_)) => "panel",
            Some(Chrome::More) => "more",
            Some(Chrome::Launcher) => "launcher",
            Some(Chrome::Agent) => "agent",
            Some(Chrome::Calendar) => "calendar",
            Some(Chrome::Keys) => "keys",
            Some(Chrome::Menu) => "menu",
            Some(Chrome::Alerts) => "alerts",
            // GUI20: the question about unsaved work is its own state.
            Some(Chrome::Power) if self.desk.power_asking().is_some() => "power ask",
            Some(Chrome::Power) => "power",
            None => "none",
        };
        if shell != self.shell {
            self.shell = shell;
            log!("shell focus {shell}");
            if shell == "launcher" {
                log!("shell launcher: {}", names(self.desk.apps()));
            }
        }
        self.note_drawer();
        // GUI56: the pins, the recent projects and the task area's order.
        if self.desk.panel() != &self.panel {
            let p = self.desk.panel().clone();
            let pins: String = p
                .pins()
                .iter()
                .map(|a| alloc::format!(" {}", text(a)))
                .collect();
            log!(
                "shell pins{}",
                if pins.is_empty() { " none" } else { &pins }
            );
            let recent: String = (p.recent().iter())
                .map(|(a, f)| alloc::format!(" {}:{}", text(a), text(f)))
                .collect();
            log!(
                "shell recent{}",
                if recent.is_empty() { " none" } else { &recent }
            );
            self.panel = p;
        }
        // Without pins the order is `shell tasks`'s.
        let pinned = !self.desk.panel().pins().is_empty();
        // Built only with pins: a tick on a desk without them costs nothing here.
        let items = if pinned {
            self.desk.items()
        } else {
            Vec::new()
        };
        let items: String = (items.into_iter())
            .map(|i| match i {
                desktop::win::Item::Pin(p) => {
                    let name = self.desk.panel().pins().get(p).map_or("?", |a| text(a));
                    alloc::format!(" pin:{name}")
                }
                desktop::win::Item::Task(s) => {
                    alloc::format!(" {}", self.desk.window(s).map_or(0, |w| w.id))
                }
            })
            .collect();
        let attention: Vec<u32> = (self.desk.stack())
            .filter(|w| self.desk.wants_attention(w.0))
            .map(|w| w.1.id)
            .collect();
        if attention != self.attention {
            let list: String = attention.iter().map(|i| alloc::format!(" {i}")).collect();
            log!(
                "win attention{}",
                if list.is_empty() { " none" } else { &list }
            );
            self.attention = attention;
        }
        if items != self.items {
            if pinned {
                log!("shell items{items}");
            }
            self.items = items;
        }
        let tasks: Vec<u32> = self.desk.tasks().iter().map(|t| t.1).collect();
        if tasks != self.tasks {
            let list: String = tasks.iter().map(|i| alloc::format!(" {i}")).collect();
            log!("shell tasks{list}");
            self.tasks = tasks;
        }
        let mut hidden: Vec<u32> = self
            .desk
            .stack()
            .filter(|w| w.1.minimised())
            .map(|w| w.1.id)
            .collect();
        hidden.sort_unstable();
        if hidden != self.hidden {
            let list: String = hidden.iter().map(|i| alloc::format!(" {i}")).collect();
            log!("win minimised{list}");
            self.hidden = hidden;
        }
        let desk = &self.desk;
        let hung: Vec<u32> = desk
            .stack()
            .filter(|w| desk.hung(w.0))
            .map(|w| w.1.id)
            .collect();
        if hung != self.hung {
            let mut list: String = hung.iter().map(|i| alloc::format!(" {i}")).collect();
            if list.is_empty() {
                list = String::from(" none");
            }
            log!("win not responding{list}");
            self.hung = hung;
        }
        let cursor = self.desk.cursor();
        if cursor != self.cursor {
            self.cursor = cursor;
            log!("win cursor {cursor:?}");
        }
        let focus = self
            .desk
            .focus()
            .and_then(|s| self.desk.window(s))
            .map(|w| w.id);
        if focus != self.focus {
            self.focus = focus;
            log!("win focus {}", focus.unwrap_or(0));
        }
        let now = self.desk.stack().map(|(_, w)| (w.id, w.x, w.y, w.w, w.h));
        if now.clone().eq(self.seen.iter().copied()) {
            return;
        }
        for g in now.clone().filter(|g| !self.seen.contains(g)) {
            log!("win {} at {},{} size {}x{}", g.0, g.1, g.2, g.3, g.4);
        }
        self.seen = now.collect();
    }

    fn present(&mut self, hash: bool) -> Option<u64> {
        let result = display::compose(
            |s| {
                let damage = self.desk.compose(s);
                self.desk.capture(s, save_screenshot);
                damage
            },
            hash,
        );
        let preview = self.desk.preview();
        if self.preview != preview {
            self.preview = preview;
            log!("win preview {}", preview.unwrap_or(0));
        }
        result
    }
}

/// Pick an unused name under the same disk lock as the write. The single-transaction
/// guard prevents an oversized write from publishing a prefix before an error.
fn save_screenshot(ppm: &[u8]) -> Option<String> {
    use super::{FILES_DIR, disk, workspace};
    use klib::dsk;
    // SAFETY: disk supplies the locked context and the drive stays live for
    // the directory scan and write. Both slices are kernel-owned.
    let saved = disk(|cx| unsafe {
        let bd = dsk::drv_is_writable(cx, b'C')?;
        let dv = dsk::let2drv(cx, b'C')?;
        let clus = dsk::name2dir_clus(cx, dv, &FILES_DIR[2..])?;
        let entries = if clus == 0 {
            Default::default()
        } else {
            dsk::red_sea_dir_names(cx, dv, clus, desktop::win::SHOT_LIMIT)?
                .ok_or(dsk::Throw::File)?
        };
        let name = desktop::win::screenshot_name(&entries).ok_or(dsk::Throw::File)?;
        let path = [FILES_DIR, name.as_bytes()].concat();
        // Include both dot slots, the new entry and the end marker.
        let slots = entries[0].len() + entries[1].len() + 4;
        let blocks =
            workspace::blocks(ppm.len()) + workspace::blocks(slots * klib::hc::CDIR_SIZE as usize);
        workspace::room(cx, blocks)?;
        // Leave space for the bitmap updates and the parent directory entry.
        if !crate::journal::begin_install(bd, blocks as usize + 16) {
            return Err(dsk::Throw::Drv);
        }
        #[cfg(debug_assertions)]
        crate::journal::SHOT.store(true, core::sync::atomic::Ordering::Relaxed);
        if dsk::file_write(cx, &path, ppm, 0, 0)? <= 0 {
            return Err(dsk::Throw::File);
        }
        Ok(name)
    });
    match saved {
        Ok(name) => {
            log!("screenshot saved {name}");
            Some(name)
        }
        Err(_) => {
            log!("screenshot failed");
            None
        }
    }
}

/// Writes a store file of the panel's pins or recent projects (GUI56) as `settings_write`
/// writes the settings: one journalled transaction on drive C, so an interrupted write leaves
/// the old file. Whether it was published; a failure is logged and not retried, and the desk
/// keeps its state until the next change.
fn save_store(path: &[u8], bytes: &[u8]) -> bool {
    use super::{disk, workspace};
    use crate::journal::{self, Install};
    use klib::dsk;
    // SAFETY: disk supplies Adam's locked context and the drive stays mounted for the call;
    // path and bytes are kernel-owned.
    let saved = disk(|cx| unsafe {
        let bd = dsk::drv_is_writable(cx, b'C')?;
        let missing = !dsk::is_dir(cx, b"C:/Modern")?;
        let parent: &[u8] = if missing { b"C:/" } else { b"C:/Modern" };
        let blocks = workspace::dir_blocks(cx, parent)?;
        workspace::room(cx, blocks + 2 + i64::from(missing))?;
        let mut prefix = [0; 1];
        let old = dsk::file_read_at(cx, path, 0, &mut prefix)?.map_or(0, |run| run.size as usize);
        let required = desktop::settings::journal_blocks(blocks as usize, old);
        if !journal::begin_install(bd, required) {
            return Err(dsk::Throw::Drv);
        }
        if dsk::is_dir(cx, path)? || dsk::file_write(cx, path, bytes, 0, 0)? <= 0 {
            return Err(dsk::Throw::File);
        }
        match journal::commit_install(bd, || true)? {
            Install::Published => Ok(true),
            Install::RecoveryPending => Ok(false),
            Install::Expired => Err(dsk::Throw::Drv),
        }
    });
    let shown = text(path);
    match saved {
        Ok(true) => {
            log!("shell store {shown} saved");
            return true;
        }
        Ok(false) => log!("shell store {shown} recovery pending"),
        Err(e) => log!("shell store {shown} failed ({e})"),
    }
    false
}

/// The pins and recent projects read from drive C at start-up (GUI56).
pub fn set_panel(panel: desktop::pins::Panel) {
    if let Some(s) = svc() {
        s.desk.set_panel(panel);
    }
}

/// The timer tick in ring 3, or of an idle desk (`idle`): hands on the bytes the PS/2 interrupt
/// took and composes when the period has passed.
pub fn tick() {
    let Some(s) = svc() else { return };
    s.ticks += 1;
    if s.live && s.ticks.is_multiple_of(1000) {
        s.update_clock();
    }
    // shortcut: ticks taken in ring 3 or idle only, so a double click's 500 ms stretch in long
    // system calls; use a wall clock if one reaches this service.
    s.desk.set_time(s.ticks);
    kbd::modern_irq(); // a byte whose interrupt edge was missed waits no longer than a tick
    for _ in 0..BYTES_PER_TICK {
        match kbd::modern_take() {
            Some((Src::Kbd, b)) => s.desk.scan(b),
            Some((src, b)) => s.mouse(b, src == Src::MouseAfterGap),
            None => break,
        }
    }
    s.note();
    while let Some((path, bytes)) = s.desk.take_store() {
        if !save_store(path, &bytes) {
            s.desk.set_notice(b"panel changes could not be saved");
        }
    }
    if s.live && s.ticks.is_multiple_of(PERIOD) {
        s.present(false);
    }
}

/// A USB keyboard's PS/2 set 1 byte (GUI41), from `proc::input` under `usb::step` in the
/// scheduler, which no tick interrupts with this service.
pub fn usb_key(source: u64, b: u8) {
    if let Some(s) = svc() {
        s.desk.usb_scan_from(source, b);
    }
}

/// Release just the departing pipe's keys (GUI10) with their break codes.
pub fn usb_detach(source: u64, breaks: &[u8]) {
    if let Some(s) = svc() {
        let before = s.desk.usb_mods();
        s.desk.usb_detach(source, breaks);
        log!(
            "usb detach: modifiers {before:#x} to {:#x}",
            s.desk.usb_mods()
        );
    }
}

/// Cancel a lost USB mouse's drag without confirming a snap.
pub fn usb_mouse_detach(source: (u64, u8)) {
    if let Some(s) = svc() {
        s.desk.usb_mouse_detach(source);
    }
}

/// A USB mouse's packet (GUI41), as a PS/2 one: motion with y downwards, buttons, wheel steps.
pub fn usb_pointer(source: (u64, u8), dx: i64, dy: i64, buttons: u32, dz: i32) {
    if let Some(s) = svc() {
        s.desk.mouse_report_from(Some(source), dx, dy, buttons, dz);
    }
}

/// The owner of a window the user asked again to close while it was marked not responding
/// (GUI4), for the scheduler to end (`Desk::take_end`).
pub fn take_end() -> Option<u32> {
    svc()?.desk.take_end()
}

/// Dismissal wakes a waiter even if another window has already reused the slot.
pub fn pending(id: u32) -> bool {
    svc().is_none_or(|s| s.desk.slot(id).is_none_or(|slot| s.desk.pending(slot)))
}

fn resolve(h: u64, rights: u8) -> Result<usize, i64> {
    let id = cur(state()).handles.get(h, Kind::Window, rights)?.obj;
    svc().and_then(|s| s.desk.slot(id)).ok_or(E_BADHANDLE)
}

/// No process can run, but one waits on a window (GUI11) or a launch (#508): halts until the
/// timer's next tick, then takes the input and composes as a tick in ring 3 does. A PS/2
/// interrupt also ends a halt; it only fills the ring and is not counted as a tick (GUI12).
pub fn idle() {
    if let Some(s) = svc()
        && !s.idled
    {
        s.idled = true;
        log!("modern idle: the processor halts until input");
    }
    let ticks = || crate::cpu::ring3::TICKS.load(core::sync::atomic::Ordering::Relaxed);
    let start = ticks();
    while ticks() == start {
        x86_64::instructions::interrupts::enable_and_hlt();
        x86_64::instructions::interrupts::disable();
    }
    tick();
}

/// The supervisor's `screen`: composes now and logs the hash of the whole screen, which a
/// screen dump of the frame buffer reproduces.
pub fn screen() {
    let Some(s) = svc() else { return };
    s.note();
    if let Some(h) = s.present(true) {
        log!("win screen hash {h:016x}");
    }
}

/// The supervisor's `counts <name>`: windows and their pixels.
pub fn log_counts(name: &str) {
    if let Some(s) = svc() {
        let n = s.desk.stack().count();
        let px: usize = s.desk.stack().map(|(_, w)| w.w * w.h).sum();
        log!("win counts {name}: windows {n} pixels {px}");
    }
}

/// The windows `pid` holds open (GUI26's process records).
pub fn owned(pid: u32) -> u32 {
    svc().map_or(0, |s| {
        s.desk.stack().filter(|(_, w)| w.owner == pid).count() as u32
    })
}

/// Whether a window `pid` holds is marked not responding (GUI4), for its process record.
pub fn hung(pid: u32) -> bool {
    svc().is_some_and(|s| {
        s.desk
            .stack()
            .any(|(slot, w)| w.owner == pid && s.desk.hung(slot))
    })
}

/// `window_create(w, h, out)`: a window of `w` by `h` logical pixels for the caller, on top
/// and focused; its handle (read and write) goes to `out`.
pub fn create(w: u64, h: u64, out: u64) -> Result<i64, i64> {
    open(out, |desk, pid| desk.create(pid, w as usize, h as usize))
}

fn open(out: u64, create: impl FnOnce(&mut Desk, u32) -> Result<usize, i64>) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 8)?;
    let p = cur(k);
    if p.handles.free() == 0 {
        return Err(E_LIMIT);
    }
    let s = svc().ok_or(E_IO)?;
    let slot = create(&mut s.desk, p.pid)?;
    let id = s.desk.window(slot).ok_or(E_IO)?.id;
    let e = Entry {
        kind: Kind::Window,
        rights: handle::READ | handle::WRITE,
        obj: id,
    };
    let hd = p.handles.insert(e)?; // a slot is free
    s.show_desktop();
    // The application's name, if it is a title `set_title` takes; else the frame shows the id.
    let named = s.desk.set_title(slot, &p.name).is_ok();
    // Only an installed application's windows match its pin; a Run.TXT image of the same name
    // does not (GUI56).
    if p.installed {
        s.desk.set_app(slot, &p.name);
    }
    if let Some(win) = s.desk.window(slot) {
        log!("win {} open: proc {} {}x{}", win.id, p.pid, win.w, win.h);
        if named {
            log!("win {} title {}", win.id, text(&p.name));
        }
        if cfg!(debug_assertions) && option_env!("KERNEL_FAULT") == Some("eve-ud") && win.id == 2 {
            // SAFETY: faults on purpose, over a drawn desktop (tools/scripts/test_preview.py);
            // the handler halts.
            unsafe { core::arch::asm!("ud2") };
        }
    }
    copy_out(out, &hd.to_le_bytes())?;
    Ok(0)
}

/// `window_draw(h, rect, ptr, len)`: copies `len` bytes of `0xRRGGBB` pixels at `ptr` into the
/// rectangle `rect` names (four `u32`: x, y, width, height) of the window `h`. The rectangle
/// must lie inside the content and `len` be four bytes a pixel of it, checked before
/// anything is allocated; the pixels are copied once, and nothing changes on any error.
pub fn draw(h: u64, rect: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let slot = resolve(h, handle::WRITE)?;
    let mut r = [0u8; 16];
    copy_in(rect, &mut r)?;
    let c = r.as_chunks::<4>().0;
    let [x, y, w, rows] = [0, 1, 2, 3].map(|i| u32::from_le_bytes(c[i]) as usize);
    let s = svc().ok_or(E_BADHANDLE)?;
    let win = s.desk.window(slot).ok_or(E_BADHANDLE)?;
    let fits = |p: usize, n: usize, max: usize| p.checked_add(n).is_some_and(|e| e <= max);
    let n = w * rows; // two 32-bit values: the product cannot overflow
    if !fits(x, w, win.w) || !fits(y, rows, win.h) || n > MAX_PIXELS || len != n as u64 * 4 {
        return Err(E_INVAL);
    }
    let mut px: Vec<u32> = Vec::new();
    px.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    px.resize(n, 0);
    // SAFETY: the bytes of `n` initialised `u32` of `px`, which nothing else uses meanwhile.
    let bytes = unsafe { core::slice::from_raw_parts_mut(px.as_mut_ptr().cast::<u8>(), n * 4) };
    copy_in(ptr, bytes)?;
    s.desk.draw(slot, (x, y, w, rows), &px)?;
    Ok(0)
}

/// `window_event(h, out)`: the next event of the window `h` as a 16-byte record at `out`;
/// returns 1, or 0 when none is queued. It never blocks: `handle_wait` on `h` waits for one.
pub fn event(h: u64, out: u64) -> Result<i64, i64> {
    let slot = resolve(h, handle::READ)?;
    writable(state(), out, EVENT_SIZE as u64)?;
    let s = svc().ok_or(E_BADHANDLE)?;
    let Some(e) = s.desk.event(slot) else {
        return Ok(0);
    };
    copy_out(out, &e.record())?;
    Ok(1)
}

/// `window_title(h, ptr, len)` (GUI1): the `len` bytes at `ptr` become the title of the window
/// `h`. `E_INVAL` unless they are 1 to `TITLE_MAX` bytes of printable ASCII, checked before
/// anything is read; the title is unchanged on any error.
pub fn title(h: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let slot = resolve(h, handle::WRITE)?;
    if !(1..=TITLE_MAX as u64).contains(&len) {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; TITLE_MAX];
    let t = &mut buf[..len as usize];
    copy_in(ptr, t)?;
    let s = svc().ok_or(E_BADHANDLE)?;
    s.desk.set_title(slot, t)?;
    if let Some(win) = s.desk.window(slot) {
        log!("win {} title {}", win.id, text(t));
    }
    Ok(0)
}

/// `window_set(h, what, a, b)` (GUI8): with `WS_MIN`, `a` by `b` becomes the smallest content a
/// resize of the window `h` leaves; with `WS_TEXT`, the pointer is a text bar over the content's
/// `x | y << 32` (`a`) by `w | h << 32` (`b`), none when empty. `E_INVAL` for another `what` or
/// a value out of `Desk::set_min`'s or `Desk::set_text_area`'s range; nothing changes then.
/// Child kinds take a geometry record at `a` and return a handle at `b`. Needs the write right.
pub fn set(h: u64, what: u64, a: u64, b: u64) -> Result<i64, i64> {
    let slot = resolve(h, handle::WRITE)?;
    if matches!(what, WS_CHILD | WS_MENU | WS_MODAL) {
        let mut bytes = [0u8; 16];
        copy_in(a, &mut bytes)?;
        let words = bytes.as_chunks::<4>().0;
        let rect = [0, 1, 2, 3].map(|i| i32::from_le_bytes(words[i]));
        // Only Session's immutable panel image. Installed names, window
        // titles and launch arguments confer no authority here.
        let p = cur(state());
        if what == WS_MODAL && p.image_agent && !p.installed && p.name == b"AgentPanel" {
            return open(b, |desk, pid| desk.credential_modal(pid, slot, rect));
        }
        return open(b, |desk, pid| desk.create_child(pid, slot, what, rect));
    }
    let s = svc().ok_or(E_BADHANDLE)?;
    let id = s.desk.window(slot).map_or(0, |w| w.id);
    match what {
        WS_MIN => {
            s.desk.set_min(slot, a, b)?;
            log!("win {id} min {a}x{b}");
        }
        WS_TEXT => {
            let (x, y, w, rows) = (a & 0xFFFF_FFFF, a >> 32, b & 0xFFFF_FFFF, b >> 32);
            s.desk.set_text_area(slot, [x, y, w, rows])?;
            log!("win {id} text {x},{y} {w}x{rows}");
        }
        WS_UNSAVED if b == 0 => {
            s.desk.set_unsaved(slot, a)?;
            log!("win {id} unsaved {a}");
        }
        _ => return Err(E_INVAL),
    }
    Ok(0)
}

/// The names separated by spaces.
fn names(apps: &[Vec<u8>]) -> String {
    let v: Vec<&str> = apps.iter().map(|n| text(n)).collect();
    v.join(" ")
}

/// A committed removal is conclusive even without a full directory listing.
pub fn app_removed(name: &[u8]) {
    if let Some(s) = svc() {
        s.desk.app_removed(name);
    }
}

/// Draws the default wallpaper (GUI45). Called once, on the boot stack: rasterizing needs more
/// than a system call's stack.
pub fn set_wallpaper() {
    let (Some(s), Some(mode)) = (svc(), display::active()) else {
        return;
    };
    let start = crate::timer::hpet();
    if s.desk.set_wallpaper(mode.width, mode.height) {
        let ms = crate::timer::us_since(start) / 1000;
        log!(
            "modern wallpaper: {}x{} in {ms} ms",
            mode.width,
            mode.height
        );
    } else {
        log!("modern wallpaper: no memory; gradient");
    }
}

/// Launchable applications and, when enumeration completed, all directory names.
pub fn set_apps(
    apps: Vec<Vec<u8>>,
    product: bool,
    dirs: Option<Vec<Vec<u8>>>,
    icons: Vec<(Vec<u8>, klib::app::Icon)>,
) {
    if let Some(s) = svc() {
        s.desk.set_installed(&apps, dirs);
        s.desk.set_icons(icons);
        s.desk.set_apps(apps, product);
        log!("shell apps: {}", names(s.desk.apps()));
    }
}

/// Whether a window of `pid` has the focus and the user has used it since (`Desk::engaged`):
/// the clipboard's guard, so a process in the background, or one that only opened a window,
/// can neither read nor replace what the user copied.
fn focused(s: &Service, pid: u32) -> bool {
    let f = s.desk.focus().and_then(|f| s.desk.window(f));
    s.desk.engaged() && f.is_some_and(|w| w.owner == pid)
}

/// `clip_set(ptr, len)`: the clipboard becomes a copy of the `len` bytes at `ptr`. `E_RIGHTS`
/// unless a window of the caller has the focus, `E_LIMIT` past `CLIP_MAX`; on any error the
/// clipboard is unchanged.
pub fn clip_set(ptr: u64, len: u64) -> Result<i64, i64> {
    let pid = cur(state()).pid;
    let s = svc().ok_or(E_RIGHTS)?;
    if !focused(s, pid) {
        return Err(E_RIGHTS);
    }
    if len > CLIP_MAX as u64 {
        return Err(E_LIMIT);
    }
    let mut b = Vec::new();
    b.try_reserve_exact(len as usize).map_err(|_| E_LIMIT)?;
    b.resize(len as usize, 0);
    copy_in(ptr, &mut b)?;
    s.clip = b;
    log!("clip set: {len} bytes by proc {pid}");
    Ok(0)
}

/// `clip_get(ptr, cap)`: copies as much of the clipboard as `cap` bytes hold to `ptr` and
/// returns its length. `E_RIGHTS` unless a window of the caller has the focus.
pub fn clip_get(ptr: u64, cap: u64) -> Result<i64, i64> {
    let pid = cur(state()).pid;
    let s = svc().ok_or(E_RIGHTS)?;
    if !focused(s, pid) {
        return Err(E_RIGHTS);
    }
    let n = s.clip.len().min(usize::try_from(cap).unwrap_or(usize::MAX));
    writable(state(), ptr, n as u64)?;
    copy_out(ptr, &s.clip[..n])?;
    Ok(s.clip.len() as i64)
}

/// Queues `app_open`'s entry, the application's name, a NUL and the file (GUI32). `E_LIMIT`
/// when the launcher's queue is full, `E_IO` without a desk.
pub fn queue_open(entry: Vec<u8>) -> Result<(), i64> {
    let s = svc().ok_or(E_IO)?;
    let shown = shown(&entry);
    if !s.desk.queue_launch(entry) {
        return Err(E_LIMIT);
    }
    log!("shell open {shown}");
    Ok(())
}

/// A launcher entry for the log: the NUL before a file shown as a space.
fn shown(entry: &[u8]) -> alloc::string::String {
    text(entry).replace('\0', " ")
}

/// Whether a `shell_take` that blocks ends: a launch is queued (#508).
pub fn launch_pending() -> bool {
    svc().is_none_or(|s| s.desk.next_launch().is_some())
}

/// `shell_take(ptr, cap, flags)`, the supervisor only: blocks until the launcher has queued an
/// application, then copies its entry to `ptr` and returns its length: the name, or for
/// `app_open` the name, a NUL and the file (GUI32). `E_LIMIT` when `cap` is too small (the
/// launch stays queued: a buffer of `app::ENTRY_MAX` bytes holds every entry).
/// With `flags` exactly `WAIT_POLL` it never blocks and returns 0 when none waits (#508).
/// The first call shows the desktop: a session serves it.
pub fn shell_take(ptr: u64, cap: u64, flags: u64) -> Result<i64, i64> {
    supervisor()?;
    let s = loop {
        let s = svc().ok_or(E_IO)?;
        s.show_desktop();
        if s.desk.next_launch().is_some() {
            break s;
        }
        if flags == WAIT_POLL {
            return Ok(0);
        }
        block(Wait::Launch);
    };
    let name = s.desk.next_launch().unwrap_or_default();
    if cap < name.len() as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), ptr, name.len() as u64)?;
    copy_out(ptr, name)?;
    let name = s.desk.take_launch().unwrap_or_default();
    match power_request(&name) {
        Some(kind) => log!("shell power {kind}"),
        None => log!("shell launch {}", shown(&name)),
    }
    Ok(name.len() as i64)
}

pub fn notify(title: u64, n: u64, body: u64, m: u64) -> Result<i64, i64> {
    let mut head = [0; desktop::win::NOTICE_TITLE];
    let mut buf = [0; NOTICE_MAX];
    if !(1..=head.len() as u64).contains(&n) || !(1..=buf.len() as u64).contains(&m) {
        return Err(E_INVAL);
    }
    let head = &mut head[..n as usize];
    let buf = &mut buf[..m as usize];
    copy_in(title, head)?;
    copy_in(body, buf)?;
    let s = svc().ok_or(E_IO)?;
    s.desk.notify(&mut cur(state()).notifications, head, buf)?;
    // A notification asks for attention: the caller's windows without the focus (GUI56).
    s.desk.attention(cur(state()).pid);
    Ok(0)
}

/// Changes the status area's states (GUI18): the scheduler's samples and `boot_slot`. A change
/// is logged at once: a supervisor may end before the next tick's `note`.
pub fn set_status(f: impl FnOnce(&mut Status)) {
    if let Some(s) = svc() {
        s.desk.set_status(f);
        if s.status != Some(s.desk.status()) {
            s.note_status();
        }
    }
}

/// The name of the agent runtime's process, whose state the status area shows (GUI18).
pub const AGENT: &[u8] = b"Agent";

pub fn fault_notice(name: &[u8], vector: u64) {
    if name == AGENT {
        set_status(|s| s.agent = desktop::win::Agent::Failed);
    }
    if let Some(s) = svc() {
        let reason = match vector {
            0 => "divide error",
            6 => "invalid opcode",
            13 => "general protection",
            14 => "page fault",
            _ => "processor exception",
        };
        s.desk
            .post(name, alloc::format!("Fault {vector}: {reason}").as_bytes());
    }
}

/// What became of USB input (`usb::tell`); `lasting` keeps it on the screen.
pub fn usb_notice(body: &str, lasting: bool) {
    let Some(s) = svc() else { return };
    let (title, body) = (b"USB input", body.as_bytes());
    if lasting {
        s.desk.post_lasting(title, body);
    } else {
        s.desk.post(title, body);
    }
}

/// Supervisor only. Replace nonprinting bytes with question marks.
pub fn shell_notice(ptr: u64, len: u64) -> Result<i64, i64> {
    supervisor()?;
    if len > NOTICE_MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; NOTICE_MAX];
    let b = &mut buf[..len as usize];
    copy_in(ptr, b)?;
    for c in b.iter_mut() {
        if !(0x20..=0x7E).contains(c) {
            *c = b'?';
        }
    }
    let s = svc().ok_or(E_IO)?;
    s.desk.set_notice(b);
    log!("shell notice {}", text(b));
    Ok(0)
}

/// A child may already have gone with its parent or an outside press.
pub fn close(id: u32) {
    if let Some(s) = svc()
        && let Some(slot) = s.desk.slot(id)
    {
        log!("win {id} closed");
        s.desk.close(slot);
    }
}
