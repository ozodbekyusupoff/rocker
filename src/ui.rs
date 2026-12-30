//! The web panel. It runs only while somebody looks at it, and does nothing the commands cannot do.
use crate::{
    args, ops,
    store::{self, Last, app_dir, cg_key, cg_num, read_json, status, status_file},
};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    process::{Command, Stdio},
    sync::{Arc, atomic::{AtomicU64, Ordering::Relaxed}},
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("panel.html");
/// Closes itself after this many seconds without a request.
const IDLE: u64 = 900;

pub fn serve(port: u16) -> Result<()> {
    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow!("cannot open the panel on port {port}: {e}"))?;
    let mut raw = [0u8; 24];
    fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    println!("Open this address in your browser:\n\n  http://127.0.0.1:{port}/#{key}\n");
    if let Ok(c) = std::env::var("SSH_CONNECTION").or_else(|_| std::env::var("SUDO_USER").map(|_| String::new())) {
        let host = c.split(' ').nth(2).unwrap_or("your-server");
        let user = std::env::var("SUDO_USER").unwrap_or("root".into());
        println!("Is this a server? Run this on your own computer first, then open the address there:\n\n  ssh -L {port}:127.0.0.1:{port} {user}@{host}\n");
    }
    println!("The panel closes after 15 minutes without use. Your apps keep running.");
    let seen = Arc::new(AtomicU64::new(store::now()));
    loop {
        match server.recv_timeout(Duration::from_secs(30))? {
            Some(r) => {
                let (key, seen) = (key.clone(), seen.clone());
                std::thread::spawn(move || {
                    let _ = answer(r, &key, &seen);
                });
            }
            None if store::now().saturating_sub(seen.load(Relaxed)) > IDLE => return Ok(()),
            None => {}
        }
    }
}

fn head(k: &str, v: &str) -> Header {
    Header::from_bytes(k, v).expect("fixed text")
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn answer(mut r: Request, key: &str, seen: &AtomicU64) -> Result<()> {
    if r.method() == &Method::Get && r.url() == "/" {
        let page = Response::from_string(PAGE)
            .with_header(head("Content-Type", "text/html; charset=utf-8"))
            .with_header(head("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"))
            .with_header(head("Referrer-Policy", "no-referrer"))
            .with_header(head("X-Content-Type-Options", "nosniff"));
        return Ok(r.respond(page)?);
    }
    // The key travels in a header of our own, which no other website can send.
    let ok = r.headers().iter().any(|h| h.field.equiv("X-Rocker-Key") && same(h.value.as_str(), key));
    if !ok {
        return Ok(r.respond(Response::from_string("{\"error\":\"key\"}").with_status_code(403))?);
    }
    seen.store(store::now(), Relaxed);
    let url = r.url().to_string();
    let result = match (r.method(), url.strip_prefix("/api/").unwrap_or("")) {
        (Method::Get, "state") => Ok(state()),
        (Method::Get, p) if p.starts_with("app/") => app(&p[4..]),
        (Method::Post, "do") => {
            let mut b = String::new();
            r.as_reader().take(100_000).read_to_string(&mut b)?;
            act(&b)
        }
        _ => Err(anyhow!("unknown address")),
    };
    seen.store(store::now(), Relaxed);
    let body = result.unwrap_or_else(|e| json!({"error": format!("{e:#}")}));
    Ok(r.respond(Response::from_string(body.to_string()).with_header(head("Content-Type", "application/json")).with_header(head("Cache-Control", "no-store")))?)
}

fn meminfo(key: &str) -> u64 {
    fs::read_to_string("/proc/meminfo").unwrap_or_default().lines()
        .find_map(|l| l.strip_prefix(key)?.trim().trim_end_matches(" kB").parse::<u64>().ok()).unwrap_or(0) * 1024
}

fn state() -> Value {
    let apps: Vec<Value> = store::all().iter().map(|a| {
        let file = |ext| fs::read_to_string(status_file(&a.name).with_extension(ext)).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
        json!({
            "name": a.name, "image": a.image, "state": status(a), "ports": a.ports, "sleep": a.sleep, "limit": a.memory,
            "memory": cg_num(&a.name, "memory.current"), "swap": cg_num(&a.name, "memory.swap.current"), "awake": file("awake"),
            "cpu": cg_key(&a.name, "cpu.stat", "usage_usec "),
        })
    }).collect();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "host": fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim(),
        "total": meminfo("MemTotal:"), "free": meminfo("MemAvailable:"), "swap": meminfo("SwapTotal:"),
        "cores": std::thread::available_parallelism().map_or(1, |n| n.get()),
        "apps": apps,
    })
}

fn app(name: &str) -> Result<Value> {
    let a = store::load(name)?;
    let last: Option<Last> = read_json(&app_dir(name).join("last.json")).ok();
    let saves: Vec<Value> = ops::saves(name).iter().map(|p| {
        let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        json!({"at": stem.split('-').next().and_then(|t| t.parse::<u64>().ok()), "auto": stem.ends_with("auto"), "size": p.metadata().map_or(0, |m| m.len())})
    }).collect();
    // Values of variables are often passwords, so only their names leave the machine.
    let env: Vec<&str> = a.env.iter().filter_map(|e| e.split('=').next()).collect();
    Ok(json!({"why": ops::why(name), "log": ops::tail(name, 30_000), "saves": saves, "volumes": a.volumes, "env": env, "last": last}))
}

fn act(body: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(body)?;
    let mut a = args::split(v["line"].as_str().context("no command")?)?;
    if a.first().is_some_and(|x| x == "sudo") {
        a.remove(0);
    }
    if a.first().is_some_and(|x| x == "docker" || x == "podman" || x == "rocker") {
        a.remove(0);
    }
    let verb = a.first().context("no command")?.clone();
    if !["run", "start", "stop", "restart", "rm", "save", "undo", "update", "sleep", "clean"].contains(&verb.as_str()) {
        return Err(anyhow!("the panel cannot do '{verb}'"));
    }
    if verb == "run" {
        a.insert(1, "-d".into());
    }
    let o = Command::new("/proc/self/exe").args(&a).current_dir("/").stdin(Stdio::null()).output()?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.status.success() {
        Ok(json!({"ok": text(&o.stdout)}))
    } else {
        let e = text(&o.stderr);
        Ok(json!({"error": e.rsplit_once("rocker: ").map_or(e.as_str(), |(_, m)| m)}))
    }
}
