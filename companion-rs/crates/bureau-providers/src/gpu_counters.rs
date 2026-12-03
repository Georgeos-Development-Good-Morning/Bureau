//! GPU load and video memory from Windows' performance counters, and choosing the adapter.
//! Pure; the Windows side supplies the counter instances and the adapter list.
//!
//! Counter instances are named like
//! `pid_1234_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D` (`GPU Engine`) and
//! `luid_0x00000000_0x0000B7E5_phys_0` (`GPU Adapter Memory`).

use std::collections::BTreeMap;

/// An adapter's locally unique id: (high part, low part).
pub type Luid = (u32, u32);

/// An adapter the graphics kernel knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    pub luid: Luid,
    /// Memory on the card itself (not shared with the system), in bytes.
    pub dedicated_bytes: u64,
    /// Microsoft's software renderer, an adapter that can't render, a virtual display (RDP).
    pub software: bool,
}

/// The GPU to show: the real adapter with the most memory of its own (the discrete card on a
/// laptop with two). None when there is no hardware adapter.
pub fn pick_adapter(adapters: &[Adapter]) -> Option<Adapter> {
    adapters
        .iter()
        .filter(|a| !a.software)
        .reduce(|best, a| {
            if a.dedicated_bytes > best.dedicated_bytes {
                a
            } else {
                best
            }
        })
        .copied()
}

/// The adapter a counter instance belongs to.
pub fn parse_luid(instance: &str) -> Option<Luid> {
    let rest = &instance[instance.find("luid_0x")? + "luid_0x".len()..];
    let (high, rest) = rest.split_once("_0x")?;
    let low: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
    Some((
        u32::from_str_radix(high, 16).ok()?,
        u32::from_str_radix(&low, 16).ok()?,
    ))
}

/// `phys_N_eng_N_engtype_X`: which engine of the adapter an instance is (many processes share one).
fn engine_of(instance: &str) -> Option<&str> {
    Some(&instance[instance.find("_phys_")? + 1..])
}

/// Percent busy, as Task Manager's GPU graph: each engine's utilization summed over all
/// processes, then the busiest engine. None when the adapter has no engine instance at all.
pub fn gpu_load(engines: &[(String, f64)], adapter: Luid) -> Option<f64> {
    let mut busy: BTreeMap<&str, f64> = BTreeMap::new();
    for (name, value) in engines {
        if parse_luid(name) == Some(adapter)
            && let Some(engine) = engine_of(name)
            && value.is_finite()
        {
            *busy.entry(engine).or_insert(0.0) += value.max(0.0);
        }
    }
    busy.into_values()
        .reduce(f64::max)
        .map(|load| crate::round1(load.min(100.0)))
}

/// Whether the adapter has any `GPU Engine` instance: without one there is no load to show
/// (virtual machines, remote sessions), so no GPU tile should be offered.
pub fn has_engine(engines: &[(String, f64)], adapter: Luid) -> bool {
    engines
        .iter()
        .any(|(name, _)| parse_luid(name) == Some(adapter) && engine_of(name).is_some())
}

/// Video memory in use on the adapter, bytes (a card with several physical parts: their sum).
pub fn vram_used_bytes(memory: &[(String, f64)], adapter: Luid) -> Option<u64> {
    let mut found = false;
    let mut total = 0.0f64;
    for (name, value) in memory {
        if parse_luid(name) == Some(adapter) && value.is_finite() && *value >= 0.0 {
            found = true;
            total += value;
        }
    }
    found.then_some(total as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Luid = (0, 0xB7E5);

    fn inst(list: &[(&str, f64)]) -> Vec<(String, f64)> {
        list.iter().map(|(n, v)| (n.to_string(), *v)).collect()
    }

    #[test]
    fn parses_the_adapter_from_an_instance_name() {
        assert_eq!(
            parse_luid("pid_1234_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D"),
            Some(ME)
        );
        assert_eq!(parse_luid("luid_0x00000000_0x0000b7e5_phys_0"), Some(ME));
        assert_eq!(
            parse_luid("luid_0xFFFFFFFF_0x00000001_phys_0"),
            Some((u32::MAX, 1))
        );
        assert_eq!(parse_luid("_Total"), None);
        assert_eq!(parse_luid("luid_0xZZ_0x12"), None);
    }

    #[test]
    fn an_adapter_with_no_engine_instance_has_no_load_to_show() {
        let list = inst(&[
            (
                "pid_1_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
                0.0,
            ),
            (
                "pid_1_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_3D",
                0.0,
            ),
        ]);
        assert!(has_engine(&list, ME));
        assert!(!has_engine(&list, (0, 7)));
        assert!(!has_engine(&[], ME));
    }

    #[test]
    fn picks_the_real_adapter_with_the_most_own_memory() {
        let a = |luid: u32, mb: u64, software| Adapter {
            luid: (0, luid),
            dedicated_bytes: mb << 20,
            software,
        };
        // An integrated GPU, a discrete one, and the software renderer (which claims nothing).
        let list = [a(1, 128, false), a(2, 8192, false), a(3, 0, true)];
        assert_eq!(pick_adapter(&list).unwrap().luid, (0, 2));
        // A software adapter is never chosen, even when it is the only one.
        assert_eq!(pick_adapter(&[a(3, 99999, true)]), None);
        assert_eq!(pick_adapter(&[]), None);
        // Equal memory: the first one.
        assert_eq!(
            pick_adapter(&[a(1, 100, false), a(2, 100, false)])
                .unwrap()
                .luid,
            (0, 1)
        );
    }

    #[test]
    fn load_is_the_busiest_engine_summed_over_processes() {
        let engines = inst(&[
            (
                "pid_1_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
                30.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
                25.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000B7E5_phys_0_eng_1_engtype_Copy",
                40.0,
            ),
            // another adapter's engine: not ours
            (
                "pid_2_luid_0x00000000_0x00001111_phys_0_eng_0_engtype_3D",
                99.0,
            ),
        ]);
        assert_eq!(gpu_load(&engines, ME), Some(55.0));
    }

    #[test]
    fn load_is_capped_at_100_and_unknown_without_instances() {
        let engines = inst(&[
            (
                "pid_1_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
                80.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
                40.0,
            ),
        ]);
        assert_eq!(gpu_load(&engines, ME), Some(100.0));
        assert_eq!(gpu_load(&[], ME), None);
        assert_eq!(gpu_load(&engines, (0, 7)), None);
        // An idle engine is a real 0, not unknown.
        let idle = inst(&[(
            "pid_4_luid_0x00000000_0x0000B7E5_phys_0_eng_0_engtype_3D",
            0.0,
        )]);
        assert_eq!(gpu_load(&idle, ME), Some(0.0));
    }

    #[test]
    fn memory_in_use_by_adapter() {
        let mem = inst(&[
            ("luid_0x00000000_0x0000B7E5_phys_0", 3_221_225_472.0),
            ("luid_0x00000000_0x00001111_phys_0", 1.0),
        ]);
        assert_eq!(vram_used_bytes(&mem, ME), Some(3_221_225_472));
        assert_eq!(vram_used_bytes(&mem, (0, 9)), None);
        assert_eq!(vram_used_bytes(&[], ME), None);
    }
}
