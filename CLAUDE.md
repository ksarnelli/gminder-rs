# GMinder

Outlook-style desktop reminders for Google Calendar: Rust and Tauri 2, with plain HTML, CSS and
JavaScript pages. Windows only, for the owner's own use. `README.md` covers using and building it,
[DECISIONS.md](DECISIONS.md) says why it is the way it is. Read that before changing direction.

## Rules

- **Never take focus or make noise on the owner's desktop.** Don't launch the app there to test it.
  Use the hidden desktop (below), and don't trigger sounds or speech.
- **Don't run a non-demo exe while the owner has GMinder open**, not even hidden: single-instance
  makes the open one show its window. Compiling is fine, and the demo build doesn't do this.
- Don't stop a GMinder you didn't start.
- The repo is private and belongs on the owner's personal GitHub account, never an organization's.
  Push only to `origin`; `old-fork` and `upstream` are the public original.
- Never commit OAuth clients, tokens or real calendar data. Screenshots in `docs/` use demo data.

## Commands

```powershell
cargo clippy --all-targets
cargo clippy --all-targets --features demo
cargo test
python tools/hidden/run.py tools/hidden/check.mjs    # GUI check on a hidden desktop
cargo build --release                                # target\release\gminder.exe
```

The GUI check needs Python and Node, saves screenshots in `target/hidden/`, and can be extended by
passing another script. It doesn't cover Google sign-in, syncing, sounds or the tray icon.

## Releasing

1. Raise `version` in `Cargo.toml`, the only place it's set: minor for a feature, patch for a fix.
   Run a build so `Cargo.lock` follows, and add an entry to `CHANGELOG.md`.
2. Run the commands above and commit.
3. **Then** build the release. `build.rs` puts the current commit in the exe, and a build made
   before committing says "with uncommitted changes" in About.
4. Tag the commit `v<version>`, and push it and the tag.

## Easy to break

- **Locks:** `App::saving` before `App::state`, and never touch a window while holding `state`. The
  main thread may be waiting for it.
- **Creating a window** from a command or event handler deadlocks. `src/windows.rs` does it on a
  thread of its own.
- **`src/model.rs` has no I/O and no clock.** Pass the time in, and test reminder rules there.
- **A new field on `Event` or `Settings`** needs a serde default, or saved files stop loading.
- **A new command** goes in three places: `generate_handler!` in `src/main.rs`, the list in
  `build.rs`, and the `capabilities/` file of each window that may call it.
- **A new setting** needs a field in `Settings` and an element with `data-key="its_name"` in
  `ui/settings.html`. `ui/settings.js` loads and saves it from there.
- **Text from Google is untrusted.** Put it in pages as text, never HTML. Open only the links
  `src/google.rs` accepts, and never read a title out as speech markup.
- **Alert sounds must be local files.** A network path would send out Windows credentials.
