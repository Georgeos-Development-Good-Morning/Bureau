//! Govee lights over the local network ("LAN Control"): JSON over UDP.
//!
//! Commands go to the light on port 4003; the light answers a status request on port 4002. A
//! scan sent to the multicast group 239.255.255.250:4001 makes every light answer, also on
//! port 4002, with its device id (which never changes). A light set up by `device` id is found
//! by that scan and followed when the router gives it a new address; one set up by `ip` keeps
//! that address.
//!
//! Tailscale and other VPNs: Windows sends multicast out of one adapter of its choosing, and a
//! VPN adapter with a low metric (Tailscale's 100.64/10) often wins, so a plain scan never
//! reaches the lights. The scan is therefore sent once from each home-network (RFC 1918)
//! address of this computer. If a light still stays "unreachable", give it an `ip` in
//! config.toml: nothing is scanned for it then.
//!
//! No light is ever shown as "off" because it wasn't found: without a recent answer its state
//! is unknown (`on: null`, with a `link` saying why).
//!
//! Scenes don't exist in the LAN protocol: they come from Govee's cloud API (`govee_cloud.rs`),
//! for lights set up by `device` id once their model is known (from the scan, or `sku`), and
//! only with a Govee API key. A scene fetcher thread asks for each light's list (DIY scenes, then
//! Govee's, filtered by the light's `scenes` setting), again every 6 hours, or 10 minutes after a
//! failure; a failure keeps the list the board already has. A `scene:<id>` tap is looked up in
//! that list only. Bluetooth lights are `govee_ble.rs`, with built-in scenes of their own.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::board_slots;
use bureau_core::lights::{LightConfig, Request, Tap};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde_json::{Value, json};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use crate::govee_cloud::{Scene, SceneCloud, pick_scenes};
use crate::light_reading::{Description, Freshness, Reading, SceneChoice};
use crate::light_state::{Cmd, Light, Turns, plan};
use crate::lights::{LightKind, tap_request};
use crate::web::{Backoff, Tries};

pub const GOVEE_SCAN: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 4001);
pub const GOVEE_LISTEN_PORT: u16 = 4002;
pub const GOVEE_CONTROL_PORT: u16 = 4003;
/// Leaves time to publish a real report before the board's 5 s tap timeout.
pub const POLL: Duration = Duration::from_secs(3);
/// No answer for this long: state unknown.
pub const STALE: Duration = Duration::from_secs(20);
/// How often to look for lights' addresses when all are answering...
pub const SCAN: Duration = Duration::from_secs(300);
/// ...and while one is missing or silent.
pub const LOST_SCAN: Duration = Duration::from_secs(15);
/// After starting, a light that hasn't answered yet is "searching", then "unreachable".
pub const SEARCH: Duration = Duration::from_secs(10);
const FRESHNESS: Freshness = Freshness {
    stale: STALE,
    search: SEARCH,
};
/// How often the scene fetcher looks for work.
pub const SCENES_CHECK: Duration = Duration::from_secs(30);
/// A light's scene list is fetched again after this long...
pub const SCENES_REFRESH: Duration = Duration::from_secs(6 * 3600);
/// ...or after this long when fetching it failed.
pub const SCENES_RETRY: Duration = Duration::from_secs(600);

const EMSGSIZE: [i32; 2] = [90, 10040]; // POSIX, WSAEMSGSIZE

pub fn govee_message(cmd: &str, data: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"msg": {"cmd": cmd, "data": data}})).unwrap_or_default()
}

pub fn scan_message() -> Vec<u8> {
    govee_message("scan", json!({"account_topic": "reserve"}))
}

/// What a light shows: a colour or a white, never both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hue {
    Color(u8, u8, u8),
    Kelvin(u16),
}

/// The `colorwc` data for a hue.
pub fn colorwc_data(hue: Hue) -> Value {
    match hue {
        Hue::Kelvin(k) => json!({"color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": k}),
        Hue::Color(r, g, b) => json!({"color": {"r": r, "g": g, "b": b}, "colorTemInKelvin": 0}),
    }
}

/// Govee device ids look like "1F:80:C5:32:32:36:72:4E"; compared in one form.
pub use bureau_core::lights::normalize_device;

/// A light's answer to a scan: (device id, model). The address the light reports is not used:
/// the caller takes the address the answer came from, so a stray packet can't point commands
/// somewhere else.
pub fn parse_scan(raw: &[u8]) -> Option<(String, String)> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let msg = v.get("msg")?;
    if msg.get("cmd")?.as_str()? != "scan" {
        return None;
    }
    let data = msg.get("data")?;
    let device = match data.get("device")? {
        Value::String(s) => normalize_device(s),
        Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
        _ => return None,
    };
    if device.is_empty()
        || device.len() > 64
        || !device
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b) || b == b':')
    {
        return None;
    }
    let model = match data.get("sku") {
        None => "?".to_string(),
        Some(Value::String(s)) => printable(s, 32),
        Some(other) => printable(&other.to_string(), 32),
    };
    Some((device, if model.is_empty() { "?".into() } else { model }))
}

/// A light's status reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub on: bool,
    /// 0-100, as the light says (the board clamps 0 up to 1).
    pub brightness: u8,
    pub hue: Option<Hue>,
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python's `int(x)` for what a light may put in `brightness`, or None where Python raised.
fn int_like(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).map(f64::trunc),
        Value::String(s) => s.trim().parse::<i64>().ok().map(|n| n as f64),
        _ => None,
    }
}

fn channel(v: Option<&Value>) -> Option<u8> {
    let n = v?.as_i64()?;
    u8::try_from(n).ok()
}

/// A `devStatus` reply, with its colour or white when it says; None if it isn't one.
pub fn parse_status(raw: &[u8]) -> Option<Status> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let msg = v.get("msg")?;
    if msg.get("cmd")?.as_str()? != "devStatus" {
        return None;
    }
    let data = msg.get("data")?;
    let on = truthy(data.get("onOff")?);
    let brightness = int_like(data.get("brightness")?)?.clamp(0.0, 100.0) as u8;
    let hue = match (data.get("colorTemInKelvin"), data.get("color")) {
        // White light: Govee reports 0 here when it shows a colour.
        (Some(k), _) if k.is_i64() && k.as_i64().is_some_and(|k| (1000..=10000).contains(&k)) => {
            k.as_i64().map(|k| Hue::Kelvin(k as u16))
        }
        (_, Some(c)) => match (
            channel(c.get("r")),
            channel(c.get("g")),
            channel(c.get("b")),
        ) {
            (Some(r), Some(g), Some(b)) => Some(Hue::Color(r, g, b)),
            _ => None,
        },
        _ => None,
    };
    Some(Status {
        on,
        brightness,
        hue,
    })
}

/// A scan stays on this network: no router passes it on.
const SCAN_TTL: u32 = 1;

fn on_home_net(ip: Ipv4Addr) -> bool {
    ip.is_private() // 10/8, 172.16/12, 192.168/16
}

/// Where a datagram may come from: the home network (where the scan goes). This host's own
/// loopback only when the scan goes to loopback too (a test's fake light): in production nothing
/// on this computer may pose as a light. Not narrowed to this computer's own subnets: the
/// address detection below knows addresses, not netmasks.
fn accepted_source(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => on_home_net(v4) || (allow_loopback && v4.is_loopback()),
        IpAddr::V6(_) => false,
    }
}

static LOCAL_CACHE: Mutex<Option<(Instant, Vec<Ipv4Addr>)>> = Mutex::new(None);

/// This computer's home-network (RFC 1918) IPv4 addresses. VPN (Tailscale's 100.64/10), public,
/// loopback and link-local addresses are left out, so the scan never goes there. Kept for a
/// minute: looking up the host name can block on a broken DNS.
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    let mut cache = LOCAL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, found)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(60)
    {
        return found.clone();
    }
    let found = find_local_ipv4s();
    *cache = Some((Instant::now(), found.clone()));
    found
}

fn find_local_ipv4s() -> Vec<Ipv4Addr> {
    use std::net::ToSocketAddrs;
    let mut addrs = BTreeSet::new();
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
    if let Ok(name) = name
        && let Ok(found) = (name.as_str(), 0).to_socket_addrs()
    {
        addrs.extend(found.filter_map(|a| match a.ip() {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        }));
    }
    // The address used for the default route (connect on UDP sends nothing).
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0")
        && s.connect("192.0.2.1:9").is_ok()
        && let Ok(SocketAddr::V4(local)) = s.local_addr()
    {
        addrs.insert(*local.ip());
    }
    addrs.into_iter().filter(|a| on_home_net(*a)).collect()
}

/// The addresses a scan to `scan_addr` is sent from: each one of this computer's, for a
/// multicast group (the OS picks one adapter otherwise, often a VPN's); none for a unicast
/// address, which is sent once, plainly.
pub fn scan_adapters(scan_addr: SocketAddr, locals: Vec<Ipv4Addr>) -> Vec<Ipv4Addr> {
    if scan_addr.ip().is_multicast() {
        locals
    } else {
        Vec::new()
    }
}

/// Sends the scan on every network adapter; returns how many sends went out. A multicast scan
/// goes out once from each home-network address (see the module note); anything else (a test's
/// loopback fake) is a single plain send.
///
/// A multicast scan with no home-network address to send from sends nothing (Ok(0)): the OS's
/// own choice of adapter may be a VPN's or a foreign network.
pub fn send_scan(sock: &Socket, scan_addr: SocketAddr) -> std::io::Result<usize> {
    send_scan_from(sock, scan_addr, local_ipv4s())
}

fn send_scan_from(
    sock: &Socket,
    scan_addr: SocketAddr,
    locals: Vec<Ipv4Addr>,
) -> std::io::Result<usize> {
    let message = scan_message();
    let target = SockAddr::from(scan_addr);
    if !scan_addr.ip().is_multicast() {
        sock.send_to(&message, &target)?;
        return Ok(1);
    }
    let mut sent = 0;
    let mut last_error = None;
    for local in scan_adapters(scan_addr, locals) {
        // An adapter that can't send multicast is skipped; the others still can.
        match sock
            .set_multicast_if_v4(&local)
            .and_then(|()| sock.send_to(&message, &target))
        {
            Ok(_) => sent += 1,
            Err(e) => last_error = Some(e),
        }
    }
    let _ = sock.set_multicast_if_v4(&Ipv4Addr::UNSPECIFIED);
    match last_error {
        Some(e) if sent == 0 => Err(e),
        _ => Ok(sent),
    }
}

// A scene's name is sent no longer than the board keeps (`board_slots::SCENE_NAME`): a frame of 6
// lights with 8 scenes each must stay under the 16 KB the board takes.

/// A scene as the board is offered it, made once when the list is fetched.
#[derive(Debug, Clone)]
struct Offered {
    sid: String,
    shown: String,
    scene: Scene,
}

impl Offered {
    fn new(scene: Scene) -> Self {
        Self {
            sid: scene.sid(),
            shown: board_slots::fit(&scene.name, board_slots::SCENE_NAME).to_string(),
            scene,
        }
    }
}

#[derive(Default)]
struct State {
    lights: Vec<LightConfig>,
    /// id -> current address. A light set up by device id starts at its `ip`, if given, and
    /// follows whatever address its scan answers come from.
    ip: HashMap<String, IpAddr>,
    sku: HashMap<String, String>,
    /// id -> what the board is offered, and when to fetch it again (cloud).
    scenes: HashMap<String, Vec<Offered>>,
    /// id -> when its scene list is due again (`SCENES_REFRESH` after a fetch, `SCENES_RETRY`
    /// after a failure).
    scenes_due: HashMap<String, Backoff>,
    /// The scene fetcher runs once per process.
    fetching: bool,
    /// What was heard of each light and what was asked since (`light_state`).
    known: HashMap<String, Light<Status>>,
    /// How many asks each light had had when its last `devStatus` went out: the reading that
    /// answers it is older than any tap asked since.
    requested: HashMap<String, u64>,
    /// When a light's address last changed (by a scan answer).
    moved_at: HashMap<String, Instant>,
    last_scan: Option<Instant>,
    started_at: Option<Instant>,
    listening: bool,
    /// The poll thread runs once per process, whatever happens to the listener.
    polling: bool,
}

/// A flash's put-back is sent again this much later: a UDP command is not acknowledged.
pub const RESEND_GAP: Duration = Duration::from_secs(1);

/// A light's address moves at most this often: a forged scan answer can't make it flap.
const MOVE_GAP: Duration = Duration::from_secs(10);

/// Where things go: the real ports, or a test's loopback fake.
#[derive(Debug, Clone, Copy)]
pub struct Ports {
    pub control: u16,
    pub listen: u16,
    pub scan: SocketAddr,
    pub poll: Duration,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            control: GOVEE_CONTROL_PORT,
            listen: GOVEE_LISTEN_PORT,
            scan: GOVEE_SCAN,
            poll: POLL,
        }
    }
}

struct Shared {
    ports: Ports,
    state: Mutex<State>,
    sender: Option<UdpSocket>,
    stop: AtomicBool,
    local_port: Mutex<Option<u16>>,
    /// What the network and the board can provoke: never a flood in the log.
    warnings: WarnBudget,
    /// "No address to scan from" is said once, not every 15 s.
    no_adapter_said: AtomicBool,
    /// Govee's cloud, for scenes: None without an API key.
    cloud: Option<Arc<dyn SceneCloud>>,
    /// One tap at a time per light.
    turns: Turns,
    /// The scene fetches' retry cycle: a refused key ends them until the companion restarts.
    scene_tries: Mutex<Tries>,
    /// What `scenes_due` counts from.
    epoch: Instant,
}

/// A light's scene list: fetched every `SCENES_REFRESH`, `SCENES_RETRY` after a failure.
fn scene_backoff() -> Backoff {
    let retry = SCENES_RETRY.as_secs_f64();
    Backoff::new(SCENES_REFRESH.as_secs_f64(), retry, retry)
}

struct StopOnDrop(Arc<Shared>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
    }
}

pub struct GoveeLan {
    shared: Arc<Shared>,
    _stop: StopOnDrop,
}

impl GoveeLan {
    pub fn new(ports: Ports) -> Self {
        Self::with_cloud(ports, None)
    }

    /// With Govee's cloud for scenes (None: the lights have none, and a scene tap says "not
    /// configured").
    pub fn with_cloud(ports: Ports, cloud: Option<Arc<dyn SceneCloud>>) -> Self {
        let sender = UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| {
                s.set_write_timeout(Some(Duration::from_secs(1)))
                    .map(|()| s)
            })
            .map_err(|e| tracing::warn!("can't open a socket for Govee commands: {e}"))
            .ok();
        let shared = Arc::new(Shared {
            ports,
            state: Mutex::new(State::default()),
            sender,
            stop: AtomicBool::new(false),
            local_port: Mutex::new(None),
            warnings: WarnBudget::default(),
            no_adapter_said: AtomicBool::new(false),
            cloud,
            turns: Turns::default(),
            scene_tries: Mutex::new(Tries::new(
                "Govee",
                "the Govee key was refused; no scenes until the companion restarts",
            )),
            epoch: Instant::now(),
        });
        Self {
            _stop: StopOnDrop(shared.clone()),
            shared,
        }
    }

    /// The port the status listener is bound to (None before `start`, or when it couldn't bind).
    pub fn local_port(&self) -> Option<u16> {
        *self
            .shared
            .local_port
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The light's current address, if it has been found.
    pub fn ip(&self, id: &str) -> Option<IpAddr> {
        self.shared.lock().ip.get(id).copied()
    }

    /// A datagram that came from `ip`: a light's answer to a scan, or its status.
    pub fn received(&self, raw: &[u8], ip: IpAddr, now: Instant) {
        self.shared.received(raw, ip, now);
    }

    pub fn scan_if_due(&self, now: Instant) -> bool {
        self.shared.scan_if_due(now)
    }

    /// Blocking (network): fetches the scene list of each light that is due and whose model is
    /// known. What the fetcher thread does every `SCENES_CHECK`.
    pub fn fetch_scenes(&self, now: Instant) {
        self.shared.fetch_scenes(now);
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Under one lock: None when there is nothing to start (already listening, or no lights);
    /// else Some(whether the poll thread is still to be started), and it is not asked twice.
    fn begin_start(&self) -> Option<bool> {
        let mut st = self.lock();
        if st.listening || st.lights.is_empty() {
            return None;
        }
        st.listening = true;
        st.started_at = Some(Instant::now());
        Some(!std::mem::replace(&mut st.polling, true))
    }

    /// How many taps have been asked of a light (`Light::asks`).
    fn asks(&self, id: &str) -> u64 {
        self.lock().known.get(id).map_or(0, Light::asks)
    }

    fn ip_of(&self, id: &str) -> Option<IpAddr> {
        self.lock().ip.get(id).copied()
    }

    /// Under one lock: whether the scene fetcher is to be started now (there is a cloud and a
    /// light set up by device id, and it is not running). Not asked twice.
    fn begin_fetching(&self) -> bool {
        let mut st = self.lock();
        let wanted = self.cloud.is_some() && st.lights.iter().any(|c| !c.device.is_empty());
        wanted && !std::mem::replace(&mut st.fetching, true)
    }

    fn scene_loop(self: &Arc<Self>) {
        while !self.stop.load(Ordering::Acquire) {
            // The web door runs on the program's runtime; while the program is shutting down that
            // can panic, and a fetcher about to be stopped anyway ends quietly.
            let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.fetch_scenes(Instant::now());
            }));
            if fetched.is_err() {
                return;
            }
            // In slices, so a stopped one ends soon.
            let end = Instant::now() + SCENES_CHECK;
            while Instant::now() < end && !self.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Blocking (network). A failure is logged and tried again later, keeping the list the board
    /// already has. A list that arrives replaces the old one even when nothing in it matches the
    /// light's `scenes` setting (as in Python): the board then has none.
    fn fetch_scenes(&self, now: Instant) {
        let Some(cloud) = &self.cloud else {
            return;
        };
        let lights = self.lock().lights.clone();
        for c in &lights {
            let m = self.mono(now);
            let (sku, due) = {
                let mut st = self.lock();
                let sku = st.sku.get(&c.id).cloned().unwrap_or_default();
                let backoff = st
                    .scenes_due
                    .entry(c.id.clone())
                    .or_insert_with(scene_backoff);
                (sku, self.scene_tries().due(backoff, m))
            };
            if c.device.is_empty() || sku.is_empty() || !due {
                continue;
            }
            // network, a refused key, a rate limit: keep what we had. Nothing held meanwhile.
            let got = cloud
                .scenes(&sku, &c.device)
                .map_err(|f| f.about(&format!("the scenes of {}", printable(&c.id, 32))));
            let all = {
                let mut st = self.lock();
                let backoff = st
                    .scenes_due
                    .entry(c.id.clone())
                    .or_insert_with(scene_backoff);
                self.scene_tries().settle(&c.id, backoff, m, got)
            };
            let Some(all) = all else {
                continue;
            };
            let picked = pick_scenes(&all, &c.scenes);
            if !c.scenes.is_empty() && picked.len() < c.scenes.len() {
                self.warnings.warn(format_args!(
                    "light {}: only {} of its {} configured scenes exist in Govee",
                    printable(&c.id, 32),
                    picked.len(),
                    c.scenes.len()
                ));
            }
            self.lock()
                .scenes
                .insert(c.id.clone(), picked.into_iter().map(Offered::new).collect());
        }
    }

    /// `now` as seconds since this kind was made (what a `Backoff` counts in).
    fn mono(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.epoch).as_secs_f64()
    }

    fn scene_tries(&self) -> MutexGuard<'_, Tries> {
        self.scene_tries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks a light for its state, noting how many taps had been asked: its answer is older than
    /// any tap asked after this.
    fn ask_status(&self, light: &LightConfig) -> bool {
        {
            let mut st = self.lock();
            let asks = st.known.get(&light.id).map_or(0, Light::asks);
            st.requested.insert(light.id.clone(), asks);
        }
        self.send(light, "devStatus", json!({}))
    }

    fn send(&self, light: &LightConfig, cmd: &str, data: Value) -> bool {
        let Some(ip) = self.ip_of(&light.id) else {
            return false;
        };
        let Some(sock) = &self.sender else {
            return false;
        };
        let addr = SocketAddr::new(ip, self.ports.control);
        match sock.send_to(&govee_message(cmd, data), addr) {
            Ok(_) => true,
            Err(e) => {
                self.warnings.warn(format_args!(
                    "couldn't reach light {} at {}: {e}",
                    printable(&light.id, 32),
                    ip
                ));
                false
            }
        }
    }

    fn received(&self, raw: &[u8], ip: IpAddr, now: Instant) {
        if !accepted_source(ip, self.ports.scan.ip().is_loopback()) {
            return;
        }
        if let Some((device, model)) = parse_scan(raw) {
            let mut moved = Vec::new();
            {
                let mut st = self.lock();
                let lights = st.lights.clone();
                for c in lights.iter().filter(|c| c.device == device) {
                    if c.sku.is_empty() && model != "?" {
                        st.sku.insert(c.id.clone(), model.clone());
                    }
                    let current = st.ip.get(&c.id).copied();
                    if current == Some(ip) {
                        continue;
                    }
                    // The Govee protocol has no authentication, so a light that is still
                    // answering keeps its address, and a silent one moves only now and then.
                    if current.is_some() {
                        let answering = st
                            .known
                            .get(&c.id)
                            .and_then(Light::reported)
                            .is_some_and(|(_, at)| FRESHNESS.is_fresh(at, now));
                        let moved_lately = st
                            .moved_at
                            .get(&c.id)
                            .is_some_and(|t| now.saturating_duration_since(*t) < MOVE_GAP);
                        if answering || moved_lately {
                            continue;
                        }
                    }
                    st.ip.insert(c.id.clone(), ip);
                    st.moved_at.insert(c.id.clone(), now);
                    moved.push(c.clone());
                }
            }
            for c in moved {
                self.warnings
                    .warn(format_args!("light {} is at {ip}", printable(&c.id, 32)));
                self.ask_status(&c); // its state now, not at the next poll
            }
            return;
        }
        let Some(status) = parse_status(raw) else {
            return;
        };
        let mut st = self.lock();
        let ids: Vec<String> = st
            .lights
            .iter()
            .filter(|c| st.ip.get(&c.id) == Some(&ip))
            .map(|c| c.id.clone())
            .collect();
        for id in ids {
            let asked_before = st
                .requested
                .get(&id)
                .copied()
                .unwrap_or_else(|| st.known.get(&id).map_or(0, Light::asks));
            // A reading older than a tap is dropped (`Light::heard`).
            st.known
                .entry(id)
                .or_default()
                .heard(status, asked_before, now);
        }
    }

    /// Scan often while a light set up by device id is missing or silent, else now and then.
    fn scan_due(&self, now: Instant) -> bool {
        let st = self.lock();
        let by_device: Vec<&LightConfig> =
            st.lights.iter().filter(|c| !c.device.is_empty()).collect();
        if by_device.is_empty() {
            return false;
        }
        let lost = by_device.iter().any(|c| {
            !st.ip.contains_key(&c.id)
                || st
                    .known
                    .get(&c.id)
                    .and_then(Light::reported)
                    .is_none_or(|(_, at)| now.saturating_duration_since(at) > STALE)
        });
        let wait = if lost { LOST_SCAN } else { SCAN };
        st.last_scan
            .is_none_or(|t| now.saturating_duration_since(t) >= wait)
    }

    fn scan_if_due(&self, now: Instant) -> bool {
        if !self.scan_due(now) {
            return false;
        }
        self.lock().last_scan = Some(now);
        // From a socket of its own: send_scan changes the multicast adapter, which must not
        // touch the listening socket. Lights answer on port 4002 whatever the source port.
        let result = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).and_then(|s| {
            s.set_multicast_ttl_v4(SCAN_TTL)?;
            send_scan(&s, self.ports.scan)
        });
        match result {
            Ok(0) => {
                if !self.no_adapter_said.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        "no home-network address to send the Govee scan from; give the light an `ip` in config.toml"
                    );
                }
            }
            Ok(_) => {}
            Err(e) => self
                .warnings
                .warn(format_args!("couldn't send the Govee scan: {e}")),
        }
        true
    }

    /// Sends `cmds` to `c`, in order; false at the first that could not be sent.
    fn send_cmds(&self, c: &LightConfig, cmds: &[Cmd]) -> bool {
        cmds.iter().all(|cmd| match cmd {
            Cmd::Power(on) => self.send(c, "turn", json!({"value": u8::from(*on)})),
            Cmd::Brightness(v) => self.send(c, "brightness", json!({"value": v})),
            Cmd::Colour(hue) => self.send(c, "colorwc", colorwc_data(*hue)),
        })
    }

    fn note_port(&self, sock: &UdpSocket) {
        *self.local_port.lock().unwrap_or_else(|e| e.into_inner()) =
            sock.local_addr().ok().map(|a| a.port());
    }

    fn listen_failed(&self, e: &std::io::Error) {
        self.lock().listening = false; // the next session's start() tries again
        let port = self.ports.listen;
        if port_in_use(e) {
            self.warnings.warn(format_args!(
                "port {port} is in use by another program; lights will show no state"
            ));
        } else {
            self.warnings.warn(format_args!(
                "can't listen for Govee status on port {port} ({e}); lights will show no state"
            ));
        }
    }

    fn listen(self: &Arc<Self>, sock: UdpSocket) {
        let mut buf = [0u8; 4096];
        while !self.stop.load(Ordering::Acquire) {
            match sock.recv_from(&mut buf) {
                Ok((n, from)) => self.received(&buf[..n], from.ip(), Instant::now()),
                Err(e) => match e.kind() {
                    // Timeout; or Windows: an earlier send got "port unreachable".
                    std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset => {}
                    _ if e.raw_os_error().is_some_and(|c| EMSGSIZE.contains(&c)) => {}
                    _ => {
                        self.warnings
                            .warn(format_args!("the Govee listener stopped: {e}"));
                        self.lock().listening = false; // the next session's start() reopens it
                        return;
                    }
                },
            }
        }
    }

    fn poll(self: &Arc<Self>) {
        while !self.stop.load(Ordering::Acquire) {
            self.scan_if_due(Instant::now());
            let lights = self.lock().lights.clone();
            for c in &lights {
                self.ask_status(c);
            }
            // In slices, so a stopped one ends soon.
            let end = Instant::now() + self.ports.poll;
            while Instant::now() < end && !self.stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(50).min(self.ports.poll));
            }
        }
    }
}

/// A light that answered `scan_lan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLight {
    /// The address the answer came from (not the one the light says).
    pub ip: IpAddr,
    /// The light's device id, which never changes.
    pub device: String,
    pub model: String,
}

/// What `scan_lan` heard, and how many scans went out (0: this computer has no home-network
/// address to send from, so nothing could be found).
#[derive(Debug, Default)]
pub struct ScanOutcome {
    pub lights: Vec<FoundLight>,
    pub sent: usize,
}

/// A scan keeps at most this many lights: the board shows 6, and anything on the home network can
/// answer with made-up device ids.
pub const MAX_FOUND: usize = 64;

/// `bureau govee-scan`: asks every Govee light on the network to identify itself and listens for
/// `wait`. The scan goes out of each home-network adapter (`send_scan`); the lights answer on the
/// status port, which this binds for itself alone: a running companion holds it, and then this
/// fails with `AddrInUse` (or `PermissionDenied` on Windows) rather than share the answers.
/// Answers from outside the home network are ignored, as the companion ignores them.
pub fn scan_lan(ports: &Ports, wait: Duration) -> std::io::Result<ScanOutcome> {
    let listener = bind_listener(ports.listen)?;
    let sender = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sender.set_multicast_ttl_v4(SCAN_TTL)?;
    let mut out = ScanOutcome {
        sent: send_scan(&sender, ports.scan)?,
        ..ScanOutcome::default()
    };
    let loopback = ports.scan.ip().is_loopback();
    let end = Instant::now() + wait;
    let mut buf = [0u8; 4096];
    while Instant::now() < end {
        let (n, from) = match listener.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e) => match e.kind() {
                std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::ConnectionReset => continue,
                _ if e.raw_os_error().is_some_and(|c| EMSGSIZE.contains(&c)) => continue,
                _ => return Err(e),
            },
        };
        if !accepted_source(from.ip(), loopback) {
            continue;
        }
        if let Some((device, model)) = parse_scan(&buf[..n]) {
            let light = FoundLight {
                ip: from.ip(),
                device,
                model,
            };
            let full = out.lights.len() >= MAX_FOUND;
            match out.lights.iter_mut().find(|l| l.device == light.device) {
                Some(known) => *known = light,
                None if full => {}
                None => out.lights.push(light),
            }
        }
    }
    Ok(out)
}

/// How many times, and how far apart, the status port is asked for again when it is in use: the
/// listener of a companion that just stopped keeps it until its next read timeout (500 ms).
const BIND_TRIES: u32 = 5;
const BIND_RETRY_EVERY: Duration = Duration::from_millis(250);

/// Another program (or this one's previous listener) holds the port: `AddrInUse`, or
/// `PermissionDenied` on Windows (SO_EXCLUSIVEADDRUSE).
fn port_in_use(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
    )
}

/// `bind_listener`, asked again up to `tries` more times `every` apart while the port is in use.
/// Blocks: not for an async thread.
fn bind_listener_retrying(port: u16, tries: u32, every: Duration) -> std::io::Result<UdpSocket> {
    let mut left = tries;
    loop {
        match bind_listener(port) {
            Err(e) if port_in_use(&e) && left > 0 => {
                left -= 1;
                std::thread::sleep(every);
            }
            bound => return bound,
        }
    }
}

/// The status listener's socket. Not shared with another program: a second one on this port
/// (another companion) would split the lights' answers, or could read them. Windows needs
/// SO_EXCLUSIVEADDRUSE for that; elsewhere a plain bind already refuses.
fn bind_listener(port: u16) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    #[cfg(windows)]
    exclusive_address(&s)?;
    s.bind(&SockAddr::from(SocketAddr::from((
        Ipv4Addr::UNSPECIFIED,
        port,
    ))))?;
    let udp: UdpSocket = s.into();
    udp.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(udp)
}

#[cfg(windows)]
fn exclusive_address(s: &Socket) -> std::io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        SO_EXCLUSIVEADDRUSE, SOCKET, SOL_SOCKET, setsockopt,
    };
    let on = 1i32.to_ne_bytes();
    let socket = SOCKET(s.as_raw_socket() as usize);
    // SAFETY: a live socket and a 4-byte option value, both outliving the call.
    let rc = unsafe { setsockopt(socket, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, Some(&on)) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

impl LightKind for GoveeLan {
    fn kind(&self) -> &'static str {
        "govee"
    }

    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        bureau_core::lights::check(c)
    }

    fn adopt(&self, lights: &[LightConfig]) {
        let mut st = self.shared.lock();
        st.lights = lights.to_vec();
        st.ip = lights
            .iter()
            .filter_map(|c| c.ip.parse().ok().map(|ip| (c.id.clone(), ip)))
            .collect();
        st.sku = lights
            .iter()
            .filter(|c| !c.sku.is_empty())
            .map(|c| (c.id.clone(), c.sku.clone()))
            .collect();
    }

    /// Opens the listener and starts asking for light status. Called on every session; the
    /// listener is reopened if it stopped, the poll thread is started once.
    fn start(&self) {
        let shared = &self.shared;
        let Some(poll) = shared.begin_start() else {
            return;
        };
        match bind_listener(shared.ports.listen) {
            Ok(sock) => {
                shared.note_port(&sock); // known once `start` returns
                let s = shared.clone();
                std::thread::spawn(move || s.listen(sock));
            }
            // Right after a restart the previous listener can still hold the port until its next
            // read timeout: try again for a moment, on a thread (`start` must not block).
            Err(e) if port_in_use(&e) => {
                let s = shared.clone();
                std::thread::spawn(move || {
                    match bind_listener_retrying(s.ports.listen, BIND_TRIES, BIND_RETRY_EVERY) {
                        Ok(sock) => {
                            s.note_port(&sock);
                            s.listen(sock);
                        }
                        Err(e) => s.listen_failed(&e),
                    }
                });
            }
            Err(e) => shared.listen_failed(&e),
        }
        if poll {
            let s = shared.clone();
            std::thread::spawn(move || s.poll());
        }
        if shared.begin_fetching() {
            let s = shared.clone();
            let spawned = std::thread::Builder::new()
                .name("govee-scenes".into())
                .spawn(move || s.scene_loop());
            if let Err(e) = spawned {
                shared.lock().fetching = false; // the next session's start() tries again
                shared
                    .warnings
                    .warn(format_args!("can't start the Govee scene fetcher: {e}"));
            }
        }
    }

    /// Why the scene lists can't be fetched, when they can't.
    fn trouble(&self) -> Option<String> {
        self.shared.scene_tries().text()
    }

    fn describe(&self, c: &LightConfig, now: Instant) -> Description {
        let st = self.shared.lock();
        // What was heard, never what was only asked: a UDP command is not an answer.
        let known = st.known.get(&c.id).and_then(Light::reported);
        let scenes = st.scenes.get(&c.id).into_iter().flatten();
        Description {
            reading: Reading {
                can_color: true,
                ..FRESHNESS.reading(known, st.started_at, now)
            },
            scenes: scenes
                .map(|s| SceneChoice {
                    id: s.sid.clone(),
                    name: s.shown.clone(),
                })
                .collect(),
            ..Description::default()
        }
    }

    fn ready(&self, c: &LightConfig) -> Result<(), ActionError> {
        if self.shared.ip_of(&c.id).is_none() {
            self.shared.warnings.warn(format_args!(
                "light {} hasn't been found on the network yet (is LAN Control on?)",
                printable(&c.id, 32)
            ));
            return Err(ActionError::new("not found"));
        }
        Ok(())
    }

    fn restorable(&self, c: &LightConfig, now: Instant) -> Option<Status> {
        let st = self.shared.lock();
        if !st.ip.contains_key(&c.id) {
            return None;
        }
        // A tap just before the flash counts: it is what the light is to be put back to.
        st.known
            .get(&c.id)?
            .restorable(now, |at| FRESHNESS.is_fresh(at, now))
    }

    /// The taps, and the same commands again `RESEND_GAP` later (Govee drops a UDP command now
    /// and then), unless the light was tapped in between: what the person asked for stands. The
    /// second pass sends exactly what the first sent, not a new plan from the first pass's
    /// outcome (that would wake a lamp put back to off before colouring it).
    fn put_back(
        &self,
        c: &LightConfig,
        taps: &[Tap],
        sleep: &dyn Fn(Duration),
        ours: &dyn Fn() -> bool,
    ) -> Result<(), ActionError> {
        let sh = &self.shared;
        let turn = sh.turns.of(&c.id);
        let (asks, cmds) = {
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            if !ours() {
                return Ok(());
            }
            let mut cmds = Vec::new();
            for tap in taps {
                cmds.extend(self.tap_in_turn(c, &tap_request(*tap))?);
            }
            (sh.asks(&c.id), cmds)
        };
        sleep(RESEND_GAP);
        let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
        if sh.asks(&c.id) != asks || !ours() {
            return Ok(());
        }
        if sh.send_cmds(c, &cmds) {
            Ok(())
        } else {
            Err(ActionError::new("failed"))
        }
    }

    fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
        // One tap at a time per light, from what it is believed to be to what is sent: two taps
        // that both started from "off" would both send "on".
        let turn = self.shared.turns.of(&c.id);
        let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
        self.tap_in_turn(c, req).map(drop)
    }
}

impl GoveeLan {
    /// A tap, by whoever holds the light's turn; the commands it sent.
    fn tap_in_turn(&self, c: &LightConfig, req: &Request) -> Result<Vec<Cmd>, ActionError> {
        let failed = ActionError::new("failed");
        let sh = &self.shared;
        let scene = match (req.tap, req.scene.as_deref()) {
            (Some(_), _) => None,
            (None, Some(wanted)) => {
                // `scene:<id>`: the id is only looked up in this light's list, never acted on.
                let (scene, sku) = {
                    let st = sh.lock();
                    (
                        st.scenes
                            .get(&c.id)
                            .and_then(|l| l.iter().find(|s| s.sid == wanted))
                            .map(|s| s.scene.clone()),
                        st.sku.get(&c.id).cloned().unwrap_or_default(),
                    )
                };
                let (Some(cloud), Some(scene)) = (sh.cloud.as_ref(), scene) else {
                    sh.warnings.warn(format_args!(
                        "light {} has no scene {}",
                        printable(&c.id, 32),
                        printable(wanted, 32)
                    ));
                    // A list the board showed before a refresh, or no Govee key: say which.
                    return Err(ActionError::new(if sh.cloud.is_some() {
                        "unknown id"
                    } else {
                        "not configured"
                    }));
                };
                Some((cloud, scene, sku))
            }
            // a `hide` or `show`: `Lights` takes those, none gets here
            (None, None) => return Err(failed),
        };
        let believed = sh
            .lock()
            .known
            .get(&c.id)
            .and_then(|l| l.believed(Instant::now()));
        let Some(plan) = plan(believed, req.tap) else {
            sh.warnings
                .warn(format_args!("light {} can't do run", printable(&c.id, 32)));
            return Err(failed);
        };
        if !sh.send_cmds(c, &plan.cmds) {
            return Err(failed);
        }
        // Said to nobody: the light has not answered. The board is told what it says next.
        sh.lock()
            .known
            .entry(c.id.clone())
            .or_default()
            .asked(plan.becomes, Instant::now());
        if let Some((cloud, scene, sku)) = scene {
            // The light reports no scene: its next status says the rest.
            cloud.run_scene(&sku, &c.device, &scene)?;
        }
        Ok(plan.cmds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::Failure;

    /// Exactly what the board is sent, key by key: which keys there are and in what order.
    #[test]
    fn what_the_board_is_sent_about_lan_lights_is_pinned() {
        let config = |id: &str| LightConfig {
            id: id.into(),
            name: id.to_uppercase(),
            kind: "govee".into(),
            ip: "10.0.0.5".into(),
            ..LightConfig::default()
        };
        let list = vec![config("a"), config("b")];
        let groups: toml::Table =
            "[[light_groups]]\nid = \"g\"\nname = \"G\"\nmembers = [\"a\", \"b\"]\n"
                .parse()
                .unwrap();
        let layout = bureau_core::light_layout::parse(&groups, &list).unwrap();
        let govee = Arc::new(GoveeLan::new(Ports::default()));
        let alone = crate::lights::Lights::new(list.clone(), vec![govee.clone()]);
        let grouped =
            crate::lights::Lights::with_layout(list, vec![govee.clone()], Some(layout), None);
        let t0 = Instant::now();
        let say = |id: &str, status: Status| {
            let known = Light::heard_at(status, t0);
            govee.shared.lock().known.insert(id.into(), known);
        };
        let status = |on, brightness, hue| Status {
            on,
            brightness,
            hue,
        };
        let sent = |lights: &crate::lights::Lights, after: Duration| {
            let mut data = lights.payload_at(t0 + after);
            serde_json::to_string(&data.remove("lights").unwrap()).unwrap()
        };
        let one = |after: Duration| {
            let all = sent(&alone, after);
            all[1..all.find(r#",{"id":"b""#).unwrap()].to_string()
        };
        let head = r#"{"id":"a","name":"A","kind":"light","on":"#;
        let now = Duration::ZERO;

        let searching =
            format!(r#"{head}null,"can_on_off":true,"can_color":true,"link":"searching"}}"#);
        let away = searching.replace("searching", "unreachable");
        assert_eq!(one(now), searching, "before the first session");
        govee.shared.lock().started_at = Some(t0);
        assert_eq!(one(SEARCH - Duration::from_millis(1)), searching);
        assert_eq!(one(SEARCH), away);
        let group = r#"[{"id":"g","name":"G","kind":"light","on":"#;
        assert_eq!(
            sent(&grouped, now),
            format!(
                r#"{group}null,"link":"searching","can_on_off":true,"can_color":true,"group":{{"count":2,"on":0,"missing":2}}}}]"#
            )
        );

        say("a", status(true, 0, None));
        assert_eq!(
            one(now),
            format!(r#"{head}true,"can_on_off":true,"can_color":true,"brightness":0}}"#),
            "the brightness as the light says it"
        );
        say("a", status(false, 40, Some(Hue::Kelvin(1500))));
        assert_eq!(
            one(now),
            format!(
                r#"{head}false,"can_on_off":true,"can_color":true,"brightness":40,"kelvin":2000}}"#
            )
        );
        say("a", status(true, 80, Some(Hue::Color(255, 122, 0))));
        say("b", status(true, 41, Some(Hue::Color(255, 122, 0))));
        let offered = vec![Offered::new(sunrise())];
        let sid = offered[0].sid.clone();
        govee.shared.lock().scenes.insert("a".into(), offered);
        let scenes = format!(r#","scenes":[{{"id":"{sid}","name":"Sunrise"}}]}}"#);
        assert_eq!(
            one(now),
            format!(
                r##"{head}true,"can_on_off":true,"can_color":true,"brightness":80,"color":"#FF7A00"{scenes}"##
            )
        );
        assert_eq!(
            sent(&grouped, now),
            format!(
                r##"{group}true,"brightness":61,"can_on_off":true,"can_color":true,"color":"#FF7A00","group":{{"count":2,"on":2,"missing":0}}}}]"##
            )
        );
        for hue in ["a", "b"] {
            say(hue, status(true, 0, Some(Hue::Kelvin(9500))));
        }
        assert_eq!(
            sent(&grouped, now),
            format!(
                r#"{group}true,"brightness":1,"can_on_off":true,"can_color":true,"kelvin":9000,"group":{{"count":2,"on":2,"missing":0}}}}]"#
            )
        );
        // no answer for a while: its scenes stay, its state goes
        assert!(one(STALE - Duration::from_millis(1)).contains("brightness"));
        assert_eq!(one(STALE), format!("{}{scenes}", &away[..away.len() - 1]));
        assert_eq!(
            sent(&grouped, STALE),
            format!(
                r#"{group}null,"link":"unreachable","can_on_off":true,"can_color":true,"group":{{"count":2,"on":0,"missing":2}}}}]"#
            )
        );
    }

    fn msg(cmd: &str, data: Value) -> Vec<u8> {
        govee_message(cmd, data)
    }

    /// After a restart the old listener lets go of the port within its 500 ms read timeout:
    /// the new one gets it by asking again, and gives up only on a port that stays taken.
    #[test]
    fn the_status_port_is_asked_for_again_while_a_previous_listener_lets_go() {
        let held = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let e = bind_listener(port).unwrap_err();
        assert!(port_in_use(&e), "{e}");
        let gone = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let sock = bind_listener_retrying(port, BIND_TRIES, BIND_RETRY_EVERY).unwrap();
        assert_eq!(sock.local_addr().unwrap().port(), port);
        gone.join().unwrap();
        drop(sock);

        let kept = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = kept.local_addr().unwrap().port();
        let started = Instant::now();
        let e = bind_listener_retrying(port, 2, Duration::from_millis(10)).unwrap_err();
        assert!(port_in_use(&e), "{e}");
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn a_status_reply_with_a_colour_or_a_white() {
        let status = msg(
            "devStatus",
            json!({"onOff": 1, "brightness": 80, "color": {"r": 1, "g": 2, "b": 3}}),
        );
        assert_eq!(
            parse_status(&status),
            Some(Status {
                on: true,
                brightness: 80,
                hue: Some(Hue::Color(1, 2, 3))
            })
        );
        let white = msg(
            "devStatus",
            json!({"onOff": 0, "brightness": 5, "color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": 2700}),
        );
        assert_eq!(
            parse_status(&white),
            Some(Status {
                on: false,
                brightness: 5,
                hue: Some(Hue::Kelvin(2700))
            })
        );
    }

    #[test]
    fn what_is_not_a_status_reply() {
        assert_eq!(parse_status(&msg("scan", json!({}))), None);
        assert_eq!(parse_status(b"not json"), None);
        assert_eq!(
            parse_status(br#"{"msg": {"cmd": "devStatus", "data": {}}}"#),
            None
        );
        assert_eq!(
            parse_status(
                br#"{"msg": {"cmd": "devStatus", "data": {"onOff": 1, "brightness": "x"}}}"#
            ),
            None
        );
        assert_eq!(
            parse_status(br#"{"msg": {"cmd": "devStatus", "data": []}}"#),
            None
        );
    }

    #[test]
    fn brightness_is_clamped_and_odd_colours_are_left_out() {
        let status = |data: Value| parse_status(&msg("devStatus", data)).unwrap();
        assert_eq!(
            status(json!({"onOff": 1, "brightness": 250})).brightness,
            100
        );
        assert_eq!(status(json!({"onOff": 1, "brightness": -3})).brightness, 0);
        assert_eq!(
            status(json!({"onOff": 1, "brightness": 55.9})).brightness,
            55
        );
        // A channel out of range, a boolean channel, a white out of range: no hue, not a wrong one.
        let bad = |c: Value| status(json!({"onOff": 1, "brightness": 1, "color": c})).hue;
        assert_eq!(bad(json!({"r": 256, "g": 0, "b": 0})), None);
        assert_eq!(bad(json!({"r": true, "g": 0, "b": 0})), None);
        assert_eq!(bad(json!({"r": 1, "g": 0})), None);
        let kelvin =
            |k: Value| status(json!({"onOff": 1, "brightness": 1, "colorTemInKelvin": k})).hue;
        assert_eq!(kelvin(json!(999)), None);
        assert_eq!(kelvin(json!(2700.0)), None, "Govee sends an integer");
    }

    #[test]
    fn a_scan_reply_names_the_device_and_model() {
        let raw = msg(
            "scan",
            json!({"ip": "10.0.0.7", "device": " 1f:80:c5:32:32:36:72:4e ", "sku": "H6008"}),
        );
        assert_eq!(
            parse_scan(&raw),
            Some(("1F:80:C5:32:32:36:72:4E".into(), "H6008".into()))
        );
        assert_eq!(parse_scan(&msg("devStatus", json!({"onOff": 1}))), None);
        assert_eq!(
            parse_scan(&msg("scan", json!({"ip": "10.0.0.7"}))),
            None,
            "no device id"
        );
        assert_eq!(
            parse_scan(&msg("scan", json!({"device": "x".repeat(100)}))),
            None
        );
        assert_eq!(
            parse_scan(&msg("scan", json!({"device": "zz"}))),
            None,
            "not a device id"
        );
        assert_eq!(parse_scan(br#"{"msg": {"cmd": "scan", "data": []}}"#), None);
        assert_eq!(parse_scan(b"\xff"), None);
        // A model name from the network can't carry escape sequences into the log.
        let raw = msg("scan", json!({"device": "AA", "sku": "H1\u{1b}[2J"}));
        assert_eq!(parse_scan(&raw).unwrap().1, "H1[2J");
    }

    #[test]
    fn the_scan_goes_out_every_adapter_for_a_multicast_group_only() {
        let locals = vec![
            "100.64.0.9".parse().unwrap(),
            "192.168.1.20".parse().unwrap(),
        ];
        assert_eq!(scan_adapters(GOVEE_SCAN, locals.clone()), locals);
        assert!(scan_adapters("127.0.0.1:4001".parse().unwrap(), locals).is_empty());
    }

    #[test]
    fn a_multicast_scan_with_no_address_to_send_from_sends_nothing() {
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
        assert_eq!(send_scan_from(&sock, GOVEE_SCAN, Vec::new()).unwrap(), 0);
        // Not multicast (a fake light on loopback): one plain send.
        let fake = UdpSocket::bind("127.0.0.1:0").unwrap();
        let to = fake.local_addr().unwrap();
        assert_eq!(send_scan_from(&sock, to, Vec::new()).unwrap(), 1);
        let mut buf = [0u8; 256];
        fake.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert!(fake.recv(&mut buf).unwrap() > 0);
    }

    #[test]
    fn a_second_listener_cannot_take_the_port() {
        let first = bind_listener(0).unwrap();
        let port = first.local_addr().unwrap().port();
        assert!(bind_listener(port).is_err());
    }

    #[test]
    fn the_poll_thread_is_started_once_even_if_the_listener_restarts() {
        let shared = Shared {
            ports: Ports::default(),
            state: Mutex::new(State::default()),
            sender: None,
            stop: AtomicBool::new(false),
            local_port: Mutex::new(None),
            warnings: WarnBudget::default(),
            no_adapter_said: AtomicBool::new(false),
            cloud: None,
            turns: Turns::default(),
            scene_tries: Mutex::new(Tries::new("Govee", "refused")),
            epoch: Instant::now(),
        };
        assert_eq!(shared.begin_start(), None, "no lights, nothing to start");
        shared.lock().lights = vec![LightConfig {
            id: "a".into(),
            ip: "10.0.0.2".into(),
            ..LightConfig::default()
        }];
        assert_eq!(shared.begin_start(), Some(true));
        assert_eq!(shared.begin_start(), None, "already listening");
        shared.lock().listening = false; // the listener died
        assert_eq!(
            shared.begin_start(),
            Some(false),
            "reopened, no second poll thread"
        );
    }

    #[test]
    fn only_home_network_addresses_are_heard() {
        for ip in ["10.1.2.3", "172.16.0.1", "172.31.255.1", "192.168.2.27"] {
            assert!(accepted_source(ip.parse().unwrap(), false), "{ip}");
        }
        assert!(
            accepted_source("127.0.0.1".parse().unwrap(), true),
            "a test's fake"
        );
        assert!(
            !accepted_source("127.0.0.1".parse().unwrap(), false),
            "not in production"
        );
        for ip in [
            "100.66.101.73",
            "8.8.8.8",
            "172.32.0.1",
            "169.254.1.1",
            "::1",
        ] {
            assert!(!accepted_source(ip.parse().unwrap(), true), "{ip}");
        }
    }

    #[test]
    fn the_scan_message_is_what_govee_documents() {
        assert_eq!(
            String::from_utf8(scan_message()).unwrap(),
            r#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#
        );
    }

    // ---- scenes (the cloud is a fake: nothing here reaches Govee) ----

    use crate::govee_cloud::SceneKind;
    use bureau_core::lights::parse_request;

    #[derive(Default)]
    struct FakeCloud {
        available: Mutex<Vec<Scene>>,
        ran: Mutex<Vec<(String, String, Scene)>>,
        calls: Mutex<Vec<(String, String)>>,
        fail: AtomicBool,
        key_refused: AtomicBool,
        refuse: Mutex<Option<&'static str>>,
    }

    impl SceneCloud for FakeCloud {
        fn scenes(&self, sku: &str, device: &str) -> Result<Vec<Scene>, Failure> {
            self.calls.lock().unwrap().push((sku.into(), device.into()));
            if self.key_refused.load(Ordering::Relaxed) {
                return Err(Failure::refused("permission denied (HTTP 401)"));
            }
            if self.fail.load(Ordering::Relaxed) {
                return Err(Failure::new("network down"));
            }
            Ok(self.available.lock().unwrap().clone())
        }

        fn run_scene(&self, sku: &str, device: &str, scene: &Scene) -> Result<(), ActionError> {
            if let Some(reason) = *self.refuse.lock().unwrap() {
                return Err(ActionError::new(reason));
            }
            self.ran
                .lock()
                .unwrap()
                .push((sku.into(), device.into(), scene.clone()));
            Ok(())
        }
    }

    fn scene(name: &str, kind: SceneKind, value: Value) -> Scene {
        Scene {
            name: name.into(),
            kind,
            value,
        }
    }

    fn sunrise() -> Scene {
        scene("Sunrise", SceneKind::Light, json!({"id": 1, "paramId": 2}))
    }

    fn mine() -> Scene {
        scene("Mine", SceneKind::Diy, json!(7))
    }

    /// The desk light (device id, address known) and a strip (address only).
    /// A light on loopback: what it is sent, as "cmd value" lines.
    fn loopback_light() -> (GoveeLan, LightConfig, UdpSocket) {
        let light = UdpSocket::bind("127.0.0.1:0").unwrap();
        light
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let govee = GoveeLan::new(Ports {
            control: light.local_addr().unwrap().port(),
            listen: 0,
            scan: "127.0.0.1:9".parse().unwrap(),
            poll: Duration::from_secs(60),
        });
        let c = LightConfig {
            id: "desk".into(),
            kind: "govee".into(),
            ip: "127.0.0.1".into(),
            ..LightConfig::default()
        };
        govee.adopt(std::slice::from_ref(&c));
        (govee, c, light)
    }

    fn sent(light: &UdpSocket) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u8; 512];
        while let Ok(n) = light.recv(&mut buf) {
            let v: Value = serde_json::from_slice(&buf[..n]).unwrap();
            let data = &v["msg"]["data"];
            let what = match v["msg"]["cmd"].as_str().unwrap() {
                "colorwc" => format!(
                    "colorwc {},{},{} {}",
                    data["color"]["r"],
                    data["color"]["g"],
                    data["color"]["b"],
                    data["colorTemInKelvin"]
                ),
                cmd => format!("{cmd} {}", data["value"]),
            };
            out.push(what);
        }
        out
    }

    /// A tap, then a flash: the flash's colour and the put-back are taps too, and the put-back
    /// is said twice (UDP) unless the light is tapped in between.
    #[test]
    fn a_tapped_lan_light_flashes_and_is_put_back_twice() {
        use crate::lights::{ALERT_HOLD, ALERT_RGB, Lights};
        let (govee, c, light) = loopback_light();
        let govee = Arc::new(govee);
        let lights = Lights::new(vec![c.clone()], vec![govee.clone()]);
        assert!(
            lights
                .alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &|_| {})
                .is_empty(),
            "never heard and never tapped: left alone"
        );
        assert_eq!(lights.handle("desk:rgb:0000FF", &|| true), Ok(()));
        assert_eq!(sent(&light), ["turn 1", "colorwc 0,0,255 0"]);
        let slept = Mutex::new(Vec::new());
        let done = lights.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &|d| {
            slept.lock().unwrap().push(d)
        });
        assert_eq!(done, ["desk"]);
        assert_eq!(
            sent(&light),
            [
                "colorwc 255,110,0 0",
                "colorwc 0,0,255 0",
                "colorwc 0,0,255 0"
            ]
        );
        assert_eq!(*slept.lock().unwrap(), [ALERT_HOLD, RESEND_GAP]);

        // switched off just after the put-back: it is not said again over the person's tap
        lights.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &|d| {
            if d == RESEND_GAP {
                lights.handle("desk:off", &|| true).unwrap();
            }
        });
        assert_eq!(
            sent(&light),
            ["colorwc 255,110,0 0", "colorwc 0,0,255 0", "turn 0"]
        );

        // put back to off: woken for the flash, then its colour and off, twice, never woken again
        lights.alert(&["desk".into()], ALERT_RGB, ALERT_HOLD, &|_| {});
        assert_eq!(
            sent(&light),
            [
                "turn 1",
                "colorwc 255,110,0 0",
                "colorwc 0,0,255 0",
                "turn 0",
                "colorwc 0,0,255 0",
                "turn 0"
            ]
        );
    }

    fn setup(cloud: &Arc<FakeCloud>, desk: LightConfig) -> GoveeLan {
        let govee = GoveeLan::with_cloud(
            Ports {
                control: 9,
                listen: 0,
                scan: "127.0.0.1:9".parse().unwrap(),
                poll: Duration::from_secs(60),
            },
            Some(cloud.clone()),
        );
        let strip = LightConfig {
            id: "strip".into(),
            ip: "10.0.0.6".into(),
            kind: "govee".into(),
            ..LightConfig::default()
        };
        govee.adopt(&[desk, strip]);
        govee
    }

    fn desk(extra: impl FnOnce(&mut LightConfig)) -> LightConfig {
        let mut c = LightConfig {
            id: "desk".into(),
            kind: "govee".into(),
            device: "AA:BB".into(),
            ip: "10.0.0.5".into(),
            ..LightConfig::default()
        };
        extra(&mut c);
        c
    }

    fn scene_ids(govee: &GoveeLan, id: &str) -> Option<Vec<(String, String)>> {
        let c = govee
            .shared
            .lock()
            .lights
            .iter()
            .find(|c| c.id == id)?
            .clone();
        let described = govee.describe(&c, Instant::now());
        (!described.scenes.is_empty()).then(|| {
            described
                .scenes
                .into_iter()
                .map(|s| (s.id, s.name))
                .collect()
        })
    }

    fn tap_scene(govee: &GoveeLan, id: &str, rest: &str) -> Result<(), ActionError> {
        let c = govee
            .shared
            .lock()
            .lights
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .clone();
        govee.tap(&c, &parse_request(rest).unwrap())
    }

    #[test]
    fn scenes_need_the_model_then_reach_the_board() {
        let cloud = Arc::new(FakeCloud::default());
        *cloud.available.lock().unwrap() = vec![sunrise(), mine()];
        let govee = setup(&cloud, desk(|_| {}));
        let t0 = Instant::now();
        govee.fetch_scenes(t0);
        assert!(
            cloud.calls.lock().unwrap().is_empty(),
            "the model isn't known yet"
        );
        // The scan answer names the model.
        govee.received(
            &msg("scan", json!({"device": "aa:bb", "sku": "H6008"})),
            "10.0.0.5".parse().unwrap(),
            t0,
        );
        govee.fetch_scenes(t0);
        assert_eq!(
            *cloud.calls.lock().unwrap(),
            [("H6008".to_string(), "AA:BB".to_string())],
            "the strip (no device id) is never asked about"
        );
        assert_eq!(
            scene_ids(&govee, "desk").unwrap(),
            [
                (mine().sid(), "Mine".to_string()),
                (sunrise().sid(), "Sunrise".to_string())
            ]
        );
        assert!(scene_ids(&govee, "strip").is_none());

        tap_scene(&govee, "desk", &format!("scene:{}", sunrise().sid())).unwrap();
        assert_eq!(
            *cloud.ran.lock().unwrap(),
            [("H6008".to_string(), "AA:BB".to_string(), sunrise())]
        );
        for bad in [
            "scene:s0".to_string(),
            "scene:x1".to_string(),
            "scene:".to_string(),
            format!("scene:{}x", sunrise().sid()),
        ] {
            assert_eq!(
                tap_scene(&govee, "desk", &bad),
                Err(ActionError::new("unknown id")),
                "{bad}"
            );
        }
        assert_eq!(
            tap_scene(&govee, "strip", &format!("scene:{}", sunrise().sid())),
            Err(ActionError::new("unknown id"))
        );
        assert_eq!(cloud.ran.lock().unwrap().len(), 1);

        // A refresh that reorders or replaces the list: the board's old ids name the same
        // scenes, and an id for a scene that is gone is refused rather than starting another.
        let aurora = scene("Aurora", SceneKind::Light, json!({"id": 5, "paramId": 6}));
        *cloud.available.lock().unwrap() = vec![aurora, sunrise()];
        govee.fetch_scenes(t0 + SCENES_REFRESH);
        tap_scene(&govee, "desk", &format!("scene:{}", sunrise().sid())).unwrap();
        assert_eq!(cloud.ran.lock().unwrap().last().unwrap().2, sunrise());
        assert_eq!(
            tap_scene(&govee, "desk", &format!("scene:{}", mine().sid())),
            Err(ActionError::new("unknown id"))
        );
    }

    #[test]
    fn the_list_is_fetched_again_on_schedule_and_a_failure_keeps_it() {
        let cloud = Arc::new(FakeCloud::default());
        *cloud.available.lock().unwrap() = vec![sunrise()];
        let govee = setup(&cloud, desk(|c| c.sku = "H6008".into()));
        let t0 = Instant::now();
        let calls = || cloud.calls.lock().unwrap().len();
        govee.fetch_scenes(t0);
        assert_eq!(calls(), 1, "a configured sku is enough");
        govee.fetch_scenes(t0 + SCENES_REFRESH - Duration::from_secs(1));
        assert_eq!(calls(), 1, "not due yet");
        cloud.fail.store(true, Ordering::Relaxed);
        govee.fetch_scenes(t0 + SCENES_REFRESH);
        assert_eq!(calls(), 2);
        assert!(
            scene_ids(&govee, "desk").is_some(),
            "a failure keeps the list"
        );
        govee.fetch_scenes(t0 + SCENES_REFRESH + SCENES_RETRY - Duration::from_secs(1));
        assert_eq!(calls(), 2, "and waits before trying again");
        cloud.fail.store(false, Ordering::Relaxed);
        govee.fetch_scenes(t0 + SCENES_REFRESH + SCENES_RETRY);
        assert_eq!(calls(), 3);
    }

    #[test]
    fn a_failure_with_no_list_yet_offers_no_scenes_and_retries_in_ten_minutes() {
        let cloud = Arc::new(FakeCloud::default());
        cloud.fail.store(true, Ordering::Relaxed);
        let govee = setup(&cloud, desk(|c| c.sku = "H6008".into()));
        let t0 = Instant::now();
        govee.fetch_scenes(t0);
        assert!(scene_ids(&govee, "desk").is_none());
        govee.fetch_scenes(t0 + SCENES_RETRY - Duration::from_secs(1));
        assert_eq!(cloud.calls.lock().unwrap().len(), 1);
        govee.fetch_scenes(t0 + SCENES_RETRY);
        assert_eq!(cloud.calls.lock().unwrap().len(), 2);
    }

    /// A refused key is not asked again every ten minutes, and the lights feed says why.
    #[test]
    fn a_refused_key_ends_the_scene_fetches_and_says_so() {
        let cloud = Arc::new(FakeCloud::default());
        let govee = setup(&cloud, desk(|c| c.sku = "H6008".into()));
        let t0 = Instant::now();
        cloud.fail.store(true, Ordering::Relaxed);
        govee.fetch_scenes(t0);
        assert_eq!(
            govee.trouble().unwrap(),
            "failing: the scenes of desk: network down (next try in 600 s)"
        );
        cloud.key_refused.store(true, Ordering::Relaxed);
        govee.fetch_scenes(t0 + SCENES_RETRY);
        assert_eq!(cloud.calls.lock().unwrap().len(), 2);
        assert_eq!(
            govee.trouble().unwrap(),
            "the Govee key was refused; no scenes until the companion restarts"
        );
        govee.fetch_scenes(t0 + SCENES_RETRY * 10);
        assert_eq!(cloud.calls.lock().unwrap().len(), 2, "not asked again");
    }

    #[test]
    fn the_configured_scene_names_pick_and_order_the_list() {
        let cloud = Arc::new(FakeCloud::default());
        *cloud.available.lock().unwrap() = ["Sunrise", "Aurora", "Movie"]
            .iter()
            .enumerate()
            .map(|(k, n)| scene(n, SceneKind::Light, json!(k)))
            .collect();
        let govee = setup(
            &cloud,
            desk(|c| {
                c.sku = "H6076".into();
                c.scenes = vec!["movie".into(), "Sunrise".into(), "Gone".into()];
            }),
        );
        govee.fetch_scenes(Instant::now());
        assert_eq!(
            *cloud.calls.lock().unwrap(),
            [("H6076".to_string(), "AA:BB".to_string())]
        );
        let names: Vec<String> = scene_ids(&govee, "desk")
            .unwrap()
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        assert_eq!(names, ["Movie", "Sunrise"]);
    }

    #[test]
    fn a_scene_govee_refuses_is_reported_with_its_reason() {
        let cloud = Arc::new(FakeCloud::default());
        *cloud.available.lock().unwrap() = vec![sunrise()];
        let govee = setup(&cloud, desk(|c| c.sku = "H6008".into()));
        govee.fetch_scenes(Instant::now());
        for reason in ["too soon", "permission denied", "failed", "timed out"] {
            *cloud.refuse.lock().unwrap() = Some(reason);
            assert_eq!(
                tap_scene(&govee, "desk", &format!("scene:{}", sunrise().sid())),
                Err(ActionError::new(reason))
            );
        }
    }

    #[test]
    fn without_a_key_there_are_no_scenes_and_a_tap_says_not_configured() {
        let govee = GoveeLan::new(Ports::default());
        govee.adopt(&[desk(|c| c.sku = "H6008".into())]);
        govee.fetch_scenes(Instant::now());
        assert!(scene_ids(&govee, "desk").is_none());
        assert_eq!(
            tap_scene(&govee, "desk", "scene:s000000"),
            Err(ActionError::new("not configured"))
        );
        assert!(!govee.shared.begin_fetching(), "no cloud, no fetcher");
    }

    #[test]
    fn the_fetcher_starts_once_and_only_for_a_light_set_up_by_device_id() {
        let cloud = Arc::new(FakeCloud::default());
        let govee = GoveeLan::with_cloud(Ports::default(), Some(cloud.clone()));
        let by_ip = LightConfig {
            id: "strip".into(),
            ip: "10.0.0.6".into(),
            ..LightConfig::default()
        };
        govee.adopt(std::slice::from_ref(&by_ip));
        assert!(
            !govee.shared.begin_fetching(),
            "an ip alone has no device id to ask about"
        );
        govee.adopt(&[by_ip, desk(|_| {})]);
        assert!(govee.shared.begin_fetching());
        assert!(!govee.shared.begin_fetching(), "once");
    }

    #[test]
    fn a_hide_request_that_reaches_the_kind_is_refused_not_run_as_a_scene() {
        // (`Lights` takes hide and show itself; a group refuses a scene before any kind sees it.)
        let cloud = Arc::new(FakeCloud::default());
        let govee = setup(&cloud, desk(|c| c.sku = "H6008".into()));
        assert_eq!(
            tap_scene(&govee, "desk", "hide"),
            Err(ActionError::new("failed"))
        );
        assert!(cloud.ran.lock().unwrap().is_empty());
    }
}
