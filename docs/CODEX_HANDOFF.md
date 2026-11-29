# Handoff — 2026-11-29
Base main b4ffbb88 (PR #23 merged, CI 46288430472 PASS). Current branch feat/a650m-02b-snapshot-acquisition. Owner approved EI-01–32 including power mismatch warning, no RO/restricted transfer, no automatic migration, and all SA-01–20. User requests compact development and continuation in Codex. No merge until verification/approval.

## Implemented in this branch
Typed errors from IO/Modbus while retaining legacy String IPC; native JobManager with one worker, snapshot lease, progress, cancel, status, result. One FC03 per target, nameplate first, F15.08 context before U00, raw-only when mode missing, symmetric JSON limit. Actor gates ordinary reads (IPC), writes, EEPROM and unlock; monitor returns paused null telemetry. Minimal JS client and real monitor pause rendering. Tests: simulator (partial/full), lease, stale IDs, JS contract, local MBAP invalid header/exception/timeout and RTU-over-TCP cancel/second start with exact wire fixtures. No new dependencies, no release.

## Review and continuation
1. Inspect branch diff, CI and actual test logs; fix failures before merge. Local Rust compilation and hardware verification not performed by chat. Test matrix is not accepted yet.
2. Review race boundaries: start vs disconnect/cancel/write, no lock held across full job, stale result retained after session change, no reopening inside job. Review new deterministic gateway fixtures (MBAP/RTU-over-TCP: wire order, exception, timeout, invalid response, cancellation, second start); add deterministic mid-job session change and remaining raw-only/size-bound tests if absent. Serial physical QA separately. Validate F15.08 and rating reads on hardware. Check simulator pause/UI gap, UI timer in 02.D, finalization/error and export size bounds. Existing monitor may resume its normal recovery after job completion; no retries within job.
3. After 02.B review, 02.C comparison engine (Snapshot/ODS/Factory, raw and enum, missing vs zero, rating warnings; raw_only and unknown context not comparable; U00/U01 excluded by default). Then 02.D production tab, 250ms local status poll and snapshot file dialogs/CSV; retain last result before new job. 02.E Windows and hardware acceptance. Combine related substeps, avoid unnecessary approval cycles; owner has not approved merging this PR yet.
4. Known limitation: snapshot start revokes write unlock and clears EEPROM preview; this is conservative implementation choice to confirm. Last job only; no database. No full UI yet. No universal loader. Version preview.8 remains unchanged.

## Verification
Run cargo test --locked --no-default-features, node --test ui/tests/*.test.cjs, python tests; inspect Windows workflow. Record CI run and results here or in follow-up commit. No independent local compile, Windows or physical tests conducted in chat at time of creation.

Follow-up commit: added gateway tests in src-tauri/tests/snapshot_gateway.rs, full simulator plan, bounded name/firmware, monitor pause text cleared on resume. PR #24: https://github.com/uzbatsu-beep/oni-a650-pro/pull/24. Initial CI run 46291412460 was in progress; verify latest head's own run (not initial run). No merge.
