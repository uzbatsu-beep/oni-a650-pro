# A650M-03 — Session Recorder & Diagnostics
Approved 2026-11-30, EI-45–63 (owner requested compact implementation, one PR 03.A–D, no merge before review).
| ID | Decision |
|---|---|
| EI-45 | Rust source of observed data |
| EI-46 | Telemetry, Communication, Events, Operations, Markers |
| EI-47 | No extra Modbus requests |
| EI-48 | Bounded queue, independent storage worker |
| EI-49 | *.odrec.jsonl + CSV; no SQLite |
| EI-50 | Diagnostic / Telemetry / Full |
| EI-51 | Manual start; Telemetry default |
| EI-52 | Existing Diagnostics tab |
| EI-53 | UTC, monotonic time, RAW, quality, session ID |
| EI-54 | TX/RX, errors, RTT min/avg/p95/max |
| EI-55 | Actual operations and SafetyGuard denials |
| EI-56 | Snapshot job and snapshot ID correlation |
| EI-57 | Observed faults/states, no inferred clearance |
| EI-58 | 100 MiB limit, 4096 queue, 250 ms UI |
| EI-59 | Partial recovery, offline viewer |
| EI-60 | Redact password RAM/EEPROM and overlapping raw frames |
| EI-61 | Session change ends recording |
| EI-62 | F15.08 unknown -> RAW only, known 0 signed/1 absolute |
| EI-63 | Combined 03.A–D, separate 03.E |
## Implementation contract
One active recorder per actor, file created via native dialog, create_new (no overwrite). Header/ordered records/footer, UTC and monotonic microseconds, connection identity and sequence/correlation. Storage worker computes counters and typed error categories, P95 upper 1ms histogram bucket capped at 60s, successful RTT only; wire time excludes interframe guard; complete write count, full response count (partial/invalid MBAP header not a full RX), attempted exchange separately. No retries or schedule change. Capture actual responses and explicit invalid/unknown quality; existing UI animation in simulator is not native telemetry. Unknown frequency mode is not inferred; only observed F15.08 read enables engineering frequency; writes invalidate context. Full mode raw frames only, other modes capture errors/events/operations, telemetry mode adds decoded monitored channels. Successful ordinary FC03 persisted as communication only in Full. No extra queries for warning/power/speed/frequency mode. Worker queue saturation terminates with queue_full, size limit terminates with size_limit, file error marked failed; incomplete tail readable, interior corruption rejected. 250-row pages, bounded line length, 100 MiB input limit; offline rescans on page/filter, no database. Existing audit remains in place; new recorder accepts only allowlisted fields, no arbitrary errors/raw legacy audit. File paths and operator comments may be sensitive; keep local. Force kill/power loss can lose buffered rows. Native close guard requires stop/finalization.
## Acceptance SR-01–28
01 start/stop; 02 modes; 03 UTC/monotonic; 04 RAW/sign/scale; 05 quality; 06 TX/RX; 07 error types; 08 RTT; 09 state; 10 fault observe/clear; 11 SafetyGuard; 12 command/outcome; 13 snapshot linkage; 14 marker; 15 loss/recovery; 16 session change; 17 overflow; 18 size; 19 filesystem error; 20 partial; 21 offline; 22 CSV; 23 no new requests; 24 performance (measure preview.9 vs recorder off/on at MBAP Block7 50ms); 25 secret redaction; 26 simulated vs physical; 27 CI; 28 hardware.
## Scope and limitations
No additional polling, no new drive commands, no history registers or pre-trigger capture, no automated migration. No independent Windows/hardware performance measurement yet. Review remaining gaps: simulator telemetry is only actual Rust transactions, not browser animation; partial RX bytes not available from existing read helper; distinguish write outcome unknown from transport category via write context; current UI monitor frequency interpretation unchanged; full dashboard chart and broader source-operation tagging not implemented in initial commit. Add deterministic transport fixtures, queue/disk error tests and confirm native dialogs/close, viewer integrity, performance before acceptance. 

## Follow-up hardening
Status/close guard now use separate RecorderRegistry, no Drive Actor mutex on local 250ms status polls. Start serialized across dialog; stop/marker scoped to recording ID. Model in header; reader rejects trailing data after footer and exposed sensitive structured fields. Full mode records all communication including FC06 separately from operation outcomes. Non-monitor successful reads and write results recorded as operations; failure telemetry has no raw/value; sampling interval measures fresh monitor U00.00 only. Frequency context is intentionally RAW-only until F15.08 is observed within recording (no new queries). Queue overflow test deterministic; create_new preserves existing files; missing directory errors tested. MBAP fixture asserts exact wire requests, typed exception, redaction, marker, stale ID, denied write, fault transition, session boundary, CSV. No mid-stream disk fault injection or hardware performance benchmark yet. RTT is software wire-exchange duration, not a hardware timestamp. A write attempt without validated echo is flagged write_unverified independently of underlying failure type.

## Status 2026-12-05
03.A–D merged PR #28; main after control fix passes Windows CI 46636922685. 03.E remains incomplete; see A650M_03E_ACCEPTANCE.md. Manual control preflight reads introduced by PR #30 are operator operations, not recorder-generated polling. Existing recorder limitations remain.
