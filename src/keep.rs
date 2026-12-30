//! The keeper: one small process per running app. It starts the app, writes its log,
//! passes visitors on, lets it sleep and starts it again when it crashes.
//! There is nothing above it, so nothing can take all apps down at once.
use crate::{
    image::{self, Image},
    net, spec,
    store::{self, App, Last, Restart, app_dir, cg_key, cgroup, status_file},
};
use anyhow::{Context, Result, bail};
use libcontainer::{container::builder::ContainerBuilder, syscall::syscall::SyscallType};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{Read, Write},
    os::{fd::{FromRawFd, OwnedFd}, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::{AtomicBool, Ordering::SeqCst}},
    time::{Duration, Instant},
};
use tokio::{io::unix::AsyncFd, net::TcpStream, signal::unix::{SignalKind, signal}};

pub const OCI: &str = "/run/rocker/oci";
const LOG_MAX: u64 = 10_000_000;
const TRIES: u32 = 5;

pub fn merged(name: &str) -> PathBuf {
    app_dir(name).join("root")
}

fn mount_root(app: &App, img: &Image) -> Result<()> {
    let dir = app_dir(&app.name);
    for d in ["root", "upper", "work"] {
        fs::create_dir_all(dir.join(d))?;
    }
    // Short relative names: the kernel takes only one page of mount options.
    std::env::set_current_dir(store::data("layers"))?;
    let lower: Vec<&str> = img.layers.iter().rev().map(String::as_str).collect();
    let opts = format!("lowerdir={},upperdir={},workdir={}", lower.join(":"), dir.join("upper").display(), dir.join("work").display());
    let (opts, root) = (CString::new(opts)?, CString::new(dir.join("root").to_string_lossy().as_bytes())?);
    let r = unsafe { libc::mount(c"overlay".as_ptr(), root.as_ptr(), c"overlay".as_ptr(), 0, opts.as_ptr().cast()) };
    let e = std::io::Error::last_os_error();
    std::env::set_current_dir("/")?;
    if r != 0 {
        return Err(e).context("cannot put the app's files together (overlayfs)");
    }
    Ok(())
}

/// Clears whatever an earlier run left, also after a power cut or a killed keeper.
pub fn clear(app: &App) {
    let cg = cgroup(&app.name);
    if cg.exists() {
        let _ = fs::write(cg.join("cgroup.kill"), "1");
        let _ = fs::write(cg.join("cgroup.freeze"), "0");
        for _ in 0..200 {
            if fs::remove_dir(&cg).is_ok() || !cg.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    net::detach(app.ip);
    let _ = fs::remove_dir_all(Path::new(OCI).join(&app.name));
    let root = CString::new(merged(&app.name).to_string_lossy().as_bytes()).unwrap_or_default();
    while unsafe { libc::umount2(root.as_ptr(), libc::MNT_DETACH) } == 0 {}
    let _ = fs::remove_file(status_file(&app.name));
}

fn set_status(name: &str, s: &str) {
    let _ = fs::write(status_file(name), s);
}

pub fn freeze(name: &str, on: bool) -> bool {
    let cg = cgroup(name);
    if fs::write(cg.join("cgroup.freeze"), if on { "1" } else { "0" }).is_err() {
        return false;
    }
    let want = u64::from(on);
    for _ in 0..500 {
        if cg_key(name, "cgroup.events", "frozen ") == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    !on
}

/// Gives the memory of a sleeping app back to the machine, in pieces, so that waking is never held up.
fn give_back(name: &str, asleep: &AtomicBool) {
    let step = 16 << 20;
    let mut left = store::cg_num(name, "memory.current");
    while left > 0 && asleep.load(SeqCst) {
        let ok = fs::write(cgroup(name).join("memory.reclaim"), step.min(left).to_string()).is_ok();
        if !ok {
            break;
        }
        left = left.saturating_sub(step);
    }
}

fn pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut p = [0; 2];
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) })
}

fn write_log(name: &str, from: OwnedFd) {
    let path = app_dir(name).join("log");
    let mut from = File::from(from);
    let mut buf = [0u8; 8192];
    let open = || File::options().create(true).append(true).open(&path);
    let mut out = open().ok();
    let mut size = fs::metadata(&path).map_or(0, |m| m.len());
    // Keeps reading even when the disk is full: a full pipe would stop the app.
    while let Ok(n @ 1..) = from.read(&mut buf) {
        if size > LOG_MAX {
            let _ = fs::rename(&path, path.with_extension("old"));
            out = open().ok();
            size = 0;
        }
        if let Some(f) = &mut out {
            let _ = f.write_all(&buf[..n]);
        }
        size += n as u64;
    }
}

pub fn keep(name: &str) -> Result<()> {
    let _lock = store::lock(&format!("app-{name}"), false)?.context("already running")?;
    let fails: u32 = std::env::var("ROCKER_FAILS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if !Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
        bail!("this system uses the old cgroups v1. Rocker needs v2 (every big distribution since 2022)");
    }
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) };
    // Out of the group of whoever started us, so closing that session does not end the app.
    fs::create_dir_all("/sys/fs/cgroup/rocker-keepers")?;
    fs::write("/sys/fs/cgroup/rocker-keepers/cgroup.procs", "0")?;
    let _ = fs::write("/proc/self/oom_score_adj", "-900");

    let app = store::load(name)?;
    let img = image::load(&app.digest)?;
    clear(&app);
    fs::write(status_file(name).with_extension("pid"), std::process::id().to_string())?;
    set_status(name, "starting");
    let started = Instant::now();
    let result = run(&app, &img);
    let last = match result {
        Ok((code, stopping)) => {
            let oom = cg_key(name, "memory.events", "oom_kill ") > 0;
            Ok((Last { code, oom, gave_up: false, at: store::now() }, stopping))
        }
        Err(e) => Err(e),
    };
    clear(&app);
    let (mut last, stopping) = last?;
    let fails = if started.elapsed() > Duration::from_secs(60) { 1 } else { fails + 1 };
    let again = !stopping
        && match app.restart {
            Restart::No => false,
            Restart::OnFailure => last.code != 0,
            Restart::Always => true,
        };
    last.gave_up = again && fails >= TRIES;
    store::write_json(&app_dir(name).join("last.json"), &last)?;
    if !again || last.gave_up {
        return Ok(());
    }
    set_status(name, "restarting");
    std::thread::sleep(Duration::from_secs(1 << fails.min(5)));
    // A fresh copy of ourselves: starting an app needs a process without threads.
    Err(Command::new("/proc/self/exe").args(["__keep", name]).env("ROCKER_FAILS", fails.to_string()).exec().into())
}

/// Returns the app's exit code, and whether we were asked to stop it.
fn run(app: &App, img: &Image) -> Result<(i32, bool)> {
    let name = &app.name;
    let mut doors = vec![];
    for p in &app.ports {
        let l = std::net::TcpListener::bind((p.host_ip.as_str(), p.host)).with_context(|| {
            format!("port {} is already used by another program on this machine", p.host)
        })?;
        l.set_nonblocking(true)?;
        doors.push((l, p.inside));
    }
    {
        let _net = store::lock("net", true)?;
        net::ensure_bridge()?;
        net::write_hosts()?;
    }
    mount_root(app, img)?;
    let stop_signal = img.text("StopSignal").and_then(|s| spec::signal(&s)).unwrap_or(libc::SIGTERM);
    let dir = app_dir(name);
    store::write_json(&dir.join("config.json"), &spec::spec(app, img, &merged(name))?)?;
    fs::create_dir_all(OCI)?;
    let (log_r, log_w) = pipe()?;
    let (mut container, _) = ContainerBuilder::new(name.clone(), SyscallType::default())
        .with_root_path(OCI)?
        .with_stdin(File::open("/dev/null")?)
        .with_stdout(log_w.try_clone()?)
        .with_stderr(log_w)
        .validate_id()?
        .as_init(&dir)
        .with_systemd(false)
        .with_detach(true)
        .build()
        .map_err(|e| anyhow::anyhow!("cannot start: {}", chain(&e)))?;
    let pid = container.pid().context("the app has no process")?.as_raw();
    net::attach(app.ip, pid)?;
    {
        let name = name.clone();
        std::thread::Builder::new().stack_size(64 << 10).spawn(move || write_log(&name, log_r))?;
    }
    container.start().map_err(|e| anyhow::anyhow!("cannot start: {}", chain(&e)))?;
    drop(container);
    // The app has started with the usual setting. From here on a visitor who hangs up must not end us.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(2)
        .thread_stack_size(128 << 10)
        .build()?;
    let out = rt.block_on(watch(app, pid, stop_signal, doors));
    rt.shutdown_background();
    out
}

fn chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut e = e.source();
    while let Some(x) = e {
        if !s.contains(&x.to_string()) {
            s += &format!(": {x}");
        }
        e = x.source();
    }
    s
}

async fn door(l: std::net::TcpListener, to: (String, u16)) -> Result<()> {
    let l = tokio::net::TcpListener::from_std(l)?;
    loop {
        let Ok((mut visitor, _)) = l.accept().await else {
            // Out of file handles, most likely. Some connection will end.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let to = to.clone();
        tokio::spawn(async move {
            // Right after a start the app may not listen yet.
            for wait in [0, 50, 100, 200, 400, 800, 1600] {
                if wait > 0 { tokio::time::sleep(Duration::from_millis(wait)).await } // even 0 would cost 1 ms
                if let Ok(mut app) = TcpStream::connect((to.0.as_str(), to.1)).await {
                    let _ = (visitor.set_nodelay(true), app.set_nodelay(true));
                    let _ = tokio::io::copy_bidirectional(&mut visitor, &mut app).await;
                    return;
                }
            }
        });
    }
}

fn reap(main: i32) -> Option<i32> {
    let mut st = 0;
    loop {
        match unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) } {
            p if p == main => {
                return Some(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) });
            }
            1.. => continue,
            _ => return None,
        }
    }
}

async fn watch(app: &App, pid: i32, stop_signal: i32, doors: Vec<(std::net::TcpListener, u16)>) -> Result<(i32, bool)> {
    let name = &app.name;
    let mut child = signal(SignalKind::child())?;
    let mut term = signal(SignalKind::terminate())?;
    let mut reload = signal(SignalKind::hangup())?;
    for (l, inside) in doors {
        tokio::spawn(door(l, (net::ip(app.ip), inside)));
    }
    // Safe: the ear owns its socket and always names the same one.
    let ear = unsafe { AsyncFd::register(net::Ear::new(app.ip)?) }?;
    let asleep = Arc::new(AtomicBool::new(false));
    let mut sleep = app.sleep;
    let mut busy = Instant::now();
    let mut stop_at: Option<tokio::time::Instant> = None;
    let mut stopping = false;
    set_status(name, "running");
    if let Some(code) = reap(pid) {
        return Ok((code, false));
    }
    let wake = |asleep: &AtomicBool| {
        asleep.store(false, SeqCst);
        freeze(name, false);
        set_status(name, "running");
    };
    loop {
        let sleeping = asleep.load(SeqCst);
        let look = sleep.map(|s| Duration::from_millis((s * 200).clamp(500, 10_000)));
        tokio::select! {
            _ = child.recv() => if let Some(code) = reap(pid) { return Ok((code, stopping)) },
            _ = term.recv() => {
                stopping = true;
                sleep = None;
                wake(&asleep);
                set_status(name, "stopping");
                unsafe { libc::kill(pid, stop_signal) };
                stop_at.get_or_insert(tokio::time::Instant::now() + Duration::from_secs(10));
            }
            _ = async { tokio::time::sleep_until(stop_at.unwrap()).await }, if stop_at.is_some() => {
                let _ = fs::write(cgroup(name).join("cgroup.kill"), "1");
                stop_at = None;
            }
            _ = reload.recv() => if !stopping {
                sleep = store::load(name)?.sleep;
                busy = Instant::now();
                if sleeping { wake(&asleep) }
            },
            r = ear.readable(), if sleeping => {
                r?.clear_ready();
                if ear.get_ref().heard() {
                    wake(&asleep);
                    busy = Instant::now();
                }
            }
            _ = async { tokio::time::sleep(look.unwrap()).await }, if look.is_some() && !sleeping => {
                if ear.get_ref().heard() {
                    busy = Instant::now();
                } else if busy.elapsed().as_secs() >= sleep.unwrap()
                    // Somebody works inside the app or saves it.
                    && store::lock(&format!("awake-{name}"), false)?.is_some()
                    && freeze(name, true)
                {
                    // Somebody may have come in while the door was closing.
                    if ear.get_ref().heard() {
                        wake(&asleep);
                        busy = Instant::now();
                        continue;
                    }
                    let _ = fs::write(status_file(name).with_extension("awake"), store::cg_num(name, "memory.current").to_string());
                    asleep.store(true, SeqCst);
                    set_status(name, "sleeping");
                    let (name, asleep) = (name.clone(), asleep.clone());
                    tokio::task::spawn_blocking(move || give_back(&name, &asleep));
                }
            }
        }
    }
}
