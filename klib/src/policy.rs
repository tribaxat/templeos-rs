//! AD16 tool policy core: workspace path resolution, capability checks and tool outcomes.
//! Pure values only; no process, file system or kernel integration. The contract is
//! docs/AD16-Policy-Contract.md.
use alloc::string::String;

/// Longest name a RedSea directory entry holds: `CDIR_FILENAME_LEN` 38 with its zero
/// (Kernel/KernelA.HH:2519, Kernel/BlkDev/DskStrA.HC:258).
pub const NAME_MAX: usize = 37;
/// Policy bounds, not original limits.
pub const PATH_MAX: usize = 512;
pub const DEPTH_MAX: usize = 16;

/// `char_bmp_filename` (Kernel/StrA.HC:345), with bytes 0x80 and above cleared: the
/// modern profile's text encoding is undecided, so no byte may hide a look-alike name.
const NAME_CHARS: [u32; 4] = [0, 0x03FF_73FB, 0xEFFF_FFFF, 0x6FFF_FFFF];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    TooLong,
    TooDeep,
    /// Starts at a root: `/`, `::/`, `~`.
    Absolute,
    /// Holds a drive or device prefix such as `C:` or a Windows device name.
    Device,
    /// A `.` or `..` component.
    Traversal,
    /// `//` or a trailing `/`.
    EmptyComponent,
    NameTooLong,
    /// A byte outside the name set, or a leading space or trailing space or dot.
    BadName,
}

/// Validate the spelling of a workspace-relative path; lexical only. The result is the same
/// path. Nothing is normalised: an input that needs normalising is refused. It does not
/// prove containment: links, reparse points and hard links are the file system layer's job.
pub fn resolve(path: &[u8]) -> Result<String, PathError> {
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    if path.len() > PATH_MAX {
        return Err(PathError::TooLong);
    }
    if matches!(path[0], b'/' | b'~') {
        return Err(PathError::Absolute);
    }
    if path.contains(&b':') {
        return Err(PathError::Device);
    }
    let mut depth = 0;
    for name in path.split(|&b| b == b'/') {
        depth += 1;
        if depth > DEPTH_MAX {
            return Err(PathError::TooDeep);
        }
        check_name(name)?;
    }
    // Every byte was checked against NAME_CHARS, which holds only ASCII.
    String::from_utf8(path.to_vec()).map_err(|_| PathError::BadName)
}

fn check_name(name: &[u8]) -> Result<(), PathError> {
    match name {
        [] => return Err(PathError::EmptyComponent),
        b"." | b".." => return Err(PathError::Traversal),
        _ if name.len() > NAME_MAX => return Err(PathError::NameTooLong),
        _ => {}
    }
    let ok = |b: u8| b < 0x80 && NAME_CHARS[usize::from(b >> 5)] & (1 << (b & 31)) != 0;
    // Windows drops trailing spaces and dots, so a host-backed workspace would alias them.
    let last = name[name.len() - 1];
    if !name.iter().all(|&b| ok(b)) || name[0] == b' ' || last == b' ' || last == b'.' {
        return Err(PathError::BadName);
    }
    if is_device(name) {
        return Err(PathError::Device);
    }
    Ok(())
}

/// Windows device names, with any extension, in any case: a host-backed workspace
/// would open the device instead of a file.
fn is_device(name: &[u8]) -> bool {
    let base = name.split(|&b| b == b'.').next().unwrap_or(name);
    let is = |s: &[u8]| base.eq_ignore_ascii_case(s);
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|d| is(d.as_bytes()))
    {
        return true;
    }
    matches!(base, [a, b, c, d] if (b"COM".eq_ignore_ascii_case(&[*a, *b, *c])
        || b"LPT".eq_ignore_ascii_case(&[*a, *b, *c])) && (b'1'..=b'9').contains(d))
}

/// A tool operation. Workspace operations go into a `Grant`; system operations never do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Read,
    Write,
    Create,
    Delete,
    Execute,
    Network,
    /// Install an application outside the workspace (AD8).
    Install,
    /// Make a boot image or kernel the one the machine boots next.
    BootActivate,
    /// Read a model or service credential (AD14).
    Credential,
}

impl Op {
    fn bit(self) -> u8 {
        match self {
            Op::Read => 1,
            Op::Write => 2,
            Op::Create => 4,
            Op::Delete => 8,
            Op::Execute => 16,
            Op::Network => 32,
            Op::Install | Op::BootActivate | Op::Credential => 0,
        }
    }
}

/// Where a request came from. Only the user is authority; the rest is data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    User,
    Model,
    ToolOutput,
    Repo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deny {
    NotGranted(Op),
    /// A system operation asked for through a workspace grant.
    SystemOp(Op),
    /// Credentials never reach tools.
    Credential,
    /// A permission change requested by something other than the user.
    NotUser(Origin),
    Path(PathError),
}

/// The operations a tool may perform in one selected workspace. It starts empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grant(u8);

impl Grant {
    /// Add a workspace operation. Only the user widens a grant.
    pub fn widen(self, op: Op, origin: Origin) -> Result<Grant, Deny> {
        if origin != Origin::User {
            return Err(Deny::NotUser(origin));
        }
        match op {
            Op::Credential => Err(Deny::Credential),
            Op::Install | Op::BootActivate => Err(Deny::SystemOp(op)),
            _ => Ok(Grant(self.0 | op.bit())),
        }
    }

    /// Remove an operation. Anyone may narrow a grant.
    pub fn narrow(self, op: Op) -> Grant {
        Grant(self.0 & !op.bit())
    }

    pub fn check(self, op: Op) -> Result<(), Deny> {
        match op {
            Op::Credential => Err(Deny::Credential),
            Op::Install | Op::BootActivate => Err(Deny::SystemOp(op)),
            _ if self.0 & op.bit() == 0 => Err(Deny::NotGranted(op)),
            _ => Ok(()),
        }
    }

    /// Check an operation and the spelling of its path; containment stays with the caller.
    pub fn check_path(self, op: Op, path: &[u8]) -> Result<String, Deny> {
        self.check(op)?;
        resolve(path).map_err(Deny::Path)
    }
}

/// Authorise one install or boot activation. It needs the user's confirmation for this
/// request alone; it is never stored in a grant.
pub fn authorize_system(op: Op, origin: Origin) -> Result<(), Deny> {
    match (op, origin) {
        (Op::Install | Op::BootActivate, Origin::User) => Ok(()),
        (Op::Install | Op::BootActivate, o) => Err(Deny::NotUser(o)),
        (Op::Credential, _) => Err(Deny::Credential),
        _ => Err(Deny::NotGranted(op)),
    }
}

/// How a tool run ended. Cancellation outranks the output limit, which outranks the exit
/// status: a truncated result is never reported as complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed(i64),
    Denied(Deny),
    Cancelled,
    OutputLimit { kept: usize, dropped: usize },
}

/// A tool's output budget in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub limit: usize,
    pub kept: usize,
    pub dropped: usize,
}

impl Output {
    pub fn new(limit: usize) -> Output {
        Output {
            limit,
            kept: 0,
            dropped: 0,
        }
    }

    /// Offer `n` more bytes; returns how many of them to keep.
    pub fn take(&mut self, n: usize) -> usize {
        let keep = n.min(self.limit - self.kept);
        self.kept += keep;
        self.dropped = self.dropped.saturating_add(n - keep);
        keep
    }

    pub fn finish(&self, cancelled: bool, exit: i64) -> Outcome {
        if cancelled {
            Outcome::Cancelled
        } else if self.dropped > 0 {
            Outcome::OutputLimit {
                kept: self.kept,
                dropped: self.dropped,
            }
        } else if exit == 0 {
            Outcome::Done
        } else {
            Outcome::Failed(exit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(p: &str) -> Result<String, PathError> {
        resolve(p.as_bytes())
    }

    #[test]
    fn accepts_plain_paths() {
        assert_eq!(r("src/Main.HC").as_deref(), Ok("src/Main.HC"));
        assert_eq!(r("a b/c-d_e.TXT.Z").as_deref(), Ok("a b/c-d_e.TXT.Z"));
        assert_eq!(r(".hidden").as_deref(), Ok(".hidden"));
        let name = "n".repeat(NAME_MAX);
        assert_eq!(r(&name).as_deref(), Ok(name.as_str()));
    }

    #[test]
    fn refuses_traversal_and_roots() {
        use PathError::*;
        for (p, e) in [
            ("", Empty),
            ("..", Traversal),
            ("../x", Traversal),
            ("a/../../x", Traversal),
            ("a/./b", Traversal),
            (".", Traversal),
            ("/Kernel", Absolute),
            ("~/Home", Absolute),
            ("::/Kernel", Device),
            ("C:/Home", Device),
            ("a/C:x", Device),
            ("a//b", EmptyComponent),
            ("a/", EmptyComponent),
            ("a\\..\\b", BadName),
            ("\\\\?\\C", BadName),
        ] {
            assert_eq!(r(p), Err(e), "{p}");
        }
    }

    #[test]
    fn refuses_odd_names() {
        use PathError::*;
        for (p, e) in [
            ("a*b", BadName),
            ("a?b", BadName),
            ("a|b", BadName),
            ("a\"b", BadName),
            ("a<b", BadName),
            ("a\tb", BadName),
            ("a\0b", BadName),
            ("\u{e9}", BadName),
            (" a", BadName),
            ("a ", BadName),
            ("secret.", BadName),
            ("NUL", Device),
            ("nul.txt", Device),
            ("src/Com1.HC", Device),
            ("lpt9", Device),
            ("conout$", Device),
        ] {
            assert_eq!(r(p), Err(e), "{p:?}");
        }
        // Near misses stay names.
        assert!(r("COM0").is_ok() && r("CONSOLE").is_ok() && r("NULL.HC").is_ok());
        assert_eq!(r(&"n".repeat(NAME_MAX + 1)), Err(NameTooLong));
    }

    #[test]
    fn bounds_length_and_depth() {
        let deep = ["d"; DEPTH_MAX].join("/");
        assert!(r(&deep).is_ok());
        assert_eq!(r(&(deep + "/d")), Err(PathError::TooDeep));
        assert_eq!(r(&"a/".repeat(300)), Err(PathError::TooLong));
    }

    fn edit_grant() -> Grant {
        [Op::Read, Op::Write, Op::Create, Op::Delete, Op::Execute]
            .into_iter()
            .fold(Grant::default(), |g, op| g.widen(op, Origin::User).unwrap())
    }

    #[test]
    fn grant_starts_empty_and_denies() {
        let g = Grant::default();
        for op in [Op::Read, Op::Write, Op::Execute, Op::Network] {
            assert_eq!(g.check(op), Err(Deny::NotGranted(op)));
        }
        let g = Grant::default().widen(Op::Read, Origin::User).unwrap();
        assert_eq!(g.check_path(Op::Read, b"a.HC").as_deref(), Ok("a.HC"));
        assert_eq!(g.check(Op::Write), Err(Deny::NotGranted(Op::Write)));
        assert_eq!(
            g.check_path(Op::Read, b"../x"),
            Err(Deny::Path(PathError::Traversal))
        );
        // The operation is checked before the path.
        assert_eq!(
            g.check_path(Op::Delete, b"../x"),
            Err(Deny::NotGranted(Op::Delete))
        );
        assert_eq!(
            g.narrow(Op::Read).check(Op::Read),
            Err(Deny::NotGranted(Op::Read))
        );
    }

    #[test]
    fn text_is_not_authority() {
        for o in [Origin::Model, Origin::ToolOutput, Origin::Repo] {
            assert_eq!(Grant::default().widen(Op::Write, o), Err(Deny::NotUser(o)));
            assert_eq!(authorize_system(Op::Install, o), Err(Deny::NotUser(o)));
            assert_eq!(authorize_system(Op::BootActivate, o), Err(Deny::NotUser(o)));
        }
    }

    #[test]
    fn edits_are_not_installs() {
        let g = edit_grant().widen(Op::Network, Origin::User).unwrap();
        for op in [Op::Install, Op::BootActivate] {
            assert_eq!(g.check(op), Err(Deny::SystemOp(op)));
            assert_eq!(g.widen(op, Origin::User), Err(Deny::SystemOp(op)));
            assert_eq!(authorize_system(op, Origin::User), Ok(()));
        }
        assert_eq!(
            authorize_system(Op::Write, Origin::User),
            Err(Deny::NotGranted(Op::Write))
        );
    }

    #[test]
    fn credentials_never_reach_tools() {
        let g = edit_grant();
        assert_eq!(g.check(Op::Credential), Err(Deny::Credential));
        assert_eq!(g.widen(Op::Credential, Origin::User), Err(Deny::Credential));
        assert_eq!(
            authorize_system(Op::Credential, Origin::User),
            Err(Deny::Credential)
        );
    }

    #[test]
    fn output_limit_and_cancel() {
        let mut o = Output::new(10);
        assert_eq!(o.take(4), 4);
        assert_eq!(o.finish(false, 0), Outcome::Done);
        assert_eq!(o.finish(false, 3), Outcome::Failed(3));
        assert_eq!(o.take(8), 6);
        assert_eq!(o.take(5), 0);
        assert_eq!(o.take(usize::MAX), 0);
        assert_eq!(o.kept, 10);
        let limited = o.finish(false, 0);
        assert_eq!(
            limited,
            Outcome::OutputLimit {
                kept: 10,
                dropped: usize::MAX
            }
        );
        assert_eq!(o.finish(false, 1), limited);
        assert_eq!(o.finish(true, 0), Outcome::Cancelled);
        assert_eq!(Output::new(10).finish(true, 0), Outcome::Cancelled);
        let mut z = Output::new(0);
        assert_eq!(z.take(1), 0);
        assert_eq!(
            z.finish(false, 0),
            Outcome::OutputLimit {
                kept: 0,
                dropped: 1
            }
        );
    }
}
