//! The RedSea file system of Kernel/BlkDev/FileSysRedSea.HC, and `Name2DirClus` of
//! DskStrB.HC. Safety: see the parent module.
use super::*;
use crate::que::{bt, lbtr, lbts, que_init, que_ins, que_rem};
use crate::str::str_first_rem;

/// Bytes of a directory entry on disk, and bits a bitmap block holds.
const CDIR: usize = CDIR_SIZE as usize;
const BLK: usize = BLK_SIZE as usize;
const BLK_BITS: i64 = BLK_SIZE << 3;
/// Offsets in a directory entry on disk, which is a `CDirEntry` from `start`.
const NAME: usize = 2;
const CLUS: usize = 40;
const SIZE: usize = 48;

/// The name in a directory entry on disk, or in a `CDirEntry`: up to its NUL.
pub(super) fn name_of(field: &[u8]) -> &[u8] {
    let field = &field[..field.len().min(CDIR_FILENAME_LEN as usize)];
    &field[..field.iter().position(|&c| c == 0).unwrap_or(field.len())]
}

fn ent_name(e: &[u8]) -> &[u8] {
    name_of(&e[NAME..])
}

fn ent_attr(e: &[u8]) -> i64 {
    i64::from(u16::from_le_bytes([e[0], e[1]]))
}

fn ent_i64(e: &[u8], at: usize) -> i64 {
    let mut b = [0; 8];
    b.copy_from_slice(&e[at..at + 8]);
    i64::from_le_bytes(b)
}

fn ent_set(e: &mut [u8], at: usize, val: i64) {
    e[at..at + 8].copy_from_slice(&val.to_le_bytes());
}

/// A directory entry as it lies on disk.
fn ent(attr: i64, name: &[u8], clus: i64, size: i64, datetime: i64) -> [u8; CDIR] {
    let mut e = [0; CDIR];
    e[..2].copy_from_slice(&(attr as u16).to_le_bytes());
    e[NAME..NAME + name.len()].copy_from_slice(name);
    ent_set(&mut e, CLUS, clus);
    ent_set(&mut e, SIZE, size);
    ent_set(&mut e, 56, datetime);
    e
}

/// The part of a `CDirEntry` that is stored on disk.
unsafe fn de_bytes<'a>(de: *mut CDirEntry) -> &'a mut [u8] {
    // SAFETY: a `CDirEntry` has `CDIR_SIZE` bytes from `start`.
    unsafe { core::slice::from_raw_parts_mut((&raw mut (*de).start).cast(), CDIR) }
}

/// A `CDirEntry` of zeros.
pub(super) fn de_zero() -> CDirEntry {
    // SAFETY: the structure holds integers and pointers, for which zero is a value.
    unsafe { core::mem::zeroed() }
}

/// `CFileNameTo` (DskStrB.HC:1): the name as a directory entry holds it, if it is valid.
pub(super) fn cfile_name(src: &[u8]) -> Option<[u8; CDIR_FILENAME_LEN as usize]> {
    let mut dst = [0; CDIR_FILENAME_LEN as usize];
    file_name_chk(src).then(|| dst[..src.len()].copy_from_slice(src))?;
    Some(dst)
}

fn dir_blocks(first: &[u8], drive_size: i64) -> Result<i64, Throw> {
    let blks = ent_i64(first, SIZE) >> BLK_SIZE_BITS;
    if blks < 1 || blks > drive_size {
        return Err(Throw::Drv);
    }
    Ok(blks)
}

/// The directory that starts at block `clus`, in whole blocks. The original reads the
/// size from the first entry and trusts it. Block 0 is what `Name2DirClus` returns for a
/// directory that does not exist; the original then reads the boot block as a directory,
/// here it is an empty one.
unsafe fn dir_read(cx: &Ctx, dv: *mut CDrv, clus: i64) -> Result<Vec<u8>, Throw> {
    if clus == 0 {
        return Ok(Vec::new());
    }
    let mut first = [0u8; BLK];
    // SAFETY: each buffer has room for the blocks read into it.
    unsafe {
        blk_read(cx, dv, first.as_mut_ptr(), clus, 1)?;
        let blks = dir_blocks(&first, (*dv).size)?;
        let mut buf = zeroed((blks << BLK_SIZE_BITS) as usize)?;
        blk_read(cx, dv, buf.as_mut_ptr(), clus, blks)?;
        Ok(buf)
    }
}

/// The directory with its first entry named `.`, as the original's scans rename it.
unsafe fn dir_read_dot(cx: &Ctx, dv: *mut CDrv, clus: i64) -> Result<Vec<u8>, Throw> {
    // SAFETY: as for `dir_read`.
    let mut buf = unsafe { dir_read(cx, dv, clus)? };
    if let Some(name) = buf.get_mut(NAME..NAME + 2) {
        name.copy_from_slice(b".\0");
    }
    Ok(buf)
}

/// The entries of a directory up to the one with an empty name.
fn entries(buf: &[u8]) -> impl Iterator<Item = &[u8]> {
    let entries = buf.as_chunks::<CDIR>().0.iter().map(|e| &e[..]);
    entries.take_while(|e| e[NAME] != 0)
}

/// GUI31 scans at most 4096 raw slots per directory, including deleted
/// entries. A bound on live names alone would not bound the disk reads.
const WORKSPACE_BLOCKS: usize = 512;

pub struct WorkspaceEntry {
    pub name: Vec<u8>,
    pub dir: bool,
    pub cluster: i64,
    pub size: i64,
    pub date: i64,
}

/// Half-open block range, validated by workspace_slots. Empty files own no blocks.
type WorkspaceRun = core::ops::Range<i64>;

impl WorkspaceEntry {
    fn run(&self) -> WorkspaceRun {
        self.cluster..self.cluster + (self.size as usize).div_ceil(BLK) as i64
    }
}

fn disjoint(run: &WorkspaceRun, others: &[WorkspaceRun]) -> bool {
    run.is_empty()
        || others
            .iter()
            .all(|other| other.is_empty() || run.end <= other.start || other.end <= run.start)
}

/// One locked preflight. Claim a whole directory's outgoing extents before
/// following any of them, including headers a relocation would rewrite.
/// A parent is itself claimed before descent, so its cluster and the unique
/// name's sorted position identify the same entry on every unchanged rescan.
#[derive(Default)]
pub struct WorkspaceRanges {
    // Start -> (exclusive end, owning directory, sorted entry index).
    runs: alloc::collections::BTreeMap<i64, (i64, i64, usize)>,
    // Outgoing directory links of completed scans. These are not needed
    // for descent and must wait for the last source and destination claims.
    headers: alloc::collections::BTreeMap<i64, usize>,
}

impl WorkspaceRanges {
    /// Reject allocator claims on live entries before any release or write.
    ///
    /// # Safety
    /// C is locked continuously since the first directory scan.
    pub unsafe fn check_allocations(&self, cx: &Ctx) -> Result<(), Throw> {
        // SAFETY: red_sea_free initializes C's queue under this lock.
        unsafe {
            let (_, _, sectors) = red_sea_free(cx, b'C')?;
            let dv = let2drv(cx, b'C')?;
            let end = (*dv).drv_offset.checked_add(sectors).ok_or(Throw::Drv)?;
            self.free_runs(dv, (*dv).data_area, end, false)?;
        }
        Ok(())
    }

    /// # Safety
    /// The locked drive has an initialized queue. Copy ranges only for simulation.
    unsafe fn free_runs(
        &self,
        dv: *mut CDrv,
        data: i64,
        end: i64,
        simulate: bool,
    ) -> Result<Vec<WorkspaceRun>, Throw> {
        // SAFETY: the drive owns the queue throughout this traversal.
        unsafe {
            let mut runs = Vec::new();
            let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
            let mut node = (*dv).next_free;
            while node != head {
                let start = (*node).start;
                let stop = start.checked_add((*node).size).ok_or(Throw::Drv)?;
                if start > stop
                    || start != stop && start <= data
                    || stop > end
                    || !self.allows_free(start, stop)
                {
                    return Err(Throw::Drv);
                }
                if simulate && start != stop {
                    runs.try_reserve(1).map_err(|_| Throw::OutMem)?;
                    runs.push(start..stop);
                }
                node = (*node).next;
            }
            Ok(runs)
        }
    }

    // Claims are disjoint, so the last claim starting before the free
    // run ends also has the greatest end among those candidates.
    fn allows_free(&self, start: i64, end: i64) -> bool {
        start == end
            || self
                .runs
                .range(..end)
                .next_back()
                .is_none_or(|(_, owner)| owner.0 <= start)
    }

    fn claim(&mut self, run: WorkspaceRun, parent: i64, index: usize) -> bool {
        if run.is_empty() {
            return true;
        }
        if let Some((&start, &owner)) = self.runs.range(..run.end).next_back()
            && owner.0 > run.start
        {
            return start == run.start && owner == (run.end, parent, index);
        }
        self.runs.insert(run.start, (run.end, parent, index));
        true
    }

    fn directory(&mut self, cluster: i64, entries: &[WorkspaceEntry]) -> bool {
        entries
            .iter()
            .enumerate()
            .all(|(i, entry)| self.claim(entry.run(), cluster, i))
    }

    fn verify_with(
        self,
        mut read: impl FnMut(i64, &mut [u8]) -> Result<(), Throw>,
    ) -> Result<bool, Throw> {
        let mut first = [0; BLK];
        for (cluster, size) in self.headers {
            read(cluster, &mut first)?;
            if workspace_header(&first, cluster) != Some(size) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// End registration. No new claim can follow verification.
    ///
    /// # Safety
    /// Same drive and uninterrupted disk lock as every workspace_dir call.
    pub unsafe fn verify(self, cx: &Ctx, dv: *mut CDrv) -> Result<bool, Throw> {
        // SAFETY: all queued extents passed the drive bounds and ownership
        // checks. The reader fills exactly one block of each.
        unsafe {
            self.verify_with(|cluster, buf| {
                blk_read(cx, dv, buf.as_mut_ptr(), cluster, 1).map(|_| ())
            })
        }
    }
}

pub struct WorkspaceDir {
    pub entries: Vec<WorkspaceEntry>,
    stale_successor: bool,
    grow: Option<(i64, Vec<u8>, Vec<i64>)>,
}

impl WorkspaceDir {
    pub fn find(&self, name: &[u8]) -> Option<&WorkspaceEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub fn contains_dir(&self, name: &[u8]) -> bool {
        self.find(name).is_some_and(|entry| entry.dir)
    }

    /// Replacement run, up to two parent blocks (reuse a deleted slot and
    /// mark the old entry deleted), and one link per child.
    pub fn growth(&self) -> Option<usize> {
        if self.stale_successor {
            return None;
        }
        match &self.grow {
            None => Some(0),
            Some((_, buf, children)) => {
                (buf.len() / BLK < WORKSPACE_BLOCKS).then_some(buf.len() / BLK + 3 + children.len())
            }
        }
    }

    /// Grow before inserting, so even the first new child records the final
    /// parent. Compatibility callers keep the original dir_grow behaviour.
    ///
    /// # Safety
    /// Same locked drive, path and transaction as workspace_dir. The full
    /// range set passed verify and there have been no intervening writes.
    pub unsafe fn prepare(self, cx: &Ctx, dv: *mut CDrv, path: &[u8]) -> Result<(), Throw> {
        let Some((old, buf, children)) = self.grow else {
            return Ok(());
        };
        // SAFETY: the scan checked the distinct children and their headers;
        // only their first block is changed, still under the caller's lock.
        unsafe {
            dir_grow(cx, dv, path, old, buf)?;
            let new = name2dir_clus(cx, dv, path)?;
            if new <= 0 {
                return Err(Throw::Drv);
            }
            for child in children {
                let mut block = [0; BLK];
                blk_read(cx, dv, block.as_mut_ptr(), child, 1)?;
                ent_set(&mut block[CDIR..], CLUS, new);
                blk_write(cx, dv, block.as_ptr(), child, 1)?;
            }
        }
        Ok(())
    }
}

fn workspace_header(first: &[u8], clus: i64) -> Option<usize> {
    let parent = &first[CDIR..];
    let size = usize::try_from(ent_i64(first, SIZE)).ok()?;
    let dir = |e: &[u8]| ent_attr(e) & (RS_ATTR_DIR | RS_ATTR_DELETED) == RS_ATTR_DIR;
    (dir(first)
        && (ent_name(first) == b"." || crate::app::file(ent_name(first)).is_ok())
        && ent_i64(first, CLUS) == clus
        && size > 0
        && size.is_multiple_of(BLK)
        && size <= WORKSPACE_BLOCKS * BLK
        && dir(parent)
        && ent_name(parent) == b".."
        && ent_i64(parent, SIZE) == 0
        && ent_i64(parent, CLUS) > 0)
        .then_some(size)
}

/// Reject duplicate names (even across kinds), malformed leaves, overlapping
/// extents and missing terminators. Never use a raw leaf as a path.
fn workspace_slots(
    buf: &[u8],
    limit: usize,
    data: i64,
    end: i64,
    ancestor_component: Option<&[u8]>,
    ancestors: &[WorkspaceRun],
) -> Option<WorkspaceDir> {
    let mut entries: Vec<WorkspaceEntry> = Vec::new();
    let mut children = Vec::new();
    let mut runs = Vec::new();
    let root = ent_i64(buf, CLUS);
    runs.push((root, root.checked_add((buf.len() / BLK) as i64)?));
    for (i, e) in buf.chunks_exact(CDIR).enumerate().skip(2) {
        if e[NAME] == 0 {
            entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            runs.sort_unstable();
            if entries.windows(2).any(|w| w[0].name == w[1].name)
                || runs.windows(2).any(|w| w[0].1 > w[1].0)
            {
                return None;
            }
            // DirNew reaches the terminator even after reusing a deleted slot.
            let full = i + 1 == buf.len() / CDIR;
            let grow = full.then(|| (root, buf.to_vec(), children));
            // DirNew can consume this terminator. Refuse insertion before
            // allocating if that would expose a stale entry (append_slot).
            let stale_successor = !full
                && buf[(i + 1) * CDIR + NAME] != 0
                && !buf[2 * CDIR..i * CDIR]
                    .chunks_exact(CDIR)
                    .any(|e| ent_attr(e) & RS_ATTR_DELETED != 0);
            return Some(WorkspaceDir {
                entries,
                grow,
                stale_successor,
            });
        }
        let attr = ent_attr(e);
        if attr & RS_ATTR_DELETED != 0 {
            continue;
        }
        let name = ent_name(e);
        // Only unrelated entries above the workspace use compatibility
        // names and attributes. Never relax checks on a resolved component.
        let structural = ancestor_component.is_some_and(|component| component != name);
        if !structural && attr & (RS_ATTR_COMPRESSED | RS_ATTR_RESIDENT | RS_ATTR_VOL_ID) != 0 {
            return None;
        }
        if entries.len() >= limit
            || !file_name_chk(name)
            || matches!(name, b"." | b"..")
            || (!structural && crate::app::file(name).is_err())
        {
            return None;
        }
        let dir = attr & RS_ATTR_DIR != 0;
        let start = ent_i64(e, CLUS);
        let size = usize::try_from(ent_i64(e, SIZE)).ok()?;
        if dir {
            if size == 0
                || !size.is_multiple_of(BLK)
                || (!structural && size > WORKSPACE_BLOCKS * BLK)
            {
                return None;
            }
            children.push(start);
        }
        if size != 0 {
            let stop = start.checked_add(size.div_ceil(BLK) as i64)?;
            if start <= data || stop > end || !disjoint(&(start..stop), ancestors) {
                return None;
            }
            runs.push((start, stop));
        } else if start != INVALID_CLUS {
            return None;
        }
        entries.push(WorkspaceEntry {
            name: name.to_vec(),
            dir,
            cluster: start,
            size: size as i64,
            date: ent_i64(e, 56),
        });
    }
    None
}

#[test]
fn workspace_scan_checks_raw_slots_before_joining() {
    let workspace_slots =
        |buf: &[u8], limit, data, end| workspace_slots(buf, limit, data, end, None, &[]);
    let mut buf = [0; BLK];
    let dir = RS_ATTR_DIR | RS_ATTR_CONTIGUOUS;
    buf[..CDIR].copy_from_slice(&ent(dir, b"src", 40, 512, 0));
    buf[CDIR..2 * CDIR].copy_from_slice(&ent(dir, b"..", 30, 0, 0));
    assert_eq!(workspace_header(&buf, 40), Some(BLK));
    assert!(workspace_slots(&buf, 0, 20, 100).is_some());
    let leaf = |name: &[u8]| ent(RS_ATTR_CONTIGUOUS, name, 41, 5, 0);
    for name in [b"x/y".as_slice(), b"..", b".hidden", b"bad.Z", &[b'x'; 38]] {
        buf[2 * CDIR..3 * CDIR].copy_from_slice(&leaf(name));
        assert!(workspace_slots(&buf, 1, 20, 100).is_none());
    }
    buf[2 * CDIR..3 * CDIR].copy_from_slice(&leaf(b"main.rs"));
    assert!(workspace_slots(&buf, 0, 20, 100).is_none());
    assert!(workspace_slots(&buf, 1, 20, 100).is_some());
    for other in [
        ent(dir, b"main.rs", 42, 512, 0),
        leaf(b"other"),
        ent(dir, b"src", 40, 512, 0),
    ] {
        buf[3 * CDIR..4 * CDIR].copy_from_slice(&other);
        assert!(workspace_slots(&buf, 2, 20, 100).is_none());
    }
    ent_set(&mut buf, SIZE, ((WORKSPACE_BLOCKS + 1) * BLK) as i64);
    assert_eq!(workspace_header(&buf, 40), None);
}

/// Walk exact components from the drive root. Read only one block until both
/// the directory's self entry and its parent agree on the bounded extent.
fn workspace_walk(
    path: &[u8],
    root: i64,
    data: i64,
    end: i64,
    limit: usize,
    ranges: &mut WorkspaceRanges,
    mut read: impl FnMut(i64, &mut [u8]) -> Result<(), Throw>,
) -> Result<Result<WorkspaceDir, i64>, Throw> {
    use crate::sys::{E_LIMIT, E_NOENT};
    let mut parts = path.split(|&b| b == b'/').filter(|p| !p.is_empty());
    let mut clus = root;
    let mut expected = None;
    let mut first = [0; BLK];
    // Two fixed components (Modern/Files) and up to eight user components.
    let mut ancestors = Vec::new();
    for depth in 0..=10 {
        if clus <= data || clus >= end {
            return Ok(Err(E_LIMIT));
        }
        read(clus, &mut first)?;
        let Some(size) = workspace_header(&first, clus) else {
            return Ok(Err(E_LIMIT));
        };
        if expected.is_some_and(|n| n != size as i64) || (size / BLK) as i64 > end - clus {
            return Ok(Err(E_LIMIT));
        }
        if depth == 0 && !ranges.claim(clus..clus + (size / BLK) as i64, 0, 0) {
            return Ok(Err(E_LIMIT));
        }
        let mut buf = zeroed(size)?;
        buf[..BLK].copy_from_slice(&first);
        if size > BLK {
            read(clus + 1, &mut buf[BLK..])?;
        }
        let part = parts.next();
        let cap = if part.is_none() {
            limit
        } else {
            WORKSPACE_BLOCKS * BLK / CDIR
        };
        // The root and Modern may contain unrelated compatibility entries.
        let component = if depth < 2 { part } else { None };
        let Some(scan) = workspace_slots(&buf, cap, data, end, component, &ancestors) else {
            return Ok(Err(E_LIMIT));
        };
        if !ranges.directory(clus, &scan.entries) {
            return Ok(Err(E_LIMIT));
        }
        if let Some(name) = part {
            let Some(entry) = scan.find(name).filter(|e| e.dir) else {
                return Ok(Err(E_NOENT));
            };
            ancestors.push(clus..clus + (size / BLK) as i64);
            clus = entry.cluster;
            expected = Some(entry.size);
            continue;
        }
        // Queue even children we never enter, since relocation may rewrite
        // their parent links. Only verify them once all branches are known.
        for entry in scan.entries.iter().filter(|e| e.dir) {
            ranges.headers.insert(entry.cluster, entry.size as usize);
        }
        return Ok(Ok(scan));
    }
    Ok(Err(E_LIMIT))
}

/// GUI31 only. Finish all walks with WorkspaceRanges::verify before using
/// the collected entries for output, payload reads or disk changes.
///
/// # Safety
/// The caller holds the disk lock and owns the RedSea drive for this scan.
pub unsafe fn workspace_dir(
    cx: &Ctx,
    dv: *mut CDrv,
    path: &[u8],
    limit: usize,
    ranges: &mut WorkspaceRanges,
) -> Result<Result<WorkspaceDir, i64>, Throw> {
    // SAFETY: the drive is checked and workspace_walk supplies whole blocks
    // within its extent. No raw directory name is interpreted as a path.
    unsafe {
        redsea_drv(dv)?;
        let end = (*dv).drv_offset.checked_add((*dv).size).ok_or(Throw::Drv)?;
        workspace_walk(
            path,
            (*dv).root_clus,
            (*dv).data_area,
            end,
            limit,
            ranges,
            |clus, buf| {
                blk_read(cx, dv, buf.as_mut_ptr(), clus, (buf.len() / BLK) as i64).map(|_| ())
            },
        )
    }
}

#[test]
fn workspace_ancestor_and_transfer_ranges() {
    let mut buf = [0; BLK];
    ent_set(&mut buf, CLUS, 50);
    let scan = |buf: &[u8]| workspace_slots(buf, 8, 20, 100, None, &[30..33, 40..42]);
    let file = |at| ent(RS_ATTR_CONTIGUOUS, b"note", at, 2 * BLK as i64, 0);
    for at in [29, 30, 32, 39, 41, 49, 50] {
        buf[2 * CDIR..3 * CDIR].copy_from_slice(&file(at));
        assert!(scan(&buf).is_none());
    }
    buf[2 * CDIR..3 * CDIR].copy_from_slice(&file(33));
    assert!(scan(&buf).is_some());
}

#[test]
fn workspace_ranges_cover_relocation_and_both_branches() {
    let dir = |name: &[u8], cluster| WorkspaceEntry {
        name: name.to_vec(),
        dir: true,
        cluster,
        size: 2 * BLK as i64,
        date: 0,
    };
    let mut ranges = WorkspaceRanges::default();
    assert!(ranges.claim(20..21, 0, 0));
    let common = [dir(b"Files", 30)];
    let branches = [dir(b"source", 40), dir(b"target", 50)];
    assert!(ranges.directory(20, &common));
    assert!(ranges.directory(30, &branches));
    // Shared parent, then two distinct branches. Revisiting the same
    // entries is valid. A different parent cannot claim even one block.
    assert!(ranges.directory(40, &[dir(b"notes", 60)]));
    assert!(ranges.directory(20, &common));
    assert!(ranges.directory(30, &branches));
    assert!(ranges.directory(40, &[dir(b"notes", 60)]));
    for start in [20, 29, 30, 39, 40, 41, 49, 50, 59, 60, 61] {
        assert!(!ranges.directory(50, &[dir(b"existing", start)]));
    }
    assert!(ranges.directory(50, &[dir(b"existing", 62)]));
    assert!(!ranges.directory(60, &[dir(b"nested", 63)]));
    assert!(ranges.directory(60, &[dir(b"nested", 64)]));
}

#[test]
fn workspace_walk_checks_relocation_headers_before_reading_them() {
    use crate::sys::E_LIMIT;
    let attr = RS_ATTR_DIR | RS_ATTR_CONTIGUOUS;
    // Independent, well-formed directories. Target has five children, so
    // insertion would relocate it and rewrite each child's first block.
    let directory = |cluster, parent, children: &[i64]| {
        let mut buf = [0; BLK];
        buf[..CDIR].copy_from_slice(&ent(attr, b".", cluster, BLK as i64, 0));
        buf[CDIR..2 * CDIR].copy_from_slice(&ent(attr, b"..", parent, 0, 0));
        for (i, &child) in children.iter().enumerate() {
            let start = (i + 2) * CDIR;
            buf[start..start + CDIR].copy_from_slice(&ent(
                attr,
                &[b'a' + i as u8],
                child,
                BLK as i64,
                0,
            ));
        }
        buf
    };
    let walk = |path: &[u8], ranges: &mut WorkspaceRanges, reads: &mut Vec<i64>| {
        workspace_walk(path, 20, 10, 100, 8, ranges, |at, out| {
            reads.push(at);
            out.copy_from_slice(&match at {
                20 => directory(20, 20, &[30, 40]),
                30 => directory(30, 20, &[50]),
                40 => directory(40, 20, &[60, 61, 62, 63, 64]),
                50 => directory(50, 30, &[]),
                60..=64 => directory(at, 40, &[]),
                _ => panic!("unexpected read"),
            });
            Ok(())
        })
        .unwrap()
        .map(|plan| plan.growth())
    };
    let mut reads = Vec::new();
    let mut ranges = WorkspaceRanges::default();
    assert_eq!(walk(b"/a", &mut ranges, &mut reads), Ok(Some(0)));
    assert_eq!(walk(b"/a/a", &mut ranges, &mut reads), Ok(Some(0)));
    assert_eq!(walk(b"/b", &mut ranges, &mut reads), Ok(Some(9)));
    assert_eq!(walk(b"/b/a", &mut ranges, &mut reads), Ok(Some(0)));
    assert_eq!(reads, [20, 30, 20, 30, 50, 20, 40, 20, 40, 60]);
    reads.clear();
    assert!(
        ranges
            .verify_with(|at, out| {
                reads.push(at);
                out.copy_from_slice(&directory(at, if at == 50 { 30 } else { 40 }, &[]));
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(reads, [50, 60, 61, 62, 63, 64]);

    // Destination registration succeeds first. A later source claim can
    // still refuse the operation without any relocation header reads.
    reads.clear();
    let mut late = WorkspaceRanges::default();
    assert_eq!(walk(b"/b", &mut late, &mut reads), Ok(Some(9)));
    assert_eq!(walk(b"/a", &mut late, &mut reads), Ok(Some(0)));
    assert_eq!(walk(b"/a/a", &mut late, &mut reads), Ok(Some(0)));
    assert!(!late.claim(64..66, 50, 0));
    assert_eq!(reads, [20, 40, 20, 30, 20, 30, 50]);

    // Simulate an existing reservation, without altering the directory
    // input. Even a conflict at the last link must stop before the first.
    let mut ranges = WorkspaceRanges::default();
    assert!(ranges.claim(64..66, 50, 0));
    reads.clear();
    assert_eq!(walk(b"/b", &mut ranges, &mut reads), Err(E_LIMIT));
    assert_eq!(reads, [20, 40]);
}

#[test]
fn workspace_last_slot_is_readable_but_growth_is_bounded() {
    for blocks in [WORKSPACE_BLOCKS - 1, WORKSPACE_BLOCKS] {
        let mut buf = alloc::vec![0;blocks*BLK];
        ent_set(&mut buf, CLUS, 40);
        let last = buf.len() - CDIR;
        for (i, slot) in buf[2 * CDIR..last - CDIR]
            .chunks_exact_mut(CDIR)
            .enumerate()
        {
            slot.copy_from_slice(&ent(
                RS_ATTR_CONTIGUOUS,
                alloc::format!("n{i}").as_bytes(),
                INVALID_CLUS,
                0,
                0,
            ));
        }
        let scan = |buf: &[u8]| workspace_slots(buf, 4096, 20, 1000, None, &[]).unwrap();
        assert_eq!(scan(&buf).growth(), Some(0));
        buf[last + NAME] = b'x';
        assert_eq!(scan(&buf).growth(), None);
        // DirNew reuses a deleted slot first, so the stale successor stays hidden.
        let kept = buf[2 * CDIR..3 * CDIR].to_vec();
        let attr = (ent_attr(&kept) | RS_ATTR_DELETED) as u16;
        buf[2 * CDIR..2 * CDIR + 2].copy_from_slice(&attr.to_le_bytes());
        assert_eq!(scan(&buf).growth(), Some(0));
        buf[2 * CDIR..3 * CDIR].copy_from_slice(&kept);
        buf[last + NAME] = 0;
        buf[last - CDIR..last].copy_from_slice(&ent(RS_ATTR_CONTIGUOUS, b"last", 800, 1, 0));
        let full = scan(&buf);
        assert!(full.find(b"last").is_some());
        assert_eq!(full.growth().is_some(), blocks < WORKSPACE_BLOCKS);
    }
}

#[test]
fn workspace_walk_checks_each_extent_before_descent() {
    use crate::sys::{E_LIMIT, E_NOENT};
    let dir = RS_ATTR_DIR | RS_ATTR_CONTIGUOUS;
    let header = |cluster| {
        let mut buf = [0; BLK];
        buf[..CDIR].copy_from_slice(&ent(dir, b".", cluster, 512, 0));
        buf[CDIR..2 * CDIR].copy_from_slice(&ent(dir, b"..", 40, 0, 0));
        buf
    };
    let mut root = header(40);
    let child = header(41);
    let walk = |root: &[u8], child: &[u8], path: &[u8]| {
        let mut ranges = WorkspaceRanges::default();
        let read = |at, buf: &mut [u8]| {
            assert_eq!(buf.len(), BLK);
            buf.copy_from_slice(match at {
                40 => root,
                41 => child,
                _ => panic!("unexpected block"),
            });
            Ok(())
        };
        let scan = workspace_walk(path, 40, 20, 100, 8, &mut ranges, read).unwrap()?;
        if !ranges.verify_with(read).unwrap() {
            return Err(E_LIMIT);
        }
        Ok(scan.entries.len())
    };
    root[2 * CDIR..3 * CDIR].copy_from_slice(&ent(dir, b"src", 41, 512, 0));
    assert_eq!(walk(&root, &child, b"/"), Ok(1));
    assert_eq!(walk(&root, &child, b"/src"), Ok(0));
    assert_eq!(walk(&root, &child, b"/missing"), Err(E_NOENT));
    assert_eq!(walk(&root, &child, b"/src/missing"), Err(E_NOENT));
    let mut compatibility = root;
    compatibility[2 * CDIR..3 * CDIR].copy_from_slice(&ent(dir, b"Modern", 41, 512, 0));
    compatibility[3 * CDIR..4 * CDIR].copy_from_slice(&ent(
        RS_ATTR_CONTIGUOUS | RS_ATTR_COMPRESSED,
        b"ReadMe.TXT.Z",
        42,
        7,
        0,
    ));
    assert_eq!(walk(&compatibility, &child, b"/Modern"), Ok(0));
    assert!(workspace_slots(&compatibility, 8, 20, 100, None, &[]).is_none());
    let mut history = root;
    history[3 * CDIR..4 * CDIR].copy_from_slice(&ent(RS_ATTR_CONTIGUOUS, b"ordinary", 42, 7, 0));
    let history = workspace_slots(&history, 8, 20, 100, None, &[]).unwrap();
    assert!(history.contains_dir(b"src"));
    assert!(!history.contains_dir(b"ordinary"));
    assert!(!history.contains_dir(b"missing"));
    let mut bad = child;
    for size in [1024, ((WORKSPACE_BLOCKS + 1) * BLK) as i64] {
        ent_set(&mut bad, SIZE, size);
        assert_eq!(walk(&root, &bad, b"/"), Err(E_LIMIT));
        assert_eq!(walk(&root, &bad, b"/src/deeper"), Err(E_LIMIT));
    }
    ent_set(&mut bad, SIZE, 512);
    ent_set(&mut bad, CLUS, 42);
    assert_eq!(walk(&root, &bad, b"/src"), Err(E_LIMIT));
    root[3 * CDIR..4 * CDIR].copy_from_slice(&ent(dir, b"src", 42, 512, 0));
    assert_eq!(walk(&root, &child, b"/src"), Err(E_LIMIT));
    ent_set(&mut root, SIZE, ((WORKSPACE_BLOCKS + 1) * BLK) as i64);
    assert_eq!(walk(&root, &child, b"/src"), Err(E_LIMIT));
}

/// Visit live slots in disk order, stopping immediately when the visitor refuses one.
unsafe fn scan_dir(
    cx: &Ctx,
    dv: *mut CDrv,
    clus: i64,
    mut visit: impl FnMut(bool, &[u8], i64) -> bool,
) -> Result<bool, Throw> {
    let mut block = [0; BLK];
    // SAFETY: the drive is checked and each read fills exactly one block.
    unsafe {
        redsea_drv(dv)?;
        blk_read(cx, dv, block.as_mut_ptr(), clus, 1)?;
        let count = dir_blocks(&block, (*dv).size)?;
        block[NAME..NAME + 2].copy_from_slice(b".\0");
        'blocks: for i in 0..count {
            if i != 0 {
                blk_read(
                    cx,
                    dv,
                    block.as_mut_ptr(),
                    clus.checked_add(i).ok_or(Throw::Drv)?,
                    1,
                )?;
            }
            for e in block.chunks_exact(CDIR) {
                if e[NAME] == 0 {
                    break 'blocks;
                }
                let (attr, name) = (ent_attr(e), ent_name(e));
                if attr & RS_ATTR_DELETED == 0
                    && !visit(attr & RS_ATTR_DIR != 0, name, ent_i64(e, CLUS))
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Check a proposed rename without writing, sorting or resolving child paths again.
/// Each descendant costs one entry and its name plus a slash on its branch.
pub unsafe fn red_sea_tree_fits(
    cx: &Ctx,
    dv: *mut CDrv,
    root: i64,
    mut left: usize,
    room: usize,
    valid: impl Fn(&[u8]) -> bool,
) -> Result<bool, Throw> {
    let mut pending = alloc::vec![(root, room)];
    while let Some((clus, room)) = pending.pop() {
        let check = |dir, name: &[u8], child| {
            if matches!(name, b"." | b"..") {
                return true;
            }
            if left == 0 || name.len() >= room || !valid(name) {
                return false;
            }
            left -= 1;
            if dir {
                pending.push((child, room - name.len() - 1));
            }
            true
        };
        // SAFETY: the caller owns the drive. scan_dir checks each block before use.
        if clus <= 0 || !unsafe { scan_dir(cx, dv, clus, check)? } {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Workspace listing in FilesFind order. Keep the reverse insertion order and
/// dot slots during QSortI64 because both affect ties such as "a" and "a.".
pub unsafe fn red_sea_dir_names(
    cx: &Ctx,
    dv: *mut CDrv,
    clus: i64,
    limit: usize,
) -> Result<Option<[Vec<Vec<u8>>; 2]>, Throw> {
    let mut entries = Vec::new();
    let mut counts = [0; 2];
    let mut dots = 0;
    let collect = |dir: bool, name: &[u8], _| {
        let kind = usize::from(!dir);
        if matches!(name, b"." | b"..") {
            // Only the two metadata slots may consume space outside the budget.
            if dots == 2 {
                return true;
            }
            dots += 1;
        } else {
            if counts[kind] == limit {
                return false;
            }
            counts[kind] += 1;
        }
        entries.push((kind, name.to_vec()));
        true
    };
    // SAFETY: the caller's drive and context stay live for the scan.
    if !unsafe { scan_dir(cx, dv, clus, collect)? } {
        return Ok(None);
    }
    let mut order: Vec<_> = (0..entries.len() as i64).rev().collect();
    let key = |i: i64| {
        let (kind, name) = &entries[i as usize];
        (*kind, file::name_key(name))
    };
    crate::qsort::qsort_i64(&mut order, &mut |a, b| key(a).cmp(&key(b)) as i64);
    let mut names = [Vec::new(), Vec::new()];
    for i in order {
        let (kind, name) = &mut entries[i as usize];
        if !matches!(name.as_slice(), b"." | b"..") {
            names[*kind].push(core::mem::take(name));
        }
    }
    Ok(Some(names))
}

/// Writes the block of a directory buffer that holds entry `i`.
unsafe fn dir_write(cx: &Ctx, dv: *mut CDrv, buf: &[u8], clus: i64, i: usize) -> Result<(), Throw> {
    let j = i * CDIR / BLK;
    // SAFETY: entry `i` lies in `buf`, which is whole blocks.
    unsafe { blk_write(cx, dv, buf[j * BLK..].as_ptr(), clus + j as i64, 1)? };
    Ok(())
}

/// The boot block of a drive.
unsafe fn boot_read(cx: &Ctx, dv: *mut CDrv) -> Result<CRedSeaBoot, Throw> {
    // SAFETY: a `CRedSeaBoot` is one block of integers.
    unsafe {
        let mut br: CRedSeaBoot = core::mem::zeroed();
        blk_read(cx, dv, (&raw mut br).cast(), (*dv).drv_offset, 1)?;
        Ok(br)
    }
}

fn boot_ok(br: &CRedSeaBoot) -> bool {
    br.signature as i64 == MBR_PT_REDSEA && br.signature2 == 0xAA55
}

/// `RedSeaFreeFreeLst` (FileSysRedSea.HC:3).
pub unsafe fn red_sea_free_free_lst(dv: *mut CDrv) {
    // SAFETY: `next_free` is null or the head of a well-formed queue of allocations.
    unsafe {
        let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
        let mut tmpf = (*dv).next_free;
        while !tmpf.is_null() && tmpf != head {
            let next = (*tmpf).next;
            free(tmpf.cast());
            tmpf = next;
        }
        (*dv).next_free = null_mut();
    }
}

/// `DrvFATBlkClean` (DskDrv.HC:105) for RedSea, which has one bitmap.
unsafe fn drv_fat_blk_clean(cx: &Ctx, dv: *mut CDrv) -> Result<(), Throw> {
    // SAFETY: `cur_fat_blk` is the block `RedSeaInit` allocated.
    unsafe {
        if (*dv).fat_blk_dirty & 1 != 0 {
            let result = blk_write(
                cx,
                dv,
                (*dv).cur_fat_blk.cast(),
                (*dv).fat1 + (*dv).cur_fat_blk_num,
                1,
            );
            (*dv).fat_blk_dirty &= !1;
            if let Err(e) = result {
                // Never retry a failed call's dirty bytes on a later switch.
                (*dv).cur_fat_blk_num = -1;
                return Err(e);
            }
        }
    }
    Ok(())
}

/// A device may change its output buffer even on failure. Keep the previous
/// clean block and its tag together until the replacement is complete.
unsafe fn load_bitmap(
    dv: *mut CDrv,
    index: i64,
    read: impl FnOnce(&mut [u8; BLK]) -> Result<bool, Throw>,
) -> Result<(), Throw> {
    let mut next = [0; BLK];
    if !read(&mut next)? {
        return Err(Throw::BlkDev);
    }
    // SAFETY: the caller holds the drive lock and supplies a live bitmap block.
    unsafe {
        (*dv)
            .cur_fat_blk
            .cast::<u8>()
            .copy_from_nonoverlapping(next.as_ptr(), BLK);
        (*dv).cur_fat_blk_num = index;
    }
    Ok(())
}

#[test]
fn bitmap_failed_switch_retries_with_distinct_bytes() {
    let mut bytes = [0x55u8; BLK];
    // SAFETY: CDrv contains integers and raw pointers. Only the tag and
    // pointer to the local block are used during these loads.
    unsafe {
        let mut drive: CDrv = core::mem::zeroed();
        drive.cur_fat_blk = bytes.as_mut_ptr().cast();
        let failed = load_bitmap(&mut drive, 1, |buf| {
            buf[..17].fill(0xee);
            Err(Throw::BlkDev)
        });
        assert_eq!(failed, Err(Throw::BlkDev));
        assert_eq!((drive.cur_fat_blk_num, bytes), (0, [0x55; BLK]));
        let retry = load_bitmap(&mut drive, 1, |buf| {
            buf.fill(0xaa);
            Ok(true)
        });
        assert_eq!(retry, Ok(()));
        assert_eq!((drive.cur_fat_blk_num, bytes), (1, [0xaa; BLK]));
    }
}

/// `DrvFATBlkSet` (DskDrv.HC:122): makes the bitmap block of cluster `c` the current one
/// and returns the bit of `c` in it. Not in the original: a cluster the bitmap does not
/// cover is an error.
unsafe fn drv_fat_blk_set(cx: &Ctx, dv: *mut CDrv, c: i64) -> Result<i64, Throw> {
    // SAFETY: `cur_fat_blk` is the block `RedSeaInit` allocated.
    unsafe {
        let bit = c.wrapping_sub((*dv).data_area);
        let fat_blk_num = bit >> (BLK_SIZE_BITS + 3);
        if c == INVALID_CLUS
            || bit < 0
            || fat_blk_num >= (*dv).data_area.wrapping_sub((*dv).drv_offset)
        {
            return Err(Throw::Drv);
        }
        if (*dv).cur_fat_blk.is_null() {
            return Err(Throw::Drv);
        }
        if fat_blk_num != (*dv).cur_fat_blk_num {
            drv_fat_blk_clean(cx, dv)?;
            load_bitmap(dv, fat_blk_num, |buf| {
                blk_read(cx, dv, buf.as_mut_ptr(), (*dv).fat1 + fat_blk_num, 1)
            })?;
        }
        Ok(bit & (BLK_BITS - 1))
    }
}

/// `RedSeaFreeLstBuild` (FileSysRedSea.HC:24): the runs of free blocks, from the bitmap.
unsafe fn red_sea_free_lst_build(cx: &Ctx, dv: *mut CDrv) -> Result<(), Throw> {
    // SAFETY: the queue head is the two pointers in the drive; nodes are fresh allocations.
    unsafe {
        let (mut first, max_blk) = ((*dv).data_area, (*dv).size.wrapping_add((*dv).drv_offset));
        red_sea_free_free_lst(dv);
        que_init(&raw mut (*dv).next_free);
        while first < max_blk {
            let mut i = 0;
            while first + i < max_blk {
                let bit = drv_fat_blk_set(cx, dv, first + i).inspect_err(|_| {
                    // A partial scan is not a valid allocation queue.
                    red_sea_free_free_lst(dv);
                })?;
                if bt((*dv).cur_fat_blk, bit) {
                    break;
                }
                i += 1;
            }
            if i != 0 {
                free_lst_add(cx, dv, first, i).inspect_err(|_| red_sea_free_free_lst(dv))?;
            }
            first += i + 1;
        }
    }
    Ok(())
}

/// A new node at the end of the free list.
unsafe fn free_lst_add(cx: &Ctx, dv: *mut CDrv, start: i64, size: i64) -> Result<(), Throw> {
    // SAFETY: the node is a fresh allocation; the drive's queue is well formed.
    unsafe {
        let tmpf = cx.amalloc(size_of::<CFreeLst>() as i64)?.cast::<CFreeLst>();
        (*tmpf).size = size;
        (*tmpf).start = start;
        que_ins(tmpf, (*dv).last_free);
    }
    Ok(())
}

/// `RedSeaInit` (FileSysRedSea.HC:58): takes the drive's geometry from its boot block.
/// Not in the original: a boot block is refused when its drive is larger than the device
/// or its bitmap is not smaller than the drive.
pub unsafe fn red_sea_init(cx: &Ctx, dv: *mut CDrv) -> Result<(), Throw> {
    // SAFETY: see the module.
    unsafe {
        let br = boot_read(cx, dv)?;
        let room = (*(*dv).bd)
            .max_blk
            .wrapping_add(1)
            .wrapping_sub((*dv).drv_offset);
        if !boot_ok(&br) || br.sects > room || br.bitmap_sects < 1 || br.bitmap_sects >= br.sects {
            return Err(Throw::Drv);
        }
        // Not in the original: a partition drive's file system stays inside its bound,
        // checked before any drive state changes.
        if let Some(b) = bound(cx, dv, (*dv).bd)?
            && ((*dv).drv_offset != b.start || br.sects > b.end - b.start)
        {
            return Err(Throw::Drv);
        }
        (*dv).fs_type = FSt_REDSEA as u16;
        red_sea_free_free_lst(dv);
        (*dv).spc = 1;
        (*dv).size = br.sects;
        (*dv).data_area = (*dv).drv_offset.wrapping_add(br.bitmap_sects);
        (*dv).root_clus = br.root_clus;
        (*dv).fat1 = (*dv).drv_offset + 1;
        (*dv).fat2 = (*dv).fat1;
        // `DrvFATBlkAlloc` (DskDrv.HC:95)
        free((*dv).cur_fat_blk.cast());
        (*dv).cur_fat_blk = null_mut();
        (*dv).cur_fat_blk = cx.amalloc(BLK_SIZE)?.cast();
        (*dv).cur_fat_blk_num = -1;
        (*dv).fat_blk_dirty = 0;
        load_bitmap(dv, 0, |buf| {
            blk_read(cx, dv, buf.as_mut_ptr(), (*dv).fat1, 1)
        })?;
    }
    Ok(())
}

/// `RedSeaValidate` (FileSysRedSea.HC:82).
pub unsafe fn red_sea_validate(cx: &Ctx, drv_let: u8) -> Result<bool, Throw> {
    // SAFETY: `let2drv` returns a checked drive.
    unsafe {
        let Ok(dv) = let2drv(cx, drv_let) else {
            return Ok(false);
        };
        Ok((*dv).fs_type as i64 == FSt_REDSEA && boot_ok(&boot_read(cx, dv)?))
    }
}

/// `RedSeaFmt` (FileSysRedSea.HC:94): an empty file system over the whole drive. The
/// original mixes the time-stamp counter into `unique_id`; this takes the date alone.
pub unsafe fn red_sea_fmt(cx: &Ctx, drv_let: u8, quick: bool) -> Result<(), Throw> {
    // SAFETY: `let2drv` returns a checked drive; the buffers written are whole blocks.
    unsafe {
        let dv = let2drv(cx, drv_let)?;
        let now = (cx.now)();
        let mut br: CRedSeaBoot = core::mem::zeroed();
        (*dv).fs_type = FSt_REDSEA as u16;
        br.signature = MBR_PT_REDSEA as u8;
        br.signature2 = 0xAA55;
        br.drv_offset = (*dv).drv_offset;
        br.sects = (*dv).size;
        br.bitmap_sects = br.sects.wrapping_add(BLK_BITS - 1) / BLK_BITS;
        br.unique_id = now;
        // `BlkWriteZero` (DskBlk.HC:2)
        let zero = [0u8; BLK];
        let n = if quick {
            br.bitmap_sects + 1
        } else {
            (*dv).size
        };
        for i in 0..n {
            blk_write(cx, dv, zero.as_ptr(), (*dv).drv_offset + i, 1)?;
        }
        blk_write(cx, dv, (&raw const br).cast(), (*dv).drv_offset, 1)?;
        red_sea_init(cx, dv)?;
        clus_alloc(cx, dv, 0, 1, false)?; // the last bitmap block, which bit 0 stands for
        let bd = (*dv).bd;
        let root_dir_blks = (*bd).init_root_dir_blks.clamp(1, (*dv).size);
        let root = clus_alloc(cx, dv, 0, root_dir_blks, false)?;
        br.root_clus = root;
        blk_write(cx, dv, (&raw const br).cast(), (*dv).drv_offset, 1)?;
        let mut root_dir = zeroed((root_dir_blks << BLK_SIZE_BITS) as usize)?;
        let attr = RS_ATTR_DIR | RS_ATTR_CONTIGUOUS;
        root_dir[..CDIR].copy_from_slice(&ent(
            attr,
            b".",
            root,
            root_dir_blks << BLK_SIZE_BITS,
            now,
        ));
        root_dir[CDIR..2 * CDIR].copy_from_slice(&ent(attr, b"..", root, 0, now));
        blk_write(cx, dv, root_dir.as_ptr(), root, root_dir_blks)?;
        red_sea_init(cx, dv)
    }
}

/// `Name2DirClus` and `Name2ParentDirClus` (DskStrB.HC:10, 50): the first block of the
/// directory `dirname`, a path from the root, and of the directory above it. Both are 0
/// when a part of the path is not a directory.
unsafe fn name2clus(cx: &Ctx, dv: *mut CDrv, dirname: &[u8]) -> Result<(i64, i64), Throw> {
    // SAFETY: the drive is checked first.
    unsafe {
        redsea_drv(dv)?;
        let (mut cur, mut parent) = ((*dv).root_clus, (*dv).root_clus);
        let mut buf = dirname.to_vec();
        let mut de = de_zero();
        while !buf.is_empty() {
            parent = cur;
            let part = str_first_rem(&mut buf, b"/");
            if !part.is_empty() {
                if !red_sea_file_find(cx, dv, cur, &part, &mut de, FUF_JUST_DIRS)? {
                    return Ok((0, 0));
                }
                cur = de.clus;
            }
        }
        Ok((cur, parent))
    }
}

/// `Name2DirClus` (DskStrB.HC:10).
pub unsafe fn name2dir_clus(cx: &Ctx, dv: *mut CDrv, dirname: &[u8]) -> Result<i64, Throw> {
    // SAFETY: see the module.
    Ok(unsafe { name2clus(cx, dv, dirname)? }.0)
}

/// `Name2ParentDirClus` (DskStrB.HC:50).
pub unsafe fn name2parent_dir_clus(cx: &Ctx, dv: *mut CDrv, dirname: &[u8]) -> Result<i64, Throw> {
    // SAFETY: see the module.
    Ok(unsafe { name2clus(cx, dv, dirname)? }.1)
}

/// `RedSeaFileFind` (FileSysRedSea.HC:155): looks `name` up in the directory at
/// `cur_dir_clus` and fills `res`, which is zeroed when nothing is found.
pub unsafe fn red_sea_file_find(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir_clus: i64,
    name: &[u8],
    res: *mut CDirEntry,
    fuf_flags: i64,
) -> Result<bool, Throw> {
    if fuf_flags & !FUG_FILE_FIND != 0 {
        return Err(Throw::Fuf);
    }
    // SAFETY: `res` is a `CDirEntry`; the drive is checked before use.
    unsafe {
        res.write_bytes(0, 1);
        if (*drv_chk(dv)?).fs_type as i64 != FSt_REDSEA || cfile_name(name).is_none() {
            return Ok(false);
        }
        let buf = dir_read_dot(cx, dv, cur_dir_clus)?;
        for e in entries(&buf) {
            let attr = ent_attr(e);
            if attr & RS_ATTR_DELETED == 0
                && !(fuf_flags & FUF_JUST_DIRS != 0 && attr & RS_ATTR_DIR == 0)
                && !(fuf_flags & FUF_JUST_FILES != 0 && attr & RS_ATTR_DIR != 0)
                && ent_name(e) == name
            {
                de_bytes(res).copy_from_slice(e);
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `RedSeaFileRead` (FileSysRedSea.HC:207): the file's blocks in a new allocation with a
/// zero behind its bytes, or null. Not in the original: a size the drive cannot hold is
/// an error.
pub unsafe fn red_sea_file_read(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    filename: &[u8],
    size: &mut i64,
    attr: &mut i64,
) -> Result<*mut u8, Throw> {
    (*size, *attr) = (0, 0);
    // SAFETY: the drive is checked; the buffer has room for the blocks read into it.
    unsafe {
        if (*drv_chk(dv)?).fs_type as i64 != FSt_REDSEA {
            return Ok(null_mut());
        }
        let cur_dir_clus = name2dir_clus(cx, dv, cur_dir)?;
        let mut de = de_zero();
        if !red_sea_file_find(cx, dv, cur_dir_clus, filename, &mut de, FUF_JUST_FILES)? {
            return Ok(null_mut());
        }
        let blks = blk_cnt(de.size);
        if de.size < 0 || blks < 0 || blks > (*dv).size {
            return Err(Throw::Drv);
        }
        let buf = cx.calloc(((blks << BLK_SIZE_BITS) + 1) as usize)?;
        if let Err(e) = blk_read(cx, dv, buf, de.clus, blks) {
            free(buf);
            return Err(e);
        }
        *size = de.size;
        *attr = file_attr(name_of(&de.name), de.attr as i64);
        Ok(buf)
    }
}

/// `RedSeaCd` (FileSysRedSea.HC:236): is `name` a directory in the one at `cur_dir_clus`?
pub unsafe fn red_sea_cd(cx: &Ctx, name: &[u8], cur_dir_clus: i64) -> Result<bool, Throw> {
    // SAFETY: the drive is checked by `red_sea_file_find`.
    unsafe {
        let dv = drv_chk((*cx.fs).cur_dv)?;
        red_sea_file_find(cx, dv, cur_dir_clus, name, &mut de_zero(), FUF_JUST_DIRS)
    }
}

/// `RedSeaFreeClus` (FileSysRedSea.HC:248): marks `cnt` blocks from `c` free. Not in the
/// original: blocks outside the data area are an error.
pub unsafe fn red_sea_free_clus(cx: &Ctx, dv: *mut CDrv, c: i64, cnt: i64) -> Result<(), Throw> {
    // SAFETY: the caller supplies the locked drive.
    unsafe { release_after(cx, dv, c, cnt, || Ok(())) }
}

/// Reserve any needed queue node before publishing the deletion. The
/// callback only writes the directory block and cannot change the queue.
unsafe fn release_after(
    cx: &Ctx,
    dv: *mut CDrv,
    c: i64,
    cnt: i64,
    publish: impl FnOnce() -> Result<(), Throw>,
) -> Result<(), Throw> {
    // SAFETY: the caller supplies a live drive and Adam heap. The new
    // node belongs to free_run_with until linked into the queue.
    unsafe {
        free_run_with(cx, dv, c, cnt, publish, || {
            // The AD10 debug kernel fails one new node on Try Eve's C.
            #[cfg(all(debug_assertions, target_os = "uefi"))]
            if option_env!("KERNEL_JOURNAL_FAULT") == Some("files-ram")
                && (*(*dv).bd).r#type as i64 == BDT_RAM
                && (*(*dv).bd).first_drv_let == b'C'
            {
                use core::sync::atomic::{AtomicBool, Ordering};
                static ARMED: AtomicBool = AtomicBool::new(true);
                if ARMED.swap(false, Ordering::Relaxed) {
                    return Err(Throw::OutMem);
                }
            }
            cx.amalloc(size_of::<CFreeLst>() as i64).map(|p| p.cast())
        })
    }
}

unsafe fn free_run_with(
    cx: &Ctx,
    dv: *mut CDrv,
    c: i64,
    cnt: i64,
    publish: impl FnOnce() -> Result<(), Throw>,
    allocate: impl FnOnce() -> Result<*mut CFreeLst, Throw>,
) -> Result<(), Throw> {
    // SAFETY: the drive is checked; the free list is well formed.
    unsafe {
        if c == 0 || (*drv_chk(dv)?).fs_type as i64 != FSt_REDSEA || cnt == 0 {
            return publish();
        }
        let end = c.checked_add(cnt).ok_or(Throw::Drv)?;
        if cnt < 0
            || cnt > 0 && (c < (*dv).data_area || end > (*dv).drv_offset.wrapping_add((*dv).size))
        {
            return Err(Throw::Drv);
        }
        if (*dv).next_free.is_null() {
            red_sea_free_lst_build(cx, dv)?;
        }
        // Keep the first adjacent run in queue order. RAM has no journal:
        // a fresh node must be available before changing even one bit.
        let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
        let mut tmpf = (*dv).next_free;
        while tmpf != head && (*tmpf).start + (*tmpf).size != c && end != (*tmpf).start {
            tmpf = (*tmpf).next;
        }
        let fresh = tmpf == head;
        if fresh {
            tmpf = allocate()?;
        }
        let update = || {
            publish()?;
            for block in c..end {
                let bit = drv_fat_blk_set(cx, dv, block)?;
                lbtr((*dv).cur_fat_blk, bit);
                (*dv).fat_blk_dirty |= 1;
            }
            drv_fat_blk_clean(cx, dv)
        };
        if let Err(e) = update() {
            if fresh {
                free(tmpf.cast());
            }
            return Err(e);
        }
        if fresh {
            (*tmpf).start = c;
            (*tmpf).size = cnt;
            que_ins(tmpf, (*dv).last_free);
        } else {
            (*tmpf).start = c.min((*tmpf).start);
            (*tmpf).size += cnt;
        }
        Ok(())
    }
}

#[test]
fn failed_bitmap_read_keeps_directory_owned() {
    check_failed_free(false);
}

#[test]
fn failed_node_allocation_keeps_ram_directory_owned() {
    check_failed_free(true);
}

#[cfg(test)]
fn check_failed_free(fail_node: bool) {
    let mut disk = [[0u8; BLK]; 6];
    let first = if fail_node { 4 } else { 3 };
    disk[1][0] = (1 << (first - 1)) - 1;
    disk[2][..CDIR].copy_from_slice(&ent(RS_ATTR_DIR, b"dir", 2, BLK_SIZE, 0));
    let original = disk[2];
    let mut bytes = [0u8; BLK];
    let mut bounds = [Bound::NONE; DRVS_NUM as usize];
    // SAFETY: the C records contain only integers and pointers. All storage
    // stays live, and the single queue node is neither allocated nor removed.
    unsafe {
        let mut drive: CDrv = core::mem::zeroed();
        let mut device: CBlkDev = core::mem::zeroed();
        let mut globals: CBlkDevGlbls = core::mem::zeroed();
        let mut run: CFreeLst = core::mem::zeroed();
        let dv = &raw mut drive;
        let bd = &raw mut device;
        globals.drvs = dv;
        globals.let_to_drv[0] = dv;
        bounds[0] = Bound {
            bd,
            start: 0,
            end: 6,
            read_only: false,
        };
        let cx = Ctx {
            fs: null_mut(),
            adam: null_mut(),
            blkdev: &raw mut globals,
            now: || 0,
            bounds: &raw mut bounds,
            hw: Some(|_, _, _, _, _| Err(Throw::BlkDev)),
        };
        (*bd).first_drv_let = b'A';
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        (*bd).flags = BDF_INITIALIZED as u32;
        (*bd).max_blk = 5;
        (*bd).r#type = BDT_ATA as u32;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        (*dv).bd = bd;
        (*dv).size = 6;
        (*dv).fs_type = FSt_REDSEA as u16;
        (*dv).data_area = 1;
        (*dv).fat1 = 1;
        (*dv).cur_fat_blk = bytes.as_mut_ptr().cast();
        (*dv).cur_fat_blk_num = -1;
        let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
        que_init(head);
        run.start = first;
        run.size = 6 - first;
        que_ins(&raw mut run, head);
        if !fail_node {
            assert_eq!(red_sea_free_clus(&cx, dv, 2, 1), Err(Throw::BlkDev));
        }
        (*bd).r#type = BDT_RAM as u32;
        (*bd).RAM_dsk = disk.as_mut_ptr().cast();
        if fail_node {
            let before = disk;
            assert_eq!(
                free_run_with(
                    &cx,
                    dv,
                    2,
                    1,
                    || panic!("published before reservation"),
                    || Err(Throw::OutMem)
                ),
                Err(Throw::OutMem)
            );
            assert_eq!(disk, before);
        }
        assert_eq!((run.start, run.size), (first, 6 - first));
        let block = red_sea_alloc_clus(&cx, dv, 1).unwrap();
        assert_eq!(block, first);
        assert_eq!(blk_write(&cx, dv, [42; BLK].as_ptr(), block, 1), Ok(true));
        assert_eq!(disk[1][0], (1 << first) - 1);
        assert_eq!(disk[2], original);
        assert_eq!(disk[first as usize], [42; BLK]);
    }
}

/// `RedSeaAllocClus` (FileSysRedSea.HC:300): `cnt` blocks in a row from the smallest free
/// run that holds them.
pub unsafe fn red_sea_alloc_clus(cx: &Ctx, dv: *mut CDrv, cnt: i64) -> Result<i64, Throw> {
    if cnt <= 0 {
        return Err(Throw::Drv);
    }
    // SAFETY: the free list is well formed.
    unsafe {
        if (*dv).next_free.is_null() {
            red_sea_free_lst_build(cx, dv)?;
        }
        let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
        let (mut tmpf, mut best_free, mut best_size) =
            ((*dv).next_free, null_mut::<CFreeLst>(), i64::MAX);
        while tmpf != head {
            if (*tmpf).size >= cnt && (*tmpf).size < best_size {
                best_free = tmpf;
                best_size = (*tmpf).size;
                if best_size == cnt {
                    break;
                }
            }
            tmpf = (*tmpf).next;
        }
        if best_free.is_null() {
            return Err(Throw::Drv);
        }
        let first = (*best_free).start;
        for i in 0..cnt {
            let bit = drv_fat_blk_set(cx, dv, first + i)?;
            lbts((*dv).cur_fat_blk, bit);
            (*dv).fat_blk_dirty |= 1;
        }
        drv_fat_blk_clean(cx, dv)?;
        (*best_free).size -= cnt;
        if (*best_free).size != 0 {
            (*best_free).start += cnt;
        } else {
            que_rem(best_free);
            free(best_free.cast());
        }
        Ok(first)
    }
}

/// Not in the original: the longest run of free blocks on the RedSea drive `drv_let`, the
/// largest file `red_sea_file_write` can place, since it allocates contiguously. The modern
/// file service (AD7) checks it first, so a full drive fails before anything is written.
pub unsafe fn red_sea_free_run(cx: &Ctx, drv_let: u8) -> Result<i64, Throw> {
    // SAFETY: the caller's.
    unsafe { red_sea_free(cx, drv_let) }.map(|f| f.0)
}

/// Not in the original: the longest run of free blocks, all free blocks and all blocks of the
/// RedSea drive `drv_let` (GUI26's totals report the last two).
pub unsafe fn red_sea_free(cx: &Ctx, drv_let: u8) -> Result<(i64, i64, i64), Throw> {
    // SAFETY: the drive is checked; the free list is well formed, as in `red_sea_alloc_clus`.
    unsafe {
        let dv = drv_chk(let2drv(cx, drv_let)?)?;
        if (*dv).fs_type as i64 != FSt_REDSEA {
            return Err(Throw::Drv);
        }
        if (*dv).next_free.is_null() {
            red_sea_free_lst_build(cx, dv)?;
        }
        let head = (&raw mut (*dv).next_free).cast::<CFreeLst>();
        let (mut tmpf, mut best, mut all) = ((*dv).next_free, 0, 0);
        while tmpf != head {
            best = best.max((*tmpf).size);
            all = i64::saturating_add(all, (*tmpf).size); // a corrupt bitmap may hold any size
            tmpf = (*tmpf).next;
        }
        Ok((best, all, (*dv).size))
    }
}

/// A file or directory replacement frees its old run before taking the new one.
#[derive(Default, Clone)]
struct Replacement {
    old: WorkspaceRun,
    blocks: i64,
}

impl Replacement {
    /// An unaligned run can cross a bitmap boundary even for two blocks.
    fn bitmap_writes(&self) -> usize {
        let touched = |n: i64| {
            if n == 0 {
                0
            } else {
                1 + ((n - 1) as usize).div_ceil(BLK_BITS as usize)
            }
        };
        touched(self.old.end - self.old.start) + touched(self.blocks)
    }

    /// Mirror FreeClus (join the first neighbour only) and AllocClus (first
    /// smallest fit, consume from the front). Queue order matters on ties.
    fn place(&self, runs: &mut Vec<WorkspaceRun>) -> Option<WorkspaceRun> {
        if !self.old.is_empty() {
            if let Some(r) = runs
                .iter_mut()
                .find(|r| r.end == self.old.start || r.start == self.old.end)
            {
                r.start = r.start.min(self.old.start);
                r.end = r.end.max(self.old.end);
            } else {
                runs.push(self.old.clone());
            }
        }
        if self.blocks == 0 {
            return Some(0..0);
        }
        let (i, r) = runs
            .iter_mut()
            .enumerate()
            .filter(|(_, r)| r.end - r.start >= self.blocks)
            .min_by_key(|(_, r)| r.end - r.start)?;
        let first = r.start;
        r.start += self.blocks;
        if r.is_empty() {
            runs.remove(i);
        }
        Some(first..first + self.blocks)
    }
}

fn delete_match(e: &[u8], mask: &[u8], flags: i64, directories: bool) -> bool {
    let attr = ent_attr(e);
    attr & RS_ATTR_DELETED == 0
        && e[NAME] != b'.'
        && (directories || attr & RS_ATTR_DIR == 0)
        && files_find_match(ent_name(e), mask, flags)
}

/// Overwriting the first terminator must not expose stale directory bytes.
/// A final slot gets its successor from the zero-filled block in DirGrow.
fn append_slot(buf: &mut [u8], i: usize) -> Result<&mut [u8; CDIR], Throw> {
    let slots = buf.as_chunks_mut::<CDIR>().0;
    if let Some(next) = slots.get(i + 1)
        && next[NAME] != 0
    {
        return Err(Throw::Drv);
    }
    slots
        .get_mut(i)
        .filter(|slot| slot[NAME] == 0)
        .ok_or(Throw::Drv)
}

/// Scratch copy of a destination or ancestor, never written to the device.
/// A created or relocated directory is already charged in full by its allocation.
struct WriteDir {
    clus: i64,
    buf: Vec<u8>,
    allocation: Option<usize>,
}

impl WriteDir {
    fn checked(
        clus: i64,
        buf: Vec<u8>,
        data: i64,
        end: i64,
        ranges: &mut WorkspaceRanges,
    ) -> Result<Self, Throw> {
        if buf.len() < BLK
            || clus <= data
            || ent_i64(&buf, CLUS) != clus
            || ent_i64(&buf, SIZE) != buf.len() as i64
            || ent_attr(&buf) & (RS_ATTR_DIR | RS_ATTR_DELETED) != RS_ATTR_DIR
            || ent_name(&buf[CDIR..]) != b".."
            || ent_attr(&buf[CDIR..]) & (RS_ATTR_DIR | RS_ATTR_DELETED) != RS_ATTR_DIR
            || entries(&buf).count() < 2
        {
            return Err(Throw::Drv);
        }
        // Keep unrelated compatibility names and attributes. The shared
        // scanner rejects duplicates, unterminated lists and aliased runs.
        let scan =
            workspace_slots(&buf, buf.len() / CDIR, data, end, Some(b""), &[]).ok_or(Throw::Drv)?;
        if !ranges.directory(clus, &scan.entries) {
            return Err(Throw::Drv);
        }
        Ok(Self {
            clus,
            buf,
            allocation: None,
        })
    }

    fn touch(&self, slot: usize, homes: &mut Vec<WorkspaceRun>) {
        if self.allocation.is_none() {
            let block = self.clus + (slot * CDIR / BLK) as i64;
            homes.push(block..block + 1);
        }
    }

    /// FileWrite deletes before insertion. DirGrow's parent update instead
    /// stops at the existing directory entry, even after filling a hole.
    fn insert(
        &mut self,
        name: &[u8],
        directory: bool,
        parent_update: bool,
        plan: &mut WritePlan,
    ) -> Result<bool, Throw> {
        let mut hole = None;
        let mut found = None;
        let mut used = 0;
        for (i, e) in entries(&self.buf).enumerate().skip(2) {
            used = i + 1;
            if ent_attr(e) & RS_ATTR_DELETED != 0 {
                hole.get_or_insert(i);
            } else if ent_name(e) == name || delete_match(e, name, 0, false) {
                if found.is_some()
                    || ent_name(e) != name
                    || parent_update != (ent_attr(e) & RS_ATTR_DIR != 0)
                    || !parent_update && (directory || !delete_match(e, name, 0, false))
                {
                    return Err(Throw::Drv);
                }
                found = Some(i);
            }
        }
        let used = used.max(2);
        if used >= self.buf.len() / CDIR || parent_update && found.is_none() {
            return Err(Throw::Drv);
        }
        let mut old = 0..0;
        if let Some(i) = found {
            self.touch(i, &mut plan.homes);
            let e = self
                .buf
                .as_chunks_mut::<CDIR>()
                .0
                .get_mut(i)
                .ok_or(Throw::Drv)?;
            if !parent_update {
                let start = ent_i64(e, CLUS);
                old = start
                    ..start
                        .checked_add(blk_cnt(ent_i64(e, SIZE)))
                        .ok_or(Throw::Drv)?;
            }
            e[1] |= (RS_ATTR_DELETED >> 8) as u8;
        }
        let at = hole.into_iter().chain(found).min().unwrap_or(used);
        if at < used {
            self.touch(at, &mut plan.homes);
        }
        let slot = if at == used {
            append_slot(&mut self.buf, at)?
        } else {
            self.buf
                .as_chunks_mut::<CDIR>()
                .0
                .get_mut(at)
                .ok_or(Throw::Drv)?
        };
        slot.copy_from_slice(&ent(
            if directory { RS_ATTR_DIR } else { 0 },
            name,
            INVALID_CLUS,
            0,
            0,
        ));
        if parent_update {
            return Ok(false);
        }
        plan.steps.last_mut().ok_or(Throw::Drv)?.old = old;
        if (used + 1) * CDIR < self.buf.len() {
            self.touch(used, &mut plan.homes);
            return Ok(false);
        }
        let n = (self.buf.len() / BLK) as i64;
        plan.steps.push(Replacement {
            old: self.clus..self.clus + n,
            blocks: n + 1,
        });
        if let Some(previous) = self.allocation {
            plan.created_growth = Some((plan.steps.len() - 1, previous));
        }
        self.allocation = Some(plan.steps.len() - 1);
        self.buf.try_reserve_exact(BLK).map_err(|_| Throw::OutMem)?;
        self.buf.resize(self.buf.len() + BLK, 0);
        Ok(true)
    }
}

#[derive(Default)]
struct WritePlan {
    steps: Vec<Replacement>,
    homes: Vec<WorkspaceRun>,
    // Only a newly created Files can grow again within eight writes.
    created_growth: Option<(usize, usize)>,
    created: bool,
}

fn distinct_blocks(mut homes: Vec<WorkspaceRun>) -> usize {
    homes.sort_unstable_by_key(|r| r.start);
    let mut end = 0;
    let mut count = 0;
    for r in homes {
        count += (r.end - r.start.max(end)).max(0) as usize;
        end = end.max(r.end);
    }
    count
}

impl WritePlan {
    fn insert(
        &mut self,
        dirs: &mut alloc::collections::BTreeMap<Vec<u8>, WriteDir>,
        path: &[u8],
        directory: bool,
        blocks: i64,
    ) -> Result<(), Throw> {
        let at = path.iter().rposition(|&b| b == b'/').ok_or(Throw::Drv)?;
        let dir = &path[..at];
        self.steps.push(Replacement { old: 0..0, blocks });
        if dirs
            .get_mut(dir)
            .ok_or(Throw::Drv)?
            .insert(&path[at + 1..], directory, false, self)?
        {
            if let Some(i) = dir.iter().rposition(|&b| b == b'/') {
                dirs.get_mut(&dir[..i]).ok_or(Throw::Drv)?.insert(
                    &dir[i + 1..],
                    true,
                    true,
                    self,
                )?;
            } else {
                // Only implicit creation can grow the root.
                self.homes.push(0..1);
            }
        }
        Ok(())
    }

    fn simulate(
        mut self,
        mut runs: Vec<WorkspaceRun>,
        data: i64,
        fat: i64,
    ) -> Result<usize, Throw> {
        runs.try_reserve(self.steps.len())
            .map_err(|_| Throw::OutMem)?;
        let mut created = 0..0;
        for (i, step) in self.steps.iter_mut().enumerate() {
            if self.created_growth.is_some_and(|(growth, _)| i == growth) {
                step.old = created.clone();
            }
            let new = step.place(&mut runs).ok_or(Throw::Drv)?;
            if self.created_growth.is_some_and(|(_, first)| i == first) {
                created = new.clone();
            }
            for r in [&step.old, &new] {
                if !r.is_empty() {
                    self.homes.push(
                        fat + (r.start - data) / BLK_BITS..fat + (r.end - 1 - data) / BLK_BITS + 1,
                    );
                }
            }
            self.homes.push(new);
        }
        Ok(distinct_blocks(self.homes))
    }
}

/// Check a call 60 comparison run without planning any allocation or reservation.
/// # Safety
/// The caller resolved this absolute service path and run on C under the
/// same uninterrupted disk lock and keeps it through the comparison.
pub unsafe fn red_sea_validate_extent(cx: &Ctx, path: &[u8], run: Run) -> Result<(), Throw> {
    // SAFETY: the caller supplies one validated path and its locked lookup.
    unsafe { write_plan(cx, &[(path, &[])], false, Some(run)).map(|_| ()) }
}

/// Calls 40 and 60. A failed coarse reservation may retry with distinct home blocks.
/// # Safety
/// Hold C locked from validation through the last write. Paths are the
/// distinct validated absolute C paths of one app::files request.
pub unsafe fn red_sea_write_plan(
    cx: &Ctx,
    files: &[crate::app::File<'_>],
    exact: bool,
) -> Result<usize, Throw> {
    // SAFETY: the caller holds C and checked each path.
    unsafe { write_plan(cx, files, exact, None) }
}

unsafe fn write_plan(
    cx: &Ctx,
    files: &[crate::app::File<'_>],
    exact: bool,
    comparison: Option<Run>,
) -> Result<usize, Throw> {
    let mut plan = WritePlan::default();
    let mut dirs = alloc::collections::BTreeMap::<Vec<u8>, WriteDir>::new();
    let mut ranges = WorkspaceRanges::default();
    // SAFETY: red_sea_free checks C and initializes its queue. Only owned
    // copies change. No pointer into the queue survives a disk call.
    unsafe {
        let (largest, _, sectors) = red_sea_free(cx, b'C')?;
        let dv = let2drv(cx, b'C')?;
        let data = (*dv).data_area;
        let end = (*dv).drv_offset.checked_add(sectors).ok_or(Throw::Drv)?;
        // Load ancestors before modelling any moves. Their directory entries
        // claim each child run, including branches shared by several paths.
        for &(path, _) in files {
            let p = &path[2..];
            for (at, _) in p.iter().enumerate().filter(|(_, b)| **b == b'/') {
                let dir = &p[..at];
                if dirs.contains_key(dir) {
                    continue;
                }
                let (clus, expected) = if let Some(i) = dir.iter().rposition(|&b| b == b'/') {
                    let parent = dirs.get(&dir[..i]).ok_or(Throw::Drv)?;
                    let name = &dir[i + 1..];
                    let entry = entries(&parent.buf)
                        .skip(2)
                        .find(|e| ent_attr(e) & RS_ATTR_DELETED == 0 && ent_name(e) == name);
                    let Some(e) = entry else {
                        if comparison.is_some() || !matches!(dir, b"/Modern" | b"/Modern/Files") {
                            return Err(Throw::Drv);
                        }
                        let allocation = plan.steps.len();
                        plan.insert(&mut dirs, dir, true, 1)?;
                        plan.created = true;
                        let mut buf = zeroed(BLK)?;
                        buf[..CDIR].copy_from_slice(&ent(RS_ATTR_DIR, name, 0, BLK_SIZE, 0));
                        buf[CDIR..2 * CDIR].copy_from_slice(&ent(RS_ATTR_DIR, b"..", 0, 0, 0));
                        dirs.insert(
                            dir.to_vec(),
                            WriteDir {
                                clus: 0,
                                buf,
                                allocation: Some(allocation),
                            },
                        );
                        continue;
                    };
                    if ent_attr(e) & RS_ATTR_DIR == 0 {
                        return Err(Throw::Drv);
                    }
                    (ent_i64(e, CLUS), Some(ent_i64(e, SIZE)))
                } else {
                    ((*dv).root_clus, None)
                };
                let buf = dir_read(cx, dv, clus)?;
                let stop = clus
                    .checked_add((buf.len() / BLK) as i64)
                    .ok_or(Throw::Drv)?;
                if stop > end
                    || expected.is_some_and(|size| size != buf.len() as i64)
                    || expected.is_none() && !ranges.claim(clus..stop, 0, 0)
                {
                    return Err(Throw::Drv);
                }
                dirs.insert(
                    dir.to_vec(),
                    WriteDir::checked(clus, buf, data, end, &mut ranges)?,
                );
            }
        }
        for &(path, bytes) in files {
            if let Some(run) = comparison {
                // Bind the resolved extent to the checked directory entry. Leave
                // the plan empty, but still check every claim against free space.
                let p = &path[2..];
                let split = p.iter().rposition(|&b| b == b'/').ok_or(Throw::Drv)?;
                let dir = dirs.get(&p[..split]).ok_or(Throw::Drv)?;
                if !entries(&dir.buf).skip(2).any(|e| {
                    ent_attr(e) & (RS_ATTR_DIR | RS_ATTR_DELETED) == 0
                        && ent_name(e) == &p[split + 1..]
                        && ent_i64(e, CLUS) == run.blk
                        && ent_i64(e, SIZE) == run.size
                }) {
                    return Err(Throw::Drv);
                }
                continue;
            }
            plan.insert(
                &mut dirs,
                &path[2..],
                false,
                bytes.len().div_ceil(BLK) as i64,
            )?;
        }
        let total = plan.steps.iter().map(|r| r.blocks as usize).sum::<usize>();
        if total > largest as usize && plan.created {
            return Err(Throw::Drv);
        }
        // Check all initial ownership before simulating any releases, even
        // when a single run would cover every allocation in any order.
        let simulate = exact || total > largest as usize;
        let runs = ranges.free_runs(dv, data, end, simulate)?;
        if !simulate {
            let bitmap = plan
                .steps
                .iter()
                .map(Replacement::bitmap_writes)
                .sum::<usize>();
            return Ok(total + plan.homes.len() + bitmap);
        }
        plan.simulate(runs, data, (*dv).fat1)
    }
}

#[test]
fn write_plan_best_fit_and_first_neighbour() {
    let data = Replacement {
        old: 0..0,
        blocks: 2,
    };
    let grow = Replacement {
        old: 30..31,
        blocks: 2,
    };
    let mut runs = alloc::vec![50..52, 10..11, 12..13];
    assert_eq!(data.place(&mut runs), Some(50..52));
    assert!(grow.place(&mut runs).is_none()); // three singles, no pair
    let mut runs = alloc::vec![29..30, 10..12, 31..32];
    assert_eq!(data.place(&mut runs), Some(10..12));
    assert_eq!(grow.place(&mut runs), Some(29..31));
    assert_eq!(runs.len(), 1); // never joins both neighbours
    assert_eq!(runs[0], 31..32);
    let mut runs = alloc::vec![29..31, 10..12, 15..18];
    assert_eq!(data.place(&mut runs), Some(29..31));
    assert_eq!(runs, [10..12, 15..18]);
    assert_eq!(data.bitmap_writes(), 2);
}

#[cfg(test)]
fn write_fixture() -> Vec<u8> {
    let mut buf = alloc::vec![0; BLK];
    buf[..CDIR].copy_from_slice(&ent(RS_ATTR_DIR, b"dir", 40, BLK_SIZE, 0));
    buf[CDIR..2 * CDIR].copy_from_slice(&ent(RS_ATTR_DIR, b"..", 20, 0, 0));
    for (i, slot) in buf
        .as_chunks_mut::<CDIR>()
        .0
        .iter_mut()
        .take(6)
        .enumerate()
        .skip(2)
    {
        slot.copy_from_slice(&ent(0, &[b'a' + i as u8], 100 + i as i64, 1, 0));
    }
    buf
}

#[test]
fn live_writers_reject_stale_append_before_allocating() {
    use crate::mem::{blk_pool_init, heap_ctrl_init};
    const PAGES: usize = 80_000;
    let mut ram = alloc::vec![0u64; PAGES * 64];
    let mut bounds = [Bound::NONE; DRVS_NUM as usize];
    // SAFETY: all C records contain integers and pointers. The task, tables,
    // heap and 32 MiB RAM drive live for the test. No hardware is attached.
    unsafe {
        let mut task: CTask = core::mem::zeroed();
        let mut heap: CHeapCtrl = core::mem::zeroed();
        let mut globals: CBlkDevGlbls = core::mem::zeroed();
        let mut devices: [CBlkDev; BLKDEVS_NUM as usize] = core::mem::zeroed();
        let mut drives: [CDrv; DRVS_NUM as usize] = core::mem::zeroed();
        globals.blkdevs = devices.as_mut_ptr();
        globals.drvs = drives.as_mut_ptr();
        for i in 0..DRVS_NUM as usize {
            globals.let_to_drv[i] = globals.drvs.add(i);
        }
        blk_pool_init(ram.as_mut_ptr().cast(), PAGES as i64);
        heap_ctrl_init(&raw mut heap, &raw mut task, ram.as_mut_ptr().cast());
        task.data_heap = &raw mut heap;
        let cx = Ctx {
            fs: &raw mut task,
            adam: &raw mut task,
            blkdev: &raw mut globals,
            now: || 1,
            bounds: &raw mut bounds,
            hw: None,
        };
        live_drive(&cx).unwrap();
        drv(&cx, b'C').unwrap();
        let dv = let2drv(&cx, b'C').unwrap();
        let src = b"C:/Saved";
        let dst = b"C:/New";
        file_write(&cx, src, b"kept", 0, 0).unwrap();
        let root = (*dv).root_clus;
        let mut dir = dir_read(&cx, dv, root).unwrap();
        // The terminator is in slot 3. Neither writer may expose slot 4.
        dir[4 * CDIR + NAME] = b'x';
        blk_write(&cx, dv, dir.as_ptr(), root, 1).unwrap();
        let before = red_sea_free(&cx, b'C').unwrap();
        assert_eq!(file_write(&cx, dst, b"payload", 0, 0), Err(Throw::Drv));
        assert_eq!(copy_single(&cx, src, dst), Err(Throw::Drv));
        assert_eq!(dir_read(&cx, dv, root).unwrap(), dir);
        assert_eq!(red_sea_free(&cx, b'C').unwrap(), before);
        red_sea_free_free_lst(dv);
        assert_eq!(red_sea_free(&cx, b'C').unwrap(), before);
        let mut bytes = [0; 4];
        assert!(file_read_at(&cx, src, 0, &mut bytes).unwrap().is_some());
        assert_eq!(&bytes, b"kept");
        assert!(file_read_at(&cx, dst, 0, &mut bytes).unwrap().is_none());
        let f = fopen(&cx, src, b"w+", 0).unwrap();
        assert!(!f.is_null());
        fclose(&cx, f).unwrap();
        // Replacing a live entry does not advance the terminator.
        file_write(&cx, src, b"next", 0, 0).unwrap();
        dir = dir_read(&cx, dv, root).unwrap();
        dir[4 * CDIR + NAME] = 0;
        blk_write(&cx, dv, dir.as_ptr(), root, 1).unwrap();
        assert_eq!(copy_single(&cx, src, dst), Ok(true));
        assert!(file_read_at(&cx, dst, 0, &mut bytes).unwrap().is_some());
        assert_eq!(&bytes, b"next");
    }
}

#[test]
fn free_runs_reject_a_run_overlapping_a_claim() {
    let mut ranges = WorkspaceRanges::default();
    assert!(ranges.claim(50..52, 20, 0));
    // SAFETY: the zeroed drive serves only as the queue head. Both nodes
    // outlive every traversal and are not moved after insertion.
    unsafe {
        let mut dv: CDrv = core::mem::zeroed();
        let dv = &raw mut dv;
        let (mut a, mut b): (CFreeLst, CFreeLst) = (core::mem::zeroed(), core::mem::zeroed());
        (a.start, a.size, b.start, b.size) = (40, 10, 52, 8);
        let b = &raw mut b;
        que_init(&raw mut (*dv).next_free);
        que_ins(&raw mut a, (*dv).last_free);
        que_ins(b, (*dv).last_free);
        // Runs touching the claim on either side are free.
        assert_eq!(
            ranges.free_runs(dv, 10, 100, true),
            Ok(alloc::vec![40..50, 52..60])
        );
        (*b).start = 51;
        assert_eq!(ranges.free_runs(dv, 10, 100, false), Err(Throw::Drv));
        (*b).start = 49;
        assert_eq!(ranges.free_runs(dv, 10, 100, true), Err(Throw::Drv));
    }
}

#[test]
fn write_plan_rejects_free_claims_before_releasing_replacements() {
    let mut ranges = WorkspaceRanges::default();
    assert!(ranges.claim(40..41, 20, 0));
    let mut dir = WriteDir::checked(40, write_fixture(), 10, 500, &mut ranges).unwrap();
    // Directory, replacement target and adjacent retained file.
    for (start, end) in [(39, 41), (102, 103), (103, 104), (101, 108)] {
        assert!(!ranges.allows_free(start, end));
    }
    assert!(ranges.allows_free(41, 102));
    assert!(ranges.allows_free(106, 110));
    let mut plan = WritePlan::default();
    plan.steps.push(Replacement {
        old: 0..0,
        blocks: 2,
    });
    assert_eq!(dir.insert(b"c", false, false, &mut plan), Ok(false));
    // Only the validated release of c joins block 101 to make a pair.
    assert_eq!(plan.simulate(alloc::vec![101..102, 106..107], 10, 1), Ok(4));
}

#[test]
fn write_plan_checks_successor_before_overwriting_terminator() {
    let mut buf = write_fixture();
    buf[7 * CDIR..].copy_from_slice(&ent(0, b"stale", 110, 1, 0));
    let mut dir =
        WriteDir::checked(40, buf.clone(), 10, 500, &mut WorkspaceRanges::default()).unwrap();
    let mut plan = WritePlan::default();
    plan.steps.push(Replacement::default());
    assert_eq!(dir.insert(b"x", false, false, &mut plan), Err(Throw::Drv));
    assert_eq!(dir.buf, buf);
    dir.buf[6 * CDIR..7 * CDIR].copy_from_slice(&ent(0, b"other", 111, 1, 0));
    assert_eq!(dir.insert(b"y", false, false, &mut plan), Err(Throw::Drv));
    assert!(append_slot(&mut dir.buf, BLK / CDIR).is_err());
}

#[test]
fn write_plan_tracks_slots_in_request_order() {
    let mut buf = write_fixture();
    let scan = |buf: &[u8]| {
        let mut dir =
            WriteDir::checked(40, buf.to_vec(), 10, 500, &mut WorkspaceRanges::default()).unwrap();
        let mut plan = WritePlan::default();
        let grows = [b"c", b"x", b"y"].map(|name| {
            plan.steps.push(Replacement::default());
            dir.insert(name, false, false, &mut plan).unwrap()
        });
        assert_eq!(plan.steps[0].old, 102..103);
        grows
    };
    assert_eq!(scan(&buf), [false, false, true]);
    buf[4 * CDIR + 1] |= (RS_ATTR_DELETED >> 8) as u8;
    assert_eq!(scan(&buf), [false; 3]);
    buf[6 * CDIR..7 * CDIR].copy_from_slice(&ent(0, b"g", 106, 1, 0));
    assert_eq!(scan(&buf), [true, false, false]);
}

#[test]
fn write_plan_rejects_ambiguous_ownership_before_admission() {
    let check = |buf| {
        let mut ranges = WorkspaceRanges::default();
        assert!(ranges.claim(40..41, 20, 0));
        assert!(ranges.claim(60..62, 20, 1));
        WriteDir::checked(40, buf, 10, 500, &mut ranges)
    };
    let mut dir = check(write_fixture()).unwrap();
    let mut plan = WritePlan::default();
    plan.steps.push(Replacement {
        old: 0..0,
        blocks: 77,
    });
    assert_eq!(dir.insert(b"c", false, false, &mut plan), Ok(false));
    assert_eq!(
        plan.simulate(alloc::vec![200..300, 400..405], 10, 1),
        Ok(79)
    );
    for (name, start) in [(b"c", 110), (b"x", 102), (b"x", 40), (b"x", 61)] {
        let mut buf = write_fixture();
        buf[6 * CDIR..7 * CDIR].copy_from_slice(&ent(0, name, start, 1, 0));
        assert!(matches!(check(buf), Err(Throw::Drv)));
    }
    let mut buf = write_fixture();
    buf[6 * CDIR..7 * CDIR].copy_from_slice(&ent(RS_ATTR_DELETED, b"c", 102, 1, 0));
    assert!(check(buf).is_ok());
}

/// `RedSeaDirNew` (FileSysRedSea.HC:350): writes `tmpde` into the directory `cur_dir`,
/// over an entry of the same name, into a deleted slot or at the end. A full directory
/// moves to a run one block longer. Always false, as in the original.
pub unsafe fn red_sea_dir_new(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    tmpde: *mut CDirEntry,
    free_old_chain: bool,
) -> Result<bool, Throw> {
    // SAFETY: `tmpde` is a `CDirEntry`; buffers written are whole blocks.
    unsafe {
        (*tmpde).attr |= RS_ATTR_CONTIGUOUS as u16;
        let new = *de_bytes(tmpde).first_chunk::<CDIR>().ok_or(Throw::Drv)?;
        let cur_dir_clus = name2dir_clus(cx, dv, cur_dir)?;
        let mut buf = dir_read(cx, dv, cur_dir_clus)?;
        if buf.is_empty() {
            return Err(Throw::Drv);
        }
        let mut written = false;
        // The first entry is the directory itself. A directory without an empty entry is
        // damaged; the original searches on behind its buffer.
        for i in 1..=buf.len() / CDIR {
            let e = buf.get_mut(i * CDIR..(i + 1) * CDIR).ok_or(Throw::Drv)?;
            if e[NAME] == 0 {
                if !written {
                    append_slot(&mut buf, i)?.copy_from_slice(&new);
                }
                if (i + 2) * CDIR <= buf.len() {
                    dir_write(cx, dv, &buf, cur_dir_clus, i)?;
                } else {
                    dir_grow(cx, dv, cur_dir, cur_dir_clus, buf)?;
                }
                break;
            } else if ent_attr(e) & RS_ATTR_DELETED != 0 {
                if !written {
                    e.copy_from_slice(&new);
                    dir_write(cx, dv, &buf, cur_dir_clus, i)?;
                    written = true;
                }
            } else if ent_name(e) == ent_name(&new) {
                if free_old_chain {
                    red_sea_free_clus(cx, dv, ent_i64(e, CLUS), blk_cnt(ent_i64(e, SIZE)))?;
                }
                let e = &mut buf[i * CDIR..(i + 1) * CDIR];
                if written {
                    e[1] |= (RS_ATTR_DELETED >> 8) as u8;
                } else {
                    e.copy_from_slice(&new);
                }
                dir_write(cx, dv, &buf, cur_dir_clus, i)?;
                break;
            }
        }
    }
    Ok(false)
}

/// The end of `RedSeaDirNew` for a full directory (FileSysRedSea.HC:379-414): moves it to
/// a run one block longer and points the boot block or the parent directory at it. The
/// `..` entries of its subdirectories keep the old block, as in the original.
unsafe fn dir_grow(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    cur_dir_clus: i64,
    mut buf: Vec<u8>,
) -> Result<(), Throw> {
    // SAFETY: buffers written are whole blocks.
    unsafe {
        let blks = (buf.len() / BLK) as i64;
        red_sea_free_clus(cx, dv, cur_dir_clus, blks)?;
        let c = clus_alloc(cx, dv, 0, blks + 1, true)?;
        buf.try_reserve_exact(BLK).map_err(|_| Throw::OutMem)?;
        buf.resize(buf.len() + BLK, 0);
        ent_set(&mut buf, SIZE, (blks + 1) << BLK_SIZE_BITS);
        ent_set(&mut buf, CLUS, c);
        blk_write(cx, dv, buf.as_ptr(), c, blks + 1)?;
        if cur_dir_clus == (*dv).root_clus {
            let mut br = boot_read(cx, dv)?;
            br.root_clus = c;
            blk_write(cx, dv, (&raw const br).cast(), (*dv).drv_offset, 1)?;
            (*dv).root_clus = c;
        } else {
            let mut parent_dir = cur_dir.to_vec();
            let tmp = crate::str::str_last_rem(&mut parent_dir, b"/");
            if parent_dir.is_empty() {
                parent_dir.push(b'/');
            }
            let mut de2 = de_zero();
            let parent_clus = name2dir_clus(cx, dv, &parent_dir)?;
            if !red_sea_file_find(cx, dv, parent_clus, &tmp, &mut de2, FUF_JUST_DIRS)? {
                return Err(Throw::Drv);
            }
            de2.clus = c;
            de2.size = (blks + 1) << BLK_SIZE_BITS;
            red_sea_dir_new(cx, dv, &parent_dir, &mut de2, false)?;
        }
    }
    Ok(())
}

/// `RedSeaFilesDel` (FileSysRedSea.HC:456): deletes the entries of `cur_dir` that match
/// the mask and frees their blocks; returns the number of files. A name that starts with
/// a dot is never deleted. The `print_msg` argument is left out with the messages.
pub unsafe fn red_sea_files_del(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    files_find_mask: &[u8],
    fuf_flags: i64,
    del_dir: bool,
) -> Result<i64, Throw> {
    // SAFETY: the directory is read and modified under the same drive lock.
    unsafe {
        let cur_dir_clus = name2dir_clus(cx, dv, cur_dir)?;
        let mut buf = dir_read_dot(cx, dv, cur_dir_clus)?;
        delete_entries(
            cx,
            dv,
            cur_dir_clus,
            &mut buf,
            files_find_mask,
            fuf_flags,
            del_dir,
        )
    }
}

/// FileWrite and preallocated FOpen both reach DirNew after allocation.
/// Validate its append against the same locked bytes used for deletion.
/// A replacement creates its own hole, so it needs no successor slot.
pub(super) unsafe fn prepare_file(
    cx: &Ctx,
    dv: *mut CDrv,
    dir: &[u8],
    name: &[u8],
    replace: bool,
) -> Result<(), Throw> {
    // SAFETY: the caller owns the locked drive and supplied a checked leaf.
    unsafe {
        let clus = name2dir_clus(cx, dv, dir)?;
        let mut buf = dir_read_dot(cx, dv, clus)?;
        let used = entries(&buf).count();
        if used == 0 || used >= buf.len() / CDIR {
            return Err(Throw::Drv);
        }
        let reuse = entries(&buf).skip(1).any(|e| {
            ent_attr(e) & RS_ATTR_DELETED != 0
                || ent_name(e) == name
                || replace && delete_match(e, name, 0, false)
        });
        if !reuse {
            append_slot(&mut buf, used)?;
        }
        if replace {
            delete_entries(cx, dv, clus, &mut buf, name, 0, false)?;
        }
        Ok(())
    }
}

unsafe fn delete_entries(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir_clus: i64,
    buf: &mut [u8],
    files_find_mask: &[u8],
    fuf_flags: i64,
    del_dir: bool,
) -> Result<i64, Throw> {
    let mut res = 0;
    // SAFETY: buf holds the directory in whole blocks. The publication
    // callback writes one block without changing the free queue.
    unsafe {
        for i in 0..buf.len() / CDIR {
            let e = &mut buf[i * CDIR..(i + 1) * CDIR];
            let attr = ent_attr(e);
            if e[NAME] == 0 {
                break;
            }
            if delete_match(e, files_find_mask, fuf_flags, del_dir) {
                if attr & RS_ATTR_DIR == 0 {
                    res += 1;
                }
                e[1] |= (RS_ATTR_DELETED >> 8) as u8;
                let (clus, size) = (ent_i64(e, CLUS), ent_i64(e, SIZE));
                release_after(cx, dv, clus, blk_cnt(size), || {
                    dir_write(cx, dv, buf, cur_dir_clus, i)
                })?;
            }
        }
    }
    Ok(res)
}

/// Not in the original: renames the entry `old` of `cur_dir` to `new` in place (`rename`).
/// False when `old` is missing or `new` is invalid or names an entry already.
pub unsafe fn red_sea_rename(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    old: &[u8],
    new: &[u8],
) -> Result<bool, Throw> {
    let (Some(new), Some(_), false) = (
        cfile_name(new),
        cfile_name(old),
        matches!(new, b"." | b".."),
    ) else {
        return Ok(false);
    };
    // SAFETY: the block written is a whole block of the buffer.
    unsafe {
        let cur_dir_clus = name2dir_clus(cx, dv, cur_dir)?;
        let mut buf = dir_read_dot(cx, dv, cur_dir_clus)?;
        let live = |e: &[u8]| ent_attr(e) & RS_ATTR_DELETED == 0;
        if entries(&buf).any(|e| live(e) && ent_name(e) == name_of(&new)) {
            return Ok(false);
        }
        let Some(i) = entries(&buf).position(|e| live(e) && e[NAME] != b'.' && ent_name(e) == old)
        else {
            return Ok(false);
        };
        buf[i * CDIR + NAME..i * CDIR + NAME + new.len()].copy_from_slice(&new);
        dir_write(cx, dv, &buf, cur_dir_clus, i)?;
    }
    Ok(true)
}

/// `RedSeaFileWrite` (FileSysRedSea.HC:509): replaces the file `name` in `cur_dir` by
/// `buf`; returns its first block, -1 for an empty file, 0 for an invalid name. The
/// original writes whole blocks from the caller's buffer; here the rest of the last
/// block is zero.
pub unsafe fn red_sea_file_write(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    name: &[u8],
    buf: &[u8],
    cdt: i64,
    attr: i64,
) -> Result<i64, Throw> {
    // SAFETY: the drive is checked; buffers written are whole blocks.
    unsafe {
        let mut de = de_zero();
        let Some(dname) = cfile_name(name) else {
            return Ok(0);
        };
        if (*drv_chk(dv)?).fs_type as i64 != FSt_REDSEA {
            return Ok(0);
        }
        de.name = dname;
        prepare_file(cx, dv, cur_dir, name, true)?;
        de.size = buf.len() as i64;
        let (whole, rest) = buf.split_at(buf.len() & !(BLK - 1));
        de.clus = INVALID_CLUS;
        if !buf.is_empty() {
            de.clus = clus_alloc(cx, dv, 0, blk_cnt(de.size), true)?; // always contiguous
            blk_write(cx, dv, whole.as_ptr(), de.clus, (whole.len() / BLK) as i64)?;
            if !rest.is_empty() {
                let mut last = [0u8; BLK];
                last[..rest.len()].copy_from_slice(rest);
                blk_write(
                    cx,
                    dv,
                    last.as_ptr(),
                    de.clus + (whole.len() / BLK) as i64,
                    1,
                )?;
            }
        }
        de.attr = (attr | RS_ATTR_CONTIGUOUS) as u16;
        de.datetime = cdt;
        red_sea_dir_new(cx, dv, cur_dir, &mut de, true)?;
        Ok(de.clus)
    }
}

/// `RedSeaFilesFind` (FileSysRedSea.HC:537): a list of the entries of the current
/// directory that match the mask, newest link first; with `FUF_RECURSE` every directory
/// is listed with its content under `sub`. Not in the original: a directory that is its
/// own ancestor is an error, where the original descends until memory runs out.
pub unsafe fn red_sea_files_find(
    cx: &Ctx,
    files_find_mask: &[u8],
    fuf_flags: i64,
    parent: *mut CDirEntry,
) -> Result<*mut CDirEntry, Throw> {
    if fuf_flags & !FUG_FILES_FIND != 0 {
        return Err(Throw::Fuf);
    }
    let mut res = null_mut();
    // SAFETY: see the module.
    unsafe {
        let r = files_find_dir(cx, files_find_mask, fuf_flags, parent, &mut res);
        if r.is_err() {
            dir_tree_del(res); // the original leaks the list when it throws
        }
        r.map(|_| res)
    }
}

unsafe fn files_find_dir(
    cx: &Ctx,
    mask: &[u8],
    fuf_flags: i64,
    parent: *mut CDirEntry,
    res: &mut *mut CDirEntry,
) -> Result<(), Throw> {
    // SAFETY: each node is a fresh `CDirEntry`; the drive is checked.
    unsafe {
        let dv = drv_chk((*cx.fs).cur_dv)?;
        let cur_dir = cx.cur_dir();
        let (cur_dir_clus, parent_clus) = name2clus(cx, dv, &cur_dir)?;
        let mut buf = dir_read_dot(cx, dv, cur_dir_clus)?;
        if buf.len() >= 2 * CDIR {
            ent_set(&mut buf[CDIR..], CLUS, parent_clus);
        }
        let recurse = fuf_flags & FUF_RECURSE != 0;
        for e in entries(&buf) {
            let (attr, name) = (ent_attr(e), ent_name(e));
            if attr & RS_ATTR_DELETED != 0 {
                continue;
            }
            let dir = attr & RS_ATTR_DIR != 0;
            let descend = recurse && dir && name[0] != b'.';
            let full_name = if descend {
                dir_name_abs_vec(cx, name)?
            } else {
                file_name_abs_vec(cx, name, 0)?
            };
            if !descend
                && !((dir || fuf_flags & FUF_JUST_DIRS == 0)
                    && !(recurse && name[0] == b'.' && dir)
                    && files_find_match(&full_name, mask, fuf_flags))
            {
                continue;
            }
            let tmpde = cx.calloc(size_of::<CDirEntry>())?.cast::<CDirEntry>();
            de_bytes(tmpde).copy_from_slice(e);
            (*tmpde).parent = parent;
            (*tmpde).next = *res;
            *res = tmpde;
            (*tmpde).full_name = cx.str_new(&full_name)?;
            if descend {
                let (mut up, clus) = (parent, (*tmpde).clus);
                while !up.is_null() && (*up).clus != clus {
                    up = (*up).parent;
                }
                if clus == cur_dir_clus || !up.is_null() {
                    return Err(Throw::Drv);
                }
                if cd(cx, Some(name), false)? {
                    (*tmpde).sub = red_sea_files_find(cx, mask, fuf_flags, tmpde)?;
                    cd(cx, Some(b".."), false)?;
                }
            }
        }
    }
    Ok(())
}

/// `RedSeaMkDir` (FileSysRedSea.HC:602): a directory `name` in the current directory,
/// which `cur_dir` must be, with room for `entry_cnt` entries. The original writes the
/// new directory's first block at whatever `FileWrite` returns, block 0 after a failure;
/// here a failure is false.
pub unsafe fn red_sea_mk_dir(
    cx: &Ctx,
    dv: *mut CDrv,
    cur_dir: &[u8],
    name: &[u8],
    entry_cnt: i64,
) -> Result<bool, Throw> {
    // SAFETY: the buffer written is whole blocks.
    unsafe {
        let cur_dir_clus = name2dir_clus(cx, dv, cur_dir)?;
        // FileWrite replaces an existing file. Never let implicit directory
        // creation use that behavior for a component of a longer path.
        if !(0..=(*drv_chk(dv)?).size).contains(&entry_cnt)
            || cfile_name(name).is_none()
            || cur_dir_clus == 0
            || red_sea_file_find(cx, dv, cur_dir_clus, name, &mut de_zero(), 0)?
        {
            return Ok(false);
        }
        let size = ((entry_cnt as usize + 3) * CDIR).next_multiple_of(BLK);
        let mut buf = zeroed(size)?;
        let c = file_write(cx, name, &buf, 0, RS_ATTR_DIR)?;
        if c <= 0 {
            return Ok(false);
        }
        let (attr, now) = (RS_ATTR_DIR | RS_ATTR_CONTIGUOUS, (cx.now)());
        buf[..CDIR].copy_from_slice(&ent(attr, name, c, size as i64, now));
        buf[CDIR..2 * CDIR].copy_from_slice(&ent(attr, b"..", cur_dir_clus, 0, now));
        blk_write(cx, dv, buf.as_ptr(), c, 1)?;
    }
    Ok(true)
}
