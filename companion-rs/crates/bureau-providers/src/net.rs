//! Network throughput from interface byte counters: which interfaces count, and the rates.
//! Pure; the Windows side only fills in `Iface` from `GetIfTable2`.

use std::collections::BTreeMap;

use crate::Net;

pub const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
pub const IF_TYPE_TUNNEL: u32 = 131;

/// One row of the interface table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iface {
    /// A stable id (the interface LUID).
    pub id: u64,
    pub if_type: u32,
    pub up: bool,
    /// A real network card, not a virtual adapter.
    pub hardware: bool,
    /// A filter driver layered over another interface: its traffic is already counted there.
    pub filter: bool,
    pub in_octets: u64,
    pub out_octets: u64,
}

/// Byte counters by interface id: (received, sent).
pub type Counters = BTreeMap<u64, (u64, u64)>;

/// Reads the computer's byte counters (the interfaces that count: `counted`).
pub trait ByteCounters: Send + Sync {
    /// None when they can't be read.
    fn read(&self) -> Option<Counters>;
}

/// The interfaces whose traffic is the computer's traffic: up, not loopback, not a tunnel (a VPN's
/// packets cross the real card too), not a filter layer. Physical cards when there are any, so a
/// virtual switch or a VM adapter doesn't count the same bytes twice; otherwise the virtual ones
/// (a virtual machine's only adapter is virtual).
pub fn counted(ifaces: &[Iface]) -> Counters {
    let eligible: Vec<&Iface> = ifaces
        .iter()
        .filter(|i| {
            i.up && !i.filter
                && i.if_type != IF_TYPE_SOFTWARE_LOOPBACK
                && i.if_type != IF_TYPE_TUNNEL
        })
        .collect();
    let any_hardware = eligible.iter().any(|i| i.hardware);
    eligible
        .into_iter()
        .filter(|i| i.hardware || !any_hardware)
        .map(|i| (i.id, (i.in_octets, i.out_octets)))
        .collect()
}

/// Kilobits per second between two samples `dt_s` apart. Only interfaces present in both count,
/// and one whose counter went down (reset) is left out of that round. No interface to compare:
/// unknown (null), never 0.
pub fn net_rate(prev: &Counters, now: &Counters, dt_s: f64) -> Net {
    let dt = dt_s.max(1e-3);
    let (mut down, mut up, mut seen) = (0u64, 0u64, false);
    for (id, &(rx, tx)) in now {
        if let Some(&(prev_rx, prev_tx)) = prev.get(id)
            && rx >= prev_rx
            && tx >= prev_tx
        {
            down += rx - prev_rx;
            up += tx - prev_tx;
            seen = true;
        }
    }
    if !seen {
        return Net::default();
    }
    let kbps = |bytes: u64| crate::round1(bytes as f64 * 8.0 / 1000.0 / dt);
    Net {
        up_kbps: Some(kbps(up)),
        down_kbps: Some(kbps(down)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(id: u64) -> Iface {
        Iface {
            id,
            if_type: 6,
            up: true,
            hardware: true,
            filter: false,
            in_octets: id * 10,
            out_octets: id * 20,
        }
    }

    #[test]
    fn skips_loopback_tunnels_filters_and_interfaces_that_are_down() {
        let list = [
            iface(1),
            Iface {
                if_type: IF_TYPE_SOFTWARE_LOOPBACK,
                ..iface(2)
            },
            Iface {
                if_type: IF_TYPE_TUNNEL,
                ..iface(3)
            },
            Iface {
                filter: true,
                ..iface(4)
            },
            Iface {
                up: false,
                ..iface(5)
            },
            Iface {
                hardware: false,
                ..iface(6)
            }, // a virtual switch next to a real card
            iface(7),
        ];
        assert_eq!(counted(&list).keys().copied().collect::<Vec<_>>(), [1, 7]);
    }

    #[test]
    fn a_machine_with_only_virtual_adapters_counts_them() {
        let list = [
            Iface {
                hardware: false,
                ..iface(1)
            },
            Iface {
                hardware: false,
                ..iface(2)
            },
        ];
        assert_eq!(counted(&list).len(), 2);
        assert!(counted(&[]).is_empty());
    }

    #[test]
    fn rates_from_byte_deltas() {
        let prev = Counters::from([(1, (1_000, 500))]);
        let now = Counters::from([(1, (126_000, 25_500))]);
        // 125,000 B down and 25,000 B up in 2 s: 500 and 100 kbit/s.
        assert_eq!(
            net_rate(&prev, &now, 2.0),
            Net {
                up_kbps: Some(100.0),
                down_kbps: Some(500.0)
            }
        );
    }

    #[test]
    fn rounds_to_one_decimal_like_python() {
        let prev = Counters::from([(1, (0, 0))]);
        let now = Counters::from([(1, (1234, 0))]); // 9.872 kbit in 1 s
        assert_eq!(net_rate(&prev, &now, 1.0).down_kbps, Some(9.9));
    }

    #[test]
    fn a_reset_counter_or_a_new_interface_is_not_a_number() {
        let prev = Counters::from([(1, (5_000, 5_000))]);
        // Counter went back: nothing honest to say.
        assert_eq!(
            net_rate(&prev, &Counters::from([(1, (10, 10))]), 1.0),
            Net::default()
        );
        // Only a new interface: nothing to compare with.
        assert_eq!(
            net_rate(&prev, &Counters::from([(2, (10, 10))]), 1.0),
            Net::default()
        );
        assert_eq!(
            net_rate(&Counters::new(), &Counters::new(), 1.0),
            Net::default()
        );
        // The reset one is skipped, the other still counts.
        let prev = Counters::from([(1, (5_000, 5_000)), (2, (0, 0))]);
        let now = Counters::from([(1, (10, 10)), (2, (125, 250))]);
        assert_eq!(
            net_rate(&prev, &now, 1.0),
            Net {
                up_kbps: Some(2.0),
                down_kbps: Some(1.0)
            }
        );
    }

    #[test]
    fn a_tiny_interval_does_not_divide_by_zero() {
        let prev = Counters::from([(1, (0, 0))]);
        let now = Counters::from([(1, (1, 1))]);
        assert!(
            net_rate(&prev, &now, 0.0)
                .down_kbps
                .is_some_and(f64::is_finite)
        );
    }
}
