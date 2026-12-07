use socket2::SockAddr;
use std::ffi::CStr;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::mpsc::{self, Receiver, SyncSender},
};

pub struct Resolver {
    cache: HashMap<IpAddr, Option<String>>,
    jobs: SyncSender<IpAddr>,
    replies: Receiver<(IpAddr, String)>,
}
impl Resolver {
    pub fn new() -> Self {
        let (jobs, requests) = mpsc::sync_channel::<IpAddr>(64);
        let (reply, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for ip in requests {
                let addr: SockAddr = SocketAddr::new(ip, 0).into();
                let mut buf = [0i8; 1025];
                // getnameinfo writes a NUL-terminated name into the caller's buffer.
                let ok = unsafe {
                    libc::getnameinfo(
                        addr.as_ptr().cast(),
                        addr.len(),
                        buf.as_mut_ptr(),
                        buf.len() as _,
                        std::ptr::null_mut(),
                        0,
                        libc::NI_NAMEREQD,
                    )
                } == 0;
                let name = if ok {
                    unsafe { CStr::from_ptr(buf.as_ptr()) }
                        .to_string_lossy()
                        .chars()
                        .filter(|c| c.is_ascii_graphic())
                        .collect()
                } else {
                    "—".into()
                };
                if reply.send((ip, name)).is_err() {
                    break;
                }
            }
        });
        Self {
            cache: HashMap::new(),
            jobs,
            replies,
        }
    }
    pub fn name(&mut self, ip: IpAddr) -> String {
        while let Ok((ip, name)) = self.replies.try_recv() {
            self.cache.insert(ip, Some(name));
        }
        if let Some(v) = self.cache.get(&ip) {
            return v.as_deref().unwrap_or("…").to_owned();
        }
        if self.cache.len() >= 4096 {
            self.cache.retain(|_, v| v.is_none());
        }
        if self.jobs.try_send(ip).is_ok() {
            self.cache.insert(ip, None);
        }
        "…".into()
    }
}
