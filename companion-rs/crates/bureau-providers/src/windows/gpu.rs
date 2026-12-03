//! GPU load, video memory and temperature: performance counters for what changes, the graphics
//! kernel for the card's size and temperature.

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
}

fn open_counters() -> Result<Counters, PdhError> {
    let mut query = Query::open()?;
    let engines = query.add(r"\GPU Engine(*)\Utilization Percentage")?;
    let memory = query.add(r"\GPU Adapter Memory(*)\Dedicated Usage")?;
    // Rates need a first sample to compare the next one with.
    let _ = query.collect();
    Ok(Counters {
        query,
        engines,
        memory,
    })
}

/// Whether the counters list an engine of this adapter. A rate counter needs a second sample
/// before it lists anything, so this waits a moment and tries again.
fn has_engine_instance(counters: &mut Counters, luid: Luid) -> bool {
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if counters.query.collect().is_err() {
            continue;
        }
        if let Ok(engines) = counters.query.values(counters.engines) {
            return has_engine(&engines, luid);
        }
    }
    false
}

impl GpuSource {
    /// None when this computer has no GPU worth showing.
    pub fn new() -> Option<Self> {
        let adapter = pick_adapter(&d3dkmt::adapters())?;
        let mut counters = open_counters()
            .map_err(|e| tracing::debug!("GPU counters: {e}"))
            .ok()?;
        // A GPU tile stuck on "—" (a virtual machine, a remote session) is worse than none:
        // the adapter must have an engine to watch.
        if !has_engine_instance(&mut counters, adapter.luid) {
            tracing::debug!("the GPU has no engine counters: not offering stats.gpu");
            return None;
        }
        Some(Self {
            adapter,
            counters: Some(counters),
        })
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
            temp: d3dkmt::temperature(luid),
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
