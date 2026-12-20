//! The panel's status area (GUI18, docs/AD12-Shell.md "Status area"): one small indicator
//! each for the network, a system update (AD19) and the agent, before the clock. The kernel
//! reports the states; the window service draws them, so no application draws into the panel
//! (decision 3). Every state starts `Unknown` and stays so until its source reports: an
//! indicator never shows a healthy state it was not told. A click or Enter opens Settings.
//! A new indicator (the volume of GUI42) needs a `Status` field and an `Indicator` row, its
//! arms in `label` and `describe`, the kernel's sample, and the widths in docs/AD12-Shell.md and
//! the QEMU scripts (`STATUS_W`).
use super::*;

/// The network device: `Off` without one or once its run ended, `Starting` until it serves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Net {
    #[default]
    Unknown,
    Off,
    Starting,
    Online,
}

impl Net {
    /// The kernel's device sample (`net::state`): none, starting (`false`) or serving.
    pub fn sample(device: Option<bool>) -> Net {
        match device {
            None => Net::Off,
            Some(false) => Net::Starting,
            Some(true) => Net::Online,
        }
    }
}

/// The system update (AD19): `Pending` once a candidate is activated and waits for a restart,
/// `Unconfirmed` while this boot is a trial nobody confirmed. Staging alone is not pending: the
/// activation is a separate step. `Off`: the live medium, which has no slots to update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Update {
    #[default]
    Unknown,
    Off,
    Current,
    Pending,
    Unconfirmed,
}

impl Update {
    /// The state at boot from the AD19 hand-over's slot and trial flag; unknown without a
    /// hand-over (a runner boot).
    pub fn at_boot(handover: Option<(u8, bool)>) -> Update {
        match handover {
            None => Update::Unknown,
            Some((klib::update::NONE, _)) => Update::Off,
            Some((_, true)) => Update::Unconfirmed,
            Some(_) => Update::Current,
        }
    }

    /// The state after a successful `boot_slot(op)` other than `STATUS`.
    pub fn after(op: u64) -> Option<Update> {
        match op {
            klib::update::ACTIVATE => Some(Update::Pending),
            klib::update::CONFIRM => Some(Update::Current),
            _ => None,
        }
    }
}

/// The agent runtime: `Failed` after its process faulted, until one runs again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Agent {
    #[default]
    Unknown,
    Off,
    Running,
    Failed,
}

/// The states the panel shows, as the kernel last reported them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub net: Net,
    pub update: Update,
    pub agent: Agent,
}

impl Status {
    /// The scheduler's sample of whether an agent process runs. A fault stays shown until an
    /// agent runs again.
    pub fn agent_runs(&mut self, runs: bool) {
        self.agent = match (runs, self.agent) {
            (true, _) => Agent::Running,
            (false, Agent::Failed) => Agent::Failed,
            (false, _) => Agent::Off,
        };
    }
}

/// The indicators in panel order. GUI42's volume joins once it exists, not before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indicator {
    Net,
    Update,
    Agent,
}

pub const INDICATORS: [Indicator; 3] = [Indicator::Net, Indicator::Update, Indicator::Agent];
/// One indicator's step: a two-letter button of 30 pixels (`ui::button` keeps its padding)
/// and the gap after it.
const STATUS_STEP: i64 = 34;
pub(super) const STATUS_W: i64 = INDICATORS.len() as i64 * STATUS_STEP;

/// A logical length as a pixel count, for the tests' desk sizes.
#[cfg(test)]
pub(super) fn px(n: i64) -> usize {
    usize::try_from(n).unwrap()
}

impl Status {
    /// The button's two letters: the source, then `?` unknown, `-` off, `~` in progress, `!`
    /// needs attention or `+` well.
    pub fn label(&self, i: Indicator) -> &'static [u8] {
        match i {
            Indicator::Net => match self.net {
                Net::Unknown => b"N?",
                Net::Off => b"N-",
                Net::Starting => b"N~",
                Net::Online => b"N+",
            },
            Indicator::Update => match self.update {
                Update::Unknown => b"U?",
                Update::Off => b"U-",
                Update::Current => b"U+",
                Update::Pending => b"U~",
                Update::Unconfirmed => b"U!",
            },
            Indicator::Agent => match self.agent {
                Agent::Unknown => b"A?",
                Agent::Off => b"A-",
                Agent::Running => b"A~",
                Agent::Failed => b"A!",
            },
        }
    }

    /// The tip's sentence: the state in words and where a click goes.
    pub fn describe(&self, i: Indicator) -> &'static [u8] {
        match i {
            Indicator::Net => match self.net {
                Net::Unknown => b"Network: unknown. Opens Settings",
                Net::Off => b"Network: off. Opens Settings",
                Net::Starting => b"Network: starting. Opens Settings",
                Net::Online => b"Network: online. Opens Settings",
            },
            Indicator::Update => match self.update {
                Update::Unknown => b"Update: unknown. Opens Settings",
                Update::Off => b"Update: none on the live medium. Opens Settings",
                Update::Current => b"Update: none waiting. Opens Settings",
                Update::Pending => b"Update: restart to try it. Opens Settings",
                Update::Unconfirmed => b"Update: trial not confirmed. Opens Settings",
            },
            Indicator::Agent => match self.agent {
                Agent::Unknown => b"Agent: unknown. Opens Settings",
                Agent::Off => b"Agent: not running. Opens Settings",
                Agent::Running => b"Agent: running. Opens Settings",
                Agent::Failed => b"Agent: failed. Opens Settings",
            },
        }
    }

    /// Whether the indicator shows a problem or an unknown state, drawn bright; a settled one
    /// is dim.
    pub fn alert(&self, i: Indicator) -> bool {
        matches!(self.label(i)[1], b'?' | b'!')
    }
}

impl Desk {
    pub fn status(&self) -> Status {
        self.status
    }

    /// Changes the reported states; the panel repaints only when one changed.
    pub fn set_status(&mut self, f: impl FnOnce(&mut Status)) {
        let mut s = self.status;
        f(&mut s);
        if s != self.status {
            self.status = s;
            self.damage_shell();
        }
    }

    /// The width the status area takes: all of it, or none on a desk so narrow that it would
    /// leave less than one task button and More beside the clock, the shortest live warning
    /// and Alerts (640 pixels). Only the desk's width and session decide, so the panel's order
    /// never changes while it runs.
    pub(super) fn status_room(&self) -> i64 {
        let clock = if self.live_session && self.w < 760 {
            60
        } else {
            CLOCK_W
        };
        let warning = if self.live_session {
            LIVE_SHORT.len() as i64 * look::CELL + 8
        } else {
            0
        };
        let room = self.w - clock - AGENT_W - 4 - TASK_X - WORKSPACE_W - 76 - warning;
        if room >= 2 * TASK_MIN + STATUS_W {
            STATUS_W
        } else {
            0
        }
    }

    /// The indicators shown: all or none (`status_room`).
    pub(super) fn status_count(&self) -> usize {
        if self.status_room() == 0 {
            0
        } else {
            INDICATORS.len()
        }
    }

    /// The panel index of the first indicator, after the tasks, More and Alerts.
    pub(super) fn status_first(&self) -> usize {
        self.layout().buttons + 1 + usize::from(self.alerts_button())
    }

    /// The place among the shown indicators of panel index `i`, if one is there.
    pub(super) fn indicator(&self, i: usize) -> Option<usize> {
        let k = i.checked_sub(self.status_first())?;
        (k < self.status_count()).then_some(k)
    }

    /// Indicator `k`'s button in the panel's coordinates, ending where the clock starts.
    pub(super) fn indicator_rect(&self, k: usize) -> Rect {
        let x = self.w - 4 - AGENT_W - self.clock_room() - self.status_room();
        Rect::new(x + k as i64 * STATUS_STEP, 4, STATUS_STEP - 4, PANEL - 8)
    }

    /// Draws the indicators. Called from `draw_shell` beside `draw_status`, never inside it:
    /// a window call composes on a process's 32 KiB kernel stack (docs/AD12-Shell.md).
    #[inline(never)]
    pub(super) fn draw_indicators(&self, c: &mut Canvas, at: Option<usize>) {
        let first = self.status_first();
        for (k, &i) in INDICATORS.iter().enumerate().take(self.status_count()) {
            let (r, alert) = (self.indicator_rect(k), self.status.alert(i));
            use icons::Symbol;
            let glyph = match i {
                Indicator::Net => Symbol::Network,
                Indicator::Update => Symbol::Update,
                Indicator::Agent => Symbol::Agent,
            };
            c.chrome(r, ui::pal().bg, at == Some(first + k));
            let (x, y, _, h) = r.parts();
            let fg = if alert { ui::pal().fg } else { ui::pal().dim };
            self.symbol(c.pixels(), glyph, x + 2, y + (h - 16) / 2, fg);
            c.mono(
                x + 19,
                y + (h - LINE) / 2,
                &self.status.label(i)[1..],
                1,
                fg,
            );
        }
    }
}
