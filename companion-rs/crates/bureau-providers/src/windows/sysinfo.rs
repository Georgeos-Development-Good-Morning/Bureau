//! What `bureau doctor` asks Windows (see `crate::sysinfo`): the running programs (Toolhelp) and
//! the adapter a multicast group would be sent through (the IP helper). Read only.

use std::net::Ipv4Addr;

use windows::Win32::Foundation::{CloseHandle, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{GetBestInterface, GetIfEntry2, MIB_IF_ROW2};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

use crate::sysinfo::{Interface, Process};

fn text(units: &[u16]) -> String {
    let n = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..n])
}

/// Every process: its id and the name of its program file.
pub fn processes() -> Option<Vec<Process>> {
    let mut out = Vec::new();
    // SAFETY: a snapshot handle closed below, and a correctly sized entry.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            out.push(Process {
                pid: entry.th32ProcessID,
                name: text(&entry.szExeFile),
                args: None,
            });
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    Some(out)
}

/// The adapter Windows would use to send to `dest` (a multicast group follows the 224.0.0.0/4
/// route with the lowest metric: often a VPN adapter's).
pub fn interface_for(dest: Ipv4Addr) -> Option<Interface> {
    let mut index = 0u32;
    // The address in network byte order, as the API wants it.
    let addr = u32::from_ne_bytes(dest.octets());
    // SAFETY: `index` is a valid out-pointer for the call.
    let rc = unsafe { GetBestInterface(addr, &mut index) };
    if rc != NO_ERROR.0 {
        return None;
    }
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: index,
        ..Default::default()
    };
    // SAFETY: `row` is a valid MIB_IF_ROW2 with the index filled in, as GetIfEntry2 requires.
    if unsafe { GetIfEntry2(&mut row) } != NO_ERROR {
        return None;
    }
    Some(Interface {
        alias: text(&row.Alias),
        description: text(&row.Description),
        if_type: row.Type,
    })
}
