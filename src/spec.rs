//! Turns an app into the standard description that the container library runs.
use crate::{
    image::Image,
    store::{App, RUN, data},
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File},
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
    process::Command,
};

/// Docker's list without MKNOD, NET_RAW and AUDIT_WRITE.
const CAPS: [&str; 11] = [
    "CAP_CHOWN", "CAP_DAC_OVERRIDE", "CAP_FSETID", "CAP_FOWNER", "CAP_SETGID", "CAP_SETUID",
    "CAP_SETFCAP", "CAP_SETPCAP", "CAP_NET_BIND_SERVICE", "CAP_SYS_CHROOT", "CAP_KILL",
];

pub fn signal(s: &str) -> Option<i32> {
    Some(match s.trim_start_matches("SIG") {
        "TERM" => libc::SIGTERM,
        "INT" => libc::SIGINT,
        "QUIT" => libc::SIGQUIT,
        "HUP" => libc::SIGHUP,
        "USR1" => libc::SIGUSR1,
        "USR2" => libc::SIGUSR2,
        "WINCH" => libc::SIGWINCH,
        "KILL" => libc::SIGKILL,
        n => return n.parse().ok().filter(|n| (1..=64).contains(n)),
    })
}

/// Opens a path inside the app's files. Links cannot lead out of them.
fn open_in(root: &Path, path: &str, flags: i32) -> Result<File> {
    let dir = File::open(root)?;
    let p = CString::new(path.trim_start_matches('/'))?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_IN_ROOT;
    let fd = unsafe { libc::syscall(libc::SYS_openat2, dir.as_raw_fd(), p.as_ptr(), &how, size_of_val(&how)) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn read_in(root: &Path, path: &str) -> String {
    let mut s = String::new();
    if let Ok(f) = open_in(root, path, libc::O_RDONLY | libc::O_NONBLOCK) {
        let _ = f.take(4 << 20).read_to_string(&mut s);
    }
    s
}

pub struct User {
    pub uid: u32,
    pub gid: u32,
    pub more: Vec<u32>,
    pub home: String,
}

pub fn user(want: &str, passwd: &str, group: &str) -> Result<User> {
    let (u, g) = want.split_once(':').map_or((want, None), |(u, g)| (u, Some(g)));
    let rows = |t: &str| t.lines().map(|l| l.split(':').map(String::from).collect::<Vec<_>>()).collect::<Vec<_>>();
    let (people, groups) = (rows(passwd), rows(group));
    let num = |s: Option<&String>| s.and_then(|s| s.parse::<u32>().ok());
    let row = people.iter().find(|r| r[0] == u || (r.get(2).is_some_and(|x| x == u)));
    let uid = match row {
        Some(r) => num(r.get(2)).context("damaged /etc/passwd")?,
        None => u.parse().ok().with_context(|| format!("the image has no user '{u}'"))?,
    };
    let gid = match g {
        Some(g) => match groups.iter().find(|r| r[0] == g) {
            Some(r) => num(r.get(2)).context("damaged /etc/group")?,
            None => g.parse().ok().with_context(|| format!("the image has no group '{g}'"))?,
        },
        None => num(row.and_then(|r| r.get(3))).unwrap_or(0),
    };
    let more = match (g, row) {
        (None, Some(p)) => groups
            .iter()
            .filter(|r| r.get(3).is_some_and(|m| m.split(',').any(|n| n == p[0])))
            .filter_map(|r| num(r.get(2)))
            .collect(),
        _ => vec![],
    };
    let home = row.and_then(|r| r.get(5)).filter(|h| !h.is_empty()).cloned().unwrap_or("/".into());
    Ok(User { uid, gid, more, home })
}

pub fn command(app: &App, img: &Image) -> Result<Vec<String>> {
    let mut v = match &app.entrypoint {
        Some(e) if e.is_empty() => vec![],
        Some(e) => vec![e.clone()],
        None => img.strings("Entrypoint"),
    };
    if !app.cmd.is_empty() {
        v.extend(app.cmd.clone());
    } else if app.entrypoint.is_none() {
        v.extend(img.strings("Cmd"));
    }
    if v.is_empty() {
        bail!("this image does not say what to run. Add a command after its name");
    }
    Ok(v)
}

fn seccomp() -> Result<Value> {
    let p: Value = serde_json::from_str(include_str!("../assets/seccomp.json"))?;
    let (arch, short) = match std::env::consts::ARCH {
        "x86_64" => ("SCMP_ARCH_X86_64", "amd64"),
        "aarch64" => ("SCMP_ARCH_AARCH64", "arm64"),
        a => bail!("no safety profile for {a} yet"),
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let ours = |v: &Value| v.as_str().is_some_and(|c| CAPS.contains(&c));
    let rules: Vec<Value> = list(&p["syscalls"])
        .into_iter()
        .filter(|s| {
            let (inc, exc) = (&s["includes"], &s["excludes"]);
            let arches = list(&inc["arches"]);
            list(&inc["caps"]).iter().all(ours)
                && (arches.is_empty() || arches.iter().any(|a| a == short))
                && !list(&exc["caps"]).iter().any(ours)
        })
        .map(|s| {
            let mut r = json!({"names": s["names"], "action": s["action"]});
            for k in ["args", "errnoRet"] {
                if !s[k].is_null() {
                    r[k] = s[k].clone();
                }
            }
            r
        })
        .collect();
    let mut arches = vec![json!(arch)];
    for m in list(&p["archMap"]) {
        if m["architecture"] == arch {
            arches.extend(list(&m["subArchitectures"]));
        }
    }
    Ok(json!({"defaultAction": p["defaultAction"], "defaultErrnoRet": p["defaultErrnoRet"], "architectures": arches, "syscalls": rules}))
}

/// The machine's name servers, without those that only answer on the machine itself.
fn resolv() -> String {
    let read = |p| fs::read_to_string(p).unwrap_or_default();
    let mut t = read("/etc/resolv.conf");
    if t.contains("127.0.0.53") {
        t = read("/run/systemd/resolve/resolv.conf");
    }
    let mut out: String = t
        .lines()
        .filter(|l| !l.trim_start().starts_with("nameserver") || !(l.contains(" 127.") || l.contains(" ::1")))
        .map(|l| format!("{l}\n"))
        .collect();
    if !out.contains("nameserver") {
        out += "nameserver 1.1.1.1\nnameserver 8.8.8.8\n";
    }
    out
}

/// A new named volume starts with what the image has in that place, like in Docker.
fn volume_source(source: &str, target: &str, root: &Path) -> Result<String> {
    if source.starts_with('/') {
        if !Path::new(source).exists() {
            fs::create_dir_all(source)?;
        }
        return Ok(source.into());
    }
    let dir = data("volumes").join(source);
    if !dir.exists() {
        let tmp = data("volumes").join(format!(".new-{source}"));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp)?;
        if let Ok(from) = open_in(root, target, libc::O_PATH | libc::O_DIRECTORY) {
            let from = format!("/proc/{}/fd/{}/.", std::process::id(), from.as_raw_fd());
            if !Command::new("cp").args(["-a", &from]).arg(&tmp).status()?.success() {
                bail!("cannot fill the volume {source}");
            }
        }
        fs::rename(&tmp, &dir)?;
    }
    Ok(dir.to_string_lossy().into())
}

pub fn spec(app: &App, img: &Image, root: &Path) -> Result<Value> {
    let u = user(
        app.user.clone().or(img.text("User")).as_deref().unwrap_or("0"),
        &read_in(root, "/etc/passwd"),
        &read_in(root, "/etc/group"),
    )?;
    let mut env = img.strings("Env");
    for e in &app.env {
        let key = format!("{}=", e.split('=').next().unwrap_or(e));
        env.retain(|x| !x.starts_with(&key));
        env.push(e.clone());
    }
    for (k, v) in [
        ("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        ("HOSTNAME", &app.name),
        ("HOME", &u.home),
    ] {
        if !env.iter().any(|e| e.starts_with(&format!("{k}="))) {
            env.push(format!("{k}={v}"));
        }
    }
    let run = Path::new(RUN);
    fs::write(run.join("resolv.conf"), resolv())?;
    let bind = |src: &str, dst: &str, ro: bool| {
        json!({"destination": dst, "type": "bind", "source": src, "options": ["rbind", "rprivate", if ro { "ro" } else { "rw" }]})
    };
    let mut mounts = vec![
        json!({"destination": "/proc", "type": "proc", "source": "proc"}),
        json!({"destination": "/dev", "type": "tmpfs", "source": "tmpfs", "options": ["nosuid", "strictatime", "mode=755", "size=65536k"]}),
        json!({"destination": "/dev/pts", "type": "devpts", "source": "devpts", "options": ["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620", "gid=5"]}),
        json!({"destination": "/dev/shm", "type": "tmpfs", "source": "shm", "options": ["nosuid", "noexec", "nodev", "mode=1777", "size=65536k"]}),
        json!({"destination": "/dev/mqueue", "type": "mqueue", "source": "mqueue", "options": ["nosuid", "noexec", "nodev"]}),
        json!({"destination": "/sys", "type": "sysfs", "source": "sysfs", "options": ["nosuid", "noexec", "nodev", "ro"]}),
        json!({"destination": "/sys/fs/cgroup", "type": "cgroup", "source": "cgroup", "options": ["nosuid", "noexec", "nodev", "relatime", "ro"]}),
        bind("/run/rocker/hosts", "/etc/hosts", true),
        bind("/run/rocker/resolv.conf", "/etc/resolv.conf", true),
    ];
    for v in &app.volumes {
        mounts.push(bind(&volume_source(&v.source, &v.target, root)?, &v.target, v.read_only));
    }
    let mut resources = json!({"pids": {"limit": 4096}});
    if let Some(m) = app.memory {
        resources["memory"] = json!({"limit": m, "swap": m * 2}); // the sum of both, as in Docker
    }
    if let Some(c) = app.cpus {
        resources["cpu"] = json!({"quota": (c * 100_000.0) as i64, "period": 100_000});
    }
    let ns: Vec<Value> = ["pid", "network", "ipc", "uts", "mount", "cgroup"].iter().map(|t| json!({"type": t})).collect();
    Ok(json!({
        "ociVersion": "1.0.2",
        "root": {"path": root, "readonly": false},
        "hostname": app.name,
        "process": {
            "terminal": false,
            "user": {"uid": u.uid, "gid": u.gid, "additionalGids": u.more},
            "args": command(app, img)?,
            "env": env,
            "cwd": app.workdir.clone().or(img.text("WorkingDir")).unwrap_or("/".into()),
            "capabilities": {"bounding": CAPS, "effective": CAPS, "permitted": CAPS},
            "noNewPrivileges": true,
            "oomScoreAdj": 0,
            "rlimits": [{"type": "RLIMIT_NOFILE", "hard": 1048576, "soft": 65536}],
        },
        "mounts": mounts,
        "linux": {
            "cgroupsPath": format!("/rocker/{}", app.name),
            "namespaces": ns,
            "resources": resources,
            "seccomp": seccomp()?,
            "sysctl": {
                "net.ipv4.ip_unprivileged_port_start": "0",
                "net.ipv4.ping_group_range": "0 2147483647",
                "net.ipv6.conf.default.disable_ipv6": "1",
            },
            "maskedPaths": [
                "/proc/acpi", "/proc/asound", "/proc/interrupts", "/proc/kcore", "/proc/keys", "/proc/latency_stats",
                "/proc/timer_list", "/proc/timer_stats", "/proc/sched_debug", "/proc/scsi", "/sys/firmware",
                "/sys/devices/virtual/powercap",
            ],
            "readonlyPaths": ["/proc/bus", "/proc/fs", "/proc/irq", "/proc/sys", "/proc/sysrq-trigger"],
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_users() {
        let (p, g) = ("root:x:0:0:root:/root:/bin/sh\nweb:x:33:34::/srv:/bin/sh\n", "root:x:0:\nweb:x:34:\nssl:x:90:bob,web\n");
        let u = user("web", p, g).unwrap();
        assert_eq!((u.uid, u.gid, u.more, u.home.as_str()), (33, 34, vec![90], "/srv"));
        let u = user("33:ssl", p, g).unwrap();
        assert_eq!((u.uid, u.gid, u.more.len()), (33, 90, 0));
        assert_eq!(user("1234", p, g).unwrap().uid, 1234);
        assert!(user("nobody", p, g).is_err());
    }

    #[test]
    fn profile_blocks_what_the_app_may_not_do() {
        let s = seccomp().unwrap();
        let allowed = |n: &str| {
            s["syscalls"].as_array().unwrap().iter().any(|r| {
                r["action"] == "SCMP_ACT_ALLOW" && r["args"].is_null() && r["names"].as_array().unwrap().iter().any(|x| x == n)
            })
        };
        assert!(allowed("read") && allowed("chroot"));
        for n in ["mount", "bpf", "init_module", "reboot", "kexec_load", "unshare", "setns"] {
            assert!(!allowed(n), "{n}");
        }
    }
}
