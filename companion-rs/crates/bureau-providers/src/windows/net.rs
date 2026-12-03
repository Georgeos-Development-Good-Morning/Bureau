//! Network throughput: the interface table (`GetIfTable2`), counted by `crate::net`.

use std::time::Instant;

use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

use crate::net::{Counters, Iface, counted, net_rate};
use crate::{Net, Stats, TryProvider};

/// The interface table now.
fn interfaces() -> Result<Vec<Iface>, String> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: on success the system allocates `table`; it is freed below.
    let status = unsafe { GetIfTable2(&mut table) };
    if status != NO_ERROR || table.is_null() {
        return Err(format!("GetIfTable2 failed ({})", status.0));
    }
    // SAFETY: the table holds `NumEntries` rows from `Table` on, valid until FreeMibTable.
    let rows = unsafe {
        std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize)
    };
    let list = rows
        .iter()
        .map(|r| Iface {
            // SAFETY: `Value` spans the whole LUID union.
            id: unsafe { r.InterfaceLuid.Value },
            if_type: r.Type,
            up: r.OperStatus == IfOperStatusUp,
            // InterfaceAndOperStatusFlags: bit 0 HardwareInterface, bit 1 FilterInterface.
            hardware: r.InterfaceAndOperStatusFlags._bitfield & 1 != 0,
            filter: r.InterfaceAndOperStatusFlags._bitfield & 2 != 0,
            in_octets: r.InOctets,
            out_octets: r.OutOctets,
        })
        .collect();
    // SAFETY: `table` came from GetIfTable2 and `rows` is no longer used.
    unsafe { FreeMibTable(table.cast_const().cast()) };
    Ok(list)
}

pub struct NetSource {
    prev: Option<(Instant, Counters)>,
}

impl NetSource {
    /// None when the interface table can't be read at all.
    pub fn new() -> Option<Self> {
        interfaces().ok()?;
        Some(Self { prev: None })
    }
}

impl TryProvider for NetSource {
    fn name(&self) -> &'static str {
        "net"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.net"]
    }
    fn try_read(&mut self) -> Result<Stats, String> {
        let now = (Instant::now(), counted(&interfaces()?));
        let net = match self.prev.replace(now.clone()) {
            Some((at, before)) => net_rate(&before, &now.1, now.0.duration_since(at).as_secs_f64()),
            None => Net::default(), // the first reading has nothing to compare with: unknown
        };
        Ok(Stats {
            net: Some(net),
            ..Stats::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_computers_interfaces() {
        let mut n = NetSource::new().expect("the interface table");
        assert_eq!(n.try_read().unwrap().net, Some(Net::default()));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let net = n.try_read().unwrap().net.unwrap();
        eprintln!("net: {net:?}");
        // A PC with no connected card has no number; one with a card has a plausible one.
        for v in [net.up_kbps, net.down_kbps].into_iter().flatten() {
            assert!((0.0..10_000_000.0).contains(&v), "{net:?}");
        }
        assert_eq!(net.up_kbps.is_some(), net.down_kbps.is_some());
        let all = interfaces().unwrap();
        eprintln!("{} interfaces, {} counted", all.len(), counted(&all).len());
    }
}
