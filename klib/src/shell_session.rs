//! AD9 shell stream protocol (GUI48, GUI50). A boundary precedes each prompt. The count
//! includes the command and its terminal input, but excludes queued commands.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const STDERR_ARG: &[u8] = b"--term-stderr-v1";
pub const STATUS_ARG: &[u8] = b"--term-status-v2";

/// Keep the protected nine-byte envelope. Startup and old sessions are unchanged.
/// Saturate only the duration. Fall back to an ordinary count on overflow.
pub fn report(lines: u64, status: u8, seconds: Option<u64>) -> u64 {
    if lines == 0 || lines > u32::MAX as u64 {
        return lines;
    }
    let elapsed = seconds.map_or(0xffff, |s| s.min(0xfffe));
    (1 << 63) | (u64::from(status) << 48) | (elapsed << 32) | lines
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResultInfo {
    pub status: u8,
    pub seconds: Option<u64>,
}

/// A separate stderr alone says nothing about whether its reader knows the protocol.
pub fn wants_stderr_markers<'a>(args: impl Iterator<Item = &'a [u8]>) -> bool {
    args.eq([b"shell".as_slice(), STDERR_ARG])
}

fn boundary(lines: u64) -> [u8; 9] {
    let mut msg = [0; 9];
    msg[1..].copy_from_slice(&lines.to_le_bytes());
    msg
}

/// On stderr this acknowledges opt-in at startup and ends each command's output.
/// Like every boundary it is already protected against child lookalikes by relay.
pub fn is_stderr_end(msg: &[u8]) -> bool {
    msg == boundary(0)
}

/// Only negotiated sessions supply the stderr writer. Its first marker precedes
/// all diagnostics, even if the terminal receives the stdout prompt first.
pub fn announce(
    lines: u64,
    cwd: &[u8],
    stderr: Option<impl FnOnce(&[u8]) -> i64>,
    mut stdout: impl FnMut(&[u8]) -> i64,
) -> bool {
    stderr.is_none_or(|send| send(&boundary(0)) == 0)
        && stdout(&boundary(lines)) == 0
        && stdout(&[cwd, b" $ "].concat()) == 0
}

pub fn is_clear(msg: &[u8]) -> bool {
    msg == boundary(u64::MAX)
}

/// Send stderr first. On failure no stdout marker is sent. If stdout
/// fails after stderr, the caller closes stdout to release the reader.
pub fn clear(stderr: impl FnOnce(&[u8]) -> i64, stdout: impl FnOnce(&[u8]) -> i64) -> bool {
    let marker = boundary(u64::MAX);
    stderr(&marker) == 0 && stdout(&marker) == 0
}

pub fn completed(msg: &[u8]) -> Option<u64> {
    let count = u64::from_le_bytes(msg.strip_prefix(&[0])?.try_into().ok()?);
    (count != u64::MAX).then_some(count)
}

/// One child message, already within the channel limit. Split a lookalike
/// across two messages so the bytes survive and neither part is a boundary.
pub fn relay(msg: &[u8], mut write: impl FnMut(&[u8])) {
    if is_clear(msg) || completed(msg).is_some() {
        write(&msg[..1]);
        write(&msg[1..]);
    } else {
        write(msg);
    }
}

/// Keep later bytes queued on whichever stream reaches the marker first.
/// If either stream closes, an unmatched request cannot commit.
#[derive(Default)]
pub struct Clear {
    paused: Option<u64>,
}

impl Clear {
    pub fn readable(&self, stream: Option<u64>) -> Option<u64> {
        stream.filter(|&h| self.paused != Some(h))
    }

    pub fn marker(&mut self, stream: u64) -> bool {
        if self.paused.take().is_some() {
            true
        } else {
            self.paused = Some(stream);
            false
        }
    }

    pub fn closed(&mut self) {
        self.paused = None;
    }
}

/// Local effects of keys received between idle stdout and the end of stderr.
/// Each shell owns its queue, so a replacement cannot inherit accepted lines.
pub enum AfterPrompt {
    Line(Vec<u8>),
    Eof,
    Display(Vec<u8>, bool),
}

#[derive(Default)]
pub struct Pending {
    pub result: Option<ResultInfo>,
    lines: u64,
    cancelled: bool,
    expect_prompt: bool,
    prompt_queued: bool,
    after_prompt: VecDeque<AfterPrompt>,
    pub input_full: bool,
    last_input_full: bool,
    stderr_markers: bool,
    // Either stream can get ahead. A prompt alone does not retire older stderr.
    stderr_lead: i64,
    help: Option<Vec<u8>>,
    cwd: Vec<u8>,
}

impl Pending {
    pub fn running(&self) -> bool {
        self.lines != 0
    }

    pub fn submit(&mut self) {
        self.lines += 1;
    }

    /// True for a control message or a prompt held for take_prompt.
    pub fn consume(&mut self, msg: &[u8], err: bool) -> bool {
        if err {
            let marker = is_stderr_end(msg);
            self.stderr_markers |= marker;
            if marker {
                self.stderr_lead += 1;
            }
            return marker;
        }
        // Only the stdout message immediately after a boundary belongs to the shell.
        // Queue an idle prompt instead of drawing it between two stderr fragments.
        if core::mem::take(&mut self.expect_prompt) {
            if let Some(path) = msg.strip_suffix(b" $ ").filter(|p| p.starts_with(b"/")) {
                self.cwd.extend_from_slice(path);
                self.prompt_queued = self.lines == 0;
                return self.prompt_queued;
            }
            return false;
        }
        let Some(word) = completed(msg) else {
            return false;
        };
        let tagged = word >> 56 == 0x80;
        self.stderr_lead -= 1;
        let n = if tagged { word & 0xffff_ffff } else { word };
        self.cwd.clear();
        self.expect_prompt = true;
        if n > 0 && n <= self.lines {
            let elapsed = (word >> 32) & 0xffff;
            self.result = tagged.then_some(ResultInfo {
                status: (word >> 48) as u8,
                seconds: (elapsed != 0xffff).then_some(elapsed),
            });
            self.lines -= n;
            self.cancelled = false;
        }
        true
    }

    pub fn idle_directory(&self) -> Option<&[u8]> {
        (self.lines == 0
            && !self.cwd.is_empty()
            && !self
                .after_prompt
                .iter()
                .any(|a| matches!(a, AfterPrompt::Line(_))))
        .then_some(&self.cwd)
    }

    /// Keep only the latest request, never a line for the shell's input queue.
    pub fn request_help(&mut self, topic: Vec<u8>) {
        self.help = Some(topic);
    }

    /// Consume eligible help during key dispatch, before a subsequent Enter
    /// in the same batch can start a command that waits for input.
    pub fn idle_help(&mut self, clear: &Clear, stderr_open: bool) -> Option<(Vec<u8>, &[u8])> {
        if self.holding() || self.held() != 0 {
            return None;
        }
        let (topic, cwd) = self.take_prompt(clear, stderr_open)?;
        Some((topic?, cwd))
    }

    /// While a prompt waits, drain stderr without letting later stdout replace the prompt.
    pub fn prompt_queued(&self) -> bool {
        self.prompt_queued
    }

    pub fn holding(&self) -> bool {
        self.prompt_queued || (self.expect_prompt && !self.running())
    }

    pub fn held(&self) -> usize {
        self.after_prompt.len()
    }

    pub fn accept_line(&mut self, outgoing: usize, limit: usize) -> bool {
        self.input_full = outgoing + self.held() >= limit;
        !self.input_full
    }

    /// Sample once per pump, even on turns with no output or window event.
    pub fn footer_changed(&mut self) -> bool {
        core::mem::replace(&mut self.last_input_full, self.input_full) != self.input_full
    }

    pub fn defer(&mut self, action: AfterPrompt) {
        self.after_prompt.push_back(action);
    }

    pub fn discard_input(&mut self) {
        self.after_prompt.clear();
        self.input_full = false;
    }

    /// A blocked send keeps its place. Only a successful send authorizes
    /// the caller to echo a line and append it to history.
    pub fn forward(
        &mut self,
        live: bool,
        send: impl FnOnce(&[u8]) -> Option<bool>,
    ) -> Option<AfterPrompt> {
        if !live {
            self.discard_input();
            return None;
        }
        if self.holding() {
            return None;
        }
        let sent = match self.after_prompt.front()? {
            AfterPrompt::Display(..) => true,
            AfterPrompt::Line(line) => send(&[line.as_slice(), b"\n"].concat())?,
            AfterPrompt::Eof => send(&[4])?,
        };
        if !sent {
            self.discard_input();
            return None;
        }
        self.input_full = false;
        let action = self.after_prompt.pop_front()?;
        if matches!(action, AfterPrompt::Line(_)) {
            self.submit();
        }
        Some(action)
    }

    pub fn take_prompt(
        &mut self,
        clear: &Clear,
        stderr_open: bool,
    ) -> Option<(Option<Vec<u8>>, &[u8])> {
        if clear.paused.is_some()
            || (stderr_open
                && (self.stderr_markers || self.result.is_some())
                && self.stderr_lead < 0)
        {
            return None;
        }
        // A held line belongs *after* this prompt and its earlier help.
        let help = if self.lines == 0
            && !self.cwd.is_empty()
            && (self.prompt_queued || self.held() == 0)
        {
            self.help.take()
        } else {
            None
        };
        if !core::mem::take(&mut self.prompt_queued) && help.is_none() {
            return None;
        }
        Some((help, &self.cwd))
    }

    /// Old shells ignore the launch argument. Their stderr lacks boundaries,
    /// so display it literally without waiting for an acknowledgement.
    pub fn styled(&self, err: bool) -> bool {
        !err || self.stderr_markers
    }

    /// None at idle. A second cancel of the same command forces a restart.
    pub fn cancel(&mut self) -> Option<bool> {
        (self.lines != 0).then(|| core::mem::replace(&mut self.cancelled, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn delayed_delivery_preserves_later_recall() {
        use crate::term::{HISTORY, History};
        for count in [2, HISTORY] {
            for delivered in [false, true] {
                let mut history = History::default();
                for i in 0..count {
                    history.push(&[b'A' + i as u8]);
                }
                let mut p = Pending::default();
                p.submit();
                assert!(p.consume(&boundary(report(1, 0, None)), false));
                assert!(p.consume(b"/ $ ", false));
                assert!(p.holding());
                assert!(p.accept_line(0, 1));
                history.reset_recall();
                p.defer(AfterPrompt::Line(b"cat msg".to_vec()));
                assert_eq!(
                    history.back(b"ec"),
                    Some([b'A' + count as u8 - 1].as_slice())
                );
                // A rejected Enter must not reset the active walk.
                assert!(!p.accept_line(0, 1));
                assert!(p.consume(&boundary(0), true));
                assert!(p.take_prompt(&Clear::default(), true).is_some());
                if let Some(AfterPrompt::Line(line)) = p.forward(true, |_| Some(delivered)) {
                    assert!(history.record(&line, || Some(History::default()), |_| true));
                }
                assert_eq!(history.forward(), Some(b"ec".as_slice()));
                assert_eq!(history.forward(), None);
                assert_eq!(
                    history.back(b"ec") == Some(b"cat msg".as_slice()),
                    delivered
                );
            }
        }
    }

    #[test]
    fn footer_recovers_on_silent_send_failure_or_exit() {
        let mut p = Pending::default();
        assert!(!p.accept_line(16, 16));
        assert!(p.footer_changed());
        assert!(!p.footer_changed());
        p.input_full = false; // ordinary outbound queue drained without a reply
        assert!(p.footer_changed());
        assert!(!p.footer_changed());
        for (live, sent) in [(true, true), (true, false), (false, false)] {
            p.defer(AfterPrompt::Eof);
            assert!(!p.accept_line(0, 1));
            assert!(p.footer_changed());
            assert!(p.forward(true, |_| None).is_none());
            assert!(!p.footer_changed()); // still blocked
            assert_eq!(p.forward(live, |_| Some(sent)).is_some(), sent);
            assert!(p.footer_changed());
            assert!(!p.input_full);
            assert!(!p.footer_changed());
        }
    }

    #[test]
    fn deferred_line_is_published_only_after_delivery() {
        for (live, succeeds) in [(false, true), (true, false), (true, true)] {
            let mut p = Pending::default();
            let mut history = crate::term::History::default();
            let mut screen = crate::term::Term::new(0, 0, 640, 400);
            p.defer(AfterPrompt::Line(b"cd t".to_vec()));
            assert!(p.forward(true, |_| None).is_none());
            assert_eq!(p.held(), 1);
            assert!(!p.running());
            if let Some(AfterPrompt::Line(line)) = p.forward(live, |bytes| {
                assert!(live);
                assert_eq!(bytes, b"cd t\n");
                Some(succeeds)
            }) {
                history.push(&line);
                screen.push(&line, false);
            }
            assert_eq!(p.held(), 0);
            assert_eq!(p.running(), live && succeeds);
            assert_eq!(history.back(b"").is_some(), live && succeeds);
            assert_eq!(screen.line(0).is_some(), live && succeeds);
            assert!(p.forward(true, |_| panic!("retried lost line")).is_none());
        }
    }

    #[test]
    fn held_completion_and_capacity_follow_acceptance() {
        let mut p = Pending::default();
        assert!(p.consume(&boundary(0), false));
        assert!(p.consume(b"/ $ ", false));
        assert_eq!(p.idle_directory(), Some(b"/".as_slice()));
        p.defer(AfterPrompt::Display(b"choices".to_vec(), false));
        for _ in 1..16 {
            assert!(p.accept_line(0, 16));
            p.defer(AfterPrompt::Line(b"cd t".to_vec()));
            assert_eq!(p.idle_directory(), None);
        }
        assert!(!p.accept_line(0, 16));
        assert!(p.input_full);
        assert_eq!(p.held(), 16);
        p.discard_input();
        assert!(!p.input_full);
        assert_eq!(p.idle_directory(), Some(b"/".as_slice()));
    }

    #[test]
    fn idle_help_precedes_enter_without_a_pump() {
        let mut p = Pending::default();
        let clear = Clear::default();
        assert!(p.consume(&boundary(0), false));
        assert!(p.consume(b"/ $ ", false));
        assert!(p.take_prompt(&clear, false).is_some());
        let mut screen = crate::term::Term::new(0, 0, 640, 400);
        p.request_help(b"cat".to_vec());
        let Some((topic, cwd)) = p.idle_help(&clear, false) else {
            panic!("late help")
        };
        assert_eq!(topic, b"cat");
        screen.prompt(cwd, Some(b"cat help\n"));
        p.submit();
        screen.push(b"cat\n", false);
        assert_eq!(screen.line(0), Some((b"[Help]".as_slice(), false)));
        assert_eq!(screen.line(2), Some((b"/ $ cat".as_slice(), false)));
        assert!(p.running());
        assert!(p.help.is_none());
    }

    #[test]
    fn window_input_waits_for_rendered_help() {
        for (cancel, eof) in [(false, false), (true, false), (false, true)] {
            let mut p = Pending::default();
            let mut screen = crate::term::Term::new(0, 0, 640, 400);
            let clear = Clear::default();
            p.submit();
            p.request_help(b"cat".to_vec());
            assert!(p.consume(&boundary(report(1, 0, None)), false));
            assert!(p.holding());
            screen.push_shell(b"partial", true);
            assert!(p.consume(b"/ $ ", false));
            assert!(p.take_prompt(&clear, true).is_none());
            // The next window batch precedes the next pump.
            p.defer(AfterPrompt::Display(b"c\ncat\ncd\n/ $ ".to_vec(), false));
            p.defer(AfterPrompt::Line(b"cat msg".to_vec()));
            assert!(p.forward(true, |_| panic!("early send")).is_none());
            assert!(!p.running());
            if cancel {
                p.discard_input();
            }
            screen.push_shell(b" error", true);
            if !eof {
                assert!(p.consume(&boundary(0), true));
            }
            let Some((topic, cwd)) = p.take_prompt(&clear, !eof) else {
                panic!("held prompt")
            };
            assert_eq!(topic.as_deref(), Some(b"cat".as_slice()));
            screen.prompt(cwd, Some(b"cat help\n"));
            let mut sent = Vec::new();
            while let Some(action) = p.forward(true, |data| {
                sent.push(data.to_vec());
                Some(true)
            }) {
                match action {
                    AfterPrompt::Display(text, err) => screen.push(&text, err),
                    AfterPrompt::Line(line) => {
                        screen.push(&line, false);
                    }
                    AfterPrompt::Eof => panic!("unexpected EOF"),
                }
            }
            assert_eq!(screen.line(0), Some((b"partial error".as_slice(), true)));
            assert_eq!(screen.line(1), Some((b"[Help]".as_slice(), false)));
            assert_eq!(screen.line(2), Some((b"cat help".as_slice(), false)));
            assert!(p.forward(true, |_| panic!("duplicate send")).is_none());
            assert_eq!(p.running(), !cancel);
            if cancel {
                assert!(sent.is_empty());
                assert_eq!(screen.line(3), Some((b"/ $ ".as_slice(), false)));
            } else {
                assert_eq!(sent, [b"cat msg\n"]);
                assert_eq!(screen.line(3), Some((b"/ $ c".as_slice(), false)));
                assert_eq!(screen.line(6), Some((b"/ $ cat msg".as_slice(), false)));
            }
        }
    }

    #[test]
    fn render_prompt_after_split_stderr() {
        let mut p = Pending::default();
        let clear = Clear::default();
        let mut screen = crate::term::Term::new(0, 0, 640, 400);
        assert!(p.consume(&boundary(0), true));
        assert!(p.consume(&boundary(0), false));
        assert!(p.consume(b"/ $ ", false));
        assert!(p.take_prompt(&clear, true).is_some());
        p.submit();
        p.request_help(b"echo".to_vec());
        for (msg, err) in [
            (boundary(report(1, 1, None)).as_slice(), false),
            (b"partial", true),
            (b"/src $ ", false),
            (b" error", true),
            (&boundary(0), true),
        ] {
            if p.consume(msg, err) {
                screen.finish_stream(err);
            } else {
                screen.push_shell(msg, err);
            }
            if let Some((topic, cwd)) = p.take_prompt(&clear, true) {
                assert!(err && is_stderr_end(msg));
                assert_eq!(topic.as_deref(), Some(b"echo".as_slice()));
                screen.prompt(cwd, Some(b"Example: echo hello\n"));
            }
        }
        assert_eq!(screen.line(0), Some((b"partial error".as_slice(), true)));
        assert_eq!(screen.line(1), Some((b"[Help]".as_slice(), false)));
        assert_eq!(
            screen.line(2),
            Some((b"Example: echo hello".as_slice(), false))
        );
        assert_eq!(screen.line(3), Some((b"/src $ ".as_slice(), false)));
        assert_eq!(screen.done(), 3);
    }

    #[test]
    fn legacy_or_closed_stderr_cannot_block_a_prompt() {
        for legacy in [true, false] {
            let mut p = Pending::default();
            p.submit();
            let word = if legacy { 1 } else { report(1, 0, None) };
            assert!(p.consume(&boundary(word), false));
            assert!(p.consume(b"/ $ ", false));
            let clear = Clear::default();
            if !legacy {
                assert!(p.take_prompt(&clear, true).is_none());
            }
            assert_eq!(p.take_prompt(&clear, legacy), Some((None, b"/".as_slice())));
            assert!(!p.prompt_queued());
        }
    }

    #[test]
    fn help_waits_for_partial_output_prompt_and_both_streams() {
        for status in [0, 130] {
            let mut p = Pending::default();
            let mut clear = Clear::default();
            assert!(p.consume(&boundary(0), true));
            assert!(p.consume(&boundary(0), false));
            assert!(p.consume(b"/ $ ", false));
            assert_eq!(p.take_prompt(&clear, true), Some((None, b"/".as_slice())));
            p.submit();
            let mut screen = crate::term::Term::new(0, 0, 640, 400);
            assert!(!p.consume(b"partial", false));
            screen.push_shell(b"partial", false);
            p.request_help(b"old".to_vec());
            p.request_help(b"echo".to_vec());
            assert!(p.take_prompt(&clear, true).is_none());
            assert!(!p.consume(b" line\n", false));
            screen.push_shell(b" line\n", false);
            assert_eq!(screen.line(0), Some((b"partial line".as_slice(), false)));
            if status == 130 {
                assert_eq!(p.cancel(), Some(false));
            }
            assert!(p.consume(&boundary(report(1, status, None)), false));
            assert!(p.take_prompt(&clear, true).is_none());
            assert!(p.consume(b"/ $ ", false));
            assert!(p.take_prompt(&clear, true).is_none());
            assert!(p.consume(&boundary(0), true));
            assert!(!clear.marker(1));
            assert!(p.take_prompt(&clear, true).is_none());
            assert!(clear.marker(2));
            assert_eq!(
                p.take_prompt(&clear, true),
                Some((Some(b"echo".to_vec()), b"/".as_slice()))
            );
            assert!(p.take_prompt(&clear, true).is_none());
        }
    }

    #[test]
    fn negotiated_results_preserve_startup_clear_and_old_shell_input() {
        assert_eq!(report(0, 255, None), 0);
        assert_eq!(report(1 << 32, 0, Some(4)), 1 << 32);
        for (status, duration, expected) in [
            (0, Some(0), Some(0)),
            (127, None, None),
            (255, Some(u64::MAX), Some(65534)),
        ] {
            let mut p = Pending::default();
            let msg = boundary(report(2, status, duration));
            assert!(!is_clear(&msg));
            p.submit();
            p.submit();
            relay(&msg, |part| assert!(!p.consume(part, false)));
            assert!(p.running());
            assert!(p.consume(&msg, false));
            assert_eq!(
                p.result,
                Some(ResultInfo {
                    status,
                    seconds: expected
                })
            );
            assert!(!p.running());
            assert!(p.consume(b"/p $ ", false));
            assert_eq!(p.idle_directory(), Some(b"/p".as_slice()));
            // An ordinary count still retires a command, with no stale status.
            p.submit();
            assert!(p.consume(&boundary(1), false));
            assert_eq!(p.result, None);
            assert!(!p.styled(true));
        }
    }

    #[test]
    fn status_retires_only_the_current_command() {
        for word in [1, report(1, 130, Some(3))] {
            let mut p = Pending::default();
            p.submit();
            p.submit();
            assert_eq!(p.cancel(), Some(false));
            assert!(p.consume(&boundary(word), false));
            assert_eq!(p.lines, 1);
            assert_eq!(
                p.result,
                (word != 1).then_some(ResultInfo {
                    status: 130,
                    seconds: Some(3)
                })
            );
            assert_eq!(p.cancel(), Some(false));
        }
    }

    #[test]
    fn clear_waits_for_old_output_on_both_streams() {
        for (first, other) in [(1, 2), (2, 1)] {
            let mut gate = Clear::default();
            let mut screen = Vec::new();
            let mut pending = Pending::default();
            pending.submit();
            pending.submit();
            let marker = boundary(u64::MAX);
            assert!(is_clear(&marker));
            assert_eq!(completed(&marker), None);
            assert!(!gate.marker(first));
            assert_eq!(gate.readable(Some(first)), None);
            assert_eq!(gate.readable(Some(other)), Some(other));
            screen.extend_from_slice(if other == 2 {
                b"old stderr"
            } else {
                b"old stdout"
            });
            assert!(gate.marker(other));
            screen.clear();
            assert_eq!(gate.readable(Some(first)), Some(first));
            assert_eq!(gate.readable(Some(other)), Some(other));
            assert!(pending.consume(&boundary(1), false));
            assert!(!pending.consume(b"/t $ ", false));
            assert_eq!(pending.idle_directory(), None);
            screen.extend_from_slice(b"new stdout\nnew stderr\n");
            assert!(pending.consume(&boundary(1), false));
            assert!(pending.consume(b"/t $ ", false));
            assert_eq!(pending.idle_directory(), Some(b"/t".as_slice()));
            assert_eq!(screen, b"new stdout\nnew stderr\n");
            assert!(!gate.marker(first));
            gate.closed();
            assert_eq!(gate.readable(Some(first)), Some(first));
        }
    }

    #[test]
    fn clear_send_failures_and_child_lookalikes() {
        for (err, out) in [(-6, 0), (0, -6), (0, 0)] {
            let mut sent = false;
            assert_eq!(
                clear(
                    |m| {
                        assert!(is_clear(m));
                        err
                    },
                    |m| {
                        sent = true;
                        assert!(is_clear(m));
                        out
                    }
                ),
                err == 0 && out == 0
            );
            assert_eq!(sent, err == 0);
        }
        let marker = boundary(u64::MAX);
        let mut bytes = Vec::new();
        relay(&marker, |part| {
            assert!(!is_clear(part));
            bytes.extend_from_slice(part);
        });
        assert_eq!(bytes, marker);
    }

    #[test]
    fn failed_announcement_stops_at_the_failed_write() {
        for fail in [1, 2, 3] {
            let mut sent = Vec::new();
            let ok = announce(3, b"/t", None::<fn(&[u8]) -> i64>, |msg| {
                sent.push(msg.to_vec());
                if sent.len() == fail { -5 } else { 0 }
            });
            assert_eq!(ok, fail == 3);
            assert_eq!(sent.len(), fail.min(2));
            assert_eq!(completed(&sent[0]), Some(3));
            if fail != 1 {
                assert_eq!(sent[1], b"/t $ ");
            }
        }
    }

    #[test]
    fn stderr_requires_explicit_opt_in_and_acknowledgement() {
        let shell = b"shell".as_slice();
        assert!(!wants_stderr_markers(core::iter::empty()));
        assert!(!wants_stderr_markers([shell].into_iter()));
        assert!(!wants_stderr_markers(
            [shell, b"--term-stderr-v2"].into_iter()
        ));
        assert!(!wants_stderr_markers(
            [shell, STDERR_ARG, b"extra"].into_iter()
        ));
        assert!(wants_stderr_markers([shell, STDERR_ARG].into_iter()));
        let mut p = Pending::default();
        assert!(p.consume(&boundary(0), false));
        assert!(p.consume(b"/ $ ", false));
        assert!(p.styled(false));
        assert!(!p.styled(true));
        relay(&boundary(0), |part| assert!(!p.consume(part, true)));
        assert!(!p.styled(true));
        assert!(announce(
            0,
            b"/",
            Some(|m: &[u8]| {
                assert!(p.consume(m, true));
                0
            }),
            |_| 0
        ));
        assert!(p.styled(true));
        assert_eq!(p.idle_directory(), Some(b"/".as_slice()));
    }

    #[test]
    fn stderr_end_is_private_and_never_retires_a_line() {
        let mut pending = Pending::default();
        pending.submit();
        let fail = |_: &[u8]| -6;
        assert!(!announce(0, b"/", Some(fail), |_| 0));
        assert!(!announce(1, b"/", Some(fail), |_| panic!(
            "stdout after failed stderr"
        )));
        let marker = boundary(0);
        assert!(pending.consume(&marker, true));
        assert_eq!(pending.cancel(), Some(false));
        assert!(!pending.consume(&boundary(1), true));
        assert!(!pending.consume(&boundary(u64::MAX), true));
        let mut bytes = Vec::new();
        relay(&marker, |part| {
            assert!(!pending.consume(part, true));
            assert!(!pending.consume(part, false));
            bytes.extend_from_slice(part);
        });
        assert_eq!(bytes, marker);
        assert!(pending.consume(&boundary(1), false));
        assert!(pending.consume(&marker, true));
        assert!(pending.consume(b"/t $ ", false));
        assert_eq!(pending.idle_directory(), Some(b"/t".as_slice()));
    }

    #[test]
    fn output_cannot_complete_a_line() {
        let mut p = Pending::default();
        p.submit();
        assert_eq!(p.cancel(), Some(false));
        assert!(p.consume(&boundary(0), false)); // late startup
        for m in [b"$ ".as_slice(), b"/t $ ", &boundary(1), &[0; 8], &[0; 10]] {
            let mut bytes = Vec::new();
            relay(m, |part| {
                assert!(!p.consume(part, false));
                bytes.extend_from_slice(part);
            });
            assert_eq!(bytes, m);
        }
        assert_eq!(p.cancel(), Some(true));
    }

    #[test]
    fn queued_commands_and_typed_input() {
        let mut p = Pending::default();
        p.submit();
        p.submit();
        assert_eq!(p.cancel(), Some(false));
        assert!(p.consume(&boundary(1), false));
        assert_eq!(p.idle_directory(), None);
        assert!(!p.consume(b"/t $ ", false));
        assert_eq!(p.idle_directory(), None);
        assert_eq!(p.cancel(), Some(false));
        assert_eq!(p.cancel(), Some(true)); // second command still outstanding
        p.submit();
        p.submit();
        assert!(p.consume(&boundary(3), false)); // command and two stdin lines
        assert!(p.consume(b"/t/src $ ", false));
        assert!(!p.consume(b"/fake $ ", false));
        assert_eq!(p.idle_directory(), Some(b"/t/src".as_slice()));
        assert_eq!(p.cancel(), None);
        assert_eq!(p.cancel(), None);
    }
}
