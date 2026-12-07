//! Nonblocking reverse DNS labels backed by one worker and a bounded job queue.
//!
//! The display thread only polls replies; libc name resolution stays off the
//! capture path. Cache entries are pending (None) or completed (Some).

use socket2::SockAddr;
use std::ffi::CStr;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::mpsc::{self, Receiver, SyncSender},
};

/// Per-run DNS cache; dropping the job sender lets the worker finish and exit.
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
                // SAFETY: addr and buf remain live, their lengths match their
                // allocations, and the unused service buffer is null with size 0.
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
                    // SAFETY: successful getnameinfo NUL-terminates buf.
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
    /// Return a cached label or enqueue a lookup without blocking the caller.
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
