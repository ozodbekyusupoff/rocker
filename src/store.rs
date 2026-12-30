//! Everything Rocker knows is plain files: no database, no daemon to ask.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

pub const RUN: &str = "/run/rocker";
pub const DATA: &str = "/var/lib/rocker";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Port {
    pub host_ip: String,
    pub host: u16,
    pub inside: u16,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Volume {
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Restart {
    No,
    #[default]
    OnFailure,
    Always,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct App {
    pub name: String,
    pub image: String,
    /// Digest of the image this app runs, so a new pull does not change it by surprise.
    pub digest: String,
    pub cmd: Vec<String>,
    pub entrypoint: Option<String>,
    pub env: Vec<String>,
    pub ports: Vec<Port>,
    pub volumes: Vec<Volume>,
    pub user: Option<String>,
    pub workdir: Option<String>,
    pub memory: Option<u64>,
    pub cpus: Option<f64>,
    /// Seconds without traffic after which the app is put to sleep.
    pub sleep: Option<u64>,
    pub restart: Restart,
    pub ip: u16,
    pub stopped: bool,
}

/// How the app ended last time.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Last {
    pub code: i32,
    pub oom: bool,
    pub gave_up: bool,
    pub at: u64,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn data(p: &str) -> PathBuf {
    Path::new(DATA).join(p)
}

pub fn app_dir(name: &str) -> PathBuf {
    data("apps").join(name)
}

pub fn valid_name(name: &str) -> Result<()> {
    let ok = name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !ok {
        bail!("'{name}' is not a usable name: use letters, digits, - _ . and at most 63 characters");
    }
    Ok(())
}

/// A crash in the middle never leaves half a file behind.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
    f.write_all(&serde_json::to_vec_pretty(value)?)?;
    f.sync_all()?;
    Ok(fs::rename(tmp, path)?)
}

pub fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T> {
    let raw = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&raw).with_context(|| format!("{} is damaged", path.display()))
}

pub fn load(name: &str) -> Result<App> {
    valid_name(name)?;
    if !app_dir(name).join("app.json").exists() {
        bail!("there is no app called '{name}'. 'rocker ps' lists them");
    }
    read_json(&app_dir(name).join("app.json"))
}

pub fn save(app: &App) -> Result<()> {
    write_json(&app_dir(&app.name).join("app.json"), app)
}

pub fn all() -> Vec<App> {
    let mut v: Vec<App> = fs::read_dir(data("apps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read_json(&e.path().join("app.json")).ok())
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Holds the lock until the returned file is dropped.
pub fn lock(name: &str, wait: bool) -> Result<Option<File>> {
    fs::create_dir_all(RUN)?;
    let f = File::create(Path::new(RUN).join(format!("{name}.lock")))?;
    let flags = libc::LOCK_EX | if wait { 0 } else { libc::LOCK_NB };
    if unsafe { libc::flock(f.as_raw_fd(), flags) } == 0 {
        return Ok(Some(f));
    }
    let e = std::io::Error::last_os_error();
    if !wait && e.raw_os_error() == Some(libc::EWOULDBLOCK) {
        return Ok(None);
    }
    Err(e.into())
}

/// The keeper holds the app's lock as long as it lives, so this cannot go stale.
pub fn alive(name: &str) -> bool {
    matches!(lock(&format!("app-{name}"), false), Ok(None))
}

pub fn status_file(name: &str) -> PathBuf {
    Path::new(RUN).join(format!("{name}.status"))
}

pub fn status(app: &App) -> String {
    if alive(&app.name) {
        return fs::read_to_string(status_file(&app.name)).unwrap_or_else(|_| "starting".into());
    }
    let last: Option<Last> = read_json(&app_dir(&app.name).join("last.json")).ok();
    match last {
        _ if app.stopped => "stopped",
        Some(l) if l.gave_up || l.code != 0 => "broken",
        Some(_) => "finished",
        None => "stopped",
    }
    .into()
}

pub fn cgroup(name: &str) -> PathBuf {
    Path::new("/sys/fs/cgroup/rocker").join(name)
}

pub fn cg_num(name: &str, file: &str) -> u64 {
    fs::read_to_string(cgroup(name).join(file)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn cg_key(name: &str, file: &str, key: &str) -> u64 {
    fs::read_to_string(cgroup(name).join(file))
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix(key)?.trim().parse().ok())
        .unwrap_or(0)
}
