# AD14: the remote-build adapter

Status: issue [#57](https://github.com/AMisljenovic/templeos-rs/issues/57) (`AD14-build`). Implemented and run in QEMU by `py -I tools/scripts/test_ad14_build.py`: a protected application builds a project of drive C on a host build service over HTTPS, verifies the signed result and the downloaded image, leaves them in the project, and the supervisor installs and runs the image through AD8's install path. Decision I80 in section 10 of [RustPort-Plan.md](RustPort-Plan.md) records the choices. The preparation proposal [AD14-Remote-Build-Contract.md](AD14-Remote-Build-Contract.md) lists the wider requirements; the last section here says which of them this version leaves out.

Remote builds are the initial route of decision 10. They do not satisfy AD17's local compilation.

## Parts

| Part | Role |
|---|---|
| `tools/apps/rbuild.rs` | The adapter, a protected application on the `tls` crate (D17) and call 35 `tcp_connect` |
| `klib/src/rbuild.rs` | Its protocol rules, with host tests: the request text, the service's replies, HTTP/1.1 response heads, and the binding of the signed result manifest to the request. The adapter includes it by `#[path]` |
| `tls::sha256`, `tls::verify_p256` | The provider's SHA-256 and ECDSA P-256 verifier ([AD13-TLS.md](AD13-TLS.md)); no cryptography of this project. This use beyond HTTPS was acknowledged by the user on 2026-12-10 (D17) |
| `app_install(project, len, 0)` | AD8's install of the project's own `App.ELF`, beside the boot volume's images 1 and up ([AD8-Install.md](AD8-Install.md)) |
| `tools/scripts/build_server.py` | The host fixture service: HTTPS with the AD13 test PKI, rustc with the D15 flags, manifests signed with an openssl key made at start. Its `--selftest` runs a build, a cancel and a cut download with Python's own client |
| `tools/fixtures/ad14/` | The test's supervisor `sup.rs`, which acts for the user, and `main.rs`, the application built remotely |

## The service profile and the request

The adapter's arguments are the service profile and the request: `<service> <ip> <port> <host> <key> <toolchain id> <version> <sha256> <target> <project> <app> <version>`. They come from the launcher, never from the project. The profile is the service's identity (`service`, and the origin `https://<host>:<port>` reached at `ip`, since the stack has no DNS call), its signing key (`key`, an uncompressed P-256 point in hex), the pinned toolchain and the target. The adapter trusts Mozilla's roots for the certificate; a build with `--cfg rbuild_test_root` trusts only the test root of `tls/tests/certs`, which the QEMU test uses. In both, rustls checks the chain, the validity at the RTC's time (with AD13's clock floor) and the name `host`.

The declared snapshot is every file of the project (at most 32, each at most 4 MiB) except `App.ELF` and `App.TXT`, a previous build's outputs, sorted by name, each with its size and SHA-256. The crate root is `main.rs`. The request text, LF lines in this order, ends with an empty line; the files' bytes follow it in the POST body:

```
rbuild 1
service fixture-builder
origin https://tls.test:50123
request 3f0c...                       32 hex digits from RDRAND (tls::random), fresh per build
toolchain rustc 1.93.0 9a1b...        id, version and the toolchain's SHA-256
target x86_64-unknown-none
app Remote 1                          the AD8 application name and version to install
entry main.rs
file main.rs 412 5d2e...              one line per snapshot file: name, size, SHA-256
file tos.rs 18734 c0de...
output App.ELF
output App.TXT

```

`request_sha256` is the SHA-256 of these exact bytes, blank line included. `klib::rbuild::Request::text` refuses (`invalid_input`) a service or target that is not one printable word, an origin that is not `https://` and one word without `@`, `?`, `#` or `/`, a file, entry or application name outside the file service's name rule (`klib::app::name`: 1 to 37 bytes of `A-Z a-z 0-9 _ . -`, no leading dot, no `.Z`), an id that is not 32 lowercase hex digits, a toolchain without its three words or with a digest that is not 64 lowercase hex digits, version 0, an unsorted or empty snapshot, a file over 64 KiB, an entry that is not a snapshot file, and a text over 8 KiB.

The fixture service's toolchain line is rustc's release and the SHA-256 of `rustc -vV` (version, commit, host and LLVM). It refuses another toolchain, target or service as `unsupported_toolchain`. A real service would hash its whole toolchain bundle.

## Wire protocol

One HTTPS connection carries a whole build, with HTTP/1.1 keep-alive: `klib::net` holds one TCP connection for the machine, and a new one waits out a 4-second TIME-WAIT. Every reply has a `Content-Length` and a raw body; a head over 8 KiB, another status line than `HTTP/1.1 <3 digits>`, a missing or repeated length, chunked transfer or a content encoding is `protocol_error`.

| Request | Reply |
|---|---|
| `POST /v1/builds`: the request text and the files | 202, `job <id>` (1 to 64 letters, digits and hyphens); 400 is `invalid_input` |
| `GET /v1/builds/<job>` | 200, `state queued`, `running`, `succeeded`, `cancelled`, or `failed <code>` with `build_failed`, `unsupported_toolchain`, `invalid_input` or `limit_exceeded` |
| `GET /v1/builds/<job>/result` | 200, the signature in lowercase hex (DER ECDSA, at most 72 bytes) on one line, then the manifest's exact bytes |
| `GET /v1/builds/<job>/artifacts/<name>` | 200, the output's raw bytes |
| `DELETE /v1/builds/<job>` | 200, the job's state after the cancel |

The adapter polls the state once per RTC second. The signed result manifest is:

```
rbuild-result 1
service fixture-builder
origin https://tls.test:50123
request 3f0c...
request_sha256 77e1...
job job-7
toolchain rustc 1.93.0 9a1b...
target x86_64-unknown-none
app Remote 1
output App.ELF 38640 a4b2...
output App.TXT 63 18f0...
```

## Verification

In this order, and nothing reaches the project before the last step:

1. The result body parses (`protocol_error` otherwise), and the signature verifies over the manifest's exact bytes under the profile's key (`untrusted_signature`). A key in the reply plays no part.
2. `Request::bind`: the manifest is exactly these eleven lines with these keys (`protocol_error`: a missing, extra, repeated or reordered line, a carriage return, no final LF, a size that is no decimal, a digest that is not 64 lowercase hex digits); then every value of the first nine lines must equal the request's, the service's origin, `request_sha256` and the acknowledged job, and the outputs must be `App.ELF` and `App.TXT` (`binding_mismatch`); then a declared size over 64 KiB is `limit_exceeded`.
3. Each output is downloaded into memory, never more than its declared size. A stream that ends early, also without TLS `close_notify`, is `download_incomplete`; a body of another length or SHA-256 is `integrity_failure`.
4. `App.TXT` must begin with the request's `name=`, `abi=1` and `version=` lines (`binding_mismatch`).
5. Both files are written into the project with the manifest's exact bytes (`Build.MAN`) and the signature in hex (`Build.SIG`); `verified` is shown with the image's size and SHA-256. A new build first removes these four files, so a failed build leaves none of them.

Installation is a separate action of the supervisor. Right before it, the supervisor runs `rbuild check <project> <key>`, which exits 0 only when `Build.SIG` signs `Build.MAN` under the pinned key and `App.ELF` and `App.TXT` have the sizes and SHA-256 that the manifest names; a missing file is `integrity_failure`. The kernel does not check provenance itself, so the supervisor installs from a project only after this check (`docs/AD16-Policy.md`). Then `app_install(project, 0)` reads the project's `App.ELF` (at most 1 MiB) and `App.TXT` and runs AD8's checks, the manifest's size and CRC against the image and `klib::elf::check_app`, then installs both in one journal transaction. A signature proves what the approved service asserted, not that the code is safe; the loader and the process boundary still contain the application.

## What the user sees

Every line starts `rbuild ` on standard output and in the debug log. Before any byte is sent: `Build location: Remote - <service> (<origin>), request <id>, <n> files, <bytes> bytes, toolchain <toolchain>`. Then `state submitting`, each state the service reports (`state queued`, `state running`, `state succeeded`), `state verifying`, `state downloading`, and one end:

- `verified: <project>/App.ELF <size> bytes sha256 <digest>; ready to review installation`, exit 0.
- `failed <class>: <message>`, exit 1, with the fixed message of the class (`Class::message`); the service's text is never shown. After a failure with a known job the adapter sends one `DELETE`; when the reply does not show the job cancelled or already ended, the line before says `Remote job may still be running; cancellation was not confirmed.`
- `cancelled: nothing was installed; remote cancellation confirmed`, or the same with the unconfirmed warning, exit 3.

A line `cancel` on standard input cancels between two requests: after the TLS handshake and before the submission (no build data is sent), while polling, or between downloads. A request in flight finishes first. The build fails with `timeout` 120 seconds after the connection opens; the deadline is checked before every read, so a service that sends one byte at a time cannot hold the adapter past it.

## Acceptance

`test_ad14_build.py` installs drive C with two compatibility boots, then boots the modern profile of a `KERNEL_NVME=qemu KERNEL_NET=qemu KERNEL_NET_CASE=https` kernel once under WHPX. The supervisor makes the project `Remote` from `main.rs` and the SDK, has `rbuild check` refuse it before any build, and runs eight adapters in turn, each against one mode of the service:

| Case | Service | Oracle |
|---|---|---|
| `rogue` | leaf signed by the untrusted root | `tls_identity`; the service logs only a refused handshake |
| `badsig` | manifest signed by a second key | `untrusted_signature`; no download |
| `mismatch` | manifest names another request | `binding_mismatch`; no download |
| `digest` | `App.ELF` with one byte flipped | `integrity_failure` |
| `cut` | `App.ELF` cut halfway, TCP close without `close_notify` | `download_incomplete` |
| `drip` | `App.ELF` sent one byte a second | `timeout` at the 120-second deadline |
| `slow` | the job stays running | the supervisor types `cancel`; `cancelled`, confirmed; the service logs the cancel |
| `good` | a normal build | `verified`; `rbuild check` refuses the project with one byte of `App.ELF` changed and accepts it restored; then `app_install` image 0 returns 0, and the installed application says `hello from a remote build` and exits 9 |
| `large` | a normal build of the project `Big`: `tools/apps/files.rs` flattened with the shell module it uses and the SDK (X1, #301) | `verified`; the image, about 200 KiB (the service builds without optimisation), is over 64 KiB; `app_install` image 0 returns 0, and the installed application, launched as `ls /Big`, lists the project's files and exits 0 |

Every case shows the build location before `state submitting`. After each failed case the project has neither `App.ELF` nor `App.TXT`. The kernel's counts are equal at the start and the end with no file, handle, channel or queued byte left, every process has ended, and the service's log holds exactly the requests each case allows. `cargo test -p klib --lib rbuild` and `cargo test -p tls --test tls` (`sha256_vectors`, `p256_signatures`) cover the rules and helpers on the host. The runs of the gate are listed in the pull request.

## Limitations, and what the preparation contract asks beyond this

- The service is a fixture on the host's loopback. Its build is rustc on uploaded source without a sandbox, so `include_bytes!` or `#[path]` in a snapshot could read host files into the artifact; it must not face another network.
- No client credential: the fixture service has no accounts. The contract's bearer token, its storage, redaction and revocation are not implemented.
- No retries, idempotent resubmission, `Retry-After`, `submission_unknown`, restart recovery (`interrupted`) or retained build records. A cut download fails at once.
- The manifest has no completion or expiry time; a fresh request id binds each result to one build, and no result is cached.
- The verified files wait in the project for the install. `rbuild check` re-verifies them right before it, but a process that can write the project could still swap both files between the check and `app_install`; the AD8 CRC detects change, not tampering. The install is supervisor-only.
- One build at a time per machine, because `klib::net` holds one TCP connection. The adapter takes the address, not a name.
- Outputs are at most 4 MiB each, the file service's limit and `app_install`'s (X1), and the snapshot is the whole project, flat, at most 4 MiB in all (`klib::rbuild::SNAPSHOT_MAX`).
