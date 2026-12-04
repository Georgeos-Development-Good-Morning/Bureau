# Installer, migration and rollback (M1 stage F)

`build.sh` (WSL) builds `target/installer/Bureau-Setup-<version>.exe`: a per-user NSIS installer
(non-solid LZMA, PE version info, no admin) that puts `Bureau.exe`, `bureau-cli.exe`,
`WebView2Loader.dll` and `installed.marker` in `%LOCALAPPDATA%\Programs\Bureau`, the folder the
Python app's Inno Setup used. Same folder means the Run entry, Start menu entries and Claude hook
commands (`.../Bureau/bureau-cli.exe claude-hook`) keep working with no rewriting.

Arguments: `/S` `/SILENT` `/VERYSILENT` (no windows), `/UPDATE=1` (close the running app first and
start it again after), `/DIR=<folder>`; `/SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS` are
accepted and ignored.

All decisions are in `bureau-cli` (`installer.rs`, `bureau_core::migrate`), tested without
running any installer; `bureau.nsi` only calls them:

| Command | What it does |
|---|---|
| `bureau-cli stop-app --exe P` | `WM_CLOSE` to the `BureauCompanionTray` window **owned by the program at P** (title alone is never enough); waits for the process to end. Exit 3 if it won't close. |
| `bureau-cli migrate check` | Says whether a Python install is registered. Changes nothing. |
| `bureau-cli migrate apply --exe P` | Closes the Python tray, keeps a verified copy in `%LOCALAPPDATA%\Bureau\rollback\`, copies the config files to `...\Bureau\migration\config-backup-<time>\`, runs the Inno uninstaller quietly, puts the Run entry back (pointing at P) if it was on. Exit 20 when it migrated. Stops before changing anything if the app won't close or the copy fails. The config, pinned certificate and keychain are never written. |
| `bureau-cli rollback` | Closes Bureau, removes the Rust files, restores the Python files, Start menu folder and Apps & features entry from the copy, sets autostart to the Python exe if either app had it on, then deletes the copy. |
| `bureau-cli migrate cleanup [--force]` | Deletes the copy once it is 24 hours old (or now). |
| `bureau-cli shortcut --lnk L --target T` | Writes a `.lnk` carrying the AppUserModelID `dev.bureau.companion`. |

The uninstaller removes the program files, shortcuts, its own registry keys and the Run entry
(only if it is ours). It leaves `%APPDATA%\bureau`, the Credential Manager entries and the kept
copy of the Python app.

## Manual install checklist (nothing here has been run yet)

1. Build: `companion-rs/installer/build.sh` (WSL). Compare `Bureau-Setup-0.3.0.exe.sha256`.
2. Quit the Python tray. Close nothing else. Note `%APPDATA%\bureau\config.toml`'s SHA-256.
3. Run `bureau-cli migrate check` from the Python install: it should name the Python version and folder.
4. Run the installer. Expect: Python app gone from Apps & features, `Bureau` (Rust) listed instead,
   `%LOCALAPPDATA%\Bureau\rollback\` present, config.toml hash unchanged, Start menu "Bureau" and
   "Return to the Python version" entries, Run entry present if autostart was on.
5. Start Bureau from the Start menu: tray icon, `bureau-cli doctor`, the board connects with no re-pairing.
6. A Claude Code prompt: the old hook command still reaches the board (agent card).
7. Run the installer again with `/S /UPDATE=1` (a self-update): the app closes and starts again.
8. Rollback: `bureau-cli rollback` (or the Start menu entry). Python app is back, Run entry points at it,
   config unchanged, the Rust files are gone (a `*.old` file may remain until next start).
9. Install the Rust build again, run for 24 hours, then `bureau-cli migrate cleanup`.
10. Uninstall from Apps & features: files and Run entry go, `%APPDATA%\bureau` stays.
