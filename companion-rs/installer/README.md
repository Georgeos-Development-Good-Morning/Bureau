# Installer

`build.sh` (WSL) builds `target/installer/Bureau-Setup-<version>.exe`: a per-user NSIS installer
(non-solid LZMA, PE version info, no admin) that puts `Bureau.exe`, `bureau-cli.exe`,
`WebView2Loader.dll` and `installed.marker` in `%LOCALAPPDATA%\Programs\Bureau`, and updates an
install that is already there (the Run entry, shortcuts and Claude hook commands keep working).

Refuses to run as administrator (setup and uninstaller).

It doesn't look for the old Python app: where that is still installed, uninstall it first. A copy a
0.3.x setup kept of it in `%LOCALAPPDATA%\Bureau\rollback` can be deleted by hand.

Arguments: `/S` `/SILENT` `/VERYSILENT` (no windows), `/UPDATE=1` (close the running app first and
start it again after), `/DIR=<folder>` (the self-update passes its own folder; the folder must be a local
absolute path with no `..` in it, and outside your user folder it is refused in silent mode and asked about otherwise); `/SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS` are
accepted and ignored.

Setup stages the applications, optional loader, marker and uninstaller in the install folder.
It moves the originals to numbered backups before publishing any replacements. A running
`bureau-cli.exe` can keep running under its backup name during self-update. Setup retries a
locked file for about 10 seconds. A failure restores files in reverse order before any change
to the registry or shortcuts. If Windows also blocks recovery, setup keeps the backups and
leaves the app stopped. A setup that was stopped leaves its staging folder (`setup.<n>.tmp`) to the
next setup or the uninstaller. A successful install or uninstall removes the numbered backups that
are no longer in use. A power loss during replacement can still require rerunning setup.

Exit codes: 0 done, 3 a running Bureau did not close, 4 the install folder was refused (not a local
absolute path, a `..` in it, or outside your user folder in silent mode; `bureau self-update`
explains this one), 5 run as administrator, 6 a file could not be staged or replaced.

Two steps are `bureau-cli` commands (`installer.rs`), tested without running any installer;
`bureau.nsi` calls them:

| Command | What it does |
|---|---|
| `bureau-cli stop-app --exe P` | `WM_CLOSE` to the `BureauCompanionTray` window **owned by the program at P** (title alone is never enough); waits for the process to end. The class is only checked when `--class` is given. Exit 3 if it won't close. |
| `bureau-cli shortcut --lnk L --target T` | Writes a `.lnk` carrying the AppUserModelID `dev.bureau.companion`. |

The uninstaller takes Bureau's hooks and status line out of Claude Code's settings, and its extension
out of omp (`claude-setup --remove`, `omp-setup --remove`; both would call a program that is gone), and removes
the program files, shortcuts, its own registry keys and the Run entry
(only if it is ours). It leaves `%APPDATA%\bureau` and the Credential Manager entries.

## Releasing

1. Raise the version in `companion-rs/Cargo.toml`, `companion-rs/app/Cargo.toml` and
   `companion-rs/app/src-tauri/tauri.conf.json` (and both `Cargo.lock` files), and merge it to `main`.
2. Actions tab > Draft app release > Run workflow, on `main`. It builds this installer on GitHub,
   signs it and creates the draft `v<version>` (keys: [docs/SECURITY.md](../../docs/SECURITY.md),
   "App releases").
3. Try the draft's installer, then press Publish. From then on `bureau-cli self-update` installs it.

An installer built here with `build.sh` alone can't update itself: it has no release key compiled
in. Set `BUREAU_RELEASE_PUBKEY` (public) for one that can.

## Manual install checklist

1. Build: `companion-rs/installer/build.sh` (WSL). Compare the `.exe.sha256`.
2. Run the installer over the installed Bureau. Expect: the app closes first, config.toml unchanged,
   the Run entry as it was.
3. Start Bureau from the Start menu: tray icon, `bureau-cli doctor`, the board connects with no
   re-pairing, and a Claude Code prompt still reaches the board.
4. Run the installer again with `/S /UPDATE=1` (a self-update): the app closes and starts again.
5. Uninstall from Apps & features: files, Run entry and Claude Code's hooks go, `%APPDATA%\bureau`
   stays.

`installer/test/run.ps1` does 2, 4 and 5 on CI's Windows runner, with the real setup and a
stand-in `Bureau.exe`; there it also updates from the installed `bureau-cli.exe`, and checks that a
locked or lost program file leaves the old version whole.
