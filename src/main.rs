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
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval, timeout};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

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
            .saturating_sub(7)
            .checked_div(if self.browser.process.is_some() { 2 } else { 1 })
            .unwrap_or(1)
            .max(1)
    }
    fn paint(&mut self, m: &Meter, error: Option<&str>, ended: bool) {
        if !self.gui {
            self.size = display::tty_size();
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
        if let Some(e) = error {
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
        lines.push(if warnings.is_empty() {
            String::new()
        } else {
            format!(
                "{}: {}",
                if error.is_some() { "Error" } else { "Warning" },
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
        let header = if detail { "Remote IP" } else { "Process" };
        lines.push(format!(
            "  {header:<19} {:>nwidth$} {:>nwidth$} {:>nwidth$} {:>nwidth$}",
            "Received", "Sent", "Unknown", "Total"
        ));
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
                    v[0], v[1], v[2], v[3]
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
            "Total bytes", total[0], total[1], total[2], total[3]
        ));
        if !ended {
            lines.push(format!(
                "Page {}/{}   Space: next   ↑/↓: select   {}   Ctrl-C: quit",
                page + 1,
                pages,
                if detail { "Esc: back" } else { "Return: IPs" }
            ));
        }
        // A narrow screen should clip each line independently, not wrap and push
        // the page controls or warning off screen.
        let frame = lines
            .iter()
            .map(|line| {
                line.chars()
                    .take(self.size.1.saturating_sub(1))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        display::present_table(
            self.gui,
            &frame,
            self.browser.keys.len(),
            self.browser.cursor,
            pages,
            detail,
        );
    }
}

async fn run(gui: bool, mut events: tokio::sync::mpsc::UnboundedReceiver<Event>) -> Result<()> {
    display::present(
        gui,
        "iPad Wi-Fi Meter\nConnecting… Unlock the iPad and confirm Trust in Finder and on the iPad.",
    );
    let mut client = timeout(Duration::from_secs(30), connect())
        .await
        .map_err(|_| "Timed out. Confirm trust and reopen the meter.")??;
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
    let error = 'capture: loop {
        let packet = client.next_packet();
        tokio::pin!(packet);
        loop {
            tokio::select! {biased;
                signal=&mut stop=>{signal?;break 'capture None;}
                Some(e)=events.recv()=>{match e {
                    Event::Size(rows,cols)=>screen.size=(rows,cols),
                    Event::Key(key)=>screen.browser.key(key,screen.limit())
                }screen.paint(&m,None,false);}
                _=timer.tick()=>screen.paint(&m,None,false),
                result=&mut packet=>match result{
                    Ok(p)=>{m.add(&p);break;}
                    Err(idevice::IdeviceError::Utf8(_))=>{m.unreadable_names+=1;break;}
                    Err(e)=>break 'capture Some(format!("Capture stopped ({e}). Reconnect and reopen."))
                }
            }
        }
    };
    // Keep the last page readable in the Finder window after a disconnect.
    screen.paint(&m, error.as_deref(), !gui);
    if let Some(message) = error {
        if gui {
            loop {
                if let Some(e) = events.recv().await {
                    match e {
                        Event::Key(k) => screen.browser.key(k, screen.limit()),
                        Event::Size(r, c) => screen.size = (r, c),
                    }
                    screen.paint(&m, Some(&message), false);
                }
            }
        }
        return Ok(());
    }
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
            let message = format!(
                "iPad Wi-Fi Meter\nError: {e}\n\nConnect one unlocked iPad with a USB data cable.\nIn Finder select the iPad, then confirm Trust on both devices.\nReopen the meter to retry."
            );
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
    let events = display::input();
    #[cfg(target_os = "macos")]
    if !io::stdin().is_terminal()
        && std::env::current_exe()
            .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
        && !std::env::args().any(|a| a == "--cli")
    {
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
