//! Stands in for an installed `bureau-cli.exe` running `self-update`: starts the setup it is given
//! as that does (`/S /UPDATE=1 /DIR=<folder>`) and waits for it, so its own file is in use for the
//! whole install. Ends with the setup's exit code. With no arguments it ends at once (it is also
//! the `Bureau.exe` of the test, which the setup starts). Compiled by run.ps1 with rustc alone.

use std::os::windows::process::CommandExt;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [setup, dir] = args.as_slice() else {
        return;
    };
    let status = std::process::Command::new(setup)
        .args(["/S", "/UPDATE=1"])
        .raw_arg(format!("/DIR=\"{dir}\""))
        .status()
        .expect("the setup starts");
    std::process::exit(status.code().unwrap_or(99));
}
