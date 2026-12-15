# Installer, migration and rollback (M1 stage F)

`build.sh` (WSL) builds `target/installer/Bureau-Setup-<version>.exe`: a per-user NSIS installer
(non-solid LZMA, PE version info, no admin) that puts `Bureau.exe`, `bureau-cli.exe`,
`WebView2Loader.dll` and `installed.marker` in `%LOCALAPPDATA%\Programs\Bureau`, the folder the
Python app's Inno Setup used. Same folder means the Run entry, Start menu entries and Claude hook
commands (`.../Bureau/bureau-cli.exe claude-hook`) keep working with no rewriting.

Refuses to run as administrator (setup, uninstaller, `migrate apply`, `rollback`).

Arguments: `/S` `/SILENT` `/VERYSILENT` (no windows), `/UPDATE=1` (close the running app first and
start it again after), `/DIR=<folder>` (the self-update passes its own folder; the folder must be a local
absolute path with no `..` in it, and outside your user folder it is refused in silent mode and asked about otherwise); `/SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS` are
accepted and ignored.

A program file that is in use (Claude Code's hooks run `bureau-cli.exe` on every prompt and tool
call) is tried again for about 10 seconds (`replace_file.nsh`). If it stays locked the setup stops
with exit code 6, says which file, and after `/UPDATE=1` starts the installed Bureau again.
`bureau-cli.exe` is replaced first, so stopping there leaves the old version whole.

Exit codes: 0 done, 1 the migration stopped, 3 a running Bureau did not close, 4 the install folder
was refused (not a local absolute path, a `..` in it, or outside your user folder in silent mode; `bureau
self-update` explains this one), 5 run as administrator, 6 a program file stayed in use, 21 a Python
install it does not trust.

All decisions are in `bureau-cli` (`installer.rs`, `bureau_core::migrate`), tested without
running any installer; `bureau.nsi` only calls them:

| Command | What it does |
|---|---|
| `bureau-cli stop-app --exe P` | `WM_CLOSE` to the `BureauCompanionTray` window **owned by the program at P** (title alone is never enough); waits for the process to end. The class is only checked when `--class` is given; the installer doesn't give it, because the Python tray's class differs, so the program path identifies either. Exit 3 if it won't close. |
| `bureau-cli migrate check` | Says whether a Python install is registered. Changes nothing. |
| `bureau-cli migrate apply --exe P` | Closes the Python tray, keeps a verified copy of the Python app in `%LOCALAPPDATA%\Bureau\rollback\` (no copy of the settings: nothing writes them, and their hashes are compared before and after), runs the Inno uninstaller quietly, puts the Run entry back (pointing at P) if it was on. Exit 20 when it migrated, 21 when a registered Python install doesn't look like ours (not a local absolute folder, not `unins<3 digits>.exe` in that folder, no `Bureau.exe`): left alone and the installer stops. A registry entry whose folder is gone is ignored. Skipped by the installer on updates and over an existing Rust install. Stops before changing anything if the app won't close or the copy fails. If the Inno uninstaller fails, running the setup again finishes the job with the copy it kept; a copy that isn't of this app is set aside as `rollback.older-N`, not deleted. The config, pinned certificate and keychain are never written. |
| `bureau-cli rollback` | Closes Bureau, replaces the Rust files by the Python ones, all or nothing (only plain relative paths from the manifest, only into the folder of the Bureau.exe being replaced), Start menu folder and Apps & features entry from the copy, sets autostart to the Python exe if either app had it on, then deletes the copy. |
| `bureau-cli migrate cleanup [--force]` | Deletes the copy once it is 24 hours old (or now). The tray app does this by itself at start and every 6 hours. |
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
