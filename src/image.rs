//! Pulls images straight from the registry and unpacks each layer once.
use crate::store::{self, App, data, read_json, write_json};
use anyhow::{Context, Result, bail};
use oci_client::{Client, Reference, client::ClientConfig, errors::OciDistributionError, secrets::RegistryAuth};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{BufReader, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Image {
    pub name: String,
    pub digest: String,
    /// Folder names under layers/, lowest first.
    pub layers: Vec<String>,
    pub config: serde_json::Value,
}

impl Image {
    pub fn strings(&self, key: &str) -> Vec<String> {
        self.config["config"][key]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }
    pub fn text(&self, key: &str) -> Option<String> {
        self.config["config"][key].as_str().filter(|s| !s.is_empty()).map(String::from)
    }
    pub fn volumes(&self) -> Vec<String> {
        self.config["config"]["Volumes"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
    }
}

fn hex(digest: &str) -> Result<&str> {
    let h = digest.split_once(':').map_or("", |(_, h)| h);
    if h.len() < 32 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("the registry sent an unusable digest: {digest}");
    }
    Ok(&h[..24])
}

fn file(digest: &str) -> Result<PathBuf> {
    Ok(data("images").join(format!("{}.json", hex(digest)?)))
}

pub fn load(digest: &str) -> Result<Image> {
    read_json(&file(digest)?).context("the image of this app is missing, 'rocker update <app>' gets it again")
}

pub fn all() -> Vec<Image> {
    fs::read_dir(data("images")).into_iter().flatten().flatten().filter_map(|e| read_json(&e.path()).ok()).collect()
}

/// nginx becomes docker.io/library/nginx:latest.
pub fn full_name(name: &str) -> Result<String> {
    Ok(name.parse::<Reference>().with_context(|| format!("'{name}' is not an image name"))?.whole())
}

/// The newest local copy of this name, if there is one.
pub fn local(name: &str) -> Option<Image> {
    let full = full_name(name).ok()?;
    let digest = fs::read_to_string(tag_file(&full)).ok()?;
    load(&digest).ok()
}

fn tag_file(full: &str) -> PathBuf {
    data("tags").join(full.replace('/', "+"))
}

pub fn pull(name: &str) -> Result<Image> {
    // Marked as old for lacking post-quantum keys. The other choice triples the program's size.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let _lock = store::lock("pull", true)?;
    let mut tries = 0;
    loop {
        tries += 1;
        match rt.block_on(pull_async(name)) {
            // Only when the line broke. What the registry itself says is final.
            Err(e) if tries < 3 && matches!(e.downcast_ref(), Some(OciDistributionError::RequestError(_))) => {
                eprintln!("  the connection broke, trying again");
                std::thread::sleep(std::time::Duration::from_secs(tries));
            }
            r => return r,
        }
    }
}

async fn pull_async(name: &str) -> Result<Image> {
    let r: Reference = name.parse().with_context(|| format!("'{name}' is not an image name"))?;
    for d in ["images", "layers", "tags"] {
        fs::create_dir_all(data(d))?;
    }
    let client = Client::new(ClientConfig::default());
    let (manifest, digest, config) = client
        .pull_manifest_and_config(&r, &RegistryAuth::Anonymous)
        .await
        .with_context(|| format!("cannot get '{name}' (wrong name, a private image, or no internet)"))?;
    eprintln!("{} · {} layers", r.whole(), manifest.layers.len());
    let mut jobs = tokio::task::JoinSet::new();
    let mut layers = vec![];
    for l in manifest.layers {
        let id = hex(&l.digest)?.to_string();
        if layers.contains(&id) {
            continue;
        }
        layers.push(id.clone());
        if data("layers").join(&id).exists() {
            continue;
        }
        let (client, r) = (client.clone(), r.clone());
        jobs.spawn(async move {
            let blob = data("layers").join(format!("{id}.part"));
            let mut out = tokio::fs::File::create(&blob).await?;
            // The client checks the digest while it downloads.
            client.pull_blob(&r, &l, &mut out).await.context("a layer did not arrive whole")?;
            tokio::io::AsyncWriteExt::flush(&mut out).await?;
            Ok::<_, anyhow::Error>((id, blob, l.size))
        });
    }
    while let Some(done) = jobs.join_next().await {
        let (id, blob, size) = done??;
        unpack(&id, &blob)?;
        eprintln!("  {} {:.1} MB", &id[..12], size as f64 / 1e6);
    }
    let image =
        Image { name: r.whole(), digest: digest.clone(), layers, config: serde_json::from_str(&config)? };
    write_json(&file(&digest)?, &image)?;
    fs::write(tag_file(&r.whole()), &digest)?;
    Ok(image)
}

fn unpack(id: &str, blob: &Path) -> Result<()> {
    let tmp = data("layers").join(format!("{id}.tmp"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir(&tmp)?;
    let out = Command::new("/proc/self/exe")
        .arg("__unpack")
        .arg(&tmp)
        .stdin(File::open(blob)?)
        .stderr(Stdio::piped())
        .output()?;
    fs::remove_file(blob)?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&tmp);
        bail!("cannot unpack a layer: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(fs::rename(&tmp, data("layers").join(id))?)
}

/// Runs in its own process, locked into the layer's folder: whatever paths or links
/// the archive holds, it cannot write anywhere else.
pub fn unpack_child(dir: &str) -> Result<()> {
    std::os::unix::fs::chroot(dir)?;
    std::env::set_current_dir("/")?;
    let mut input = BufReader::with_capacity(1 << 16, std::io::stdin());
    let head = std::io::BufRead::fill_buf(&mut input)?.to_vec();
    let reader: Box<dyn Read> = match head.as_slice() {
        [0x1f, 0x8b, ..] => Box::new(flate2::read::MultiGzDecoder::new(input)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => {
            Box::new(ruzstd::decoding::StreamingDecoder::new(input).map_err(|e| anyhow::anyhow!("{e}"))?)
        }
        _ => Box::new(input),
    };
    unpack_tar(reader, Path::new("/"))
}

fn unpack_tar(reader: impl Read, root: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(reader);
    tar.set_preserve_permissions(true);
    tar.set_preserve_ownerships(true);
    tar.set_unpack_xattrs(true);
    tar.set_overwrite(true);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let name = path.file_name().map(|n| n.as_bytes().to_vec()).unwrap_or_default();
        let Some(hidden) = name.strip_prefix(b".wh.") else {
            entry.unpack_in(root)?;
            continue;
        };
        // Deleted files: Docker's marker becomes the one overlayfs understands.
        let parent = root.join(path.parent().unwrap_or(Path::new("")));
        fs::create_dir_all(&parent)?;
        if hidden == b".wh..opq" {
            let p = std::ffi::CString::new(parent.as_os_str().as_bytes())?;
            let r = unsafe {
                libc::setxattr(p.as_ptr(), c"trusted.overlay.opaque".as_ptr(), c"y".as_ptr().cast(), 1, 0)
            };
            if r != 0 {
                return Err(std::io::Error::last_os_error()).context("cannot mark a replaced folder");
            }
        } else {
            let p = parent.join(std::ffi::OsStr::from_bytes(hidden));
            let p = std::ffi::CString::new(p.as_os_str().as_bytes())?;
            if unsafe { libc::mknod(p.as_ptr(), libc::S_IFCHR, 0) } != 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::EEXIST) {
                    return Err(e).context("cannot mark a deleted file");
                }
            }
        }
    }
    Ok(())
}

/// Removes images and layers no app uses. Returns the freed names.
pub fn clean(apps: &[App]) -> Result<Vec<String>> {
    let _lock = store::lock("pull", true)?;
    let (keep, drop): (Vec<_>, Vec<_>) =
        all().into_iter().partition(|i| apps.iter().any(|a| a.digest == i.digest));
    for i in &drop {
        fs::remove_file(file(&i.digest)?)?;
    }
    for t in fs::read_dir(data("tags")).into_iter().flatten().flatten() {
        let d = fs::read_to_string(t.path()).unwrap_or_default();
        if !keep.iter().any(|i| i.digest == d) {
            fs::remove_file(t.path())?;
        }
    }
    for l in fs::read_dir(data("layers")).into_iter().flatten().flatten() {
        let n = l.file_name().to_string_lossy().into_owned();
        if !keep.iter().any(|i| i.layers.contains(&n)) {
            if l.path().is_dir() { fs::remove_dir_all(l.path())? } else { fs::remove_file(l.path())? }
        }
    }
    Ok(drop.into_iter().map(|i| i.name).collect())
}
