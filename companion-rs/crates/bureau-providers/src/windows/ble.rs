//! The Bluetooth radio of Govee lights through Windows' own Bluetooth LE API
//! (`Windows.Devices.Bluetooth`, GATT): find the light by address, find the two Govee
//! characteristics, subscribe to the one the light answers on, write frames to the other.
//!
//! Every WinRT call is made on the calling thread, which joins the multithreaded apartment first
//! (`ensure_apartment`, shared with media.rs). An operation is never waited for without a
//! deadline: it is polled, and cancelled when the deadline passes, so a light that is out of range
//! costs at most the time `govee_ble::Link` allows. Whatever was opened is held by a guard that
//! removes the handler, turns the notification off and closes the device when dropped, also when
//! a connect fails half way, so the Govee app can connect again.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStatus, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattValueChangedEventArgs, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Foundation::{AsyncStatus, IAsyncInfo, IAsyncOperation, IClosable, TypedEventHandler};
use windows::Storage::Streams::{DataReader, DataWriter};
use windows::core::{GUID, Interface, Ref};

use super::ensure_apartment;
use crate::govee_ble::{
    BleConnection, BleError, BleTransport, Frame, Heard, NOTIFY_CHAR, WRITE_CHAR, merge_heard,
};

fn err(what: &str, e: windows::core::Error) -> BleError {
    BleError(format!("{what}: {e}"))
}

const TIMED_OUT: &str = "no answer in time";
/// What `GetResults` of an operation that found nothing says: success, and a null.
const NOTHING: &str = "nothing found";

fn timed_out(e: &BleError) -> bool {
    e.0.ends_with(TIMED_OUT)
}

/// Waits for an operation until `deadline`; cancels it if it isn't done by then. A null result
/// (Windows' "found nothing", which arrives as an error with a success code) is `NOTHING`.
fn wait<T: windows::core::RuntimeType + 'static>(
    what: &str,
    op: &IAsyncOperation<T>,
    deadline: Instant,
) -> Result<T, BleError> {
    let info: IAsyncInfo = op.cast().map_err(|e| err(what, e))?;
    loop {
        match info.Status().map_err(|e| err(what, e))? {
            AsyncStatus::Started => {}
            AsyncStatus::Completed => {
                return op.GetResults().map_err(|e| {
                    if e.code().is_ok() {
                        BleError(format!("{what}: {NOTHING}"))
                    } else {
                        err(what, e)
                    }
                });
            }
            AsyncStatus::Canceled => return Err(BleError(format!("{what}: cancelled"))),
            _ => {
                return Err(info
                    .ErrorCode()
                    .map_or_else(|e| err(what, e), |c| err(what, c.into())));
            }
        }
        if Instant::now() >= deadline {
            let _ = info.Cancel();
            return Err(BleError(format!("{what}: {TIMED_OUT}")));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Windows' Bluetooth LE, as `govee_ble::Link` uses it.
pub struct WinBle;

impl WinBle {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WinBle {
    fn default() -> Self {
        Self::new()
    }
}

impl BleTransport for WinBle {
    fn connect(&self, address: u64, deadline: Instant) -> Result<Box<dyn BleConnection>, BleError> {
        ensure_apartment();
        Ok(Box::new(WinConn::open(address, deadline)?))
    }
}

/// Listens for advertisements (an active scan, as bleak does) until `done` says so or `deadline`
/// passes; `on_ad` sees each one. Ok(true) when `done`, Ok(false) at the deadline. The watcher is
/// stopped and its handler removed on every way out.
fn watch(
    deadline: Instant,
    on_ad: impl Fn(&BluetoothLEAdvertisementReceivedEventArgs) + Send + Sync + 'static,
    done: impl Fn() -> bool,
) -> Result<bool, BleError> {
    ensure_apartment();
    let watcher = BluetoothLEAdvertisementWatcher::new().map_err(|e| err("scan", e))?;
    watcher
        .SetScanningMode(BluetoothLEScanningMode::Active)
        .map_err(|e| err("scan", e))?;
    let handler = TypedEventHandler::new(
        move |_: Ref<'_, BluetoothLEAdvertisementWatcher>,
              args: Ref<'_, BluetoothLEAdvertisementReceivedEventArgs>| {
            if let Some(a) = args.as_ref() {
                on_ad(a);
            }
            Ok(())
        },
    );
    let token = watcher.Received(&handler).map_err(|e| err("scan", e))?;
    let result = (|| {
        watcher.Start().map_err(|e| err("scan", e))?;
        loop {
            if done() {
                return Ok(true);
            }
            if watcher.Status().ok() == Some(BluetoothLEAdvertisementWatcherStatus::Aborted) {
                return Err(BleError("Bluetooth is off or has no adapter".into()));
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    let _ = watcher.Stop();
    let _ = watcher.RemoveReceived(token);
    result
}

/// Windows only knows a device it has seen advertise lately; `FromBluetoothAddressAsync` answers
/// null for any other. Listen for its advertisement until `deadline`.
fn scan_for(address: u64, deadline: Instant) -> Result<(), BleError> {
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    let found = watch(
        deadline,
        move |a| {
            if a.BluetoothAddress().is_ok_and(|x| x == address) {
                flag.store(true, Ordering::SeqCst);
            }
        },
        || seen.load(Ordering::SeqCst),
    )?;
    if found {
        Ok(())
    } else {
        Err(BleError("not seen nearby".into()))
    }
}

/// Every advertisement heard in `wait` (an active scan, so names in scan responses arrive too).
/// Folded as they arrive, one entry per address (`merge_heard`: the name if any, the strongest
/// signal), so a device flooding the air costs nothing and can't crowd a light's scan response out.
pub fn scan_adverts(wait: Duration) -> Result<Vec<Heard>, BleError> {
    let heard: Arc<Mutex<HashMap<u64, Heard>>> = Arc::default();
    let sink = heard.clone();
    watch(
        Instant::now() + wait,
        move |a| {
            let Ok(address) = a.BluetoothAddress() else {
                return;
            };
            let name = a
                .Advertisement()
                .and_then(|ad| ad.LocalName())
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            let rssi = a.RawSignalStrengthInDBm().map_or(i32::MIN, i32::from);
            let mut v = sink.lock().unwrap_or_else(|e| e.into_inner());
            merge_heard(
                &mut v,
                Heard {
                    address,
                    name,
                    rssi,
                },
            );
        },
        || false,
    )?;
    let v = std::mem::take(&mut *heard.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(v.into_values().collect())
}

/// The device, by address; scans for it first when Windows doesn't know it.
fn device_at(address: u64, deadline: Instant) -> Result<BluetoothLEDevice, BleError> {
    let by_address = || {
        wait(
            "connect",
            &BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .map_err(|e| err("connect", e))?,
            deadline,
        )
    };
    match by_address() {
        Err(e) if e.0.ends_with(NOTHING) => {
            scan_for(address, deadline)?;
            by_address().map_err(|e| {
                if e.0.ends_with(NOTHING) {
                    BleError("not seen nearby".into())
                } else {
                    e
                }
            })
        }
        other => other,
    }
}

/// What has been opened so far; letting go of it closes the services and the device.
struct Held {
    device: BluetoothLEDevice,
    services: Vec<GattDeviceService>,
    /// The notification subscription, once there is one.
    subscribed: Option<(GattCharacteristic, i64)>,
}

impl Drop for Held {
    fn drop(&mut self) {
        ensure_apartment();
        if let Some((notifier, token)) = self.subscribed.take() {
            let _ = notifier.RemoveValueChanged(token);
            // Best effort, and quick: the device is closed next either way.
            if let Ok(op) = notifier.WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::None,
            ) {
                let _ = wait(
                    "unsubscribe",
                    &op,
                    Instant::now() + Duration::from_millis(500),
                );
            }
        }
        for s in &self.services {
            if let Ok(c) = s.cast::<IClosable>() {
                let _ = c.Close();
            }
        }
        if let Ok(c) = self.device.cast::<IClosable>() {
            let _ = c.Close();
        }
    }
}

/// An open link; `writer` is the characteristic frames go to.
struct WinConn {
    held: Held,
    writer: GattCharacteristic,
    replies: Arc<Mutex<VecDeque<Frame>>>,
}

impl WinConn {
    fn open(address: u64, deadline: Instant) -> Result<Self, BleError> {
        let device = device_at(address, deadline)?;
        // From here the guard closes whatever was opened, on every way out.
        let mut held = Held {
            device,
            services: Vec::new(),
            subscribed: None,
        };
        // Uncached makes Windows reach the light now instead of answering from what it knew.
        let found = wait(
            "services",
            &held
                .device
                .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
                .map_err(|e| err("services", e))?,
            deadline,
        )?;
        if found.Status().map_err(|e| err("services", e))? != GattCommunicationStatus::Success {
            return Err(BleError("the light did not answer".into()));
        }
        held.services = found
            .Services()
            .map_err(|e| err("services", e))?
            .into_iter()
            .collect();
        let writer = find(&held.services, GUID::from_u128(WRITE_CHAR), deadline)?;
        let notifier = find(&held.services, GUID::from_u128(NOTIFY_CHAR), deadline)?;

        let replies: Arc<Mutex<VecDeque<Frame>>> = Arc::default();
        let sink = replies.clone();
        let handler = TypedEventHandler::new(
            move |_: Ref<'_, GattCharacteristic>, args: Ref<'_, GattValueChangedEventArgs>| {
                if let Some(bytes) = args.as_ref().and_then(notification_bytes) {
                    let mut q = sink.lock().unwrap_or_else(|e| e.into_inner());
                    crate::govee_ble::keep_reply(&mut q, &bytes);
                }
                Ok(())
            },
        );
        let token = notifier
            .ValueChanged(&handler)
            .map_err(|e| err("subscribe", e))?;
        let op = notifier.WriteClientCharacteristicConfigurationDescriptorAsync(
            GattClientCharacteristicConfigurationDescriptorValue::Notify,
        );
        held.subscribed = Some((notifier, token));
        let status = wait("subscribe", &op.map_err(|e| err("subscribe", e))?, deadline)?;
        if status != GattCommunicationStatus::Success {
            return Err(BleError("the light refused notifications".into()));
        }
        replies.lock().unwrap_or_else(|e| e.into_inner()).clear();
        Ok(Self {
            held,
            writer,
            replies,
        })
    }
}

/// What a notification carries (at most 64 bytes of it: a frame is 20).
fn notification_bytes(args: &GattValueChangedEventArgs) -> Option<Vec<u8>> {
    let buffer = args.CharacteristicValue().ok()?;
    let len = buffer.Length().ok()?.min(64);
    let reader = DataReader::FromBuffer(&buffer).ok()?;
    let mut bytes = vec![0u8; len as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(bytes)
}

/// The characteristic with this UUID in whichever service has it.
fn find(
    services: &[GattDeviceService],
    uuid: GUID,
    deadline: Instant,
) -> Result<GattCharacteristic, BleError> {
    for s in services {
        let Ok(op) =
            s.GetCharacteristicsForUuidWithCacheModeAsync(uuid, BluetoothCacheMode::Uncached)
        else {
            continue;
        };
        let r = match wait("characteristics", &op, deadline) {
            Ok(r) => r,
            Err(e) if timed_out(&e) => return Err(e),
            Err(_) => continue,
        };
        if r.Status().ok() != Some(GattCommunicationStatus::Success) {
            continue;
        }
        if let Some(c) = r.Characteristics().ok().and_then(|v| v.into_iter().next()) {
            return Ok(c);
        }
    }
    Err(BleError(
        "this is not a Govee light (no characteristic)".into(),
    ))
}

impl BleConnection for WinConn {
    fn write(&mut self, frame: &Frame, deadline: Instant) -> Result<(), BleError> {
        let writer = DataWriter::new().map_err(|e| err("write", e))?;
        writer.WriteBytes(frame).map_err(|e| err("write", e))?;
        let buffer = writer.DetachBuffer().map_err(|e| err("write", e))?;
        let op = self
            .writer
            .WriteValueWithOptionAsync(&buffer, GattWriteOption::WriteWithoutResponse)
            .map_err(|e| err("write", e))?;
        let status = wait("write", &op, deadline)?;
        if status == GattCommunicationStatus::Success {
            Ok(())
        } else {
            Err(BleError(format!("write: {status:?}")))
        }
    }

    fn replies(&self) -> Vec<Frame> {
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect()
    }

    fn clear_replies(&self) {
        self.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn connected(&self) -> bool {
        self.held
            .device
            .ConnectionStatus()
            .is_ok_and(|s| s == BluetoothConnectionStatus::Connected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::govee_ble::{Link, Timings, queries, valid};

    /// Read-only: listens for advertisements for a few seconds and prints the Govee lights it
    /// hears. Sends nothing, connects to nothing. Needs Bluetooth on.
    #[test]
    #[ignore = "needs a Bluetooth adapter"]
    fn scan_hears_the_air() {
        let heard = scan_adverts(Duration::from_secs(5)).expect("a Bluetooth adapter");
        eprintln!("{} advertisements", heard.len());
        for l in crate::govee_ble::lights_heard(&heard) {
            eprintln!("{} {} {} dBm", l.address, l.model, l.rssi);
        }
    }

    /// Read-only, on real hardware: connects to the light named by BUREAU_BLE_TEST_ADDRESS
    /// (A4:C1:38:12:34:56), asks it for its power, brightness and mode (read requests: nothing
    /// is changed on the light), prints what it said and lets go. `cargo test -- --ignored`
    /// with Bluetooth on and the Govee app closed.
    #[test]
    #[ignore = "needs a real Govee light in range"]
    fn reads_the_state_of_a_real_light() {
        let Ok(text) = std::env::var("BUREAU_BLE_TEST_ADDRESS") else {
            eprintln!("BUREAU_BLE_TEST_ADDRESS is not set; nothing to do");
            return;
        };
        let (address, _) = crate::govee_ble::parse_address(&text).expect("a Bluetooth address");
        let sku = std::env::var("BUREAU_BLE_TEST_SKU").unwrap_or_else(|_| "H6102".into());
        let link = Link::new(Arc::new(WinBle::new()), Timings::default());
        let frames = queries();
        let replies = link
            .exchange(address, &frames, crate::govee_ble::EXCHANGE)
            .expect(
                "the light did not answer: out of range, Bluetooth off, or held by the Govee app",
            );
        assert!(replies.iter().all(|r| valid(r)));
        let status =
            crate::govee_ble::parse_status(&replies, crate::govee_ble::profile_for(&sku, ""));
        eprintln!("{} answers: {status:?}", replies.len());
        assert!(status.on.is_some(), "no power state in {replies:?}");
        assert_eq!(link.open(), 1);
        link.close_all();
        assert_eq!(link.open(), 0);
    }
}
