//! Govee lights over the local network ("LAN Control"): JSON over UDP (lights.py `GoveeLan`).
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
//! Not yet (M4 parity): scenes (they come from Govee's cloud API). Bluetooth lights are `govee_ble.rs`. A
//! `scene:` tap answers "not supported".

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bureau_core::actions::ActionError;
use bureau_core::lights::{KELVIN_MAX, KELVIN_MIN, LightConfig, Request, Tap};
use bureau_core::text::printable;
use bureau_core::throttle::WarnBudget;
use serde_json::{Map, Value, json};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use crate::lights::{LightKind, Restore};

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
pub fn normalize_device(device: &str) -> String {
    device.trim().to_uppercase().replace('-', ":")
}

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

/// A light as last heard from.
#[derive(Debug, Clone, Copy)]
struct Known {
    status: Status,
    at: Instant,
}

#[derive(Default)]
struct State {
    lights: Vec<LightConfig>,
    /// id -> current address. A light set up by device id starts at its `ip`, if given, and
    /// follows whatever address its scan answers come from.
    ip: HashMap<String, IpAddr>,
    sku: HashMap<String, String>,
    known: HashMap<String, Known>,
    /// When a light's address last changed (by a scan answer).
    moved_at: HashMap<String, Instant>,
    last_scan: Option<Instant>,
    started_at: Option<Instant>,
    listening: bool,
    /// The poll thread runs once per process, whatever happens to the listener.
    polling: bool,
}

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

    fn ip_of(&self, id: &str) -> Option<IpAddr> {
        self.lock().ip.get(id).copied()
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
                            .is_some_and(|k| now.saturating_duration_since(k.at) < STALE);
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
                self.send(&c, "devStatus", json!({})); // its state now, not at the next poll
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
            st.known.insert(id, Known { status, at: now });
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
                    .is_none_or(|k| now.saturating_duration_since(k.at) > STALE)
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
            s.set_multicast_ttl_v4(1)?; // the home network only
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
                self.send(c, "devStatus", json!({}));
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
    sender.set_multicast_ttl_v4(2)?;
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

/// The status listener's socket. Not shared with another program: a second one on this port
/// (the Python companion) would split the lights' answers, or could read them. Windows needs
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

/// The state as the board is told it.
fn shown(s: &Status, out: &mut Map<String, Value>) {
    out.insert("on".into(), s.on.into());
    out.insert("brightness".into(), s.brightness.into());
    match s.hue {
        Some(Hue::Kelvin(k)) => {
            out.insert("kelvin".into(), k.clamp(KELVIN_MIN, KELVIN_MAX).into());
        }
        Some(Hue::Color(r, g, b)) => {
            out.insert("color".into(), format!("#{r:02X}{g:02X}{b:02X}").into());
        }
        None => {}
    }
}

impl LightKind for GoveeLan {
    fn kind(&self) -> &'static str {
        "govee"
    }

    fn claim(&self, c: &mut LightConfig) -> Option<String> {
        if c.ip.is_empty() && c.device.is_empty() {
            return Some(crate::lights::MISSING_SETTINGS.into());
        }
        if !c.device.is_empty() {
            c.device = normalize_device(&c.device);
        }
        if !c.ip.is_empty() && c.ip.parse::<IpAddr>().is_err() {
            return Some("its ip is not an address".into());
        }
        None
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
                *shared.local_port.lock().unwrap_or_else(|e| e.into_inner()) =
                    sock.local_addr().ok().map(|a| a.port());
                let s = shared.clone();
                std::thread::spawn(move || s.listen(sock));
            }
            Err(e) => {
                shared.lock().listening = false; // the next session's start() tries again
                let port = shared.ports.listen;
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
                ) {
                    shared.warnings.warn(format_args!(
                        "port {port} is in use (is the Python companion running?); lights will show no state"
                    ));
                } else {
                    shared.warnings.warn(format_args!(
                        "can't listen for Govee status on port {port} ({e}); lights will show no state"
                    ));
                }
            }
        }
        if poll {
            let s = shared.clone();
            std::thread::spawn(move || s.poll());
        }
    }

    fn describe(&self, c: &LightConfig, now: Instant) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("can_color".into(), true.into());
        let st = self.shared.lock();
        match st.known.get(&c.id) {
            Some(k) if now.saturating_duration_since(k.at) < STALE => shown(&k.status, &mut out),
            known => {
                // Not "unverifiable" like an Apple light: this one would answer if it could.
                let searching = known.is_none()
                    && st
                        .started_at
                        .is_none_or(|t| now.saturating_duration_since(t) < SEARCH);
                out.insert(
                    "link".into(),
                    if searching {
                        "searching"
                    } else {
                        "unreachable"
                    }
                    .into(),
                );
            }
        }
        out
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

    fn colour_state(&self, c: &LightConfig, now: Instant) -> Option<Restore> {
        let st = self.shared.lock();
        let k = st.known.get(&c.id)?;
        let hue = k.status.hue?;
        (now.saturating_duration_since(k.at) < STALE && st.ip.contains_key(&c.id)).then_some(
            Restore {
                on: k.status.on,
                hue,
            },
        )
    }

    fn switch(&self, c: &LightConfig, on: bool) {
        self.shared.send(c, "turn", json!({"value": u8::from(on)}));
    }

    fn show(&self, c: &LightConfig, hue: Hue) {
        self.shared.send(c, "colorwc", colorwc_data(hue));
    }

    fn tap(&self, c: &LightConfig, req: &Request) -> Result<(), ActionError> {
        let failed = ActionError::new("failed");
        let Some(tap) = req.tap else {
            // `scene:<id>`: scenes come from Govee's cloud, which is not in this build (M4).
            return Err(ActionError::new("not supported"));
        };
        let sh = &self.shared;
        let mut st = sh.lock().known.get(&c.id).map_or(
            Status {
                on: false,
                brightness: 100,
                hue: None,
            },
            |k| k.status,
        );
        match tap {
            Tap::Toggle | Tap::On | Tap::Off => {
                st.on = if tap == Tap::Toggle {
                    !st.on
                } else {
                    tap == Tap::On
                };
                if !sh.send(c, "turn", json!({"value": u8::from(st.on)})) {
                    return Err(failed);
                }
            }
            Tap::Bri(v) => {
                if !sh.send(c, "brightness", json!({"value": v})) {
                    return Err(failed);
                }
            }
            Tap::Rgb(..) | Tap::Kelvin(_) => {
                let hue = match tap {
                    Tap::Rgb(r, g, b) => Hue::Color(r, g, b),
                    Tap::Kelvin(k) => Hue::Kelvin(k),
                    _ => unreachable!(),
                };
                // A colour sent to a light that is off isn't seen: switch it on first.
                if !st.on && !sh.send(c, "turn", json!({"value": 1})) {
                    return Err(failed);
                }
                if !sh.send(c, "colorwc", colorwc_data(hue)) {
                    return Err(failed);
                }
            }
            Tap::Run => {
                sh.warnings
                    .warn(format_args!("light {} can't do run", printable(&c.id, 32)));
                return Err(failed);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(cmd: &str, data: Value) -> Vec<u8> {
        govee_message(cmd, data)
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
    fn device_ids_are_compared_in_one_form() {
        assert_eq!(normalize_device(" 1f-80-c5 "), "1F:80:C5");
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
}
