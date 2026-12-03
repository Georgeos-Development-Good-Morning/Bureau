//! The graphics kernel's view of the adapters (`D3DKMT*` in gdi32.dll): which adapters there are,
//! how much memory each has of its own, and the temperature the driver reports.

use std::ffi::c_void;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERTYPE, D3DKMT_CLOSEADAPTER,
    D3DKMT_ENUMADAPTERS2, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMT_SEGMENTSIZEINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTOpenAdapterFromLuid,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_GETSEGMENTSIZE,
    KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;

use crate::gpu_counters::{Adapter, Luid};
use crate::plausible_temp;

/// `KMTQAITYPE_ADAPTERTYPE` (the crate doesn't name it): a `D3DKMT_ADAPTERTYPE`.
const QUERY_ADAPTER_TYPE: KMTQUERYADAPTERINFOTYPE = KMTQUERYADAPTERINFOTYPE(15);
/// `D3DKMT_ADAPTERTYPE` flag bits: the adapter can render, is a software device, is an indirect
/// display (a virtual monitor driver, RDP): none of those is a GPU worth a tile.
const RENDER_SUPPORTED: u32 = 1;
const SOFTWARE_DEVICE: u32 = 1 << 2;
const INDIRECT_DISPLAY_DEVICE: u32 = 1 << 6;

/// Whether the adapter-type flags describe something that is not a real GPU. An adapter that
/// won't say what it is is taken as real (the counters check then decides).
fn not_a_gpu(flags: Option<u32>) -> bool {
    flags.is_some_and(|f| {
        f & RENDER_SUPPORTED == 0 || f & (SOFTWARE_DEVICE | INDIRECT_DISPLAY_DEVICE) != 0
    })
}

/// Asks the driver for one structure. None if it can't or won't answer.
///
/// # Safety
/// `T` must be the structure the kernel fills in for `kind`, and `handle` an open adapter.
unsafe fn query<T: Default>(handle: u32, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
    let mut out = T::default();
    let mut request = D3DKMT_QUERYADAPTERINFO {
        hAdapter: handle,
        Type: kind,
        pPrivateDriverData: std::ptr::addr_of_mut!(out).cast::<c_void>(),
        PrivateDriverDataSize: std::mem::size_of::<T>() as u32,
    };
    // SAFETY: the request points at `out`, `PrivateDriverDataSize` bytes long, alive for the
    // call; the caller vouches for the type and the handle.
    let status = unsafe { D3DKMTQueryAdapterInfo(&mut request) };
    (status.0 >= 0).then_some(out)
}

fn close(handle: u32) {
    let request = D3DKMT_CLOSEADAPTER { hAdapter: handle };
    // SAFETY: `handle` was opened by this module and is closed once.
    let _ = unsafe { D3DKMTCloseAdapter(&request) };
}

/// Every adapter, with its own memory and whether it is a software renderer.
pub fn adapters() -> Vec<Adapter> {
    let mut e = D3DKMT_ENUMADAPTERS2::default();
    // SAFETY: with no buffer, the call only stores the number of adapters.
    if unsafe { D3DKMTEnumAdapters2(&mut e) }.0 < 0 || e.NumAdapters == 0 {
        return Vec::new();
    }
    let mut list = vec![D3DKMT_ADAPTERINFO::default(); e.NumAdapters as usize];
    e.pAdapters = list.as_mut_ptr();
    // SAFETY: `pAdapters` points at `NumAdapters` writable entries.
    if unsafe { D3DKMTEnumAdapters2(&mut e) }.0 < 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    for info in list.iter().take(e.NumAdapters as usize) {
        // SAFETY: each handle comes from the enumeration above and is closed right after;
        // the structures are the ones these query types return.
        unsafe {
            let sizes = query::<D3DKMT_SEGMENTSIZEINFO>(info.hAdapter, KMTQAITYPE_GETSEGMENTSIZE);
            let kind = query::<D3DKMT_ADAPTERTYPE>(info.hAdapter, QUERY_ADAPTER_TYPE);
            if let Some(sizes) = sizes {
                found.push(Adapter {
                    luid: (info.AdapterLuid.HighPart as u32, info.AdapterLuid.LowPart),
                    dedicated_bytes: sizes.DedicatedVideoMemorySize,
                    software: not_a_gpu(kind.map(|k| k.Anonymous.Value)),
                });
            }
        }
        close(info.hAdapter);
    }
    found
}

/// The temperature the driver reports for the adapter, °C. None when it doesn't report one
/// (the driver's answer is in tenths of a degree; 0 and other placeholders are not readings).
pub fn temperature(luid: Luid) -> Option<f64> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: LUID {
            LowPart: luid.1,
            HighPart: luid.0 as i32,
        },
        hAdapter: 0,
    };
    // SAFETY: `open` is a valid request; on success `hAdapter` is an open handle.
    if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.0 < 0 {
        return None;
    }
    // SAFETY: the handle is open; ADAPTERPERFDATA fills a D3DKMT_ADAPTER_PERFDATA.
    let perf =
        unsafe { query::<D3DKMT_ADAPTER_PERFDATA>(open.hAdapter, KMTQAITYPE_ADAPTERPERFDATA) };
    close(open.hAdapter);
    plausible_temp(f64::from(perf?.Temperature) / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_adapters_that_render_and_are_not_virtual_count() {
        assert!(!not_a_gpu(None), "unknown: left to the counters check");
        assert!(!not_a_gpu(Some(RENDER_SUPPORTED | 2)), "a real card");
        assert!(not_a_gpu(Some(2)), "can't render");
        assert!(not_a_gpu(Some(RENDER_SUPPORTED | SOFTWARE_DEVICE)));
        assert!(not_a_gpu(Some(RENDER_SUPPORTED | INDIRECT_DISPLAY_DEVICE)));
    }
}
