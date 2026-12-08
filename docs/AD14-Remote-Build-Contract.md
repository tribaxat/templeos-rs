# AD14 remote-build adapter contract (preparation)

## Status and scope

This is the independent documentation slice for [issue #57](https://github.com/AMisljenovic/templeos-rs/issues/57). It proposes a provider-neutral contract and acceptance fixtures; no adapter, server, credential store or fixture runner exists as a result of this document. The values below are proposed acceptance requirements, subject to reconciliation with merged prerequisite contracts before implementation. They do not select a provider, cryptographic dependency, application language or ABI.

The governing requirements are [CLAUDE.md, decision 10](../CLAUDE.md#decisions-already-made) and [AD14 in the desktop plan](Agent-Desktop-Plan.md#phase-11-connectivity-and-a-guest-native-agent): disclose remote compilation, declare sources, pin inputs, authenticate the service and treat returned executables as untrusted. Remote compilation does not satisfy [AD17 local application compilation](Agent-Desktop-Plan.md#phase-12-local-builds-and-recovery).

**Dependency-wait:** implementation, integrated acceptance and issue completion remain gated by #55 (TLS), #43 (installation), and the required #53/#54 networking outcomes. No unpublished implementation or unmerged PR is an API dependency. On 2026-12-08, PR #90 was observed merged, while #53 remained open and PR #108 remained unmerged. The merge of a host-only preparation slice does not establish working guest networking. See the reconciliation gates below.

## User-visible identity and authority

Before sending any bytes, the build action shows `Build remotely on <service name> (<HTTPS origin>)`, the selected workspace snapshot digest, file count and total upload size, toolchain/target identity, and the configured source-retention policy. The user selects this remote action or has previously enabled that exact service for that workspace; project files, model output and server responses cannot enable it. A changed origin, upload scope or trust profile requires a new selection. A generic `Build` action must not silently fall back from local to remote compilation.

Every progress view, terminal result and retained build record carries `Build location: Remote - <service name> (<origin>)`, request ID and the current state. Sanitize and bound displayed service names and diagnostics; remote text is inert text, never terminal control sequences, executable actions or permission requests. Build output is labelled `Remote build output - untrusted; installation pending validation`. Report `Artifacts verified - ready to review installation` only after all verification steps pass. Never equate remote success, local verification, installation or launch.

Use one configured HTTPS origin without userinfo, query parameters or fragments. Resolve operations only under that origin; reject redirects and server-supplied download URLs. DNS results alone do not establish identity. The configured service ID, origin, TLS trust policy, artifact-signing trust keys, toolchain allowlist and retention policy form the service profile, stored outside the project. Repository content cannot replace them. Source upload is limited to the displayed snapshot, never a recursive upload of the working directory or an implicit dirty-tree exclusion.

## Request and response schema

Version 1 uses bounded UTF-8 JSON control messages and raw, uncompressed file bodies over authenticated HTTPS. It does not upload archives or allow remote dependency discovery. Reject malformed UTF-8, duplicate JSON keys, unknown fields, unsupported versions, out-of-range integers and unknown enum values. Hashes are SHA-256, encoded as exactly 64 lowercase hexadecimal characters; sizes are nonnegative byte counts. IDs are opaque ASCII letters, digits and hyphens, at most 64 bytes. Request IDs are fresh 128-bit random values rendered as 32 lowercase hex characters, supplied by the approved entropy source.

The client freezes files before submission, writes one request JSON byte sequence and computes `request_sha256` over those exact bytes. The hash is transported separately, not embedded recursively in the request. Preserve those bytes for replay; reserialization is not a retry. A version-control revision is optional provenance and never a substitute for a content snapshot. A dirty workspace is allowed only when its exact selected bytes are included and shown. Build scripts, lockfiles, generated inputs and configuration that affect compilation must be declared.

| Request field | Type and rule |
|---|---|
| `version` | Integer `1`. |
| `request_id`, `service_id` | Fresh request ID and configured service ID. |
| `snapshot` | Object with `revision` (string or null, informational) and `files` (ordered array, sorted by path). Each file has `path`, `size_bytes`, `sha256`, and `role` (`source`, `build_config` or `dependency`). The request digest binds the whole snapshot. |
| `toolchain` | Object with `id`, exact `version`, `bundle_sha256` and `target_abi`. All must match the locally allowed profile; labels such as `latest` are invalid. The bundle digest covers compiler, linker, SDK and runtime inputs. |
| `dependencies` | Array of `{id, version, sha256, source}`. `source` is either a declared snapshot path or `toolchain_bundle`; the digest must match the corresponding declared input. No registry/network fetch or floating version is permitted during the job. |
| `build` | Object with `recipe_path`, `entry_path`, `profile` (`debug` or `release`), and `outputs`. Paths must name declared files. `outputs` is an array of `{id, path, kind, target_abi}`; `kind` is `application` or `install_manifest`. The service uses the selected pinned recipe, with no undeclared environment input. |
| `limits` | Object containing the client limits from the bounds table. The service may accept equal or smaller limits; it cannot increase them. |

All paths are relative, case-sensitive slash-separated UTF-8 paths, at most 256 bytes each. Reject empty components, `.`, `..`, absolute paths, drive prefixes, backslashes, control characters, symlinks, hard links, special files, duplicate paths and paths that collide under the eventual install filesystem's normalization. Files are bytes, not normalized text. Output IDs and paths must also be unique. Manifest paths never grant access outside the selected snapshot or install staging area.

The logical operations below describe the adapter boundary, not an existing HTTP library API. The service profile's v1 wire mapping must be agreed and tested before a real adapter is written.

| Operation | Request | Response and invariant |
|---|---|---|
| Submit | `POST /v1/builds`: request bytes, their digest, and file bodies labelled by declared path and digest in a bounded multipart body. `Idempotency-Key` is `request_id`. Credentials are in the authorization header only. | HTTP 202 with `{version, request_id, request_sha256, job_id, state, limits}`; state is `queued` or `running`. Accept only after all input lengths/hashes match. A repeated identical request returns the same job; the same ID with different bytes returns 409. |
| Observe | `GET /v1/builds/<job_id>` with authentication. | HTTP 200 with `{version, request_id, request_sha256, job_id, state, diagnostics, result, error}`. Validate all IDs and digests. `state` is `queued`, `running`, `succeeded`, `failed` or `cancelled`. `result` is non-null only for success; `error` is non-null only for failure. Diagnostics are bounded inert text. Terminal states are immutable. |
| Fetch artifact | `GET /v1/builds/<job_id>/artifacts/<output_id>` with authentication. | HTTP 200, raw bytes, no content encoding or automatic decompression; bytes and count must match the verified result manifest. No redirect or range resume in v1. |
| Cancel | `DELETE /v1/builds/<job_id>` with authentication. | HTTP 200 with the bound status envelope and terminal `cancelled`, or the already terminal state. HTTP 202 is cancellation pending, not acknowledgement of termination. See local cancellation below. |

Each operation is scoped to the authenticated principal; IDs are not access credentials. A job is created only after full request validation. The server must bind the idempotency key atomically before acknowledging it or executing the job and retain that binding for 24 hours. Missing job status after an ambiguous submission is not permission to submit a new ID automatically.

`diagnostics` is a string. `error` is null or `{code}`, where `code` is `build_failed`, `unsupported_toolchain`, `limit_exceeded` or `service_unavailable`. Queued/running/cancelled envelopes have null `result` and `error`; success has a result and null error; failure has null result and one error. HTTP 400 maps to `invalid_input`, 401 to `auth_expired`, 403 to `forbidden`, 409 to `binding_mismatch`, 413 to `limit_exceeded`, and 429 to `rate_limited`. An unknown job (404), unexpected success status, unsupported error code or inconsistent envelope is `protocol_error`. HTTP 408/5xx use bounded transient retries and become `service_unavailable` on exhaustion unless the whole deadline has expired. Never parse an HTTP error body for authority or display it verbatim.

`result` is `{manifest_base64, signature}`. Decode `manifest_base64` with the size bound before parsing. `signature` contains `algorithm`, `key_id` and `value_base64`. The detached signature authenticates the **exact decoded manifest bytes**, avoiding JSON canonicalization or reparsing ambiguities. Accept only the algorithm and trust key already provisioned in the service profile. A key delivered in the response cannot establish trust. The precise audited signature implementation and algorithm remain a #55/dependency-approval gate; until selected, verification is unavailable and installation must remain blocked.

| Signed result-manifest field | Required binding |
|---|---|
| `version`, `service_id`, `origin` | Version 1 and exact configured service identity. |
| `request_id`, `request_sha256`, `job_id` | Exact original request and acknowledged job. |
| `toolchain` | Exact requested ID, version, bundle digest and target ABI; no silent substitution. |
| `outputs` | Array of `{id, path, kind, target_abi, size_bytes, sha256}`. Exactly the requested output set, with matching identity/path/kind/ABI and bounded sizes. Include the installation manifest as a hashed output. |
| `completed_at`, `expires_at` | UTC timestamps checked using trustworthy time. Expiry must follow completion and be at most 24 hours later; reject expired results or completion in the future beyond the accepted #55 clock tolerance. |

A signature and hashes prove the approved service's assertion and byte integrity, not safe machine code, reproducible compilation or runtime isolation. A compromised builder can sign harmful output. The installer and process boundary must still reject unsupported formats, privileges and ABIs.

## Authentication and credential boundaries

Authenticate the server through #55's certificate-chain and hostname validation, trustworthy time and entropy, before sending credentials or sources. Missing time, entropy, trust roots or hostname validation is a closed failure. Never offer an insecure HTTP or certificate-bypass mode. Service authentication is distinct from client authorization and artifact verification.

The initial client credential is a short-lived bearer token, provisioned by the user outside the repository and scoped to submit/read/cancel that principal's build jobs. It grants no installation, account administration or signing-key management. A token must never be placed in a URL, manifest, build environment, source bundle, model context, diagnostics or retained build record. Do not inherit ambient environment variables into the build request. Explicit input selection must exclude known credential stores; secret-like project files require removal from the selection before upload. Do not promise that automatic detection finds every secret.

The default storage location is adapter-process memory for the session. Persistent storage is allowed only in the future OS-managed, per-user credential store outside all workspaces, addressed by an opaque credential reference in the service profile. Record the actual store path/namespace and at-rest protection in the implementation evidence. This preparation does not claim disk encryption or a working protected store. If the OS cannot isolate the store and protect it at rest, disable persistent credentials and ask for a session credential on next use; never silently save plaintext. Best-effort memory clearing is not a guarantee against privileged memory inspection. Compatibility ring-0 mode cannot enforce the modern credential boundary and must not host this adapter.

Logs use an allowlist: service ID/origin, request/job IDs, digests, phase, byte counts, elapsed time and local error class. Never log authorization/cookie headers, raw request bodies, source contents, credential references, raw server error bodies or unrestricted URLs. Provider diagnostics can echo secrets; disable their persistent capture by default and redact known credential values before display. Connection/authentication failures use local messages below. Real-adapter validation must inject a sentinel secret into headers and echoed errors and prove it absent from UI, logs, crash records and saved state.

Revocation has two actions: forgetting the local token immediately clears the session/store entry and prevents new authenticated requests; server-side revocation invalidates the token for every client. Explain that forgetting locally does not revoke a remote copy. The user revokes through the configured provider's account controls; no revocation API is assumed here. On 401, expired token or known revocation, clear the active token, stop transfers, discard unverified staging and require fresh user-provided credentials. Do not refresh automatically or repeatedly retry authorization. Stop using a revoked signing key immediately; cached output must be rechecked against current trust before installation. The service's declared source retention must be shown before upload; client cancellation cannot promise remote deletion.

## Verification and installation boundary

The client follows this sequence, with no install callback before step 6:

1. Validate the bounded response and its original request/job binding. Ignore unsolicited or late results from other request generations.
2. Verify the detached signature against the configured key and approved algorithm, then validate the signed manifest schema, identity, time, exact output set and pinned toolchain. Reject missing/invalid signatures even if a digest supplied alongside the artifact matches.
3. Allocate bounded, non-executable staging outside installation and project source trees. Download each requested artifact, enforcing both the declared size and absolute cap while streaming; hash the bytes actually stored. Never load or execute a partially received artifact.
4. Require exact byte count and SHA-256 match for every output. A hash mismatch, short read, excess byte, changed manifest or unexpected output invalidates the entire result. Discard incomplete staging and prevent installation.
5. Validate the hashed install manifest and executable through #43's accepted schema/ABI/path/privilege rules. Reject traversal, unsupported formats, conflicting install contents and requests for broader capabilities. A remote install manifest is data and cannot run hooks or widen permissions.
6. Produce `verified` with immutable staged handles, request/result digests and output hashes for a **separate** user-authorized install action. #43 must either consume those same immutable bytes or rehash them immediately before its atomic commit, closing replacement races. Installation failure or interruption preserves the prior working application under #43's documented durability guarantees.

Keep the retained record outside secrets: explicit remote location, selected input digests, pinned toolchain, request/job IDs, verified output digests, final state, error class and whether installation was requested/completed. Do not record the credential or imply that a remotely reported test result was run locally. After a restart, nonterminal records become `interrupted`, never successful; reauthentication and bound status reconciliation are required before continuing.

## Bounds, cancellation and retries

All bounds are enforced locally even when a service claims larger capacity. Check integer arithmetic before allocation. One active build per adapter is sufficient for v1; excess submissions return `busy`. These small initial limits permit deterministic acceptance without establishing future product maxima.

| Resource | Proposed v1 limit |
|---|---|
| Input files, dependencies, requested outputs | 256 files, 256 dependency entries, 16 outputs. |
| Input bytes | 1 MiB per file; 8 MiB total. |
| Request/result manifest | 64 KiB each decoded; control envelope 128 KiB; detached signature at most 512 decoded bytes. |
| Artifact bytes | 32 MiB per output; 64 MiB total, including the install manifest. |
| Local staging | 80 MiB per build, including frozen input and metadata; preflight available capacity, then enforce streamed quotas. No artifact archive extraction. |
| Diagnostics | 256 KiB total across the job; show a truncation marker and continue status processing without buffering excess text. |
| Connect/TLS, control call, transfer idle | 10 seconds, 30 seconds, 30 seconds respectively. |
| Whole build | 600 seconds from first submission attempt through verification, including queueing, transfers, retry delays and reconnects. Use monotonic elapsed time; wall-clock changes cannot extend it. |
| Polling and retry | Status polling no faster than every 2 seconds; at most 3 attempts per operation, with 1-second then 2-second retry delays. |

Cancellation takes precedence locally once accepted by the client: stop upload/download/polling, prevent the install handoff and discard unverified staging. Report `cancelled` promptly, without waiting for remote acknowledgement. If a job ID is known, attempt cancellation once within 5 seconds; retain `remote_cancel_confirmed: false` and show `Cancelled locally; remote job may still be running` if it cannot be confirmed. If submission was ambiguous and no job ID exists, show the same warning; the idempotency key permits later status reconciliation. A late success cannot restore a cancelled request or trigger installation. If an install action has already started, cancellation belongs to #43's install transaction, not the build request.

Retry only connection loss, HTTP 408/429/5xx and interrupted reads, within the attempt and total-deadline bounds. For 429, respect a valid `Retry-After` only if it fits the remaining deadline; otherwise fail with `rate_limited`. Never retry TLS identity failures, auth failures, protocol errors, signature/hash mismatches, resource limits or compiler failures automatically. A truncated artifact may restart **from byte zero** at most twice against the same verified manifest. Never combine partial files or accept an HTTP range response in v1.

Submit retries must reuse exactly the original ID, bytes and hashes and rely on the agreed service idempotency guarantee. Until that guarantee is available, an acknowledgement lost after transmission yields `submission_unknown`, with no automatic resubmission. After the 24-hour idempotency retention window, never replay automatically. An explicit user retry after a terminal failure creates a fresh request and repeats the disclosure; preserve the earlier failure record. Cancellation never causes a retry. Reconnect never changes the configured origin or credentials.

## Failure classes and offline behavior

The adapter's local states are `preparing`, `submitting`, `queued`, `running`, `downloading`, `verifying`, `verified`, `failed`, `cancelled` and `interrupted`. `verified`, `failed` and `cancelled` are terminal for that request. Transport success alone does not produce `verified`. Failures carry a local `error_class`, phase and safe fixed message, plus IDs when available; remote error strings cannot replace these messages.

| Error class | User-visible message | Recovery rule |
|---|---|---|
| `offline` | `Remote build unavailable: offline. Your project is unchanged.` | No upload and no automatic queue. User may explicitly retry when online. |
| `busy` / `limit_exceeded` | `Remote build limit reached: <local limit name>. Nothing was installed.` | Reduce input or wait for the active build; no automatic retry. |
| `invalid_input` / `unsupported_toolchain` | `Remote build inputs are invalid or the pinned toolchain is unavailable.` | Correct the declared snapshot/profile. |
| `tls_unavailable` / `tls_identity` | `Cannot authenticate the build service. No build data was sent.` | Repair time/entropy/trust or endpoint configuration; no bypass. For a failure after an earlier authenticated transfer, instead say `Build service authentication failed; transfer stopped. Nothing was installed.` |
| `auth_expired` / `auth_required` | `Build-service credential expired or was revoked. Sign in again.` / `A build-service credential is required.` | Clear expired/revoked credential; no auth retry. |
| `forbidden` | `This credential is not allowed to perform this build operation.` | User changes scope/account; no automatic retry. |
| `rate_limited` / `service_unavailable` | `Build service is rate limited.` / `Build service unavailable; retry limit reached.` | Bounded transient retries only. |
| `timeout` | `Remote build timed out. Nothing was installed; remote cancellation may be unconfirmed.` | Stop all local work, best-effort remote cancel; explicit new build only. |
| `submission_unknown` | `Build submission was not confirmed. The service may still be building; no second job was submitted.` | Reconcile original ID; do not guess success. |
| `build_failed` | `Remote compilation failed. Nothing was installed.` | Show bounded sanitized diagnostics separately; edit inputs. |
| `protocol_error` / `binding_mismatch` | `Build-service response is invalid or belongs to another request. Nothing was installed.` | Discard response/staging; no automatic retry. |
| `integrity_failure` / `untrusted_signature` | `Remote artifact verification failed. Nothing was installed.` | Discard staging; inspect service/trust before explicit retry. |
| `download_incomplete` | `Remote artifact download is incomplete. Nothing was installed.` | After allowed full-download retries are exhausted, discard partial files. |
| `install_rejected` / `storage_failure` | `Downloaded application failed install validation.` / `Build staging could not be saved. Nothing was installed.` | Preserve prior install; correct input or available storage. |

When already offline, disable the remote action with the explicit offline message and keep editing, navigation and installed applications usable. Do not claim a cached artifact is a new build or silently invoke another service. A user may separately choose an already verified cached result for installation only after rechecking its byte hashes, current signing trust, expiry, request identity and #43's rules. Loss of connectivity during a job follows bounded retries and becomes a visible terminal failure; reconnect does not silently resume after that failure, cancellation or restart. Missing prerequisites report `Remote builds are not available in this system image` before requesting credentials or uploading.

## Acceptance fixture rows (specified, not executed)

The future harness uses fake time, fake transport, a signer/verifier test double and an install spy; it does not contact a public service. Signature fixtures must additionally run through the approved real crypto verifier once selected. Base fixture F: service `fixture-builder`, origin `https://builder.example`, request ID `00000000000000000000000000000001`, job `job-1`, source `src/main.txt` with exactly the three ASCII bytes `abc`, toolchain `fixture-cc` version `1.0.0`, target `fixture-abi-v1`, and fixture SDK bundle bytes exactly ASCII `abc`. Their SHA-256 is `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`. Also declare `build.json` with role `build_config` and bytes `{}`, sorted before `src/main.txt`; set `recipe_path` to `build.json`, `entry_path` to `src/main.txt`, profile `debug`, revision null, dependencies empty and limits equal to the v1 table. The fake builder interprets this fixture recipe; it is not a real compiler invocation.

F declares `app` at `out/app.bin` and `manifest` at `out/install.json`. The app payload is exactly ASCII `abc`; install-manifest bytes are exactly ASCII `{}` (two bytes), with digest `44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a`. These deliberately opaque payloads use an accepting installer test double for the happy adapter path, not a claim of a valid executable or #43 manifest. Freeze the actual request JSON bytes and compute their digest in the harness; copy that digest to every bound response. Sign the exact result-manifest bytes with an independently provisioned fixture key. Set clock to `2030-01-01T00:00:10Z`, completion to `2030-01-01T00:00:00Z` and expiry to `2030-01-01T01:00:00Z`. Each row changes only the stated part of F. No fixture uses real credentials.

| Scenario | Concrete input/event | Expected outcome/status and assertions |
|---|---|---|
| Explicit remote happy path | F; token `FIXTURE_SECRET`; 202, queued, running, signed success; both payloads complete. | `verified`; Remote label present before first byte and in saved result; exact toolchain/digests retained; install spy has zero calls until separate install action. |
| Snapshot changes during upload | Freeze F, then workspace source becomes `abd`. | Upload/hash remain `abc`; result binds frozen F, UI identifies that snapshot, workspace is not overwritten. |
| Tampered artifact | Signed F manifest still declares app digest for `abc`; download `abd` (same length). | `failed/integrity_failure`; discard all staged outputs; install spy zero calls; no retry. |
| Forged or missing signature | Correct output hashes, signature absent or made by an unconfigured key. | `failed/untrusted_signature`; no install handoff or download of unverified output. |
| Wrong request or toolchain | Valid fixture-key signature, but request ID ends in `02` or toolchain version is `1.0.1`. | `failed/binding_mismatch`; no artifact accepted, no install call. |
| Expired credential | First authenticated submit returns HTTP 401 with body echoing `FIXTURE_SECRET`. | `failed/auth_expired`; token cleared; no second submission; sentinel absent from UI, logs and saved record. |
| Invalid service identity | Wrong-host TLS certificate before submit; repeat with unavailable trusted time. | `failed/tls_identity` or `failed/tls_unavailable`; zero source/credential bytes transmitted, zero install calls. |
| Deadline timeout | Status remains queued; advance monotonic time from 0 to 600 seconds. | `failed/timeout`; no polling beyond deadline; best-effort cancel bounded by 5 seconds; unconfirmed remote cancellation disclosed. |
| Partial download exhausted | App declares 3 bytes; each of three HTTP 200 attempts yields only `ab`, then EOF. | `failed/download_incomplete`; three downloads starting at offset zero, delays 1 then 2 seconds, no partial file handed off. |
| Partial download recovered | First attempt ends after `ab`; second returns full `abc`, with unchanged signed manifest. | `verified`; first partial discarded, complete bytes rehashed, no byte concatenation. |
| Oversized stream | Signed manifest declares app length 3; response streams `abcd`; also test declared artifact 33554433 bytes. | `failed/integrity_failure` for extra byte, `failed/limit_exceeded` for cap; bounded storage and zero install calls. |
| Invalid install path/ABI | Signed result contains path `../app.bin`, duplicate output, or target `other-abi`. | `failed/protocol_error` or `failed/binding_mismatch` before handoff; no outside-path write. |
| Unsafe but correctly signed app | F with real #43 validator rejecting its opaque bytes. | `failed/install_rejected`; adapter integrity success never substitutes for executable/manifest validation. |
| Cancel races with success | User cancels while downloading; DELETE fails; late signed success arrives. | Terminal `cancelled`, warning about remote job, staging discarded, no install and no automatic retry. |
| Ambiguous submit | Service creates `job-1`, then response is lost. | With agreed idempotency, identical replay returns `job-1` and server execution count is one; without it, `failed/submission_unknown` and submit count one. |
| Reused ID, changed bytes | Resubmit F ID with source `abd` and updated request digest. | HTTP 409 maps to `failed/binding_mismatch`; original job unchanged. |
| Offline start / mid-job loss | Transport offline before submit; separately lose connection during status polling for all three attempts. | First `failed/offline` with zero upload; second `failed/service_unavailable`; project/editor and installed app remain usable. |
| Rate-limit exceeds deadline | At elapsed 599 seconds, HTTP 429 with `Retry-After: 10`. | `failed/rate_limited`; no 10-second wait, no request after deadline. |
| Expired cached result / revoked key | Recheck F at `2030-01-01T01:00:01Z`; separately revoke its signing key before install. | `failed/untrusted_signature` for either trust-policy rejection; no install, even with cached matching hashes. |
| Restart before completion | Persist state `running`, terminate adapter, restart offline. | `interrupted`, remote location retained; no successful/install state, no silent submission or credential persistence. |

## Reconciliation and remaining gates

| Prerequisite / owner | Contract to reconcile after accepted outcome merges | Required implementation evidence |
|---|---|---|
| [#53 device](https://github.com/AMisljenovic/templeos-rs/issues/53), [PR #90](https://github.com/AMisljenovic/templeos-rs/pull/90) | Merged host-only queue logic does not define a usable build transport. Reconcile guest device lifecycle, DMA ownership, disconnect/reset and bounded buffers with modern process isolation. | Real guest network traffic, reset/disconnect and buffer-exhaustion cases without corrupting unrelated processes. |
| [#54 IP/DNS/TCP](https://github.com/AMisljenovic/templeos-rs/issues/54), [PR #108](https://github.com/AMisljenovic/templeos-rs/pull/108) | Unmerged codecs are not consumed. Reconcile accepted address/DNS/TCP APIs, streaming backpressure, EOF/error mapping, monotonic deadlines and cancellation. | Acceptance outcome merged, followed by guest upload/download, truncated streams, reconnect and deadline fixtures using its actual APIs. |
| [#55 HTTPS/TLS](https://github.com/AMisljenovic/templeos-rs/issues/55) | Reconcile HTTPS framing, origin/certificate/hostname checks, clock tolerance, entropy, trust-root lifecycle, approved SHA-256/signature components and key provisioning/revocation. No custom cryptography or new dependency is authorized by this proposal. | Accepted TLS outcome merged; wrong-host/expired certificate, missing time/entropy, truncation, real signature vectors and secret-redaction tests. Record approved algorithm and implementation before adapter work. |
| [#43 installation](https://github.com/AMisljenovic/templeos-rs/issues/43) | Reconcile actual install manifest/ABI, normalization rules, private staging and credential-store location, immutable handoff, atomic activation, recovery and storage quotas/durability. No installer API or filesystem guarantees are invented here. | Accepted install outcome merged; invalid executable/path/privilege rejection, byte-replacement race, interrupted write/reboot recovery and prior-app preservation. |
| #57 service profile and harness | Choose one real service, agree wire schema, sandboxed pinned build recipe and no undeclared network inputs, idempotency window, retention, source disclosure and credential provisioning. Record the fixture command and real-adapter acceptance command in #57 before implementation launch. | Execute the fixture rows with recorded command, source/head, fixture identities and output. Then perform an authorized real-service smoke build, explicit disclosure, cancellation and verified install in a disposable VM. |
| Coordinator documentation/review | Shared plans and CLAUDE.md are deliberately outside this file's ownership. The coordinator records accepted decisions and partial coverage after review; AD14/#57 remain incomplete. | Exact-head review and applicable repository checks after implementation; update shared plans only with evidenced runtime outcomes. |

This preparation modifies only this document. Its validation is document/link checking and `git diff --check`, recorded with exact results in the PR. The fixture rows are specifications, not passing tests. No Cargo, compiler, kernel, VM, networking or TLS validation is claimed. At this checkpoint the owner yields in dependency-wait; resume in the same thread/worktree after the required accepted outcomes merge, update the base, reconcile this proposal and run affected gates. Do not close #57 on the strength of this preparation.
