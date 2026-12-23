# Verification record

Run with `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Simulated / automated (Linux, this machine)
- 23 tests pass, 2 ignored (live). Clippy clean.
- Covers: persistence, backup/restore incl. attachments, transcript pagination and run isolation, transactional run start/finish with injected faults, interrupted-run recovery, schedule missed-occurrence policy, cancellation (closed pipes, child tool process, blocked git hook), missing-CLI failure, single-instance lock, ACP handshake/permission/malformed output, UI state races (stale events/diff), read-only transcript.

## Live provider checks (separate from the above)
- Claude Code returned `WISE_SMOKE_OK` through Wise in an isolated worktree, re-run on the final launch code (2026-12-13).
- Codex returned `WISE_SMOKE_OK` once, on an EARLIER version of the launch code. Re-run on the final code (2026-12-13) it launched and started a turn, then the provider refused with "usage limit reached", so Wise correctly marked the run Failed. Codex needs a re-run after its limit resets. (opt-in: `WISE_RUN_LIVE_AGENTS=1 cargo test -p wise-runtime --test local_flows live_ -- --ignored`).
- NOT verified live: code-editing tasks, resume, provider approval prompts, ACP with a real agent.

## Native UI (Xvfb, X11)
- Screens rendered and inspected; issue-edit/save, transcript select/copy/paste, Ctrl+K, and Quit exercised via synthetic X input.
- NOT verified: Wayland, real tray host, desktop notifications, keyboard-only navigation end to end.

## Desktop pet (Xvfb, X11, 2026-12-23)
- Exercised with synthetic input against the demo data: switched on in Settings, a background run that failed and one that completed, click on a notice (opens the Inbox), right-click → Hide pet (saves the setting), drag (quick, slow and after hovering; place saved), Back to the corner, a theme change, "Keep it when nothing is happening" off, hidden while idle and back for an approval, exit on Quit. The window's background is transparent. About 31 MB in a debug build.
- Hovering, in a headless GNOME 50.1 Wayland session with every composed frame recorded (2026-12-24): no black frame in 44 first hovers after a fresh start, in 16 repeated hovers on a 240 Hz screen (the version before had one in all 16), or at the screen's edges. Clicks beside the robot reach the window behind it. Start, hide and show, menu and drag work as before, also when the pet is the first X11 program of the session. About 1% of one core in a debug build. Scale 1.5 and 2, and a screen without a compositor, on Xvfb.
- NOT verified: a GNOME or KDE session on a real screen, fractional scaling on Wayland, several monitors, Windows, macOS.

## Offline
- `unshare -rn cargo test --workspace --offline` (no network namespace): all 23 tests pass. Live provider tests excluded.

## Not verified
- Windows and macOS builds. Tray code for them is unbuilt on this machine.
- Linux release tarball builds (`scripts/package-linux.sh`, 7.9 MB) and contains the binary, licenses and docs; it was not installed or launched from the tarball. macOS/Windows scripts have not been run.

## Open release blockers
- License texts: 51 of 370 dependency packages ship no license file, so `dependency-licenses/` is incomplete. MIT/Apache-2.0 require the text to be distributed; fill these in before publishing a release. (Several are probably Windows/macOS-only crates.) `option-ext` is MPL-2.0 and is used unmodified.
- Tray: close-to-tray and tray Quit were never tested against a real tray host.
