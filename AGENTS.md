# Engineering instructions for Codex and contributors
- Read ROADMAP.md, docs/A650M_02_SNAPSHOT.md and docs/CODEX_HANDOFF.md before changing code. Review current PR and CI, do not assume the handoff is newer than Git.
- A650M only. Other ONI models are research-only. No universal runtime/import, schema expansion or new transports without owner approval.
- Preserve existing SafetyGuard, session checks, signed frequency semantics, ODS compatibility, H00 EEPROM, polling modes, themes. Never add FC06/EEPROM operations to snapshots/comparison. Read-only/restricted values are not migration settings. No automatic scaling by drive power.
- Use existing actor/Modbus transport; typed failures, no retries/reconnect within snapshot, release actor mutex between requests. No bus access through offline comparison.
- Windows-first checks: cargo test --locked --no-default-features (src-tauri), node --test ui/tests/*.test.cjs, python -m unittest discover -s tools/profile_tests; use existing Windows workflow and artifact. Record exact status; do not claim hardware tests from simulation.
- Update ROADMAP and handoff when scope, implementation, tests or blockers change. One coherent PR per agreed stage; no release/version change or merge without explicit approval. No secrets or real installation addresses in fixtures.

- EI-33–44 approved: combined 02.C+D. Comparison must stay offline, strict A650M catalog, no ODS editor mutation, no FC06. Read only values are evidence, never transferable. Unknown nameplate/frequency context must stay unknown; CSV must match the selected source pair and filter. Native dialogs only; protect unsaved snapshots; no SQLite. See handoff for exact outstanding QA.

- EI-45–63: passive Rust recorder, no extra Modbus traffic, no disk I/O under actor Mutex, bounded queue and explicit terminal errors, no secret frames or unfiltered audit/error text. Session change ends recording. Unknown F15.08 remains RAW-only. Do not claim full simulator UI animation is physical telemetry. See docs/A650M_03_RECORDER.md and latest handoff.

- Current acceptance gate: read docs/A650M_FIX01_ACCEPTANCE.md and docs/A650M_03E_ACCEPTANCE.md before control/recorder work. Keep submitted operator reports distinct from unsubmitted UI selections and automatic CI. No physical PASS from echo alone; no automatic motion or source switching. Preserve historical release notes; record unreleased changes separately.
