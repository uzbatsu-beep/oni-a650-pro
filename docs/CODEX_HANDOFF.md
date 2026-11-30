# Handoff — 2026-11-29, 02.C + 02.D
Base main 79834c116e2177ad1836a8e6b70888ef7863781c, PR #24 merged. Main CI 46292639431 SUCCESS. Previous PR final CI 46291890619: Python 10/10, Rust 53/53, JS 23/23, Windows build/startup/artifact PASS. WSAECONNRESET fixture corrected (6c81c4a5). Prior evidence in PR #24 comments. Owner approved EI-01–44; compact development, one combined PR, no merge before review, no release.
Current branch feat/a650m-02cd-snapshot-comparison.

## Implemented / review scope
- Pure Rust comparison of Snapshot/ODS Parameter Set/Factory, quality/status/raw/enum, rating warnings and restricted/RO classification; CSV generation from same source pair and explicit filtered code set.
- Native bounded open/save/export dialogs; remember last directory in UI settings; three-subsection workspace, 250ms Job ID polling, in-memory list, unsaved warning and explicit removal confirmation. No main editor changes or write API. No new dependencies.
- Tests added: Rust comparison, raw_only/size, deterministic session replacement between transactions, JS filters/plan; Windows workflow updated.
- UI and native Windows dialog review required; no independent local compile/hardware testing performed in chat. Validate close-window behavior (beforeunload alone is not guaranteed in WebView), unsaved result if IPC polling fails, monitor gap/resume (physical and SIM), scope/filtered CSV, file limits, ODS signed value contract, unknown defaults/enum, source identity, empty/malformed files. Verify actual CI of latest commit, not just main. If bugs are found, fix in this PR, update handoff and run CI.
- Conservative choices: ODS/Factory exclude all nonpersistent and RO entries; unknown mode and enum are incompatible; 24 in-memory sources; no automatic ODS application or migration. Do not assume equal nameplate authorizes writing.
- 02.E: Windows artifact manual acceptance PS-01–27 and SA-01–20, actual RS485, MBAP, RTU-over-TCP if available; two nominal sizes if available. Mark NOT RUN where necessary. Keep old preview.8 release unchanged until approval.

Follow-up: native unsaved retention (up to 24), idempotent retain/release, pending job recovery, close-request guard and native warning; IPC errors do not abandon known job. UI restores same-session simulated readings and shows gap; verify physical and simulator in Windows. Existing status polling remains 250ms. All unsaved results are memory-only until explicit Save; force kill/power loss not protected. Verify full Windows CI on latest commit. 

CI fix: initial run 46294243748, head e69c2da8, Rust E0308 in comparison.rs:69 (str::replace second argument must be &str). Fixed decimal normalization with replace(',', "."). Additional hardening: bound imported header strings, prevent saving before retention completes, include source IDs/time/origin/ratings in CSV. No acceptance claimed; verify latest head's own Windows run.

## Update 2026-11-30 — 02.E
PR #25 merged, main 160e79f52639a263e333bd602d5d1fae8ddb0669. PR final CI 46294557981 SUCCESS (58 Rust, 25 JS, 10 Python; Windows artifact 15323930377). Manual acceptance not started. See [A650M_02E_ACCEPTANCE.md](A650M_02E_ACCEPTANCE.md) for block-by-block procedure, PS/SA mapping, offline fixtures, evidence and release gate. Preserve read-only; do not claim hardware PASS without logs. No release or runtime change in this documentation PR. Next: E-01, then E-02; record each result, fix defects before proceeding. Check main CI 46349080228.

## Acceptance outcome — 2026-11-30
Owner's interactive report: all 41 E-01.01–E-10.02 cases PASS; no recorded remarks, FAIL/BLOCKED/NOT RUN. Main CI 46349080228 SUCCESS at 160e79f5. Updated acceptance matrix in PR #26. Evidence is operator-reported; exact tested EXE SHA, raw logs, test environment/rating details and transport inventory not supplied independently. No changes to runtime, no merge, no release. Next: review/merge documentation, decide versioned Windows release separately, then discuss A650M-03 (session recorder and diagnostics). Do not reopen the deferred universal runtime or enable automated parameter migration without owner approval.
