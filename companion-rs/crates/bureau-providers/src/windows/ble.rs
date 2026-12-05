//! The Bluetooth radio of Govee lights through Windows' own Bluetooth LE API
//! (`Windows.Devices.Bluetooth`, GATT): connect by address, find the two Govee characteristics,
//! subscribe to the one the light answers on, write frames to the other.
//!
//! Every WinRT call is made on the calling thread, which joins the multithreaded apartment first
//! (`ensure_apartment`, as media.rs does). An operation is never waited for without a deadline:
//! it is polled, and cancelled when the deadline passes, so a light that is out of range costs
//! at most the time `govee_ble::Link` allows. Dropping a connection removes the handler, turns
//! the notification off and closes the device, so the Govee app can connect again.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattValueChangedEventArgs, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
};
use windows::Foundation::{AsyncStatus, IAsyncInfo, IAsyncOperation, IClosable, TypedEventHandler};
use windows::Storage::Streams::{DataReader, DataWriter};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{GUID, Interface, Ref};

use crate::govee_ble::{BleConnection, BleError, BleTransport, Frame, NOTIFY_CHAR, WRITE_CHAR};

/// Every thread that calls WinRT joins the multithreaded apartment once, and the process keeps an
/// MTA alive (`CoIncrementMTAUsage`, once) so a thread that was put in a single-threaded
/// apartment by someone else can still call WinRT.
fn ensure_apartment() {
    static MTA: OnceLock<()> = OnceLock::new();
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
                if e.code() == RPC_E_CHANGED_MODE {
                    tracing::debug!("this thread is already in a single-threaded apartment");
                } else {
                    tracing::debug!("RoInitialize: {e}");
                }
            }
            d.set(true);
        }
    });
    MTA.get_or_init(|| {
        // SAFETY: no arguments; the cookie is kept for the life of the process, on purpose.
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            tracing::debug!("CoIncrementMTAUsage: {e}");
        }
    });
}

fn err(what: &str, e: windows::core::Error) -> BleError {
    BleError(format!("{what}: {e}"))
}

/// Waits for an operation until `deadline`; cancels it if it isn't done by then.
fn wait<T: windows::core::RuntimeType + 'static>(
    what: &str,
    op: &IAsyncOperation<T>,
    deadline: Instant,
) -> Result<T, BleError> {
    let info: IAsyncInfo = op.cast().map_err(|e| err(what, e))?;
    loop {
        match info.Status().map_err(|e| err(what, e))? {
            AsyncStatus::Started => {}
            AsyncStatus::Completed => return op.GetResults().map_err(|e| err(what, e)),
            AsyncStatus::Canceled => return Err(BleError(format!("{what}: cancelled"))),
            _ => {
                return Err(info
                    .ErrorCode()
                    .map_or_else(|e| err(what, e), |c| err(what, c.into())));
            }
        }
        if Instant::now() >= deadline {
            let _ = info.Cancel();
            return Err(BleError(format!("{what}: no answer in time")));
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

/// An open link: the device and its GATT service are held so the link stays up, and `writer` is
/// the characteristic frames go to.
struct WinConn {
    device: BluetoothLEDevice,
    services: Vec<GattDeviceService>,
    writer: GattCharacteristic,
    notifier: GattCharacteristic,
    token: i64,
    replies: Arc<Mutex<VecDeque<Frame>>>,
}

// SAFETY: these WinRT classes are agile (free-threaded): they may be used from any thread of the
// multithreaded apartment, which every thread that touches them has joined. A connection is only
// used by one thread at a time (the link's lock).
unsafe impl Send for WinConn {}

impl WinConn {
    fn open(address: u64, deadline: Instant) -> Result<Self, BleError> {
        let device = wait(
            "connect",
            &BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .map_err(|e| err("connect", e))?,
            deadline,
        )?;
        // Uncached makes Windows reach the light now instead of answering from what it knew.
        let found = wait(
            "services",
            &device
                .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
                .map_err(|e| err("services", e))?,
            deadline,
        )?;
        if found.Status().map_err(|e| err("services", e))? != GattCommunicationStatus::Success {
            return Err(BleError("the light did not answer".into()));
        }
        let services: Vec<GattDeviceService> = found
            .Services()
            .map_err(|e| err("services", e))?
            .into_iter()
            .collect();
        let writer = find(&services, GUID::from_u128(WRITE_CHAR), deadline)?;
        let notifier = find(&services, GUID::from_u128(NOTIFY_CHAR), deadline)?;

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
        let conn = Self {
            device,
            services,
            writer,
            notifier,
            token,
            replies,
        };
        // From here a failure drops `conn`, which lets go of everything.
        let status = wait(
            "subscribe",
            &conn
                .notifier
                .WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::Notify,
                )
                .map_err(|e| err("subscribe", e))?,
            deadline,
        )?;
        if status != GattCommunicationStatus::Success {
            return Err(BleError("the light refused notifications".into()));
        }
        conn.replies
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        Ok(conn)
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
        let Ok(r) = wait("characteristics", &op, deadline) else {
            continue;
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
    fn write(&mut self, frame: &Frame) -> Result<(), BleError> {
        let writer = DataWriter::new().map_err(|e| err("write", e))?;
        writer.WriteBytes(frame).map_err(|e| err("write", e))?;
        let buffer = writer.DetachBuffer().map_err(|e| err("write", e))?;
        let op = self
            .writer
            .WriteValueWithOptionAsync(&buffer, GattWriteOption::WriteWithoutResponse)
            .map_err(|e| err("write", e))?;
        let status = wait("write", &op, Instant::now() + Duration::from_secs(3))?;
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
        self.device
            .ConnectionStatus()
            .is_ok_and(|s| s == BluetoothConnectionStatus::Connected)
    }
}

impl Drop for WinConn {
    fn drop(&mut self) {
        ensure_apartment();
        let _ = self.notifier.RemoveValueChanged(self.token);
        // Best effort, and quick: the device is closed next either way.
        if let Ok(op) = self
            .notifier
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::None,
            )
        {
            let _ = wait(
                "unsubscribe",
                &op,
                Instant::now() + Duration::from_millis(500),
            );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::govee_ble::{Link, Timings, queries, valid};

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
