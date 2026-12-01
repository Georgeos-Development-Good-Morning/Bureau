"""Entry point of the Windows release build (Bureau.exe and bureau-cli.exe).

    Bureau.exe                    the tray icon (no console window)
    Bureau.exe run | tray | ...   any `bureau` command, without a console
    bureau-cli.exe [command]      the `bureau` command line, e.g. doctor, pair, self-update
    bureau-cli.exe -m module ...  acts like `python -m module` for bundled modules, so code
                                  that starts `sys.executable -m bureau claude-hook` works
"""
import os
import runpy
import sys


def main() -> None:
    args = sys.argv[1:]
    gui = os.path.basename(sys.argv[0]).lower().startswith("bureau.") and not os.path.basename(
        sys.argv[0]).lower().startswith("bureau-cli")
    if args[:1] == ["-m"] and len(args) > 1:
        sys.argv = [sys.argv[0], *args[2:]]
        runpy.run_module(args[1], run_name="__main__", alter_sys=True)
        return
    from bureau.__main__ import main as bureau_main

    bureau_main(args or (["tray"] if gui else []))


if __name__ == "__main__":
    main()
