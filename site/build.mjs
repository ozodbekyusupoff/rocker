// Builds the three language versions, the panel demo and the sitemap into public/.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import langs from './text.mjs'
import { scene } from './scene.mjs'
const n = JSON.parse(readFileSync(new URL('numbers.json', import.meta.url)))
const site = 'https://getrocker.web.app', repo = 'https://github.com/ozodbekyusupoff/rocker'
const me = 'https://ozodbeksobirjonovich.uz', by = { '@id': `${me}/#person` }
const ld = (t) => JSON.stringify({ '@context': 'https://schema.org', '@graph': [
  { '@type': 'WebSite', '@id': `${site}/#website`, url: `${site}/`, name: 'Rocker', inLanguage: ['en', 'ru', 'uz'], creator: by },
  { '@type': 'SoftwareApplication', '@id': `${site}/#app`, name: 'Rocker', url: `${site}/`, description: t.desc, applicationCategory: 'DeveloperApplication', operatingSystem: 'Linux', softwareVersion: n.rocker, downloadUrl: `${repo}/releases/latest`, license: 'https://opensource.org/license/mit', offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' }, creator: by },
  { '@type': 'Person', ...by, name: 'Ozodbek Yusupov', alternateName: ['Ozodbek Sobirjonovich', 'Ozodbek Yusupoff'], url: me }] }).replace(/</g, '\\u003c')
const out = (p, s) => { const f = new URL('public/' + p, import.meta.url); mkdirSync(new URL('.', f), { recursive: true }); writeFileSync(f, s) }
const fill = (s) => s.replace(/\{(\w+)\}/g, (m, k) => n[k] ?? m)
const logo = '<svg width="36" height="36" viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="8" fill="#103033"/><path d="M6 15 16 7l10 8v11H6z" fill="#e9603d"/><rect x="12" y="16" width="8" height="7" rx="1" fill="#ffc857"/></svg>'
const box = (lit, extra) => `<svg viewBox="0 0 200 130" aria-hidden="true"><path d="M44 58 100 18l56 40z" fill="var(--mid)"/><rect x="54" y="56" width="92" height="62" rx="4" fill="${lit ? '#e9603d' : 'var(--far)'}"/><rect x="68" y="72" width="26" height="26" rx="3" fill="${lit ? '#ffc857' : 'var(--mute)'}"/><rect x="106" y="72" width="26" height="26" rx="3" fill="${lit ? '#ffc857' : 'var(--mute)'}"/>${extra}</svg>`
const pics = [box(true, '<path d="M170 30v22l14 9" fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round"/><circle cx="170" cy="50" r="22" fill="none" stroke="currentColor" stroke-width="4"/>'),
  box(false, '<g fill="currentColor" font-weight="800" font-family="Onest"><text x="156" y="52" font-size="20">z</text><text x="170" y="34" font-size="26">z</text></g>'),
  box(true, '<g fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round"><path d="M22 74h20M16 90h26M22 106h20"/></g>')]
const mb = (v) => Math.round(v)
const page = (t) => {
  const max = (b) => Math.max(...b)
  const bars = n.bars.map(([d, r], i) => `<div class="num"><h3>${fill(t.nums[i])}</h3><div class="barr">${[['Docker', d, ''], ['Rocker', r, ' r']].map(([name, v, c]) => `<b>${name}</b><div class="track${c}"><i style="--v:${(v / max([d, r])).toFixed(4)}"></i><b>${mb(v)} MB</b></div>`).join('')}</div></div>`).join('')
  const [head, ...rows] = t.cmp
  return `<!doctype html>
<html lang="${t.lang}">
<head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${t.title}</title><meta name="description" content="${t.desc}">
<link rel="canonical" href="${site}${t.path}">${langs.map((l) => `<link rel="alternate" hreflang="${l.lang}" href="${site}${l.path}">`).join('')}<link rel="alternate" hreflang="x-default" href="${site}/">
<meta property="og:title" content="${t.title}"><meta property="og:description" content="${t.desc}"><meta property="og:image" content="${site}/og.png"><meta property="og:url" content="${site}${t.path}"><meta property="og:type" content="website"><meta name="twitter:card" content="summary_large_image">
<link rel="icon" href="/icon.svg" type="image/svg+xml"><link rel="preload" href="/onest-latin.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/style.css"><script src="/theme.js"></script>
<meta name="author" content="Ozodbek Yusupov (Ozodbek Sobirjonovich)"><link rel="author" href="${me}"><script type="application/ld+json">${ld(t)}</script>
</head>
<body>
<div class="top">
<nav class="w"><a class="logo" href="${t.path}">${logo}Rocker</a><a class="hide" href="#measured">${t.nav[0]}</a><a class="hide" href="#compare">${t.nav[1]}</a><a class="hide" href="#panel">${t.nav[2]}</a><a class="hide" href="${repo}">GitHub</a>
<select id="lang" aria-label="${t.langName}">${langs.map((l) => `<option value="${l.path}"${l === t ? ' selected' : ''}>${{ en: 'English', ru: 'Русский', uz: 'O‘zbekcha' }[l.lang]}</option>`).join('')}</select><button id="theme" data-day="${t.day}" data-night="${t.night}">${t.night}</button></nav>
<header class="hero w"><h1>${t.h1}</h1><p>${t.lead}</p><div class="cta"><a class="b go" href="#install">${t.install}</a><a class="b" href="#panel">${t.seeUi}</a></div></header>
<div class="street">${scene(t.houses)}<p class="count" data-t="${t.count}" aria-live="polite"></p></div>
</div>
<main>
<section class="ground" id="measured"><div class="w"><h2>${t.numH}</h2><p class="soft">${t.numP}</p><div class="nums">${bars}</div><p class="soft small" style="margin-top:30px">${fill(t.numNote)} <a href="${repo}/blob/main/BENCHMARK.md">${t.numLink}</a></p></div></section>
<section><div class="w"><h2>${t.sleepH}</h2><div class="steps">${t.steps.map(([h, p], i) => `<div>${pics[i]}<h3>${h}</h3><p>${p}</p></div>`).join('')}</div><p class="soft" style="margin-top:34px">${t.sleepNote}</p></div></section>
<section id="compare" style="padding-top:0"><div class="w"><h2>${t.cmpH}</h2><p class="soft">${t.cmpP}</p><div class="scroll" tabindex="0" role="region" aria-label="${t.cmpH}"><table><thead><tr>${head.map((h) => `<th scope="col">${h}</th>`).join('')}</tr></thead><tbody>${rows.map(([h, ...c]) => `<tr><th scope="row">${h}</th>${c.map((x) => `<td>${x.startsWith('rocker ') ? `<code>${x}</code>` : x}</td>`).join('')}</tr>`).join('')}</tbody></table></div></div></section>
<section style="padding-top:0"><div class="w"><h2>${t.easyH}</h2><div class="easy">${t.easy.map(([h, p, c]) => `<div><h3>${h}</h3><p>${p}</p><pre>${c}</pre></div>`).join('')}</div></div></section>
<section id="panel" style="padding-top:0"><div class="w"><h2>${t.uiH}</h2><p class="soft">${t.uiP}</p><div class="frame"><iframe src="/demo/#${t.lang}" title="${t.uiTitle}"></iframe></div></div></section>
<section style="padding-top:0"><div class="w"><h2>${t.fitH}</h2><div class="two"><div><h3>${t.yes}</h3><ul>${t.yesL.map((x) => `<li>${x}</li>`).join('')}</ul></div><div><h3>${t.no}</h3><ul>${t.noL.map((x) => `<li>${x}</li>`).join('')}</ul></div></div></div></section>
<section class="ground" id="install"><div class="w" style="padding-top:30px"><h2>${t.insH}</h2><p class="soft">${t.insP}</p><div class="cmd"><code>curl -fsSL ${site}/install.sh | sudo sh</code><button data-ok="${t.copied}">${t.copy}</button></div><p style="margin-top:22px">${t.insNote}</p></div></section>
</main>
<footer><div class="w"><a href="${me}" rel="author">${t.by}</a><a href="${repo}">${t.foot[0]}</a><a href="${repo}/blob/main/LICENSE">${t.foot[1]}</a><span>${t.foot[2]}</span></div></footer>
<script src="/main.js"></script>
</body></html>
`
}
for (const t of langs) out(t.path.slice(1) + 'index.html', page(t))
// The demo is the real panel. Only the answers come from demo.js.
out('demo/index.html', readFileSync(new URL('../src/panel.html', import.meta.url), 'utf8')
  .replace('<meta charset="utf-8">', '<meta charset="utf-8"><meta name="robots" content="noindex">')
  .replace('<script>\nconst T=', '<script src="/demo/demo.js"></script>\n<script src="/demo/panel.js"></script>\n<!--').replace('</script>\n</body>', '-->\n</body>').replace(/<!--[\s\S]*-->/, ''))
out('demo/panel.js', readFileSync(new URL('../src/panel.html', import.meta.url), 'utf8').match(/<script>\n([\s\S]*)<\/script>\n<\/body>/)[1])
out('install.sh', readFileSync(new URL('../install.sh', import.meta.url), 'utf8'))
out('icon.svg', logo.replace('<svg', '<svg xmlns="http://www.w3.org/2000/svg"'))
out('theme.js', "try{if(localStorage.theme)document.documentElement.dataset.theme=localStorage.theme}catch{}\n")
out('robots.txt', `User-agent: *\nAllow: /\nSitemap: ${site}/sitemap.xml\n`)
out('sitemap.xml', `<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">${langs.map((l) => `<url><loc>${site}${l.path}</loc></url>`).join('')}</urlset>\n`)
if (n.todo) console.warn('numbers.json holds no measured values yet')
