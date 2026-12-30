mod args;
mod image;
mod keep;
mod net;
mod ops;
mod spec;
mod store;
mod ui;

use anyhow::{Context, Result, bail};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const HELP: &str = "Rocker: containers without a daemon. Idle apps sleep and give their memory back.

  rocker run -d -p 8080:80 nginx     start an app (docker run options work)
      --sleep 10m                    let it sleep when nobody used it for 10 minutes
      -v name:/data  -e KEY=value  --memory 512m  --cpus 1.5  --name web  --restart always
  rocker ps                          all apps, with state and memory
  rocker logs [-f] APP               what the app writes
  rocker why APP                     what is wrong, in plain words
  rocker sh APP                      a shell inside the app
  rocker exec APP COMMAND            one command inside the app
  rocker start | stop | restart APP
  rocker sleep APP 10m | off         change when it sleeps
  rocker save APP                    make a save point (files and data)
  rocker saves APP                   list the save points
  rocker undo APP [NUMBER]           go back to one, undo it by running it again
  rocker update APP                  newest image; goes back by itself if it does not work
  rocker move APP user@server        send the app with its data over SSH
  rocker rm [-f] [--data] APP        remove it; its data stays without --data
  rocker pull IMAGE | images | clean
  rocker ui [PORT]                   the web panel, closes itself when nobody looks
";

fn main() {
    // Like every other command: end quietly when the reader is gone ('rocker ps | head -1').
    // Apps inherit this, too, and shell pipes inside them count on it.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let a: Vec<String> = std::env::args().skip(1).collect();
    match go(&a) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("rocker: {e:#}");
            std::process::exit(1);
        }
    }
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1048576.0)
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn go(a: &[String]) -> Result<i32> {
    let cmd = a.first().map_or("help", String::as_str);
    let rest = a.get(1..).unwrap_or_default();
    match cmd {
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            return Ok(0);
        }
        "version" | "-V" | "--version" => {
            println!("rocker {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }
        _ => {}
    }
    if unsafe { libc::geteuid() } != 0 {
        bail!("run it with sudo: sudo rocker {}", a.join(" "));
    }
    unsafe { libc::umask(0o022) };
    let name = || rest.iter().find(|x| !x.starts_with('-')).cloned().with_context(|| format!("say which app: rocker {cmd} APP"));
    let has = |f: &str| rest.iter().any(|x| x == f);
    match cmd {
        "__keep" => keep::keep(&name()?)?,
        "__unpack" => image::unpack_child(&rest[0])?,
        "run" => return run(rest),
        "ps" | "ls" => ps(),
        "start" => ops::start(&name()?)?,
        "stop" => ops::stop(&name()?)?,
        "restart" => {
            ops::stop(&name()?)?;
            ops::start(&name()?)?;
        }
        "rm" => {
            let left = ops::remove(&name()?, has("-f"), has("--data"))?;
            if !left.is_empty() {
                println!("Its data is still in {}/volumes: {}", store::DATA, left.join(", "));
            }
        }
        "logs" => {
            let n = name()?;
            store::load(&n)?;
            print!("{}", ops::tail(&n, 100_000));
            if has("-f") {
                ops::follow(&n, false, || !store::alive(&n))?;
            }
        }
        "why" => {
            let n = name()?;
            println!("{}", ops::why(&n).join("\n"));
            let t = ops::tail(&n, 2000);
            if !t.is_empty() {
                println!("\nLast lines:\n{t}");
            }
        }
        "sleep" => ops::sleep(&name()?, args::time(rest.get(1).context("say when: rocker sleep APP 10m")?)?)?,
        "save" => println!("Saved. 'rocker undo {}' goes back to {}", name()?, ops::save(&name()?, false)?.display()),
        "saves" => {
            for (i, p) in ops::saves(&name()?).iter().enumerate() {
                let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let at: u64 = stem.split('-').next().unwrap_or("").parse().unwrap_or(0);
                let auto = if stem.ends_with("auto") { "  automatic" } else { "" };
                println!("{:>3}  {} ago  {}{auto}", i + 1, ago(store::now().saturating_sub(at / 1000)), mb(p.metadata()?.len()));
            }
        }
        "undo" => ops::undo(&name()?, rest.get(1).map_or(Ok(1), |n| n.parse()).context("the number of a save point, see 'rocker saves'")?)?,
        "update" => println!("{}", if ops::update(&name()?)? { "Updated, and it works." } else { "Already the newest version." }),
        "move" => {
            ops::send(&name()?, rest.get(1).map_or("", String::as_str))?;
            println!("Moved. The copy here is stopped, 'rocker rm --data {}' removes it.", name()?);
        }
        "receive" => ops::receive(&name()?)?,
        "exec" | "sh" => {
            let mut v: Vec<String> = rest.iter().skip_while(|x| x.starts_with('-')).cloned().collect();
            if v.is_empty() {
                bail!("say which app: rocker {cmd} APP");
            }
            let n = v.remove(0);
            if cmd == "sh" {
                v = vec!["/bin/sh".into()];
            }
            return exec(&n, v);
        }
        "pull" => {
            image::pull(&name()?)?;
        }
        "images" => image::all().iter().for_each(|i| println!("{}  {}", i.name, &i.digest[..19.min(i.digest.len())])),
        "clean" => image::clean(&store::all())?.iter().for_each(|n| println!("removed {n}")),
        "boot" => ops::boot(),
        "ui" => ui::serve(rest.first().map_or(Ok(7070), |p| p.parse()).context("that is not a port")?)?,
        _ => bail!("there is no command '{cmd}'. 'rocker help' shows them all"),
    }
    Ok(0)
}

fn ago(s: u64) -> String {
    match s {
        0..120 => format!("{s} s"),
        120..7200 => format!("{} min", s / 60),
        7200..172_800 => format!("{} h", s / 3600),
        _ => format!("{} days", s / 86400),
    }
}

fn ps() {
    println!("{:<20} {:<10} {:>10}  {:<22} IMAGE", "NAME", "STATE", "MEMORY", "PORTS");
    for a in store::all() {
        let ports: Vec<String> = a.ports.iter().map(|p| format!("{}->{}", p.host, p.inside)).collect();
        println!("{:<20} {:<10} {:>10}  {:<22} {}", a.name, store::status(&a), mb(store::cg_num(&a.name, "memory.current")), ports.join(" "), a.image);
    }
}

fn run(rest: &[String]) -> Result<i32> {
    let r = args::run(rest)?;
    let (detach, remove) = (r.detach, r.remove);
    let name = ops::create(r)?.name;
    if let Err(e) = ops::start(&name) {
        let _ = ops::remove(&name, true, false);
        return Err(e);
    }
    if detach {
        println!("{name}");
        return Ok(0);
    }
    extern "C" fn on_int(_: i32) {
        INTERRUPTED.store(true, Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_int as *const () as usize);
        libc::signal(libc::SIGTERM, on_int as *const () as usize);
    }
    ops::follow(&name, true, || INTERRUPTED.load(Relaxed) || !store::alive(&name))?;
    if INTERRUPTED.load(Relaxed) {
        ops::stop(&name)?;
    }
    let code = store::read_json::<store::Last>(&store::app_dir(&name).join("last.json")).map_or(130, |l| l.code);
    if remove {
        ops::remove(&name, true, false)?;
    }
    Ok(code)
}

fn exec(name: &str, cmd: Vec<String>) -> Result<i32> {
    use libcontainer::{container::builder::ContainerBuilder, syscall::syscall::SyscallType};
    if cmd.is_empty() {
        bail!("say what to run: rocker exec {name} COMMAND");
    }
    store::load(name)?;
    if !store::alive(name) {
        bail!("'{name}' is not running. 'rocker why {name}' says why");
    }
    let _awake = ops::hold(name)?;
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1) };
    let (pid, _) = ContainerBuilder::new(name.into(), SyscallType::default())
        .with_root_path(keep::OCI)?
        .validate_id()?
        .as_tenant()
        .with_container_args(cmd)
        .with_no_new_privs(true)
        .with_detach(false)
        .build()?;
    let mut st = 0;
    while unsafe { libc::waitpid(pid.as_raw(), &mut st, 0) } < 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Ok(1);
        }
    }
    Ok(if libc::WIFEXITED(st) { libc::WEXITSTATUS(st) } else { 128 + libc::WTERMSIG(st) })
}
