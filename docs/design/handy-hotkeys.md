# KORUS Handy Hotkeys

## Problem Statement

Using the HANDYGroupware8 document toolbar repeatedly requires switching from the keyboard to the mouse. Available commands vary with the document state. A shortcut based on position could activate a different command in another window.

## Solution

Build a standalone Rust tray application for Windows. Offer direct shortcuts and Office-style key tips for the foreground XSAppr.exe document window. Support all document modes, including drafting, approval, in-progress review and receipt. Ship a per-user installer through public GitHub Releases.

## User Stories

- As a reviewer, I can open document information with the same shortcut across document modes.
- As an occasional user, I can tap Alt to discover shortcuts and choose a command without moving the mouse.
- As a document handler, I can rely on HANDY's own confirmation dialogs and retain control of the final decision.
- As a user, I can change shortcuts, pause the helper and choose whether it starts with Windows.
- As a user, I can finish work before a downloaded update takes effect.

## Implementation Decisions

### Target and command execution

Use Windows UI Automation from Rust. Match the foreground process, document window and toolbar, then resolve a unique visible, enabled button by its accessible name within that toolbar. Give each action a stable internal identifier and verified names per mode. Treat toolbar ID 2 as an observed hint. Revalidate the foreground window and button immediately before invocation. Skip missing, ambiguous, disabled or stale targets. Never act on a background window or through a modal dialog.

First verify that invoking 문서정보·결재선·수신자 지정 opens the same dialog as a mouse click. Alt+I is a candidate pending conflict testing. If invocation fails, report the unsupported command and investigate before enabling it. Never retry an uncertain invocation. Leave all native prompts to the user. For approval, receipt, rejection and recall, verify the normal click behavior in a controlled setting before assigning defaults. Disclose actions that take effect immediately in settings.

### Keyboard behavior

Scope input handling to eligible foreground windows. Preserve unrelated input and native shortcuts, including Alt+Tab and Alt+F4. Trigger once per physical press and suppress repeat until release. Use physical letter keys consistently under Korean and English input modes. Prefer English mnemonics, leave unverified or conflicting defaults unbound, and keep the same command mapping across modes.

Run a direct chord immediately. A solitary Alt tap shows non-activating key tips anchored to eligible buttons. Pressing the displayed key executes the command once. Show the full chord for custom combinations, allowing that chord while tips are visible. Escape or a second Alt cancels. Dismiss on focus, toolbar or modal changes. Preserve normal Alt behavior where the helper is inactive. Verify native menu interactions before shipping.

### User controls

Run one instance per user. The tray offers pause/resume, current shortcuts, settings, launch at sign-in (off by default), about and exit. A native desktop settings window supports rebinding, per-action enablement, reset, import and export. Keep one user-local TOML configuration. Validate duplicate bindings, reserved keys and invalid entries before applying changes. Apply valid edits and imports immediately, retain the last valid configuration on failure and show the offending entry. Key tips and the list use the same active mapping.

### Distribution and privacy

Trigger a GitHub Actions Windows release build on a version tag. Publish the installer, release notes and signed update metadata to kadragon/korus-handy-hotkeys. Check for stable releases on startup and daily while running. Download newer versions in the background. Verify a signed manifest binding the version, platform and installer digest against a trusted key shipped with the application. Verify the staged installer again before installation. Keep signing material out of the repository and restrict signing to release jobs.

Apply a verified update only on explicit tray Exit, after the helper stops. Never close HANDY. Defer installation on crashes or system shutdown. Keep the current version usable offline or after verification failure. Preserve settings across upgrades. Report update status in About.

Limit network activity to release checks and downloads. Never collect document text, titles, attachments or personal data. Do not log keystrokes. Use synthetic fixtures and keep institutional records, screenshots and local settings out of the public repository.

## Alternatives rejected

- Modifying vendor binaries or using fixed coordinates couples execution to a specific build or layout.
- C# and Python were considered. Rust fits the chosen native resident utility and avoids a separate interpreter installation.
- System-wide shortcut registration risks interfering with other applications. Always-visible overlays obscure the toolbar.
- Fixed mappings and file-only settings lack interactive conflict feedback.
- Portable-only delivery omits the requested installer. Immediate update restarts interrupt active work.
- Private release hosting adds authentication or separate infrastructure for public distribution.

## Testing Decisions

- Exercise shortcut handling through a simulated foreground window, toolbar and command receiver. Assert one invocation for a held key and zero for focus changes, duplicate names, disabled targets, dialogs and unrelated apps.
- Test configuration round trips, rejected imports, live changes, key-tip cancellation and Korean/English key equivalence. Test update decisions with signed synthetic releases, corrupted files, older versions, offline operation and explicit versus unexpected exits.
- Run cargo fmt --check, cargo clippy --all-targets -- -D warnings and cargo test on Windows once the Rust project exists.
- Manually compare the information dialog opened by mouse, direct chord and key tips. Verify placement across display scaling and multiple windows. Test each document mode as it becomes available. Record only mode, action, outcome and client version. Use synthetic or authorized test documents for state-changing operations.
- On a clean Windows test account, verify installation, optional startup, pause, exit, upgrade with retained settings and uninstall. Check that an invalid package never launches.

## Out of Scope

- Browser shortcuts, unattended processing, automatic confirmation and modifications to HANDY.
- Sending usage analytics or synchronizing settings through a cloud service.
- Production implementation during this planning phase.

## Further Notes

The observed HANDYGroupware8 XSAppr.exe version 1.0.0.48 exposed 19 toolbar buttons in one in-progress window, 10 enabled and 9 disabled. Accessibility discovery alone does not establish successful invocation. Other modes, shortcut conflicts and update installation remain unverified. Treat first successful non-mutating invocation as the prerequisite for expanding coverage.
