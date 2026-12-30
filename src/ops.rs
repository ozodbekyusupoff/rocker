//! What a person can ask for. The panel uses exactly these, too.
use crate::{
    args::Run,
    image::{self, Image},
    keep, net,
    store::{self, App, Last, Restart, Volume, alive, app_dir, cg_key, data, read_json, status},
};
use anyhow::{Context, Result, bail};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn wait(secs: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if done() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn tell(name: &str, signal: i32) -> Result<()> {
    if alive(name) {
        let pid: i32 = fs::read_to_string(store::status_file(name).with_extension("pid"))?.trim().parse()?;
        unsafe { libc::kill(pid, signal) };
    }
    Ok(())
}

pub fn create(run: Run) -> Result<App> {
    let mut app = run.app;
    let img = match image::local(&app.image) {
        Some(i) => i,
        None => image::pull(&app.image)?,
    };
    for d in ["apps", "volumes", "saves"] {
        fs::create_dir_all(data(d))?;
    }
    let _lock = store::lock("create", true)?;
    let apps = store::all();
    if app.name.is_empty() {
        let full = image::full_name(&app.image)?;
        let short = full.rsplit('/').next().unwrap_or("app").split([':', '@']).next().unwrap_or("app").to_string();
        app.name = (1..).map(|n| if n == 1 { short.clone() } else { format!("{short}-{n}") }).find(|n| !app_dir(n).exists()).unwrap_or(short);
        store::valid_name(&app.name)?;
    }
    if app_dir(&app.name).exists() {
        bail!("there already is an app called '{0}'. Remove it with 'rocker rm {0}' or choose another --name", app.name);
    }
    if let Some((p, a)) = app.ports.iter().find_map(|p| apps.iter().find(|a| !a.stopped && a.ports.iter().any(|q| q.host == p.host)).map(|a| (p, a))) {
        bail!("port {} already belongs to the app '{}'", p.host, a.name);
    }
    // Data the image itself calls data gets a volume with a readable name, so updates keep it.
    for v in img.volumes() {
        let v = v.trim_end_matches('/').to_string();
        if v.starts_with('/') && !v.contains("..") && !app.volumes.iter().any(|x| x.target == v) {
            let slug = v.trim_start_matches('/').replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            app.volumes.push(Volume { source: format!("{}-{slug}", app.name), target: v, read_only: false });
        }
    }
    app.image = image::full_name(&app.image)?;
    app.digest = img.digest;
    app.ip = net::free_ip(&apps)?;
    fs::create_dir_all(app_dir(&app.name))?;
    store::save(&app)?;
    Ok(app)
}

pub fn start(name: &str) -> Result<()> {
    let mut app = store::load(name)?;
    if alive(name) {
        return Ok(());
    }
    app.stopped = false;
    store::save(&app)?;
    let _ = fs::remove_file(app_dir(name).join("last.json"));
    let _ = fs::remove_file(store::status_file(name));
    let notes = app_dir(name).join("keeper.log");
    let mut c = Command::new("/proc/self/exe");
    c.args(["__keep", name]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(File::create(&notes)?).env_remove("ROCKER_FAILS");
    unsafe { c.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
    let mut child = c.spawn()?;
    let mut ended = None;
    wait(60, || {
        ended = child.try_wait().ok().flatten();
        ended.is_some() || fs::read_to_string(store::status_file(name)).is_ok_and(|s| s != "starting")
    });
    if ended.is_some_and(|s| !s.success()) {
        app.stopped = true;
        store::save(&app)?;
        bail!("{}", fs::read_to_string(notes)?.trim().trim_start_matches("rocker: "));
    }
    Ok(())
}

pub fn stop(name: &str) -> Result<()> {
    let mut app = store::load(name)?;
    app.stopped = true;
    store::save(&app)?;
    halt(&app)
}

fn halt(app: &App) -> Result<()> {
    tell(&app.name, libc::SIGTERM)?;
    if !wait(20, || !alive(&app.name)) {
        tell(&app.name, libc::SIGKILL)?;
        wait(5, || !alive(&app.name));
    }
    let _lock = store::lock(&format!("app-{}", app.name), false)?.context("the app does not stop")?;
    keep::clear(app);
    Ok(())
}

fn own_volumes(app: &App) -> Vec<String> {
    app.volumes.iter().map(|v| v.source.clone()).filter(|s| !s.starts_with('/')).collect()
}

/// Returns the volumes that were left alone.
pub fn remove(name: &str, force: bool, with_data: bool) -> Result<Vec<String>> {
    let app = store::load(name)?;
    if alive(name) && !force {
        bail!("'{name}' is running. Stop it first, or use 'rocker rm -f {name}'");
    }
    halt(&app)?;
    fs::remove_dir_all(app_dir(name))?;
    net::write_hosts()?;
    let mut left = own_volumes(&app);
    if with_data {
        let others: Vec<String> = store::all().iter().flat_map(own_volumes).collect();
        left.retain(|v| others.contains(v) || fs::remove_dir_all(data("volumes").join(v)).is_err());
        let _ = fs::remove_dir_all(data("saves").join(name));
    }
    Ok(left)
}

pub fn sleep(name: &str, after: Option<u64>) -> Result<()> {
    let mut app = store::load(name)?;
    app.sleep = after;
    store::save(&app)?;
    tell(name, libc::SIGHUP)
}

/// Keeps the app awake while the returned file lives.
pub fn hold(name: &str) -> Result<Option<File>> {
    let l = store::lock(&format!("awake-{name}"), true)?;
    if alive(name) && fs::read_to_string(store::status_file(name))? == "sleeping" {
        tell(name, libc::SIGHUP)?;
        wait(5, || fs::read_to_string(store::status_file(name)).is_ok_and(|s| s == "running"));
    }
    Ok(l)
}

fn tar(args: &[String]) -> Result<Command> {
    let v = Command::new("tar").arg("--version").output().context("'tar' is missing")?;
    if !String::from_utf8_lossy(&v.stdout).contains("GNU") {
        bail!("this needs GNU tar. Install the package 'tar'");
    }
    let mut c = Command::new("tar");
    c.args(["--numeric-owner", "--xattrs", "--xattrs-include=*", "--acls", "-C", store::DATA]).args(args);
    Ok(c)
}

fn pack(app: &App, out: Stdio) -> Result<()> {
    let base = format!("apps/{}", app.name);
    let mut a: Vec<String> = vec!["-cf".into(), "-".into(), format!("{base}/app.json"), format!("{base}/upper")];
    fs::create_dir_all(data(&base).join("upper"))?;
    a.extend(own_volumes(app).into_iter().filter(|v| data("volumes").join(v).exists()).map(|v| format!("volumes/{v}")));
    // 1 means "a file changed while reading", which cannot happen to a paused app.
    if !tar(&a)?.stdout(out).status()?.success() {
        bail!("cannot pack the app's files");
    }
    Ok(())
}

pub fn saves(name: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(data("saves").join(name)).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "tar")).collect();
    v.sort();
    v.reverse();
    v
}

/// The app stands still for the moment of copying, so files and database fit together.
pub fn save(name: &str, auto: bool) -> Result<PathBuf> {
    let app = store::load(name)?;
    let _awake = hold(name)?;
    let dir = data("saves").join(name);
    fs::create_dir_all(&dir)?;
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
    let path = dir.join(format!("{millis}{}.tar", if auto { "-auto" } else { "" }));
    let part = path.with_extension("part");
    let running = alive(name);
    if running {
        keep::freeze(name, true);
    }
    let done = File::create(&part).map_err(Into::into).and_then(|f| pack(&app, f.into()));
    if running {
        keep::freeze(name, false);
    }
    if let Err(e) = done {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    File::open(&part)?.sync_all()?;
    fs::rename(&part, &path)?;
    // Automatic ones make room for new ones, those a person made stay.
    for old in saves(name).iter().filter(|p| p.to_string_lossy().ends_with("-auto.tar")).skip(3) {
        fs::remove_file(old)?;
    }
    Ok(path)
}

/// Goes back to a save point. The state before is saved first, so undo can be undone.
pub fn undo(name: &str, number: usize) -> Result<()> {
    let from = saves(name).into_iter().nth(number.saturating_sub(1))
        .with_context(|| format!("there is no such save point. 'rocker saves {name}' lists them"))?;
    // Keeps the chosen file even if it is the oldest automatic one.
    let from_file = File::open(&from)?;
    save(name, true)?;
    restore(name, from_file)
}

fn restore(name: &str, from: File) -> Result<()> {
    let now = store::load(name)?;
    let was_running = !now.stopped;
    halt(&now)?;
    let mut aside = vec![];
    let mut move_away = |p: PathBuf| -> Result<()> {
        if p.exists() {
            let to = p.with_file_name(format!(".before-undo-{}", p.file_name().unwrap_or_default().to_string_lossy()));
            let _ = fs::remove_dir_all(&to);
            fs::rename(&p, &to)?;
            aside.push((p, to));
        }
        Ok(())
    };
    move_away(app_dir(name).join("upper"))?;
    for v in own_volumes(&now) {
        move_away(data("volumes").join(v))?;
    }
    if !tar(&["-xpf".into(), "-".into()])?.stdin(from).status()?.success() {
        for (p, to) in aside {
            let _ = fs::remove_dir_all(&p);
            fs::rename(to, p)?;
        }
        bail!("the save point cannot be read. Nothing was changed");
    }
    for (_, to) in aside {
        fs::remove_dir_all(to)?;
    }
    let mut app: App = store::load(name)?;
    app.ip = now.ip;
    app.stopped = now.stopped;
    store::save(&app)?;
    if was_running { start(name) } else { Ok(()) }
}

/// True when the app stays up and, if it has ports, answers.
fn healthy(app: &App) -> bool {
    let up = || alive(&app.name) && matches!(status(app).as_str(), "running" | "sleeping");
    std::thread::sleep(Duration::from_secs(3));
    if app.ports.is_empty() {
        return up();
    }
    let at = |p: u16| format!("{}:{p}", net::ip(app.ip)).parse().map_err(std::io::Error::other);
    wait(60, || !up() || app.ports.iter().all(|p| at(p.inside).and_then(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(1))).is_ok())) && up()
}

/// Returns false when it already was the newest. A version that does not work is taken back.
pub fn update(name: &str) -> Result<bool> {
    let mut app = store::load(name)?;
    let img: Image = image::pull(app.image.split('@').next().unwrap_or(&app.image))?;
    if img.digest == app.digest {
        return Ok(false);
    }
    let back = save(name, true)?;
    let was_running = !app.stopped;
    halt(&app)?;
    fs::remove_dir_all(app_dir(name).join("upper"))?;
    app.digest = img.digest;
    store::save(&app)?;
    if was_running {
        let ok = start(name);
        if ok.is_err() || !healthy(&app) {
            let why = why(name).join(" ");
            app.stopped = false;
            store::save(&app)?;
            restore(name, File::open(back)?).context("the old version does not come back either")?;
            bail!("the new version does not work, so the old one is running again. {why}");
        }
    }
    Ok(true)
}

/// Sends a whole app to another machine that has Rocker. Nothing else is needed, no registry either.
pub fn send(name: &str, to: &str) -> Result<()> {
    if to.starts_with('-') || to.is_empty() {
        bail!("say where to, like: rocker move {name} root@10.0.0.5");
    }
    let app = store::load(name)?;
    let was_running = !app.stopped;
    halt(&app)?;
    let sent = (|| {
        let mut ssh = Command::new("ssh").args([to, "sudo", "rocker", "receive", name]).stdin(Stdio::piped()).spawn().context("'ssh' is missing")?;
        let packed = pack(&app, ssh.stdin.take().context("no connection")?.into());
        let ok = ssh.wait()?.success();
        packed?;
        if !ok {
            bail!("the other machine did not take it");
        }
        Ok(())
    })();
    if sent.is_err() {
        if was_running {
            start(name)?;
        }
        return sent.context("nothing was moved, the app runs here as before");
    }
    stop(name)
}

pub fn receive(name: &str) -> Result<()> {
    store::valid_name(name)?;
    if app_dir(name).exists() {
        bail!("this machine already has an app called '{name}'");
    }
    for d in ["apps", "volumes", "saves"] {
        fs::create_dir_all(data(d))?;
    }
    let part = data("saves").join(format!("{name}.incoming"));
    std::io::copy(&mut std::io::stdin(), &mut File::create(&part)?)?;
    let list = tar(&["-tf".into(), part.to_string_lossy().into()])?.output()?;
    for l in String::from_utf8_lossy(&list.stdout).lines() {
        if let Some(v) = l.strip_prefix("volumes/").and_then(|v| v.split('/').next())
            && data("volumes").join(v).exists()
        {
            fs::remove_file(&part)?;
            bail!("this machine already has a volume called '{v}'");
        }
    }
    let ok = tar(&["-xpf".into(), part.to_string_lossy().into()])?.status()?.success();
    fs::remove_file(&part)?;
    if !ok {
        bail!("the app did not arrive whole");
    }
    let mut app = store::load(name)?;
    let repo = app.image.split('@').next().unwrap_or("").to_string();
    let exact = format!("{}@{}", repo.rsplit_once(':').filter(|(_, t)| !t.contains('/')).map_or(repo.as_str(), |(r, _)| r), app.digest);
    // Another kind of processor has another digest, then the name decides.
    let img = image::pull(&exact).or_else(|_| image::pull(&repo))?;
    app.digest = img.digest;
    let lock = store::lock("create", true)?;
    app.ip = 0;
    store::save(&app)?;
    app.ip = net::free_ip(&store::all())?;
    store::save(&app)?;
    drop(lock);
    start(name)
}

/// Says in plain words what is wrong with an app.
pub fn why(name: &str) -> Vec<String> {
    let Ok(app) = store::load(name) else { return vec![format!("There is no app called '{name}'.")] };
    let mut out = vec![];
    let last: Option<Last> = read_json(&app_dir(name).join("last.json")).ok();
    let state = status(&app);
    out.push(match state.as_str() {
        "sleeping" => "It sleeps because nobody used it. The next visitor wakes it.".into(),
        "running" => "It is running.".into(),
        "stopped" => format!("Somebody stopped it. 'rocker start {name}' starts it."),
        "finished" => "It did its work and ended without an error.".into(),
        "broken" => "It is not running because it ended with an error.".into(),
        s => format!("It is {s}."),
    });
    if let Some(l) = last.filter(|_| state != "stopped") {
        if l.oom || (l.code == 137 && app.memory.is_some()) {
            out.push(match app.memory {
                Some(m) => format!("It needed more memory than its limit of {} MB. Give it more with --memory.", m >> 20),
                None => "The machine ran out of memory. Put other apps to sleep or give this one a limit.".into(),
            });
        } else if let Some(t) = match l.code {
            0 => None,
            126 => Some("Its command is there but may not be executed."),
            127 => Some("Its command does not exist in the image. Check the words after the image name."),
            139 => Some("The program crashed (segmentation fault). Often the image is for another kind of processor."),
            _ => Some("The reason is most likely in its last lines below."),
        } {
            out.push(format!("Exit code {}. {t}", l.code));
        }
        if l.gave_up {
            out.push(format!("Rocker tried 5 times and then stopped trying. 'rocker start {name}' tries again."));
        }
    }
    if state == "running" {
        for p in &app.ports {
            let ok = format!("{}:{}", net::ip(app.ip), p.inside).parse().ok()
                .is_some_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(1)).is_ok());
            if !ok {
                out.push(format!("Nothing answers on port {} inside the app. It may still be starting, listen on another port, or only listen on 127.0.0.1 instead of 0.0.0.0.", p.inside));
            }
        }
        if let Some(m) = app.memory {
            let used = store::cg_num(name, "memory.current").saturating_sub(cg_key(name, "memory.stat", "file "));
            if used * 10 > m * 9 {
                out.push(format!("It uses {} of its {} MB of memory and may be ended soon.", used >> 20, m >> 20));
            }
        }
    }
    if app.sleep.is_some() && !fs::read_to_string("/proc/swaps").is_ok_and(|s| s.lines().count() > 1) {
        out.push("This machine has no swap, so sleeping gives back only a part of the memory.".into());
    }
    out
}

pub fn tail(name: &str, bytes: u64) -> String {
    let mut s = vec![];
    if let Ok(mut f) = File::open(app_dir(name).join("log")) {
        let len = f.metadata().map_or(0, |m| m.len());
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(bytes)));
        let _ = f.take(bytes).read_to_end(&mut s);
        if len > bytes && let Some(n) = s.iter().position(|b| *b == b'\n') {
            s.drain(..=n);
        }
    }
    String::from_utf8_lossy(&s).into_owned()
}

/// Prints the log until `until` says stop.
pub fn follow(name: &str, all: bool, mut until: impl FnMut() -> bool) -> Result<()> {
    let path = app_dir(name).join("log");
    let mut at = if all { 0 } else { fs::metadata(&path).map_or(0, |m| m.len()) };
    loop {
        let end = until();
        if let Ok(mut f) = File::open(&path) {
            if f.metadata()?.len() < at {
                at = 0;
            }
            f.seek(SeekFrom::Start(at))?;
            at += std::io::copy(&mut f, &mut std::io::stdout())?;
            std::io::stdout().flush()?;
        }
        if end {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Runs after the machine started.
pub fn boot() {
    for a in store::all().iter().filter(|a| !a.stopped && a.restart != Restart::No) {
        if let Err(e) = start(&a.name) {
            eprintln!("{}: {e:#}", a.name);
        }
    }
}
