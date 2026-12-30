# Rocker

**Containers that sleep when nobody needs them.** Rocker runs Docker images on Linux without a daemon. An app nobody uses freezes, gives its memory back, and wakes for the next visitor. One 6 MB program written in Rust, with a web panel. [getrocker.web.app](https://getrocker.web.app)

```sh
curl -fsSL https://getrocker.web.app/install.sh | sudo sh
sudo rocker run -d -p 8080:80 --sleep 10m nginx
sudo rocker ui
```

> Version 0.1 is new. Nobody outside has checked its security yet. Try it on a test server first, and use virtual machines for code you do not trust.

## Measured

The same five apps (nginx, PostgreSQL, Valkey, Memos, Gitea) on the same machine, one engine after the other:

| | Docker 29.10 | Rocker 0.1 |
|---|---:|---:|
| Memory of the engine | 205 MB | **7 MB** |
| Engine and apps, all awake | 360 MB | **174 MB** |
| Engine and apps, nobody visits | 360 MB | **18 MB** |
| Program files | 177 MB | **6 MB** |
| First answer of a sleeping app | | 7 to 55 ms |

Sleeping moved 151 MB to swap on the disk. Without swap only a part of the memory comes back. [How it was measured](BENCHMARK.md).

## How sleep works

Each app has one small process beside it, the keeper. It listens to the app's network interface with a packet filter in the kernel. When no packet was meant for the app, or came from it, for the time you chose, the keeper freezes the app with cgroups and asks the kernel to reclaim its memory. The next packet wakes it, whether it comes from a browser or from another app that knows it by name. Connections stay open meanwhile.

Leave sleep off for apps that work on their own, such as timers and queue workers: a frozen app does nothing.

## Commands

| | |
|---|---|
| `rocker run -d -p 8080:80 nginx` | start an app, with the usual `docker run` options |
| `rocker ps`, `logs -f APP`, `sh APP`, `exec APP CMD` | look at it and into it |
| `rocker why APP` | what is wrong, in plain words |
| `rocker sleep APP 10m`, `off` | when it sleeps |
| `rocker save APP`, `saves APP`, `undo APP [N]` | save points of files and volumes; undo can be undone |
| `rocker update APP` | newest image; goes back by itself when it does not start or answer |
| `rocker move APP root@server` | send the app with its data over SSH |
| `rocker ui` | web panel in English, Russian and Uzbek |
| `rocker rm APP`, `clean` | remove an app (its data stays without `--data`), remove unused images |

The panel listens on 127.0.0.1 only, needs the key from its address, and closes after 15 minutes without use. On a server, open it through `ssh -L`; the command prints the line.

## What it does not do

No image building, no Compose, no UDP ports, no private registries, no clusters. Volumes inside folders of the machine (`-v /folder:/data`) are not part of save points and moves. Visitors reach apps through the keeper, so an app sees the address 10.213.0.1 in place of the visitor's. For many machines take Kubernetes; to build images take Docker or Podman.

## Safety of apps

Every app gets its own process, network, mount, IPC, host name and cgroup namespaces, Docker's system call filter, no new privileges, three capabilities fewer than in Docker, and at most 4096 processes. Root inside an app is root of the machine held back by these walls: there are no user namespaces yet. Published ports are ordinary listening sockets, so firewall rules such as ufw apply to them.

## Needs

Linux on x86-64 or ARM64 with cgroups v2 and kernel 5.19 or newer, `iproute2`, `iptables`, and GNU `tar` for save points. Everything lives in `/var/lib/rocker` as plain files.

## Build and test

On Alpine: `apk add cargo libseccomp-dev libseccomp-static`, then the two commands in [.github/workflows/linux.yml](.github/workflows/linux.yml). `sudo ./tests.sh target/.../rocker` runs real apps on the machine.

MIT. See [NOTICE](NOTICE) for the parts that come from others.
