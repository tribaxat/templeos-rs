//! The desk's panel, notices, launcher, menus and their keys and clicks (AD12, AD15).
use super::*;

impl Desk {
    pub fn apps(&self) -> &[Vec<u8>] {
        &self.apps
    }

    pub fn notice(&self) -> &[u8] {
        self.history.front().map_or(&[], |n| n.body.as_slice())
    }

    /// Build the launcher rows. Report whether any visible application did not fit.
    pub fn set_apps(&mut self, mut apps: Vec<Vec<u8>>, product: bool) -> bool {
        apps.retain(|a| a != TASKS); // Ctrl+Shift+Esc opens it; it takes no launcher row
        // Keep the product's Agent button reachable even before provisioning.
        if product && !apps.iter().take(APPS_MAX).any(|n| n == AGENT_PANEL) {
            apps.insert(apps.len().min(APPS_MAX - 1), AGENT_PANEL.to_vec());
        }
        let more = apps.len() > APPS_MAX;
        apps.truncate(APPS_MAX);
        self.damage_shell();
        self.apps = apps;
        self.refresh_launcher();
        self.damage_shell();
        more
    }

    /// The launcher's rows: the applications, then the recent projects and, with any, the
    /// row that clears them (GUI56).
    pub(super) fn refresh_launcher(&mut self) {
        let mut rows = self.apps.clone();
        for (a, p) in self.panel.recent() {
            rows.push([&p[..], b" (", &a[..], b")"].concat());
        }
        if !self.panel.recent().is_empty() {
            rows.push(CLEAR_RECENT.to_vec());
        }
        self.launcher.r = launcher_list(rows.len());
        self.launcher.set_items(rows);
    }

    /// Only validated apps can be pinned. Only a complete directory listing can
    /// prove absence, including when the stores load after the first scan.
    pub fn set_installed(&mut self, apps: &[Vec<u8>], directories: Option<Vec<Vec<u8>>>) {
        self.installed = apps.to_vec();
        self.directories = directories.filter(|dirs| dirs.len() <= crate::app::APP_DIRS);
        self.prune(None);
    }

    /// A committed removal proves only this name is gone, regardless of the last scan.
    pub fn app_removed(&mut self, name: &[u8]) {
        self.installed.retain(|a| a != name);
        self.prune(Some(name));
    }

    pub(super) fn prune(&mut self, removed: Option<&[u8]>) {
        let dirs = &self.directories;
        let (p, r) = self.panel.retain(|a| match removed {
            Some(name) => a != name,
            None => dirs
                .as_ref()
                .is_none_or(|names| names.iter().any(|n| n == a)),
        });
        self.store |= (u8::from(p) * STORE_PINS) | (u8::from(r) * STORE_RECENT);
        if p && self.chrome == Some(Chrome::More) {
            self.set_chrome(None);
        }
        self.damage_shell();
        self.refresh_launcher();
        self.damage_shell();
    }

    /// Whether the latest scan validated this application.
    pub(super) fn is_installed(&self, app: &[u8]) -> bool {
        self.installed.iter().any(|a| a == app)
    }

    /// The pins and recent projects as the store gave them at start-up (GUI56); those of
    /// applications no longer installed go, and that is saved.
    pub fn set_panel(&mut self, panel: Panel) {
        self.panel = panel;
        self.prune(None);
    }

    pub fn panel(&self) -> &Panel {
        &self.panel
    }

    /// The next store file to write and its bytes, once per change: the kernel writes it.
    pub fn take_store(&mut self) -> Option<(&'static [u8], Vec<u8>)> {
        if self.store & STORE_PINS != 0 {
            self.store &= !STORE_PINS;
            return Some((pins::PINS, self.panel.encode_pins()));
        }
        if self.store & STORE_RECENT != 0 {
            self.store &= !STORE_RECENT;
            return Some((pins::RECENT, self.panel.encode_recent()));
        }
        None
    }

    /// Names the application of `slot`'s process, which its pin matches (GUI56).
    pub fn set_app(&mut self, slot: usize, app: &[u8]) {
        if let Some(w) = self.wins.get_mut(slot).and_then(Option::as_mut)
            && crate::app::name(app).is_ok()
        {
            w.app = app.to_vec();
            if self.active(slot) {
                self.damage_shell();
            }
        }
    }

    /// `owner` asked for the user's attention, by a notification: its windows without the
    /// focus are marked on their task buttons until they take it (GUI56).
    pub fn attention(&mut self, owner: u32) {
        let focused = self.focus.map(|s| self.root(s));
        let ids: Vec<u32> = self
            .z
            .iter()
            .copied()
            .filter(|&s| self.root(s) == s)
            .filter(|&s| Some(s) != focused)
            .filter_map(|s| self.window(s).filter(|w| w.owner == owner).map(|w| w.id))
            .collect();
        let live: Vec<u32> = self.wins.iter().flatten().map(|w| w.id).collect();
        self.attention.retain(|id| live.contains(id));
        for id in ids {
            if !self.attention.contains(&id) {
                self.attention.push(id);
            }
        }
        self.damage_shell();
    }

    /// Whether the window in `slot` wants attention.
    pub fn wants_attention(&self, slot: usize) -> bool {
        self.window(slot)
            .is_some_and(|w| self.attention.contains(&w.id))
    }

    pub fn set_notice(&mut self, text: &[u8]) {
        if !text.is_empty() {
            self.post(b"Shell", text);
        }
    }

    pub fn notify(&mut self, rate: &mut NoticeRate, title: &[u8], body: &[u8]) -> Result<(), i64> {
        if !(1..=NOTICE_TITLE).contains(&title.len())
            || !(1..=NOTICE_MAX).contains(&body.len())
            || !title.iter().chain(body).all(|b| (32..=126).contains(b))
        {
            return Err(E_INVAL);
        }
        if rate
            .0
            .is_some_and(|last| self.now.saturating_sub(last) < 1000)
        {
            return Err(E_LIMIT);
        }
        rate.0 = Some(self.now);
        self.post(title, body);
        Ok(())
    }

    /// Set at boot, before any windows or notifications.
    pub fn set_live_session(&mut self, live: bool) {
        self.live_session = live;
    }

    /// Called once when regular desktop composition replaces the startup screen.
    pub fn start_toasts(&mut self) {
        for n in self.history.iter_mut().take(3) {
            if n.until != 0 {
                n.until = self.now.saturating_add(TOAST_MS);
            }
        }
        self.damage(self.toast_area());
    }

    pub fn post(&mut self, title: &[u8], body: &[u8]) {
        self.damage_shell();
        let old_buttons = self.layout().buttons;
        self.history.truncate(31);
        self.history.push_front(Notice {
            // Faults use the full application name. notify checks its own smaller limit.
            title: title[..title.len().min(crate::app::NAME_MAX)].to_vec(),
            body: body[..body.len().min(NOTICE_MAX)].to_vec(),
            until: if self.quiet {
                0
            } else {
                self.now.saturating_add(TOAST_MS)
            },
        });
        if self.history.len() == 1 && self.chrome != Some(Chrome::More) {
            self.reconcile_panel(old_buttons, true);
        }
        self.damage(self.toast_area());
        self.damage_shell();
    }

    /// Redraw only on a minute change. The first valid sample reserves a button.
    pub fn set_clock(&mut self, date: Calendar) {
        if self.clock == Some(date) {
            return;
        }
        let old_buttons = self.layout().buttons;
        let agent = self.clock.is_none() && self.chrome == Some(Chrome::Panel(self.agent_index()));
        if self.clock.replace(date).is_none() {
            if agent {
                self.chrome = Some(Chrome::Panel(self.agent_index()));
            } else {
                self.reconcile_panel(old_buttons, false);
            }
        }
        self.damage_shell();
    }

    pub(super) fn clock_room(&self) -> i64 {
        if self.clock.is_none() {
            0
        } else if self.live_session && self.w < 760 {
            60
        } else {
            CLOCK_W
        }
    }

    // Keep the visible task count and the selected overflow row stable until More closes.
    pub(super) fn alerts_button(&self) -> bool {
        if self.chrome == Some(Chrome::More) {
            self.more_had_alerts
        } else {
            !self.history.is_empty()
        }
    }
    pub(super) fn live_warning(&self) -> &'static [u8] {
        // Reserve room for More even on a 640-wide desktop with a clock and Alerts.
        let room = self.w
            - self.clock_room()
            - AGENT_W
            - 4
            - TASK_X
            - TASK_MIN
            - self.alerts_room()
            - self.status_room()
            - WORKSPACE_W;
        if room >= LIVE_WARNING.len() as i64 * look::CELL + 8 {
            LIVE_WARNING
        } else {
            LIVE_SHORT
        }
    }

    pub(super) fn alerts_room(&self) -> i64 {
        if self.alerts_button() { 76 } else { 0 }
    }

    /// The room between the workspace buttons and the clock: the live warning, Alerts and the
    /// status area (GUI18).
    pub(super) fn notice_room(&self) -> i64 {
        let warning = if self.live_session {
            self.live_warning().len() as i64 * look::CELL + 8
        } else {
            0
        };
        warning + self.alerts_room() + self.status_room()
    }

    pub(super) fn toast_area(&self) -> (i64, i64, i64, i64) {
        let h = 3 * ALERT_ROW;
        let bottom = self.h - PANEL - 6;
        if self.chrome == Some(Chrome::Calendar)
            && self.switching.is_none()
            && let Some((x, y, _, _)) = self.popup()
        {
            if y >= h + 6 {
                return (self.w - 308, y - 6 - h, 302, h);
            }
            // Short displays can fit the stack beside the calendar instead.
            return ((x - 308).max(0), bottom - h, 302, h);
        }
        (self.w - 308, bottom - h, 302, h)
    }

    pub(super) fn alert_rows(&self) -> usize {
        ((self.h - PANEL - ALERT_HEADER - 10) / ALERT_ROW).clamp(1, 8) as usize
    }

    pub(super) fn scroll_alerts(&mut self, delta: i32) {
        self.first_alert = self
            .first_alert
            .saturating_add_signed(delta as isize)
            .min(self.history.len().saturating_sub(self.alert_rows()));
        self.damage_shell();
    }

    pub(super) fn silence(&mut self) {
        self.quiet = !self.quiet;
        for n in &mut self.history {
            n.until = 0;
        }
        self.damage_shell();
    }

    /// Removes and returns the oldest launch the launcher queued.
    pub fn take_launch(&mut self) -> Option<Vec<u8>> {
        self.launches.pop_front()
    }

    /// The next launch without removing it.
    pub fn next_launch(&self) -> Option<&[u8]> {
        self.launches.front().map(Vec::as_slice)
    }

    /// One entry per group, most recently focused first, including minimised groups.
    pub(super) fn mru(&self) -> impl Iterator<Item = usize> + '_ {
        self.z
            .iter()
            .rev()
            .copied()
            .filter(|&s| self.root(s) == s && self.active(s))
    }

    /// All tasks in creation order, including those under More.
    pub fn tasks(&self) -> Vec<(usize, u32)> {
        let mut t: Vec<(usize, u32)> = self
            .mru()
            .filter_map(|s| Some((s, self.window(s)?.id)))
            .collect();
        t.sort_by_key(|&(_, id)| id);
        t
    }

    /// The task area in order (GUI56): each pin with its application's windows in creation
    /// order, or alone without one, then the other windows in creation order. Without pins
    /// this is `tasks`.
    pub fn items(&self) -> Vec<Item> {
        let tasks = self.tasks();
        let mut used = alloc::vec![false; tasks.len()];
        let mut out = Vec::with_capacity(tasks.len() + pins::PINS_MAX);
        for (p, app) in self.panel.pins().iter().enumerate() {
            let before = out.len();
            for (k, &(s, _)) in tasks.iter().enumerate() {
                if !used[k] && self.window(s).is_some_and(|w| &w.app == app) {
                    used[k] = true;
                    out.push(Item::Task(s));
                }
            }
            if out.len() == before {
                out.push(Item::Pin(p));
            }
        }
        let rest = tasks.iter().zip(used).filter(|(_, u)| !u);
        out.extend(rest.map(|(&(s, _), _)| Item::Task(s)));
        out
    }

    /// `items().len()` without allocating: window calls reach `layout` close to the end of a
    /// process's kernel stack.
    pub(super) fn item_count(&self) -> usize {
        let idle = |p: &&Vec<u8>| {
            !self
                .mru()
                .any(|s| self.window(s).is_some_and(|w| &w.app == *p))
        };
        self.mru().count() + self.panel.pins().iter().filter(idle).count()
    }

    /// An entry's full label: a window's title, else the pinned application's name.
    pub(super) fn item_label(&self, item: Item) -> Vec<u8> {
        match item {
            Item::Task(s) => self.window(s).map_or(Vec::new(), |w| {
                w.task_label(&mut [0; 32], &mut [0; LABEL]).to_vec()
            }),
            Item::Pin(p) => self.panel.pins().get(p).cloned().unwrap_or_default(),
        }
    }

    pub(super) fn layout(&self) -> Tasks {
        Tasks::fit(
            self.w - self.clock_room() - self.notice_room() - WORKSPACE_W,
            self.item_count(),
        )
    }

    pub(super) fn refresh_more(&mut self) {
        if self.chrome == Some(Chrome::More) {
            let labels = self
                .items()
                .into_iter()
                .skip(self.layout().visible)
                .map(|i| self.item_label(i))
                .collect::<Vec<_>>();
            self.more.r = launcher_list(labels.len());
            self.more.set_items(labels);
        }
    }

    /// Focuses a window entry or launches a pinned application.
    pub(super) fn open_item(&mut self, item: Item) {
        match item {
            Item::Task(s) => self.set_focus(Some(s)),
            Item::Pin(p) => {
                if let Some(app) = self.panel.pins().get(p).cloned() {
                    self.open_app(app);
                }
            }
        }
    }

    /// Queues `entry` and leaves the shell; a notice when the queue is full.
    pub(super) fn open_app(&mut self, entry: Vec<u8>) {
        if !self.queue_launch(entry) {
            self.set_notice(b"launches are waiting");
        }
        self.set_chrome(None);
    }

    /// Opens the context menu of a task area entry, with its left edge at `x` (GUI56).
    pub(super) fn item_menu(&mut self, item: Item, x: i64) {
        let (app, window) = match item {
            Item::Pin(p) => (self.panel.pins().get(p).cloned().unwrap_or_default(), None),
            Item::Task(s) => match self.window(s) {
                Some(w) => (w.app.clone(), Some(w.id)),
                None => return,
            },
        };
        self.open_menu(app, window, None, x);
    }

    /// Opens a context menu with the rows its subject allows.
    pub(super) fn open_menu(
        &mut self,
        app: Vec<u8>,
        window: Option<u32>,
        recent: Option<Vec<u8>>,
        x: i64,
    ) {
        let mut acts = Vec::new();
        let installed = self.is_installed(&app);
        let pinned = self.panel.pins().contains(&app);
        if installed {
            acts.push(Do::Open);
        }
        if recent.is_some() {
            acts.push(Do::ClearRecent);
        } else if pinned {
            acts.extend([Do::Unpin, Do::Left, Do::Right]);
        } else if installed {
            acts.push(Do::Pin);
        }
        if window.is_some() {
            acts.push(Do::Close);
        }
        if acts.is_empty() {
            return;
        }
        let labels = acts.iter().map(|a| a.label().to_vec()).collect::<Vec<_>>();
        self.menu_list.r = launcher_list(labels.len());
        self.menu_list.set_items(labels);
        self.menu = Some(PanelMenu {
            app,
            window,
            recent,
            x,
            acts,
        });
        if self.chrome == Some(Chrome::Menu) {
            self.chrome = None;
        }
        self.set_chrome(Some(Chrome::Menu));
    }

    /// Does the menu's row `i`, then closes the menu. A subject gone since the menu opened
    /// changes nothing: the pin moves by name and the window closes by id.
    pub(super) fn menu_do(&mut self, i: usize) {
        let Some(m) = self.menu.take() else { return };
        let Some(&act) = m.acts.get(i) else {
            return self.set_chrome(None);
        };
        let mut store = 0;
        match act {
            Do::Open => match &m.recent {
                // The project opens only while the list still holds it, so a clear or a newer
                // file since the menu opened never opens another one.
                Some(p) if !self.panel.recent().contains(&(m.app.clone(), p.clone())) => {}
                Some(p) => return self.open_app([&m.app[..], b"\0", &p[..]].concat()),
                None => return self.open_app(m.app.clone()),
            },
            // Removed since the menu opened: nothing to pin.
            Do::Pin if !self.is_installed(&m.app) => {}
            Do::Pin => match self.panel.pin(&m.app) {
                Ok(true) => store = STORE_PINS,
                Ok(false) => {}
                Err(E_LIMIT) => self.set_notice(b"the panel holds 8 pins"),
                Err(_) => self.set_notice(b"this window has no application to pin"),
            },
            Do::Unpin => store = u8::from(self.panel.unpin(&m.app)) * STORE_PINS,
            Do::Left | Do::Right => {
                store = u8::from(self.panel.move_pin(&m.app, act == Do::Right)) * STORE_PINS;
            }
            Do::Close => {
                if let Some(s) = m.window.and_then(|id| self.slot(id)) {
                    self.request_close(self.target(s));
                }
            }
            Do::ClearRecent => self.clear_recent(),
        }
        self.store |= store;
        self.set_chrome(None);
    }

    /// Empties the recent projects; queued launches stay.
    pub(super) fn clear_recent(&mut self) {
        if self.panel.clear_recent() {
            self.store |= STORE_RECENT;
            self.refresh_launcher();
        }
    }

    /// The hover or focus tip: the full label of the task area entry under the pointer, or
    /// with the keyboard focus, in a box above it (GUI56).
    pub(super) fn tip(&self) -> Option<(Box4, Vec<u8>)> {
        if self.switching.is_some() || self.popup().is_some() {
            return None;
        }
        let layout = self.layout();
        let first = self.status_first();
        let status = first..first + self.status_count();
        let i = match self.chrome {
            Some(Chrome::Panel(i)) => i,
            None if self.grab.is_none() => {
                let py = self.ptr.1 - (self.h - PANEL);
                (1..=layout.visible)
                    .chain(status.clone())
                    .find(|&i| py >= 0 && self.element(i).contains(self.ptr.0, py))?
            }
            _ => return None,
        };
        // An indicator's tip says its state in words (GUI18).
        let label = if let Some(k) = self.indicator(i) {
            self.status.describe(INDICATORS[k]).to_vec()
        } else if (1..=layout.visible).contains(&i) {
            self.item_label(*self.items().get(i - 1)?)
        } else {
            return None;
        };
        let w = (label.len() as i64 * look::CELL + 12).min(self.w);
        let x = self.element(i).parts().0.clamp(0, (self.w - w).max(0));
        let h = LINE + 6;
        Some(((x, self.h - PANEL - 2 - h, w, h), label))
    }

    /// The band above the panel where a tip can be. Damaging it never computes the tip: window
    /// calls and the idle compose reach here close to the end of a process's kernel stack.
    pub(super) fn damage_tip(&mut self) {
        let h = LINE + 8;
        self.damage((0, self.h - PANEL - h, self.w, h));
    }

    pub(super) fn agent_index(&self) -> usize {
        self.layout().buttons
            + 1
            + self.status_count()
            + usize::from(self.clock.is_some())
            + usize::from(self.alerts_button())
    }

    /// The panel's element in the panel's own coordinates.
    pub(super) fn element(&self, i: usize) -> Rect {
        let Tasks { buttons, step, .. } = self.layout();
        if i == 0 {
            Rect::new(4, 4, TASK_X - 12, PANEL - 8)
        } else if i <= buttons {
            Rect::new(TASK_X + (i as i64 - 1) * step, 4, step - 4, PANEL - 8)
        } else if i == buttons + 1 && self.alerts_button() {
            let x = self.w - self.clock_room() - self.status_room() - AGENT_W - 80;
            Rect::new(x, 4, 72, PANEL - 8)
        } else if let Some(k) = self.indicator(i) {
            self.indicator_rect(k)
        } else if i < self.agent_index() {
            Rect::new(
                self.w - 4 - AGENT_W - self.clock_room(),
                4,
                self.clock_room() - 4,
                PANEL - 8,
            )
        } else {
            Rect::new(self.w - 4 - AGENT_W, 4, AGENT_W, PANEL - 8)
        }
    }

    pub(super) fn workspace_button(&self, n: u8) -> Rect {
        let end = self.w - self.clock_room() - AGENT_W - self.notice_room() - 4;
        Rect::new(end - WORKSPACE_W + i64::from(n - 1) * 24, 4, 21, PANEL - 8)
    }

    pub(super) fn switch_rows(&self) -> usize {
        let room = self.h - PANEL - 4 - HEADER - 6;
        self.mru().count().min((room / (LINE + 4)).max(1) as usize)
    }

    /// The visible shell popup on the screen, as x, y, width and height.
    pub(super) fn popup(&self) -> Option<(i64, i64, i64, i64)> {
        let bottom = self.h - PANEL - 4;
        if self.switching.is_some() {
            let w = self.w.min(360);
            let h = HEADER + 6 + (LINE + 4) * self.switch_rows() as i64;
            return Some(((self.w - w) / 2, ((bottom - h) / 2).max(0), w, h));
        }
        match self.chrome? {
            Chrome::Alerts => {
                let h = ALERT_HEADER + ALERT_ROW * self.alert_rows().min(self.history.len()) as i64;
                Some((self.w - 308, bottom - h, 302, h))
            }
            Chrome::More => {
                let h = HEADER + self.more.r.parts().3;
                let x = self.w - self.clock_room() - AGENT_W - 8 - LAUNCHER_W - self.notice_room();
                Some((x.max(0), bottom - h, LAUNCHER_W, h))
            }
            Chrome::Launcher => {
                let h = HEADER + self.launcher.r.parts().3;
                Some((4, bottom - h, LAUNCHER_W, h))
            }
            Chrome::Calendar => Some((self.w - 244, bottom - 196, 240, 196)),
            Chrome::Agent => {
                let (w, h) = AGENT_BOX;
                Some((self.w - w - 4, bottom - h, w, h))
            }
            Chrome::Keys => {
                let (w, h) = keys_box(self.key_rows());
                // On a desk too small for it, cut at the right and bottom, never the left or top.
                Some((((self.w - w) / 2).max(0), ((bottom - h) / 2).max(0), w, h))
            }
            Chrome::Menu => {
                let h = HEADER + self.menu_list.r.parts().3;
                let x = self.menu.as_ref().map_or(0, |m| m.x);
                Some((
                    x.clamp(0, (self.w - LAUNCHER_W).max(0)),
                    bottom - h,
                    LAUNCHER_W,
                    h,
                ))
            }
            Chrome::Panel(_) => None,
        }
    }

    pub(super) fn damage_shell(&mut self) {
        self.damage((0, self.h - PANEL, self.w, PANEL));
        self.damage_tip();
        // Both sides of a popup transition must repaint the active stack.
        if self.history.front().is_some_and(|n| self.now < n.until) {
            self.damage(self.toast_area());
        }
        if let Some(p) = self.popup() {
            self.damage(p);
        }
    }

    /// Gives the keyboard focus to a shell element, or with `None` back to the window that had
    /// it, else to the top window.
    pub(super) fn set_chrome(&mut self, c: Option<Chrome>) {
        self.damage_shell();
        match (self.chrome, c) {
            (None, Some(_)) => {
                self.back = self.focus;
                self.chrome = c;
                self.set_focus(None);
            }
            (Some(_), None) => {
                self.chrome = None;
                let back = self.back.take().filter(|&s| self.shown(s));
                self.set_focus(back.or(self.top()));
            }
            _ => self.chrome = c,
        }
        if c == Some(Chrome::Menu) {
            self.menu_list.select(0);
        } else {
            self.menu = None;
        }
        if c == Some(Chrome::Keys) {
            self.keys_top = 0;
        } else if c == Some(Chrome::Launcher) {
            self.launcher.select(0);
        } else if c == Some(Chrome::Alerts) {
            self.first_alert = 0;
        } else if c == Some(Chrome::More) {
            self.more_had_alerts = !self.history.is_empty();
            self.refresh_more();
            self.more.select(0);
        }
        self.damage_shell();
    }

    /// Activates Apps, a task, More, Alerts, the calendar or Agent.
    pub(super) fn activate(&mut self, i: usize) {
        let layout = self.layout();
        if i == 0 {
            self.set_chrome(Some(Chrome::Launcher));
        } else if i <= layout.visible {
            if let Some(&item) = self.items().get(i - 1) {
                self.open_item(item);
            }
        } else if i <= layout.buttons {
            self.set_chrome(Some(Chrome::More));
        } else if i == layout.buttons + 1 && self.alerts_button() {
            self.set_chrome(Some(Chrome::Alerts));
        } else if self.indicator(i).is_some() {
            // Settings has no page per indicator yet (GUI29, #380): its first page opens.
            self.open_app(SETTINGS.to_vec());
        } else if i < self.agent_index() {
            self.set_chrome(Some(Chrome::Calendar));
        } else if let Some(p) = self.apps.iter().position(|a| a == AGENT_PANEL) {
            self.launch(p);
        } else {
            self.set_chrome(Some(Chrome::Agent));
        }
    }

    /// Queues the launcher's row `i` for the session and leaves the shell: an application, a
    /// recent project's file or, last, the row that clears the recent projects (GUI56).
    pub(super) fn launch(&mut self, i: usize) {
        let recent = (self.panel.recent().get(i.wrapping_sub(self.apps.len())))
            .map(|(a, p)| [&a[..], b"\0", &p[..]].concat());
        if let Some(name) = self.apps.get(i).cloned() {
            self.open_app(name);
        } else if let Some(entry) = recent {
            self.open_app(entry);
        } else {
            self.clear_recent();
            self.set_chrome(None);
        }
    }

    /// The context menu of the launcher's row `i`, right of the launcher (GUI56).
    pub(super) fn launcher_menu(&mut self, i: usize) {
        let x = 4 + LAUNCHER_W + 4;
        if let Some(a) = self.apps.get(i).cloned() {
            self.open_menu(a, None, None, x);
        } else if let Some((a, p)) = self.panel.recent().get(i - self.apps.len()).cloned() {
            self.open_menu(a, None, Some(p), x);
        }
    }

    /// Queues a launcher entry, a name or a file to open (GUI32); false when `LAUNCH_MAX` wait.
    /// A file's project becomes the first recent project (GUI56).
    pub fn queue_launch(&mut self, entry: Vec<u8>) -> bool {
        let room = self.launches.len() < LAUNCH_MAX;
        if room {
            if let Some(nul) = entry.iter().position(|&c| c == 0)
                && self.panel.record(&entry[..nul], &entry[nul + 1..])
            {
                self.store |= STORE_RECENT;
                self.refresh_launcher();
                self.damage_shell();
            }
            self.launches.push_back(entry);
        }
        room
    }

    /// A key while a shell element has the focus.
    pub(super) fn chrome_key(&mut self, c: Chrome, code: u32, mods: u32) {
        let esc = code == 0x1B;
        match c {
            Chrome::Panel(i) => {
                let n = self.agent_index() + 1;
                let back = code == K_LEFT || (code == u32::from(b'\t') && mods & SHIFT != 0);
                if esc {
                    self.set_chrome(None);
                } else if ui::activates(code) {
                    self.activate(i);
                } else if back {
                    self.set_chrome(Some(Chrome::Panel((i + n - 1) % n)));
                } else if code == K_RIGHT || code == u32::from(b'\t') {
                    self.set_chrome(Some(Chrome::Panel((i + 1) % n)));
                } else if code == K_UP
                    && (1..=self.layout().visible).contains(&i)
                    && let Some(&item) = self.items().get(i - 1)
                {
                    // Up opens the entry's context menu above it (GUI56).
                    self.item_menu(item, self.element(i).parts().0);
                }
            }
            Chrome::Launcher | Chrome::More | Chrome::Alerts | Chrome::Menu if esc => {
                self.set_chrome(None)
            }
            Chrome::Menu => {
                if let Some(i) = self.menu_list.key(code) {
                    self.menu_do(i);
                }
                self.damage_shell();
            }
            // Right opens the selected row's context menu (GUI56).
            Chrome::Launcher if code == K_RIGHT => {
                if let Some(i) = self.launcher.selected() {
                    self.launcher_menu(i);
                }
            }
            Chrome::Alerts => match code {
                K_UP => self.scroll_alerts(-1),
                K_DOWN => self.scroll_alerts(1),
                _ if ui::activates(code) => self.silence(),
                _ => {}
            },
            Chrome::More => {
                if let Some(i) = self.more.key(code)
                    && let Some(&item) = self.items().get(self.layout().visible + i)
                {
                    self.open_item(item);
                }
                self.damage_shell();
            }
            Chrome::Launcher => {
                if let Some(i) = self.launcher.key(code) {
                    self.launch(i);
                }
                self.damage_shell();
            }
            // The placeholder takes no input: its one button closes it.
            Chrome::Agent | Chrome::Keys | Chrome::Calendar if esc || ui::activates(code) => {
                self.set_chrome(None)
            }
            // Up and Down scroll a key list taller than the desk (GUI55).
            Chrome::Keys if matches!(code, K_UP | K_DOWN) => {
                let last = KEY_ROWS - self.key_rows();
                let top = self.keys_top;
                self.keys_top = if code == K_UP {
                    top.saturating_sub(1)
                } else {
                    (top + 1).min(last)
                };
                self.damage_shell();
            }
            Chrome::Agent | Chrome::Keys | Chrome::Calendar => {}
        }
    }

    /// A press of `ptr`'s buttons on the shell: whether the shell took it. A press outside an
    /// open launcher, agent area or key list closes it and goes on to the panel and the windows.
    pub(super) fn shell_press(&mut self, pressed: u32) -> bool {
        let (px, py) = self.ptr;
        let was = self.chrome;
        let popup = self.popup();
        let panel_y = py - (self.h - PANEL);
        if let Some((x, y, w, h)) = popup
            && Rect::new(x, y, w, h).contains(px, py)
        {
            let (lx, ly) = (px - x, py - y);
            if was == Some(Chrome::More) {
                if let Some(i) = self.more.click(lx, ly)
                    && let Some(&item) = self.items().get(self.layout().visible + i)
                {
                    self.item_press(item, pressed, x);
                }
            } else if was == Some(Chrome::Launcher) && pressed == 2 {
                if let Some(i) = self.launcher.click(lx, ly) {
                    self.launcher_menu(i);
                }
            } else if pressed != 1 {
                return true;
            } else if was == Some(Chrome::Menu) {
                if let Some(i) = self.menu_list.click(lx, ly) {
                    self.menu_do(i);
                }
                self.damage_shell();
            } else if was == Some(Chrome::Alerts) && silence_button().contains(lx, ly) {
                self.silence();
            } else if was == Some(Chrome::Launcher) {
                if let Some(i) = self.launcher.click(lx, ly) {
                    self.launch(i);
                }
                self.damage_shell();
            } else if was == Some(Chrome::Agent) && agent_close().contains(lx, ly) {
                self.set_chrome(None);
            }
            return true;
        }
        if panel_y < 0 {
            if popup.is_some() {
                self.set_chrome(None);
            }
            return false;
        }
        // Closing More can reveal the first Alerts button. Hit-test the panel as drawn.
        if let Some(n) = (1..=4).find(|&n| self.workspace_button(n).contains(px, panel_y)) {
            if pressed == 1 {
                self.change_workspace(n, false);
            }
            return true;
        }
        let layout = self.layout();
        let n = layout.buttons;
        let agent = self.agent_index();
        let hit = (0..=agent).find(|&i| self.element(i).contains(px, panel_y));
        let item = hit
            .filter(|i| (1..=layout.visible).contains(i))
            .and_then(|i| self.items().get(i - 1).copied());
        if popup.is_some() {
            self.set_chrome(None);
        }
        if let Some(i) = hit {
            if let Some(item) = item {
                self.item_press(item, pressed, self.element(i).parts().0);
                return true;
            }
            let toggle = (i == 0 && was == Some(Chrome::Launcher))
                || (i == n && was == Some(Chrome::More))
                || (i == n + 1 && was == Some(Chrome::Alerts))
                || (i + 1 == agent && was == Some(Chrome::Calendar))
                || (i == agent && was == Some(Chrome::Agent));
            if !toggle && pressed == 1 {
                if i == agent {
                    self.activate(self.agent_index());
                } else if self.clock.is_some() && i + 1 == agent {
                    self.set_chrome(Some(Chrome::Calendar));
                } else {
                    self.activate(i);
                }
            }
        }
        true
    }

    /// A press on a task area entry: the right button opens its context menu at `x` (GUI56).
    pub(super) fn item_press(&mut self, item: Item, pressed: u32, x: i64) {
        match (item, pressed) {
            (_, 2) => self.item_menu(item, x),
            (Item::Task(slot), _) => self.task_press(slot, pressed),
            (Item::Pin(_), 1) => self.open_item(item),
            _ => {}
        }
    }

    pub(super) fn task_press(&mut self, slot: usize, pressed: u32) {
        match pressed {
            1 if self.focus.or(self.back).map(|s| self.root(s)) == Some(slot) => {
                self.minimise(slot);
                self.set_chrome(None);
            }
            1 => self.set_focus(Some(slot)),
            4 => {
                self.set_chrome(None);
                self.request_close(self.target(slot));
            }
            _ => {}
        }
    }
}
