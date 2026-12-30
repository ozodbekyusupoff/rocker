//! One bridge, one address per app, and a socket that hears when a sleeping app is wanted.
use crate::store::{App, RUN, all};
use anyhow::{Context, Result, bail};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{Seek, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    process::Command,
};

const BRIDGE: &str = "rocker0";
const NET: &str = "10.213.0.0/16";

pub fn ip(n: u16) -> String {
    format!("10.213.{}.{}", n >> 8, n & 255)
}

pub fn veth(n: u16) -> String {
    format!("rk{n}")
}

fn cmd(program: &str, args: &[&str]) -> Result<()> {
    let o = Command::new(program).args(args).output().with_context(|| {
        format!("'{program}' is missing. Install the packages iproute2 and iptables")
    })?;
    if !o.status.success() {
        bail!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(())
}

/// The lowest address nobody has. 1 is the bridge itself.
pub fn free_ip(apps: &[App]) -> Result<u16> {
    (2..u16::MAX).find(|n| n & 255 != 255 && n & 255 != 0 && apps.iter().all(|a| a.ip != *n)).context("no address left")
}

/// Names work between apps because all of them see this one file.
/// Written in place: the running apps have this very file mounted.
pub fn write_hosts() -> Result<()> {
    fs::create_dir_all(RUN)?;
    let mut text = String::from("127.0.0.1 localhost\n10.213.0.1 host.rocker.internal host.docker.internal\n");
    for a in all() {
        text += &format!("{} {}\n", ip(a.ip), a.name);
    }
    let mut f = File::options().create(true).write(true).truncate(false).open(Path::new(RUN).join("hosts"))?;
    f.rewind()?;
    f.write_all(text.as_bytes())?;
    Ok(f.set_len(text.len() as u64)?)
}

pub fn ensure_bridge() -> Result<()> {
    if !Path::new("/sys/class/net").join(BRIDGE).exists() {
        cmd("ip", &["link", "add", BRIDGE, "type", "bridge"])?;
        cmd("ip", &["addr", "add", "10.213.0.1/16", "dev", BRIDGE])?;
        let _ = fs::write(format!("/proc/sys/net/ipv6/conf/{BRIDGE}/disable_ipv6"), "1");
    }
    cmd("ip", &["link", "set", BRIDGE, "up"])?;
    fs::write("/proc/sys/net/ipv4/ip_forward", "1")?;
    let rules: [(&str, &str, &[&str]); 3] = [
        ("nat", "POSTROUTING", &["-s", NET, "!", "-o", BRIDGE, "-j", "MASQUERADE"]),
        ("filter", "FORWARD", &["-i", BRIDGE, "-j", "ACCEPT"]),
        ("filter", "FORWARD", &["-o", BRIDGE, "-m", "conntrack", "--ctstate", "RELATED,ESTABLISHED", "-j", "ACCEPT"]),
    ];
    for (table, chain, rule) in rules {
        let run = |op: &str| {
            let mut a = vec!["-w", "-t", table, op, chain];
            a.extend(rule);
            cmd("iptables", &a)
        };
        if run("-C").is_err() {
            run("-I")?;
        }
    }
    Ok(())
}

pub fn detach(n: u16) {
    if Path::new("/sys/class/net").join(veth(n)).exists() {
        let _ = cmd("ip", &["link", "del", &veth(n)]);
    }
}

pub fn attach(n: u16, pid: i32) -> Result<()> {
    let (host, inside) = (veth(n), format!("rki{n}"));
    cmd("ip", &["link", "add", &host, "type", "veth", "peer", "name", &inside])?;
    let _ = fs::write(format!("/proc/sys/net/ipv6/conf/{host}/disable_ipv6"), "1");
    cmd("ip", &["link", "set", &host, "master", BRIDGE, "up"])?;
    cmd("ip", &["link", "set", &inside, "netns", &pid.to_string()])?;
    let ns = File::open(format!("/proc/{pid}/ns/net"))?;
    // A thread of its own, so only it (and the commands it starts) enters the app's network.
    std::thread::spawn(move || -> Result<()> {
        if unsafe { libc::setns(ns.as_raw_fd(), libc::CLONE_NEWNET) } != 0 {
            return Err(std::io::Error::last_os_error()).context("cannot enter the app's network");
        }
        cmd("ip", &["link", "set", "lo", "up"])?;
        cmd("ip", &["link", "set", &inside, "name", "eth0"])?;
        cmd("ip", &["addr", "add", &format!("{}/16", ip(n)), "dev", "eth0"])?;
        cmd("ip", &["link", "set", "eth0", "up"])?;
        cmd("ip", &["route", "add", "default", "via", "10.213.0.1"])
    })
    .join()
    .map_err(|_| anyhow::anyhow!("the network thread crashed"))?
}

/// Hears the app's real traffic: IPv4 to one receiver. Broadcasts and address questions do not count.
pub struct Ear(OwnedFd);

impl AsRawFd for Ear {
    fn as_raw_fd(&self) -> i32 {
        self.0.as_raw_fd()
    }
}

impl Ear {
    pub fn new(n: u16) -> Result<Self> {
        let err = || std::io::Error::last_os_error();
        let all = (libc::ETH_P_ALL as u16).to_be();
        // Opened with protocol 0: nothing arrives before the filter is in place.
        let fd = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(err()).context("cannot listen for traffic");
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let op = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
        let mut code = [
            op(0x30, 0, 0, 0),          // first byte of the receiver's address
            op(0x45, 3, 0, 1),          // sent to many: drop
            op(0x28, 0, 0, 12),         // kind of packet
            op(0x15, 0, 1, 0x0800),     // not IPv4: drop
            op(0x06, 0, 0, 1),          // keep one byte, it only has to be noticed
            op(0x06, 0, 0, 0),
        ];
        let prog = libc::sock_fprog { len: code.len() as u16, filter: code.as_mut_ptr() };
        let small: libc::c_int = 4096;
        let name = CString::new(veth(n))?;
        unsafe {
            if libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, (&raw const prog).cast(), size_of_val(&prog) as u32) != 0 {
                return Err(err()).context("cannot filter traffic");
            }
            libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&raw const small).cast(), 4);
            let mut addr: libc::sockaddr_ll = std::mem::zeroed();
            addr.sll_family = libc::AF_PACKET as u16;
            addr.sll_protocol = all;
            addr.sll_ifindex = libc::if_nametoindex(name.as_ptr()) as i32;
            if addr.sll_ifindex == 0 || libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), size_of_val(&addr) as u32) != 0 {
                return Err(err()).context("cannot listen on the app's network");
            }
        }
        Ok(Ear(fd))
    }

    /// Empties the buffer. True when there was anything in it.
    pub fn heard(&self) -> bool {
        let mut any = false;
        let mut b = [0u8; 1];
        while unsafe { libc::recv(self.0.as_raw_fd(), b.as_mut_ptr().cast(), 1, 0) } >= 0 {
            any = true;
        }
        any
    }
}
