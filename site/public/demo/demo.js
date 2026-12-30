// Stands in for the machine: the panel is real, these apps are not.
(() => {
  const MB = 1048576, hour = 3600e3, now = Date.now()
  window.rockerLang = location.hash.slice(1)
  const a = (name, image, state, port, memory, awake, sleep) => ({ name, image: 'docker.io/' + image, state, ports: port ? [{ host_ip: '0.0.0.0', host: port, inside: 80 }] : [], memory: memory * MB, swap: 0, awake: awake * MB, sleep, limit: null, cpu: 0, saves: [] })
  const apps = [a('api', 'acme/api:2', 'running', 8000, 96, 0, null), a('blog', 'library/ghost:5-alpine', 'sleeping', 2368, 9, 214, 600), a('notes', 'neosmemo/memos:stable', 'sleeping', 5230, 3, 41, 600), a('postgres', 'library/postgres:17-alpine', 'running', 5432, 58, 0, null), a('shop', 'acme/shop:9', 'broken', 8080, 0, 0, null)]
  apps[1].saves = [{ at: now - 2 * hour, auto: false, size: 48 * MB }, { at: now - 50 * hour, auto: true, size: 46 * MB }]
  const why = { running: 'It is running.', sleeping: 'It sleeps because nobody used it. The next visitor wakes it.', stopped: 'Somebody stopped it.', broken: 'It is not running because it ended with an error.' }
  const wait = (ms) => new Promise((r) => setTimeout(r, ms))
  window.rockerDemo = async (path, line) => {
    if (path === 'state') {
      const used = apps.reduce((s, x) => s + x.memory, 0)
      return { version: 'demo', host: 'demo-server', total: 1024 * MB, free: 1024 * MB - used - 190 * MB, swap: 1024 * MB, cores: 1, apps: structuredClone(apps) }
    }
    if (path.startsWith('app/')) {
      const x = apps.find((y) => y.name === path.slice(4))
      const reasons = [why[x.state]]
      if (x.state === 'broken') reasons.push('It needed more memory than its limit of 128 MB. Give it more with --memory.')
      return { why: reasons, log: `${x.name}: ready\n${x.name}: GET / 200 4ms\n` + (x.state === 'broken' ? `${x.name}: loading 48213 products\n` : ''), saves: x.saves, volumes: [], env: [] }
    }
    await wait(700)
    const w = line.trim().split(/\s+/).filter((y) => !['sudo', 'docker', 'podman', 'rocker'].includes(y)), verb = w[0]
    if (verb === 'run') {
      const name = (line.match(/--name[ =](\S+)/) || [])[1] || w.at(-1).split('/').at(-1).split(':')[0]
      if (apps.some((y) => y.name === name)) throw new Error(`there already is an app called '${name}'`)
      apps.push(a(name.slice(0, 40), w.at(-1), 'running', +(line.match(/-p[ =]?(?:[\d.]+:)?(\d+):/) || [])[1] || 0, 34, 0, /--sleep/.test(line) ? 600 : null))
      return { ok: name }
    }
    const x = apps.find((y) => w.slice(1).includes(y.name))
    if (verb === 'rm') apps.splice(apps.indexOf(x), 1)
    if (verb === 'stop') Object.assign(x, { state: 'stopped', memory: 0 })
    if (verb === 'start' || verb === 'restart' || verb === 'undo') Object.assign(x, { state: 'running', memory: (x.awake / MB || 64) * MB })
    if (verb === 'save') x.saves.unshift({ at: Date.now(), auto: false, size: 48 * MB })
    if (verb === 'sleep') x.sleep = w[2] === 'off' ? null : parseInt(w[2]) * 60
    return { ok: '' }
  }
})()
