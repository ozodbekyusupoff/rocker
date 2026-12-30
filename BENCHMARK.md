# How the numbers were measured

30 December 2026, a virtual machine with 6 processors and 4 GB of memory on an Apple silicon Mac: Alpine Linux 3.25, kernel 7.3.9, ext4, 2 GB of swap on the disk. Docker 29.10.2 from Alpine's packages, Rocker 0.1.0. One run each; the engines never ran at the same time, and Docker's daemon was started fresh before its run.

`bench.sh docker` and `bench.sh rocker` start the same five images with the same options, wait 25 seconds, ask three of them for a page ten times and wait again.

- **Engine**: proportional memory (PSS) of its processes. For Docker these are dockerd, containerd, one shim per app and docker-proxy. For Rocker one keeper per app.
- **Apps**: memory of their cgroups without inactive file cache, as `docker stats` counts it.
- **Asleep**: the same apps 14 seconds after `rocker sleep APP 5s`.
- **First answer**: one request with curl to an app that sleeps, from the machine itself.
- **Program files**: dockerd, docker, containerd with its shim, runc, docker-proxy and docker-init, against the one file of Rocker.

| MB | Docker | Rocker awake | Rocker asleep |
|---|---:|---:|---:|
| dockerd | 74 | | |
| containerd | 47 | | |
| shims (5) | 42 | | |
| docker-proxy (10) | 42 | | |
| keepers (5) | | 7 | 7 |
| apps | 155 | 167 | 11 |
| **together** | **360** | **174** | **18** |
| moved to swap | 0 | 0 | 151 |

First answer of a sleeping app, two tries: nginx 7 and 12 ms, Memos 26 and 27 ms, Gitea 54 and 55 ms. Awake (median of nine): 0.4, 0.2 and 0.7 ms with Rocker, 0.4, 0.3 and 0.8 ms with Docker.

What this does not say: nobody used the apps, and the disk of the test machine is a fast one. On a slow disk waking takes longer. Without swap, sleeping gives back only file cache. Two of Docker's parts can be made smaller: `"userland-proxy": false` saves the docker-proxy processes.
