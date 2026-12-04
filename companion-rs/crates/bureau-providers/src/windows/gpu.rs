//! GPU load, video memory and temperature: performance counters for what changes, the graphics
//! kernel for the card's size and temperature.

use std::time::{Duration, Instant};

use crate::gpu_counters::{Adapter, Luid, gpu_load, has_engine, pick_adapter, vram_used_bytes};
use crate::windows::d3dkmt;
use crate::windows::pdh::{Counter, PdhError, Query};
use crate::{Gpu, Stats, TryProvider};

struct Counters {
    query: Query,
    engines: Counter,
    memory: Counter,
}

pub struct GpuSource {
    adapter: Adapter,
    counters: Option<Counters>,
    /// The driver's temperature and when it was asked: it moves slowly and asking opens the
    /// adapter in the kernel, so it is asked every `TEMP_EVERY`, not every second.
    temp: Option<f64>,
    temp_at: Option<Instant>,
}

/// The board's GPU tile shows a temperature that changes by a degree over many seconds; a
/// reading this old is as good as a new one.
const TEMP_EVERY: Duration = Duration::from_secs(5);

const ALL_ENGINES: &str = r"\GPU Engine(*)\Utilization Percentage";

/// The engines of this adapter only (`pid_N_luid_0xHHHHHHHH_0xLLLLLLLL_phys_...`): another
/// adapter's processes are not collected and formatted every second for nothing.
fn engine_path(luid: Luid) -> String {
    format!(
        r"\GPU Engine(*luid_0x{:08X}_0x{:08X}_*)\Utilization Percentage",
        luid.0, luid.1
    )
}

fn open_counters(engine_path: &str) -> Result<Counters, PdhError> {
    let mut query = Query::open()?;
    let engines = query.add(engine_path)?;
    let memory = query.add(r"\GPU Adapter Memory(*)\Dedicated Usage")?;
    // Rates need a first sample to compare the next one with.
    let _ = query.collect();
    Ok(Counters {
        query,
        engines,
        memory,
    })
}

/// Whether the counters list an engine of this adapter. PDH lists a wildcard counter's instances
/// from the first collection on (only the rates need a second one), so the answer is there at
/// once; the short retries are for a driver that is still registering its engines.
fn has_engine_instance(counters: &mut Counters, luid: Luid) -> bool {
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if counters.query.collect().is_err() {
                continue;
            }
        }
        if let Ok(names) = counters.query.instances(counters.engines) {
            let engines: Vec<(String, f64)> = names.into_iter().map(|n| (n, 0.0)).collect();
            if has_engine(&engines, luid) {
                return true;
            }
        }
    }
    false
}

impl GpuSource {
    /// None when this computer has no GPU worth showing.
    pub fn new() -> Option<Self> {
        let adapter = pick_adapter(&d3dkmt::adapters())?;
        // A GPU tile stuck on "—" (a virtual machine, a remote session) is worse than none:
        // the adapter must have an engine to watch. The path that names the adapter is tried
        // first; if PDH does not list its engines that way, all engines are collected.
        let mut counters = None;
        for path in [engine_path(adapter.luid), ALL_ENGINES.to_string()] {
            match open_counters(&path) {
                Ok(mut c) => {
                    if has_engine_instance(&mut c, adapter.luid) {
                        counters = Some(c);
                        break;
                    }
                }
                Err(e) => tracing::debug!("GPU counters: {e}"),
            }
        }
        let Some(counters) = counters else {
            tracing::debug!("the GPU has no engine counters: not offering stats.gpu");
            return None;
        };
        Some(Self {
            adapter,
            counters: Some(counters),
            temp: None,
            temp_at: None,
        })
    }
}

impl GpuSource {
    fn temperature(&mut self) -> Option<f64> {
        if self.temp_at.is_none_or(|t| t.elapsed() >= TEMP_EVERY) {
            self.temp = d3dkmt::temperature(self.adapter.luid);
            self.temp_at = Some(Instant::now());
        }
        self.temp
    }
}

impl TryProvider for GpuSource {
    fn name(&self) -> &'static str {
        "gpu"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.gpu"]
    }

    fn try_read(&mut self) -> Result<Stats, String> {
        const MB: u64 = 1 << 20;
        let luid = self.adapter.luid;
        let mut gpu = Gpu {
            vram_total_mb: (self.adapter.dedicated_bytes > 0)
                .then_some(self.adapter.dedicated_bytes / MB),
            temp: self.temperature(),
            ..Gpu::default()
        };
        let mut failure = None;
        if let Some(c) = &mut self.counters {
            match c.query.collect() {
                Ok(()) => {
                    match c.query.values(c.engines) {
                        Ok(engines) => gpu.load = gpu_load(&engines, luid),
                        Err(PdhError::NoDataYet) => {}
                        Err(e) => failure = Some(e),
                    }
                    match c.query.values(c.memory) {
                        // Used out of an unknown total says nothing: both stay unknown.
                        Ok(memory) if gpu.vram_total_mb.is_some() => {
                            gpu.vram_used_mb = vram_used_bytes(&memory, luid).map(|b| b / MB)
                        }
                        Ok(_) => {}
                        Err(PdhError::NoDataYet) => {}
                        Err(e) => failure = Some(e),
                    }
                }
                Err(PdhError::NoDataYet) => {}
                Err(e) => failure = Some(e),
            }
        }
        match failure {
            Some(e) if gpu == Gpu::default() => Err(e.to_string()),
            _ => Ok(Stats {
                gpu: Some(gpu),
                ..Stats::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads this computer's GPU twice. A PC with no GPU skips; one with a GPU must give
    /// plausible numbers (and a temperature only if its driver reports one).
    #[test]
    fn reads_this_computers_gpu() {
        let Some(mut gpu) = GpuSource::new() else {
            eprintln!("no GPU on this computer: skipped");
            return;
        };
        let _ = gpu.try_read();
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let g = gpu
            .try_read()
            .expect("a reading")
            .gpu
            .expect("a gpu section");
        eprintln!("gpu: {g:?}");
        assert!(g.load.is_some_and(|l| (0.0..=100.0).contains(&l)), "{g:?}");
        let total = g.vram_total_mb.expect("the card's memory");
        assert!(total >= 64, "{g:?}");
        assert!(g.vram_used_mb.is_some_and(|u| u <= total + 512), "{g:?}");
        if let Some(t) = g.temp {
            assert!((1.0..=150.0).contains(&t), "{g:?}");
        }
    }
}
