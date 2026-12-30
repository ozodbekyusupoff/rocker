//! Reads commands the way people already type them for Docker.
use crate::store::{App, Port, Restart, Volume, valid_name};
use anyhow::{Context, Result, bail};

#[derive(Default, Debug)]
pub struct Run {
    pub app: App,
    pub detach: bool,
    pub remove: bool,
}

pub fn size(s: &str) -> Result<u64> {
    let t = s.trim().to_lowercase();
    let t = t.trim_end_matches('b').trim_end_matches('i');
    let (n, unit) = t.split_at(t.find(|c: char| c.is_alphabetic()).unwrap_or(t.len()));
    let m = match unit {
        "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        _ => bail!("'{s}' is not a size. Write it like 512m or 2g"),
    };
    let v = n.parse::<f64>().with_context(|| format!("'{s}' is not a size. Write it like 512m or 2g"))? * m as f64;
    if v < 4e6 {
        bail!("{s} is too little memory for any app");
    }
    Ok(v as u64)
}

pub fn time(s: &str) -> Result<Option<u64>> {
    if ["off", "0", "never"].contains(&s) {
        return Ok(None);
    }
    let bad = || format!("'{s}' is not a time. Write it like 30s, 10m, 2h or off");
    let (n, unit) = s.split_at(s.find(|c: char| c.is_alphabetic()).unwrap_or(s.len()));
    let m = match unit {
        "s" | "" => 1,
        "m" => 60,
        "h" => 3600,
        _ => bail!(bad()),
    };
    let v = n.parse::<u64>().with_context(bad)?.checked_mul(m).with_context(bad)?;
    if v < 5 {
        bail!("the shortest time before sleep is 5s");
    }
    Ok(Some(v))
}

fn port(s: &str) -> Result<Port> {
    if s.ends_with("/udp") {
        bail!("UDP ports are not supported yet");
    }
    let s = s.trim_end_matches("/tcp");
    let bad = || format!("'{s}' is not a port pair. Write it like 8080:80");
    let mut parts = s.rsplitn(3, ':');
    let inside = parts.next().with_context(bad)?.parse().with_context(bad)?;
    let host = parts.next().with_context(bad)?.parse().with_context(bad)?;
    let host_ip = parts.next().unwrap_or("0.0.0.0").trim_matches(['[', ']']).to_string();
    host_ip.parse::<std::net::IpAddr>().with_context(bad)?;
    Ok(Port { host_ip, host, inside })
}

fn volume(s: &str) -> Result<Volume> {
    let p: Vec<&str> = s.split(':').collect();
    let (source, target, opt) = match p[..] {
        [a, b] => (a, b, ""),
        [a, b, o] => (a, b, o),
        _ => bail!("'{s}' is not a folder pair. Write it like /my/folder:/data or name:/data"),
    };
    let source = if source.starts_with('.') || source.starts_with('~') {
        let base = if source.starts_with('~') { std::env::var("HOME")? } else { std::env::current_dir()?.to_string_lossy().into() };
        format!("{base}/{}", source.trim_start_matches(['~']).trim_start_matches("./").trim_start_matches('/'))
    } else {
        source.to_string()
    };
    if !source.starts_with('/') {
        valid_name(&source)?;
    }
    if !target.starts_with('/') || target == "/" || target.split('/').any(|x| x == "..") {
        bail!("the place inside the app must be a full path like /data, not '{target}'");
    }
    Ok(Volume { source, target: target.trim_end_matches('/').into(), read_only: opt.split(',').any(|o| o == "ro") })
}

/// `args` is everything after "run".
pub fn run(args: &[String]) -> Result<Run> {
    let mut r = Run::default();
    let mut restart = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if !arg.starts_with('-') {
            r.app.image = arg.clone();
            r.app.cmd = it.cloned().collect();
            break;
        }
        // -dit and friends
        if !arg.starts_with("--") && arg.len() > 2 && arg[1..].chars().all(|c| "dit".contains(c)) {
            r.detach |= arg.contains('d');
            continue;
        }
        let (key, mut given) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            // -p8080:80
            None if !arg.starts_with("--") && arg.len() > 2 && arg.is_char_boundary(2) => (arg[..2].into(), Some(arg[2..].into())),
            None => (arg.clone(), None),
        };
        match key.as_str() {
            "-d" | "--detach" => { r.detach = true; continue }
            "--rm" => { r.remove = true; continue }
            "-i" | "-t" | "--interactive" | "--tty" | "--init" | "-q" | "--quiet" => continue,
            "--privileged" => bail!("Rocker has no --privileged: such an app could take over the whole machine"),
            _ => {}
        }
        let known = ["--name", "-p", "--publish", "-v", "--volume", "-e", "--env", "--env-file", "-m", "--memory", "--cpus",
            "--restart", "--sleep", "-u", "--user", "-w", "--workdir", "--entrypoint", "-h", "--hostname", "--label", "-l", "--pull"];
        if !known.contains(&key.as_str()) {
            bail!("Rocker does not know the option {key} yet");
        }
        let v = given.take().or_else(|| it.next().cloned()).with_context(|| format!("{key} needs a value"))?;
        match key.as_str() {
            "--name" => { valid_name(&v)?; r.app.name = v }
            "-p" | "--publish" => r.app.ports.push(port(&v)?),
            "-v" | "--volume" => r.app.volumes.push(volume(&v)?),
            "-e" | "--env" => r.app.env.push(if v.contains('=') { v } else { format!("{v}={}", std::env::var(&v).unwrap_or_default()) }),
            "--env-file" => r.app.env.extend(
                std::fs::read_to_string(&v).with_context(|| format!("cannot read {v}"))?
                    .lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && l.contains('=')).map(String::from),
            ),
            "-m" | "--memory" => r.app.memory = Some(size(&v)?),
            "--cpus" => r.app.cpus = Some(v.parse().ok().filter(|c| (0.01..=1024.0).contains(c)).with_context(|| format!("'{v}' is not a number of processors"))?),
            "--sleep" => r.app.sleep = time(&v)?,
            "-u" | "--user" => r.app.user = Some(v),
            "-w" | "--workdir" => r.app.workdir = Some(v),
            "--entrypoint" => r.app.entrypoint = Some(v),
            "--restart" => restart = Some(match v.split(':').next().unwrap_or("") {
                "no" => Restart::No,
                "always" | "unless-stopped" => Restart::Always,
                "on-failure" => Restart::OnFailure,
                _ => bail!("--restart is no, on-failure or always"),
            }),
            // The app's name is its host name, labels and pull rules have no meaning here.
            _ => {}
        }
    }
    if r.app.image.is_empty() {
        bail!("say which image to run, for example: rocker run -d -p 8080:80 nginx");
    }
    r.app.restart = restart.unwrap_or(if r.detach { Restart::OnFailure } else { Restart::No });
    Ok(r)
}

/// Splits a pasted command like a shell would, but never expands anything.
pub fn split(line: &str) -> Result<Vec<String>> {
    let (mut out, mut cur, mut quote, mut has) = (vec![], String::new(), None, false);
    let mut it = line.trim().chars();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (_, '\\') => match it.next() {
                Some('\n') => {}
                Some('\r') => { it.next(); }
                Some(n) => {
                    if quote.is_some() && !"\"\\$`".contains(n) { cur.push('\\') }
                    cur.push(n);
                    has = true;
                }
                None => bail!("the command ends in the middle"),
            },
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => { quote = Some(c); has = true }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() { out.push(std::mem::take(&mut cur)) }
                has = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        bail!("a quotation mark is not closed");
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Run> {
        run(&split(s)?)
    }

    #[test]
    fn docker_command() {
        let r = parse("-dit --name web -p 127.0.0.1:8080:80 -p443:443/tcp -v data:/data/ -v /a:/b:ro \\\n -e A='x y' -m 512m --cpus=1.5 --sleep 10m nginx:1 nginx -g 'daemon off;'").unwrap();
        let a = r.app;
        assert!(r.detach);
        assert_eq!((a.name.as_str(), a.image.as_str()), ("web", "nginx:1"));
        assert_eq!(a.cmd, ["nginx", "-g", "daemon off;"]);
        assert_eq!(a.ports[0], Port { host_ip: "127.0.0.1".into(), host: 8080, inside: 80 });
        assert_eq!(a.ports[1].host, 443);
        assert_eq!(a.volumes[0], Volume { source: "data".into(), target: "/data".into(), read_only: false });
        assert!(a.volumes[1].read_only);
        assert_eq!(a.env, ["A=x y"]);
        assert_eq!((a.memory, a.cpus, a.sleep), (Some(512 << 20), Some(1.5), Some(600)));
    }

    #[test]
    fn refuses() {
        for s in ["", "--privileged x", "--gpus all x", "-p 80 x", "-p 99999:80 x", "-p 53:53/udp x", "-v ../x x", "-v a/../b:/c x",
            "-v a:/ x", "-v a:/b/../../etc x", "--name ../x y", "--name .x y", "-m 5x y", "--sleep 1s y", "-e 'A=1 x"] {
            assert!(parse(s).is_err(), "{s}");
        }
    }

    #[test]
    fn splits() {
        assert_eq!(split(r#"a "b c" 'd"e' f\ g "" "\n""#).unwrap(), ["a", "b c", "d\"e", "f g", "", "\\n"]);
    }
}
