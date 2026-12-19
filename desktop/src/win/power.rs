//! The power menu (GUI20, docs/AD12-Shell.md#power-menu-gui20): a popup over the desk that
//! Super+Esc, the panel's Power button and the drawer's `Power` open. A choice becomes the
//! launcher entry `sys::power_entry`, which the session supervisor turns into the power call;
//! with windows whose owners declared unsaved work it first asks, and Cancel changes nothing.
use super::*;
use crate::sys::{POWER_COMPAT, POWER_OFF, POWER_RESTART, power_entry};

/// The menu's choices, in order, before its `Cancel` row.
pub const POWER_ROWS: [&[u8]; 3] = [
    b"Shut down",
    b"Restart",
    b"Restart into the compatibility profile",
];
const KINDS: [u64; 3] = [POWER_OFF, POWER_RESTART, POWER_COMPAT];
const CANCEL: &[u8] = b"Cancel";
/// The popup's width: the longest row and the list's margins.
pub(super) const BOX_W: i64 = 336;

/// The list of `n` rows under the popup's title.
pub(super) fn list(n: usize) -> Rect {
    Rect::new(0, HEADER, BOX_W, 6 + ui::ROW * n as i64)
}

impl Desk {
    /// The titles of the windows whose owners declared unsaved work, in stacking order.
    pub fn unsaved(&self) -> Vec<Vec<u8>> {
        let mut buf = [0; 32];
        self.wins
            .iter()
            .flatten()
            .filter(|w| w.unsaved)
            .map(|w| w.shown(&mut buf).to_vec())
            .collect()
    }

    /// The kind the open menu asks about, `None` while it shows the choices.
    pub fn power_asking(&self) -> Option<u64> {
        self.power_ask
    }

    /// Opens the menu on its choices, or closes it when it is open.
    pub(super) fn toggle_power(&mut self) {
        if self.chrome == Some(Chrome::Power) {
            return self.set_chrome(None);
        }
        self.set_power_rows(None);
        self.set_chrome(Some(Chrome::Power));
    }

    fn set_power_rows(&mut self, ask: Option<u64>) {
        self.damage_shell();
        let rows: Vec<Vec<u8>> = match ask {
            None => POWER_ROWS
                .iter()
                .chain([&CANCEL])
                .map(|r| r.to_vec())
                .collect(),
            Some(k) => {
                let at = KINDS.iter().position(|&x| x == k).unwrap_or(0);
                let label = POWER_ROWS[at];
                alloc::vec![[label, b" anyway"].concat(), CANCEL.to_vec()]
            }
        };
        self.power_ask = ask;
        self.power_list.r = list(rows.len());
        self.power_list.set_items(rows);
        // The question starts on Cancel, as the shared confirmations do (GUI15).
        self.power_list.select(usize::from(ask.is_some()));
        self.damage_shell();
    }

    /// Does row `i`: a choice asks first while a window holds unsaved work, else queues the
    /// request and closes the menu; `Cancel` only closes it. The question is advisory: it
    /// reflects the declarations when the choice was made, and `anyway` goes on even when a
    /// window declares unsaved work after it (the power call does not ask applications).
    pub(super) fn power_do(&mut self, i: usize) {
        let kind = match self.power_ask {
            None => KINDS.get(i).copied(),
            Some(k) => (i == 0).then_some(k),
        };
        match kind {
            Some(k) if self.power_ask.is_none() && !self.unsaved().is_empty() => {
                self.set_power_rows(Some(k));
            }
            Some(k) => {
                if self.launches.len() < LAUNCH_MAX {
                    self.launches.push_back(power_entry(k).to_vec());
                } else {
                    self.set_notice(b"launches are waiting");
                }
                self.set_chrome(None);
            }
            None => self.set_chrome(None),
        }
    }

    pub(super) fn power_key(&mut self, code: u32) {
        if code == 0x1B {
            return self.set_chrome(None);
        }
        if let Some(i) = self.power_list.key(code) {
            self.power_do(i);
        }
        self.damage_shell();
    }

    /// The menu's title: `Power`, or which windows hold unsaved work, or, when they have
    /// saved or closed since the question opened, that none does now.
    pub(super) fn power_title(&self) -> Vec<u8> {
        let names = self.unsaved();
        match self.power_ask {
            None => b"Power".to_vec(),
            Some(_) if names.is_empty() => b"No unsaved work now".to_vec(),
            Some(_) => [&b"Unsaved work in "[..], &names.join(&b", "[..])].concat(),
        }
    }

    /// The popup, centred above the panel.
    pub(super) fn power_box(&self) -> (i64, i64, i64, i64) {
        let h = HEADER + self.power_list.r.parts().3;
        let bottom = self.h - PANEL - 4;
        (
            ((self.w - BOX_W) / 2).max(0),
            ((bottom - h) / 2).max(0),
            BOX_W,
            h,
        )
    }
}
