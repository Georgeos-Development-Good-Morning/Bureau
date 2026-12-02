# PyInstaller spec for the Windows release. Run through build.ps1, not by hand.
# One folder, two programs sharing it: Bureau.exe (windowed, the tray) and bureau-cli.exe.
# Structure follows github.com/zacharyinserra/deskhub (MIT), companion/release/deskhub.spec.
import pathlib

from PyInstaller.utils.hooks import collect_submodules, is_module_or_submodule

HERE = pathlib.Path(SPECPATH)
ICON = HERE / "build" / "bureau.ico"

hiddenimports = (collect_submodules("bureau", filter=lambda name: not is_module_or_submodule(name, "bureau.tools"))
                 + collect_submodules("winrt")
                 + collect_submodules("keyring.backends")
                 + ["pystray._win32", "PIL._tkinter_finder"])

a = Analysis(
    [str(HERE / "launcher.py")],
    pathex=[str(HERE.parent / "src")],
    datas=[],
    hiddenimports=hiddenimports,
    excludes=["tkinter", "bureau.tools", "cryptography"],
    noarchive=False,
)
pyz = PYZ(a.pure)


def exe(name, console):
    return EXE(pyz, a.scripts, [], exclude_binaries=True, name=name, console=console,
               icon=str(ICON) if ICON.is_file() else None, upx=False)


gui = exe("Bureau", console=False)
cli = exe("bureau-cli", console=True)

COLLECT(gui, cli, a.binaries, a.datas, name="Bureau", upx=False)
