//! Disk use of the system drive: `GetDiskFreeSpaceExW`.

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::core::HSTRING;

use crate::{Stats, TryProvider, drive_root, shape_disk};

pub struct DiskSource {
    root: HSTRING,
}

/// `C:\`, the drive Windows is on.
fn system_drive() -> Option<String> {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer is valid and writable for its whole length.
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
    drive_root(&String::from_utf16_lossy(buffer.get(..len)?))
}

impl DiskSource {
    /// None when the drive can't be measured at all.
    pub fn new() -> Option<Self> {
        let source = Self {
            root: HSTRING::from(system_drive()?),
        };
        source.measure().ok()?;
        Some(source)
    }

    fn measure(&self) -> Result<(u64, u64), String> {
        let (mut total, mut free) = (0u64, 0u64);
        // SAFETY: `root` is a NUL-terminated wide string; the out-pointers are valid u64s.
        unsafe { GetDiskFreeSpaceExW(&self.root, None, Some(&mut total), Some(&mut free)) }
            .map_err(|e| e.to_string())?;
        Ok((total, free))
    }
}

impl TryProvider for DiskSource {
    fn name(&self) -> &'static str {
        "disk"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.disk"]
    }
    fn try_read(&mut self) -> Result<Stats, String> {
        let (total, free) = self.measure()?;
        Ok(Stats {
            disk: Some(shape_disk(total.saturating_sub(free), total)),
            ..Stats::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_system_drive() {
        let mut d = DiskSource::new().expect("the system drive");
        let disk = d.try_read().unwrap().disk.unwrap();
        let (used, total) = (disk.used_gb.unwrap(), disk.total_gb.unwrap());
        eprintln!("disk: {used} / {total} GB");
        assert!(total > 10.0 && used > 0.0 && used <= total);
    }
}
