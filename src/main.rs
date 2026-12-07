//! iPad Wi-Fi traffic meter: USB connection lifecycle, accounting, and report frames.
//!
//! Counters retain raw bytes and I/O flags so newly learned directions can
//! reclassify earlier packets. Only presentation rounds values to MiB.
//! AppKit owns the main thread; capture and terminal input run separately.

mod display;
mod dns;

use display::{Browser, Event};
use idevice::{
    IdeviceService,
    lockdown::LockdownClient,
    pcapd::{DevicePacket, PcapdClient},
    usbmuxd::{Connection, UsbmuxdAddr},
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal},
    time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval, timeout};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Open pcapd only after verifying there is exactly one USB-connected iPad.
async fn connect() -> Result<PcapdClient> {
    let addr = UsbmuxdAddr::default();
    let mut mux = addr.connect(1).await?;
    let devices: Vec<_> = mux
        .get_devices()
        .await?
        .into_iter()
        .filter(|d| d.connection_type == Connection::Usb)
        .collect();
    let [device] = devices.as_slice() else {
        return Err(
            "Connect exactly one unlocked iPad by USB. Disconnect other iPhones or iPads.".into(),
        );
    };
    let provider = device.to_provider(addr, "iPad Wi-Fi Meter");
    let mut lockdown = LockdownClient::connect(&provider).await?;
    let product = lockdown.get_value(Some("ProductType"), None).await?;
    if !product.as_string().unwrap_or("").starts_with("iPad") {
        return Err("The connected device is not an iPad.".into());
    }
    drop(lockdown);
    Ok(PcapdClient::connect(&provider).await?)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    Received,
    Sent,
    Conflict,
}

// The wire protocol exposes an I/O flag without a documented numeric mapping.
// Learn each value independently from traffic whose direction is identifiable.
// Conflicting observations keep that bucket in Unknown. Totals are unconditional.
fn observe_direction(p: &DevicePacket) -> Option<Direction> {
    use Direction::*;
    let offset = if p.frame_pre_length == 0 {
        14
    } else {
        p.frame_pre_length as usize
    };
    let ip = p.data.get(offset..)?;
    let (proto, transport) = match ip.first()? >> 4 {
        4 if ip.len() >= 20
            && ip[0] & 15 >= 5
            && (u16::from_be_bytes([ip[6], ip[7]]) & 0x1fff) == 0 =>
        {
            (ip[9], ip.get(usize::from(ip[0] & 15) * 4..)?)
        }
        6 if ip.len() >= 40 => (ip[6], &ip[40..]),
        _ => return None,
    };
    if proto == 58 && ip[0] >> 4 == 6 && ip[7] == 255 && transport.get(1) == Some(&0) {
        // IPv6 router advertisements received by this Wi-Fi client (RFC 4861).
        if transport.first() == Some(&134) {
            return Some(Received);
        }
    }
    if transport.len() < 4 {
        return None;
    }
    let src = u16::from_be_bytes([transport[0], transport[1]]);
    let dst = u16::from_be_bytes([transport[2], transport[3]]);
    if proto == 17 {
        match (src, dst) {
            (68, 67) | (546, 547) => return Some(Sent),
            (67, 68) | (547, 546) => return Some(Received),
            _ => {}
        }
        // Classic DNS client transactions from the iPad's system resolver.
        if p.comm == "mDNSResponder" && transport.len() >= 20 {
            let reply = transport[10] & 0x80 != 0;
            if !reply && dst == 53 && src > 1023 {
                return Some(Sent);
            }
            if reply && src == 53 && dst > 1023 {
                return Some(Received);
            }
        }
    }
    // A browser connecting to an HTTP(S) server supplies a calibration even
    // when the network uses encrypted DNS. Only use initial TCP handshakes.
    if proto == 6
        && transport.len() >= 20
        && (p.comm == "MobileSafari" || p.comm.contains("WebKit") || p.ecomm == "MobileSafari")
    {
        let flags = transport[13] & 0x17;
        if flags == 2 && matches!(dst, 80 | 443) && src > 1023 {
            return Some(Sent);
        }
        if flags == 18 && matches!(src, 80 | 443) && dst > 1023 {
            return Some(Received);
        }
    }
    None
}

/// Source/destination IPs, or no pair for unsupported or truncated frames.
type Endpoints = Option<(IpAddr, IpAddr)>;
fn endpoints(p: &DevicePacket) -> Endpoints {
    let offset = if p.frame_pre_length == 0 {
        14
    } else {
        p.frame_pre_length as usize
    };
    let ip = p.data.get(offset..)?;
    let protocol = if p.protocol_family == 0 && offset >= 14 {
        match p.data.get(offset - 2..offset) {
            Some([8, 0]) => 2,
            Some([0x86, 0xdd]) => 30,
            _ => 0,
        }
    } else {
        p.protocol_family
    };
    match (protocol, ip.first()? >> 4) {
        (2, 4) if ip.len() >= 20 => Some((
            Ipv4Addr::from(<[u8; 4]>::try_from(&ip[12..16]).ok()?).into(),
            Ipv4Addr::from(<[u8; 4]>::try_from(&ip[16..20]).ok()?).into(),
        )),
        (30, 6) if ip.len() >= 40 => Some((
            Ipv6Addr::from(<[u8; 16]>::try_from(&ip[8..24]).ok()?).into(),
            Ipv6Addr::from(<[u8; 16]>::try_from(&ip[24..40]).ok()?).into(),
        )),
        _ => None,
    }
}
#[derive(Default)]
/// In-memory Wi-Fi byte counts, retained across transient connection failures.
struct Meter {
    rows: BTreeMap<String, BTreeMap<u8, u64>>,
    directions: BTreeMap<u8, Direction>,
    unreadable_names: u64,
    peers: BTreeMap<String, BTreeMap<(Endpoints, u8), u64>>,
}
impl Meter {
    fn add(&mut self, p: &DevicePacket) {
        if !(p.interface_name == "en0" || (p.interface_name == "en" && p.unit == 0)) {
            return;
        }
        if let Some(dir) = observe_direction(p) {
            self.directions
                .entry(p.io)
                .and_modify(|old| {
                    if *old != dir {
                        *old = Direction::Conflict;
                    }
                })
                .or_insert(dir);
        }
        let name: String = p.comm.chars().filter(|c| !c.is_control()).collect();
        let name = if name.trim().is_empty() {
            "(unattributed)".into()
        } else {
            name
        };
        let peers = self.peers.entry(name.clone()).or_default();
        let mut key = (endpoints(p), p.io);
        if peers.len() >= 4096 && !peers.contains_key(&key) {
            key.0 = None;
        }
        *peers.entry(key).or_default() += u64::from(p.packet_length);
        *self.rows.entry(name).or_default().entry(p.io).or_default() += u64::from(p.packet_length);
    }
    /// Return received, sent, unknown, and total bytes using current calibration.
    fn values(&self, counts: &BTreeMap<u8, u64>) -> [u64; 4] {
        let mut result = [0; 4];
        for (flag, bytes) in counts {
            let i = match self.directions.get(flag) {
                Some(Direction::Received) => 0,
                Some(Direction::Sent) => 1,
                _ => 2,
            };
            result[i] += bytes;
            result[3] += bytes;
        }
        result
    }
    fn detail(&self, process: &str) -> BTreeMap<String, [u64; 4]> {
        let mut out = BTreeMap::<String, [u64; 4]>::new();
        if let Some(peers) = self.peers.get(process) {
            for ((pair, flag), bytes) in peers {
                let (addr, i) = match (pair, self.directions.get(flag)) {
                    (Some((src, _)), Some(Direction::Received)) => (src.to_string(), 0),
                    (Some((_, dst)), Some(Direction::Sent)) => (dst.to_string(), 1),
                    (Some(_), _) => ("(direction unknown)".into(), 2),
                    (None, dir) => (
                        "(other / non-IP)".into(),
                        match dir {
                            Some(Direction::Received) => 0,
                            Some(Direction::Sent) => 1,
                            _ => 2,
                        },
                    ),
                };
                let v = out.entry(addr).or_default();
                v[i] += bytes;
                v[3] += bytes;
            }
        }
        out
    }
}

/// Round only for display; preserve zero and distinguish small nonzero counts.
fn format_mib(bytes: u64) -> String {
    const MIB: u64 = 1 << 20;
    if bytes == 0 {
        return "0".into();
    }
    if bytes < MIB / 2 {
        return "+".into();
    }
    // Divide before rounding to avoid overflowing even for u64::MAX.
    let rounded = bytes / MIB + u64::from(bytes % MIB >= MIB / 2);
    let digits = rounded.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Current connection state; a successful attempt replaces any previous error.
#[derive(Default)]
enum ConnectionStatus {
    #[default]
    Connecting,
    Ready,
    Failed(String),
}
impl ConnectionStatus {
    fn complete<T>(&mut self, result: Result<T>) -> Option<T> {
        match result {
            Ok(client) => {
                *self = Self::Ready;
                Some(client)
            }
            Err(error) => {
                *self = Self::Failed(format!("{error} Retrying…"));
                None
            }
        }
    }
}

/// Navigation and presentation state shared by terminal and native reports.
struct Screen {
    browser: Browser,
    resolver: dns::Resolver,
    size: (usize, usize),
    gui: bool,
    start: Instant,
}
impl Screen {
    fn limit(&self) -> usize {
        self.size
            .0
            .saturating_sub(9)
            .checked_div(if self.browser.process.is_some() { 2 } else { 1 })
            .unwrap_or(1)
            .max(1)
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Size(rows, cols) => self.size = (rows, cols),
            Event::Key(key) => self.browser.key(key, self.limit()),
        }
    }
    fn paint(&mut self, m: &Meter, status: &ConnectionStatus, ended: bool) {
        if !self.gui {
            self.size = display::tty_size();
        }
        let frame = self.frame(m, status, ended);
        display::present_table(
            self.gui,
            &frame,
            self.browser.keys.len(),
            self.browser.cursor,
            self.browser.keys.len().div_ceil(self.limit()).max(1),
            self.browser.process.is_some(),
        );
    }
    /// Compose a complete replacement frame, including the current status line.
    fn frame(&mut self, m: &Meter, status: &ConnectionStatus, ended: bool) -> String {
        if self.browser.help && !self.gui {
            return display::HELP.to_owned();
        }
        let detail = self.browser.process.is_some();
        let data: BTreeMap<_, _> = match &self.browser.process {
            Some(p) => m.detail(p),
            None => m
                .rows
                .iter()
                .map(|(name, c)| (name.clone(), m.values(c)))
                .collect(),
        };
        let mut ranked: Vec<_> = data.keys().cloned().collect();
        ranked.sort_by(|a, b| data[b][3].cmp(&data[a][3]).then(a.cmp(b)));
        self.browser.update(ranked);
        let mut total = [0; 4];
        for v in data.values() {
            for i in 0..4 {
                total[i] += v[i];
            }
        }
        let t = self.start.elapsed().as_secs();
        let mut lines = Vec::new();
        lines.push(format!(
            "iPad Wi-Fi Meter    {:02}:{:02}:{:02}   {}",
            t / 3600,
            t / 60 % 60,
            t % 60,
            self.browser.process.as_deref().unwrap_or("All processes")
        ));
        let mut warnings = Vec::new();
        if let ConnectionStatus::Failed(e) = status {
            warnings.push(e.to_owned());
        }
        if total[2] > 0 {
            warnings.push("Direction pending or ambiguous".into());
        }
        if m.unreadable_names > 0 {
            warnings.push(format!(
                "{} frames omitted (name encoding)",
                m.unreadable_names
            ));
        }
        lines.push(if matches!(status, ConnectionStatus::Connecting) {
            "Connecting… Unlock the iPad and confirm Trust on both devices.".into()
        } else if warnings.is_empty() {
            String::new()
        } else {
            format!(
                "{}: {}",
                if matches!(status, ConnectionStatus::Failed(_)) {
                    "Error"
                } else {
                    "Warning"
                },
                warnings.join(" / ")
            )
        });
        let limit = self.limit();
        let page = self.browser.cursor / limit;
        let pages = self.browser.keys.len().div_ceil(limit).max(1);
        // Put long IPv6 addresses and names on separate lines from counters.
        let nwidth = self
            .size
            .1
            .saturating_sub(25)
            .checked_div(4)
            .unwrap_or(12)
            .clamp(8, 13);
        let header = if detail {
            "Remote IP (MiB)"
        } else {
            "Process (MiB)"
        };
        lines.push(format!(
            "  {header:<19} {:>nwidth$} {:>nwidth$} {:>nwidth$} {:>nwidth$}",
            "Received", "Sent", "Unknown", "Total"
        ));
        lines.push("─".repeat(self.size.1.saturating_sub(1)));
        for (idx, key) in self
            .browser
            .keys
            .iter()
            .enumerate()
            .skip(if ended { 0 } else { page * limit })
            .take(if ended { usize::MAX } else { limit })
        {
            let v = data[key];
            let selected = if idx == self.browser.cursor { ">" } else { " " };
            let numeric = |v: [u64; 4]| {
                format!(
                    "{:>nwidth$} {:>nwidth$} {:>nwidth$} {:>nwidth$}",
                    format_mib(v[0]),
                    format_mib(v[1]),
                    format_mib(v[2]),
                    format_mib(v[3])
                )
            };
            if detail {
                let dns = key
                    .parse()
                    .ok()
                    .map(|ip| self.resolver.name(ip))
                    .unwrap_or_default();
                lines.push(format!("{selected} {key}  {dns}"));
                lines.push(format!("  {:19} {}", "", numeric(v)));
            } else {
                lines.push(format!("{selected} {key:<19} {}", numeric(v)));
            }
        }
        lines.push(format!(
            "  {:19} {:>nwidth$} {:>nwidth$} {:>nwidth$} {:>nwidth$}",
            "Total MiB",
            format_mib(total[0]),
            format_mib(total[1]),
            format_mib(total[2]),
            format_mib(total[3])
        ));
        if !ended {
            lines.push(String::new());
            lines.push(format!(
                "Page {}/{}   Space: next   ↑/↓: select   {}   ?: Help   Ctrl-C: quit",
                page + 1,
                pages,
                if detail { "Esc: back" } else { "Return: IPs" }
            ));
        }
        // A narrow screen should clip each line independently, not wrap and push
        // the page controls or warning off screen.
        lines
            .iter()
            .map(|line| {
                line.chars()
                    .take(self.size.1.saturating_sub(1))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Retry device failures while keeping input, redraws, and shutdown responsive.
async fn run(gui: bool, mut events: tokio::sync::mpsc::UnboundedReceiver<Event>) -> Result<()> {
    let mut m = Meter::default();
    let mut screen = Screen {
        browser: Browser::default(),
        resolver: dns::Resolver::new(),
        size: (28, 105),
        gui,
        start: Instant::now(),
    };
    let _keys = if gui {
        None
    } else {
        Some(display::Keys::start())
    };
    let mut timer = interval(Duration::from_secs(1));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    let mut status = ConnectionStatus::Connecting;
    screen.paint(&m, &status, false);
    'running: loop {
        let retry = matches!(status, ConnectionStatus::Failed(_));
        let attempt = async {
            if retry {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            timeout(Duration::from_secs(30), connect())
                .await
                .map_err(|_| "Connection timed out. Confirm Trust on both devices.")?
        };
        tokio::pin!(attempt);
        let result = loop {
            tokio::select! {biased;
                signal = &mut stop => { signal?; break 'running; }
                Some(event) = events.recv() => {
                    screen.event(event);
                    screen.paint(&m, &status, false);
                }
                _ = timer.tick() => screen.paint(&m, &status, false),
                result = &mut attempt => break result,
            }
        };
        let client = status.complete(result);
        // Repaint immediately on success, even before the first packet arrives.
        screen.paint(&m, &status, false);
        let Some(mut client) = client else { continue };
        let error = 'capture: loop {
            // Keep the same read alive across redraws and keyboard events.
            let packet = client.next_packet();
            tokio::pin!(packet);
            loop {
                tokio::select! {biased;
                    signal = &mut stop => { signal?; break 'running; }
                    Some(event) = events.recv() => {
                        screen.event(event);
                        screen.paint(&m, &status, false);
                    }
                    _ = timer.tick() => screen.paint(&m, &status, false),
                    result = &mut packet => match result {
                        Ok(packet) => { m.add(&packet); break; }
                        Err(idevice::IdeviceError::Utf8(_)) => {
                            m.unreadable_names += 1;
                            break;
                        }
                        Err(error) => break 'capture format!("Capture stopped ({error}). Retrying…"),
                    }
                }
            }
        };
        status = ConnectionStatus::Failed(error);
        screen.paint(&m, &status, false);
    }
    screen.browser.help = false;
    screen.paint(&m, &status, !gui);
    Ok(())
}

fn launch(gui: bool, events: tokio::sync::mpsc::UnboundedReceiver<Event>) -> bool {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(run(gui, events))
    {
        Ok(()) => true,
        Err(e) => {
            let message = format!("iPad Wi-Fi Meter\nError: {e}");
            if gui {
                display::present(true, &message);
            } else {
                eprintln!("{message}");
            }
            false
        }
    }
}
fn main() {
    if std::env::args().any(|arg| arg == "--help" || arg == "-h") {
        print!("{}", display::HELP);
        return;
    }
    if std::env::args().any(|arg| arg == "--licenses") {
        print!("{}", include_str!("../THIRD_PARTY_LICENSES.txt"));
        return;
    }
    let events = display::input();
    #[cfg(target_os = "macos")]
    if !io::stdin().is_terminal() && !std::env::args().any(|a| a == "--cli") {
        std::thread::spawn(move || launch(true, events));
        display::window();
        return;
    }
    if !launch(false, events) {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_recovery_clears_the_error_before_any_packets_arrive() {
        let mut status = ConnectionStatus::Connecting;
        let mut screen = Screen {
            browser: Browser::default(),
            resolver: dns::Resolver::new(),
            size: (28, 105),
            gui: false,
            start: Instant::now(),
        };
        let meter = Meter::default();
        assert!(
            status
                .complete::<()>(Err("No iPad connected.".into()))
                .is_none()
        );
        assert!(
            screen
                .frame(&meter, &status, false)
                .contains("Error: No iPad connected.")
        );
        assert_eq!(status.complete(Ok(())), Some(()));
        let recovered = screen.frame(&meter, &status, false);
        assert!(!recovered.contains("Error:"));
        assert!(!recovered.contains("Retrying"));
        assert!(recovered.contains("Total MiB"));
        assert!(recovered.lines().nth(3).unwrap().starts_with('─'));
        assert!(recovered.contains("\n\nPage "));
    }

    #[test]
    fn mib_counts_round_group_and_distinguish_small_values() {
        for (bytes, expected) in [
            (0, "0"),
            (1, "+"),
            (524_287, "+"),
            (524_288, "1"),
            (1_048_576, "1"),
            (1_572_863, "1"),
            (1_572_864, "2"),
            (999 * 1_048_576, "999"),
            (1_000 * 1_048_576 - 524_288, "1,000"),
            (1_234_567 * 1_048_576, "1,234,567"),
            (u64::MAX, "17,592,186,044,416"),
        ] {
            assert_eq!(format_mib(bytes), expected, "{bytes} bytes");
        }
    }

    #[test]
    fn terminal_help_preserves_navigation_state() {
        let mut browser = Browser::default();
        browser.update(vec!["A".into(), "B".into()]);
        browser.key(b'j', 2);
        browser.key(b'?', 2);
        assert!(browser.help);
        browser.key(b'k', 2);
        assert_eq!(browser.cursor, 1);
        browser.key(b'b', 2);
        assert!(!browser.help);
        assert_eq!(browser.cursor, 1);
        browser.key(b'?', 2);
        browser.key(b'?', 2);
        assert!(!browser.help);
    }

    fn packet(interface: &str, name: &str, flag: u8, ipv6: bool, reply: bool) -> DevicePacket {
        // Real pcapd v2 framing, including the interface unit and mixed-endian PID.
        let mut ip = vec![0; if ipv6 { 60 } else { 40 }];
        let off = if ipv6 {
            ip[0] = 0x60;
            ip[6] = 6;
            40
        } else {
            ip[0] = 0x45;
            ip[9] = 6;
            20
        };
        let ports: [u16; 2] = if reply { [443, 53123] } else { [53123, 443] };
        ip[off..off + 2].copy_from_slice(&ports[0].to_be_bytes());
        ip[off + 2..off + 4].copy_from_slice(&ports[1].to_be_bytes());
        ip[off + 13] = if reply { 18 } else { 2 };
        let mut raw = vec![0u8; 95 + 14];
        raw[..4].copy_from_slice(&95u32.to_be_bytes());
        raw[4] = 2;
        raw[5..9].copy_from_slice(&((14 + ip.len()) as u32).to_be_bytes());
        raw[12] = flag;
        raw[17..21].copy_from_slice(&14u32.to_be_bytes());
        raw[25..25 + interface.len()].copy_from_slice(interface.as_bytes());
        raw[45..45 + name.len()].copy_from_slice(name.as_bytes());
        raw.extend(ip);
        DevicePacket::from_vec(&raw).unwrap()
    }

    #[test]
    fn reconciles_wifi_only_and_reclassifies_earlier_unknowns() {
        let mut m = Meter::default();
        m.add(&packet("en", "", 7, false, false));
        assert_eq!(m.values(&m.rows["(unattributed)"]), [0, 0, 54, 54]);
        m.add(&packet("utun", "VPN", 7, false, false));
        m.add(&packet("en0", "MobileSafari", 7, true, false));
        m.add(&packet("en0", "MobileSafari", 8, true, true));
        assert_eq!(m.rows.len(), 2);
        assert_eq!(m.values(&m.rows["MobileSafari"]), [74, 74, 0, 148]);
        assert_eq!(m.values(&m.rows["(unattributed)"]), [0, 54, 0, 54]);
    }
    #[test]
    fn conflicting_direction_preserves_totals() {
        let mut m = Meter::default();
        m.add(&packet("en", "MobileSafari", 1, false, false));
        m.add(&packet("en", "MobileSafari", 1, false, true));
        assert_eq!(m.values(&m.rows["MobileSafari"]), [0, 0, 108, 108]);
    }
    #[test]
    fn remote_addresses_reconcile_after_direction_is_known() {
        for v6 in [false, true] {
            let mut meter = Meter::default();
            let remote = if v6 { "2001:db8::9" } else { "203.0.113.9" };
            let local = if v6 { "2001:db8::1" } else { "192.168.1.4" };
            for (reply, src, dst, flag) in [(false, local, remote, 7), (true, remote, local, 9)] {
                let mut p = packet("en", "Other", flag, v6, reply);
                let n = if v6 { 16 } else { 4 };
                p.protocol_family = if v6 { 30 } else { 2 };
                let start = 14 + if v6 { 8 } else { 12 };
                for (i, a) in [src, dst].iter().enumerate() {
                    let bytes = match a.parse::<IpAddr>().unwrap() {
                        IpAddr::V4(a) => a.octets().to_vec(),
                        IpAddr::V6(a) => a.octets().to_vec(),
                    };
                    p.data[start + i * n..start + (i + 1) * n].copy_from_slice(&bytes);
                }
                meter.add(&p);
                assert!(meter.detail("Other").contains_key("(direction unknown)"));
                p.comm = "MobileSafari".into();
                meter.add(&p);
            }
            let n = if v6 { 74 } else { 54 };
            assert_eq!(meter.detail("Other")[remote], [n, n, 0, 2 * n]);
        }
    }
    #[test]
    fn pages_freeze_wrap_and_preserve_selection() {
        let keys = |s: &str| s.split_whitespace().map(str::to_owned).collect();
        let mut b = Browser::default();
        b.update(keys("A B C D E"));
        b.key(b' ', 2);
        b.update(keys("E D C B A F"));
        assert_eq!(b.keys[b.cursor], "C");
        b.key(b'j', 2);
        b.key(13, 2);
        assert_eq!(b.process.as_deref(), Some("D"));
        b.update(keys("X Y"));
        b.key(b'b', 2);
        assert_eq!(b.keys[b.cursor], "D");
        b.key(b' ', 2);
        assert_eq!(b.keys[b.cursor], "E");
        b.key(b' ', 2);
        b.update(keys("F E D C B A"));
        assert_eq!(b.keys[b.cursor], "F");
    }
}
