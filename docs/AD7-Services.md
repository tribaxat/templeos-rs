# AD7: application services

Status: issue #41 (`AD7-services`). Implemented and tested in a QEMU boot by `py -I tools/scripts/test_ad7_services.py`: standard streams, exit status, allocation, files on the journaled drive C and source-linked diagnostics, reached through protected handles, and two applications of which one crashes. Window binding belongs to AD11 (#49). Decision I63 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The services extend the protected-process contract of [AD6-Process-Contract.md](AD6-Process-Contract.md) (calls, handles, channels, loader): every rule there still holds, and its syscall table lists the calls below. They supersede the behaviour matrix of draft PR #136.

## What an application gets

| Service | How | Version-1 rule |
|---|---|---|
| Standard streams | The start block's `handles[0]` (standard output, a channel send end), `handles[1]` (standard input, a receive end) and `handles[2]` (standard error, a send end, or 0) | A stream is the channel `process_spawn` makes between parent and child. Each message carries up to 4,096 bytes; a stream ends when its sender's handle is closed, at the latest when the sender ends, and the reader then drains what was queued and gets `E_CLOSED`. Standard error exists only when the parent passed `SPAWN_STDERR` |
| Exit status | `exit(status)`; the parent reads it with `process_wait` on the process handle | Unchanged from AD6: an unsigned 32-bit status, -100 minus the vector for a fault, -200 for a cancellation |
| Allocation | `map_anon` and `unmap` | Unchanged from AD7-loader (#40): zero-filled pages, all or nothing within 16 MiB a process. The SDK's global allocator maps each allocation as its own region |
| Files | `file_open`, `file_read`, `file_write`, `handle_close` | Below |
| Diagnostics | `diagnose(record, len)` | Below |

## Calls

The calls append to version 1 of the table (numbers 12 to 15); a version-1 application that does not use them sees no change. Errors -9 and -10 are new; `process_wait`'s record codes still lie outside every error.

| No. | Call | Meaning |
|---|---|---|
| 9 | `process_spawn(index, out, flags)` | As in AD6, with `flags` in `rdx`: 0 as before (three `u64` to `out`), or `SPAWN_STDERR` (1), which also makes a standard-error channel from the child and writes a fourth `u64`, its receive end; it needs four free handles and three channels of the child's 16. Any other value is AD6's spawn: callers written before #41 leave `rdx` unset, so only the exact value 1 asks for standard error |
| 12 | `file_open(name, len, mode, out)` | Opens the file `name` (`len` bytes) of the service's directory, `mode` `OPEN_READ` (1) or `OPEN_WRITE` (2), and writes the handle (a `u64`) to `out`. Read: the whole file is read now, at most `FILE_MAX` (65,536) bytes, else `E_LIMIT`; a missing file is `E_NOENT`. Write: the content starts empty. `E_INVAL` for another mode or a refused name, `E_LIMIT` when the caller's handles or the kernel's 16 open files are used up, `E_IO` when the disk fails or drive C is absent |
| 13 | `file_read(h, ptr, cap)` | Copies up to `cap` bytes from the read position and advances it; returns the count, 0 at the end. Needs the read right (`E_RIGHTS`) |
| 14 | `file_write(h, ptr, len)` | Appends `len` bytes; returns `len`. Past `FILE_MAX` it is `E_LIMIT` and nothing is appended. Needs the write right |
| 2 | `handle_close(h)` | For a file opened to write: replaces the file on drive C with what was written, as one disk transaction, then closes the handle; `E_IO` if that write failed (the handle is closed either way). A file handle an ending process still holds is dropped without writing: a crash leaves the file as it was |
| 15 | `diagnose(record, len)` | Reports a diagnostic record; returns 0. `E_INVAL` for a malformed record, `E_LIMIT` after a process's 64th, except that one error more is accepted, so a panic after 64 reports still arrives |

A file handle names a file object with the read or write right (`klib::handle::READ`, `WRITE`); it is checked like every other handle (slot, generation, class, right), so a channel used as a file, a file used as a channel, or a closed file is `E_BADHANDLE`. Handles are not transferred in version 1, so only the opener reaches the file.

## Files

The backing store is drive C, the RedSea data partition of an installed NVMe disk, journaled by AD8 ([AD8-Durability.md](AD8-Durability.md), I59). The modern profile mounts it only in a `KERNEL_NVME=qemu` build (decision 16): after the RAM disk, `nvme::attach` and `nvme::start` run as in the compatibility profile, the journal is replayed before the drive is mounted, and the controller's registers are mapped in a 2 MiB window of the kernel half (`paging::user::map_mmio`), since QEMU's BAR lies at 768 GiB, inside the user range. Without the disk every file call reaches no drive and returns `E_IO`.

- **Where.** Every file lies directly in `C:/Modern/Files/`, made by the first write. An application names a file, not a path: 1 to 37 bytes of `A-Z a-z 0-9 _ . -`, not starting with a dot and not ending in `.Z` in either case (`klib::app::name`). No separator, drive letter, `..`, wildcard or `~` is admitted, so no name reaches outside the directory, and no name selects `klib::dsk`'s `.Z` compression. Since AD8 a name may also be `<project>/<name>`, a file of a project directory, each part under the same rule (`klib::app::path`, [AD8-Install.md](AD8-Install.md)).
- **No search.** A read uses `klib::dsk::file_read_exact`: exactly that name in that directory. It takes the size from the directory entry first and refuses a file over `FILE_MAX` (`E_LIMIT`) before anything is allocated, since HolyC code of the compatibility profile can put any file there. The compatibility `FileRead` also tries the name with or without `.Z` and the directories above, which would let a missing file resolve to one outside the directory; the service never uses it. A file stored compressed is refused (`E_LIMIT`).
- **Atomic replacement.** What `file_write` appends stays in a kernel buffer until `handle_close`, which writes the whole file with `klib::dsk::file_write` and commits the journal at once, under the disk lock, as `api::dsk::d` does for HolyC calls. Nothing writes drive C except through its journal. The file on the disk is therefore the old content or the new one, also across a crash, and a process that ends without closing leaves it unchanged. When the write itself fails (a full drive, a device error), nothing of it is committed: `journal::abandon` drops the blocks it held and makes drive C read-only for the rest of the boot, since the in-memory RedSea structures may hold half of the change; the next mount sees the disk as it was. `E_IO` at close means the buffered content is gone with the handle. Opening to write only reads the disk, since AD8, to refuse a missing project (`E_NOENT`) and a name that is a directory (`E_EXIST`); a full drive shows only at close, and of two write handles on one name the last close wins.
- **Bounds.** At most 16 files are open at once in the whole kernel, each at most 64 KiB, so file buffers take at most 1 MiB of kernel heap; every buffer is reserved with `try_reserve`, so a full heap is `E_LIMIT`, never a kernel failure. A file name is copied once into a 37-byte buffer, before any disk access.
- **Context.** The calls run `klib::dsk` with Adam's task record (`ramdisk::cx_for(task::adam())`), never with `cpu::fs`, which names nothing once the modern profile has loaded its own GDT; no HolyC runs, so no owned value is held across a HolyC callback.
- **Shared.** Every application sees the same directory and its projects; per-application directories, listing, deletion and partial updates are later work.

## Diagnostics

A diagnostic record, version 1, little-endian (`klib::app::diag`):

| Offset | Width | Field |
|---|---|---|
| 0 | 4 | Version, 1 |
| 4 | 4 | Level: 0 info, 1 warning, 2 error |
| 8 | 4 | Line, 1-based, 0 when unknown |
| 12 | 4 | Column, 1-based, 0 when unknown |
| 16 | 2 | Bytes of the source path, 1 to 128 |
| 18 | 2 | Bytes of the text, 1 to 256 |
| 20 | | The source path (`A-Z a-z 0-9 _ . - /`), then the text (printable ASCII, 0x20 to 0x7E) |

The lengths must fill the record exactly; anything else is `E_INVAL`, and nothing is reported. The kernel copies the record once, at most 404 bytes, and reports it as the AD2 event `diagnostic <level> app.source "proc <pid> <path>:<line>:<column>: <text>"` ([AD2-Guest-Events.md](AD2-Guest-Events.md)) and as the same line in the serial log. The path and text are data: nothing opens or runs them. They reach only the serial log and the host's decoder: the modern profile has no DolDoc terminal, so `$` and the other DolDoc markers are inert there, and a later renderer (AD11's desktop) must escape them before display. They are the application's own claim, like `debug_write`: the kernel's records (`proc.end`, `process_wait`) remain the evidence of how a process ended.

The SDK (`tools/sdk/tos.rs`) reports `#[track_caller]` locations with `report`, and its panic handler reports a panic's message at its source location as an error, then exits with status 101. Paths are what `rustc` was given; the SDK turns `\` into `/`, drops a drive and replaces other refused bytes, so an application built from the repository root reports `tools/fixtures/ad7/svc_crash.rs:20:13`. A fault (a page fault, `ud2`) is not source-linked: the kernel logs its `rip`, and mapping that to a line needs the image's debug information, which the loader does not keep.

## The SDK

`tools/sdk/tos.rs` is one source file an application includes with `#[path]`; no crate is added (decision 2). It provides the ABI note, the start block and its arguments, the system calls, the three streams, files, diagnostics, a global allocator over `map_anon` and `unmap`, the panic handler and the `_start` entry, which calls the application's `fn main() -> u32` and exits with its result. Its allocator maps every allocation as its own region, at least a page, with at most 4 KiB alignment; it is correct but wasteful for many small allocations (a recorded shortcut).

## Scenario and evidence

| ID | Scenario | Oracle | Entry point |
|---|---|---|---|
| S14 | The supervisor spawns the worker with `SPAWN_STDERR` and the arguments `alpha beta`, sends `run` and closes its input. The worker writes its arguments to standard output and a line to standard error, reports an info diagnostic, writes `Svc.TXT` (5,000 bytes) in two calls, closes it, reads it back in 1,000-byte reads, and checks the refusals: a read on a write handle and a write on a read handle (`E_RIGHTS`), a write past 64 KiB (`E_LIMIT`), a file handle used as a channel and a second close (`E_BADHANDLE`), a kernel-half buffer (`E_FAULT`), `../Svc.TXT`, `C:Svc.TXT`, `/Svc.TXT`, `Svc.TXT.Z`, an empty name, `.Svc`, `*` and an unknown mode (`E_INVAL`), a missing file (`E_NOENT`), a version-2 diagnostic record (`E_INVAL`). It exits 7 | `services.streams`: standard output is `args alpha beta`, `files ok`, standard error its own line, each in order; `services.exit`: `process_wait` gives 7; the info diagnostic names the worker's `report` line | `py -I tools/scripts/test_ad7_services.py`; `cargo test -p klib --lib app`; `cargo test -p klib --test dsk exact` |
| S15 | A second worker answers pings while a separately built crasher, which opened `Crash.TXT` to write and wrote to it, panics, and then another copy writes to a kernel address | `services.crash`: the crasher's records are 101 and -114, the worker answers after each, then finds no `Crash.TXT`, writes `Other.TXT` and exits 0; the panic's diagnostic names the crasher's indexing line; the kernel's counts before and after S14 and S15, and at the start and the end, are equal, with no file, handle, channel or queued byte left | same |
| S16 | The host reads the disk after the boot | `check_install.py`: the journal header is clear; `Modern/Files/Svc.TXT` holds the worker's 5,000 bytes, `Other.TXT` the second worker's line, and `Crash.TXT` does not exist | same |
| S3 | AD6's unassigned-number case now also calls 12 to 15 with arguments on unmapped memory | `E_INVAL` (unknown mode), `E_BADHANDLE` twice, `E_INVAL` (overlong record); AD8's calls follow (AD6-Process-Contract.md, S3) | `py -I tools/scripts/test_ad6_memory.py` |

`test_ad7_services.py` first installs onto a blank 256 MiB image (`target/ad7svc/disk.img`) with a compatibility boot of the same `KERNEL_NVME=qemu` kernel, then boots the modern profile with the disk on QEMU's NVMe device, under `-accel whpx -cpu host` (`TOS_QEMU_ARGS_BASE` overrides). The runs and results of the gate are listed in the pull request.

## Limitations

- One directory shared by every application, with AD8's projects as its only subdirectories; no listing, deletion, rename, seek or partial update.
- Files are at most 64 KiB and 16 are open at once; a larger file needs streaming writes with their own crash rule.
- Standard error needs the parent's `SPAWN_STDERR`; only the supervisor spawns in version 1, so an application cannot yet start another with streams (AD9's shell).
- Faults carry no source location (no debug information is loaded).
- Drive C exists only in a `KERNEL_NVME=qemu` build on QEMU's NVMe model (decision 16); AHCI is not attached in the modern profile.
