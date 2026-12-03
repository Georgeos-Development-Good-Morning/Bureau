# PyInstaller spec for the Windows release. Run through build.ps1, not by hand.
# One folder, two programs sharing it: Bureau.exe (windowed, the tray) and bureau-cli.exe.
# Structure follows github.com/zacharyinserra/deskhub (MIT), companion/release/deskhub.spec.
import pathlib
import tomllib

from PyInstaller.utils.hooks import collect_submodules, is_module_or_submodule
from PyInstaller.utils.win32.versioninfo import (
    FixedFileInfo,
    StringFileInfo,
    StringStruct,
    StringTable,
    VSVersionInfo,
    VarFileInfo,
    VarStruct,
)

HERE = pathlib.Path(SPECPATH)
ICON = HERE / "build" / "bureau.ico"
VERSION = tomllib.loads((HERE.parent / "pyproject.toml").read_text(encoding="utf-8"))["project"]["version"]
_PARTS = [int(p) for p in VERSION.split(".")[:3]]
_VERSION_TUPLE = tuple((_PARTS + [0, 0, 0, 0])[:4])
_VERSION_QUAD = ".".join(str(n) for n in _VERSION_TUPLE)


def version_info(name: str, description: str) -> VSVersionInfo:
    return VSVersionInfo(
        ffi=FixedFileInfo(
            filevers=_VERSION_TUPLE,
            prodvers=_VERSION_TUPLE,
            mask=0x3F,
            flags=0x0,
            OS=0x40004,
            fileType=0x1,
            subtype=0x0,
        ),
        kids=[
            StringFileInfo([
                StringTable("040904B0", [
                    StringStruct("CompanyName", "Bureau"),
                    StringStruct("FileDescription", description),
                    StringStruct("FileVersion", _VERSION_QUAD),
                    StringStruct("InternalName", name),
                    StringStruct("LegalCopyright", "MIT License"),
                    StringStruct("OriginalFilename", f"{name}.exe"),
                    StringStruct("ProductName", "Bureau"),
                    StringStruct("ProductVersion", VERSION),
                ]),
            ]),
            VarFileInfo([VarStruct("Translation", [0x0409, 0x04B0])]),
        ],
    )


hiddenimports = (
    collect_submodules("bureau", filter=lambda name: not is_module_or_submodule(name, "bureau.tools"))
    + collect_submodules("winrt")
    + ["keyring.backends.Windows", "keyring.backends.chainer", "keyring.backends.fail", "keyring.backends.null"]
    + ["pystray._win32"]
)

# noarchive=True keeps compiled .pyc files in _internal instead of appending a compressed
# PYZ overlay onto both executables (which lowers entropy and avoids duplicating bytecode).
a = Analysis(
    [str(HERE / "launcher.py")],
    pathex=[str(HERE.parent / "src")],
    datas=[],
    hiddenimports=hiddenimports,
    excludes=["tkinter", "bureau.tools", "cryptography", "pynput"],
    noarchive=True,
)
pyz = PYZ(a.pure)


def exe(name: str, description: str, console: bool):
    return EXE(
        pyz,
        a.scripts,
        [],
        exclude_binaries=True,
        name=name,
        console=console,
        icon=str(ICON) if ICON.is_file() else None,
        version=version_info(name, description),
        upx=False,
    )


gui = exe("Bureau", "Bureau Desk Display Companion", console=False)
cli = exe("bureau-cli", "Bureau Desk Display Companion CLI", console=True)

COLLECT(gui, cli, a.binaries, a.datas, name="Bureau", upx=False)
