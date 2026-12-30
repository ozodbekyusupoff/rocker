const root = document.documentElement
const isDark = () => root.dataset.theme ? root.dataset.theme === 'dark' : matchMedia('(prefers-color-scheme:dark)').matches
const theme = document.querySelector('#theme')
const label = () => { theme.textContent = isDark() ? theme.dataset.day : theme.dataset.night }
theme.onclick = () => { root.dataset.theme = isDark() ? 'light' : 'dark'; try { localStorage.theme = root.dataset.theme } catch {} label() }
label()
document.querySelector('#lang').onchange = (e) => { location.href = e.target.value + location.hash }

// The street works like Rocker does: a visit wakes a house, quiet puts it to sleep again.
const houses = [...document.querySelectorAll('.house')], count = document.querySelector('.count')
const timers = new Map()
const show = () => { const n = houses.filter((h) => h.classList.contains('awake')).length; count.textContent = count.dataset.t.replace('{a}', n).replace('{b}', houses.length - n) }
const set = (h, on) => { h.classList.toggle('awake', on); h.setAttribute('aria-pressed', on); show() }
const visit = (h) => { set(h, true); clearTimeout(timers.get(h)); timers.set(h, setTimeout(() => set(h, false), 6000)) }
for (const h of houses) {
  h.addEventListener('click', () => visit(h))
  h.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); visit(h) } })
}
show()
document.querySelector('.cmd button').onclick = async (e) => {
  const b = e.currentTarget, was = b.textContent
  try { await navigator.clipboard.writeText(document.querySelector('.cmd code').textContent); b.textContent = b.dataset.ok } catch { getSelection().selectAllChildren(document.querySelector('.cmd code')) }
  setTimeout(() => { b.textContent = was }, 2000)
}
