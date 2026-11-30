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
