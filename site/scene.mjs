// The street: every container is a house. Lit windows are awake, dark ones sleep.
const house = (x, y, w, h, name, color, awake) => {
  const ribs = Array.from({ length: Math.floor(w / 14) - 1 }, (_, i) => `<path d="M${x + 14 + i * 14} ${y + 6}v${h - 12}"/>`).join('')
  const win = (wx) => `<rect class="glass" x="${wx}" y="${y + 34}" width="30" height="30" rx="3"/><path class="bars" d="M${wx + 15} ${y + 34}v30M${wx} ${y + 49}h30"/>`
  return `<g class="house${awake ? ' awake' : ''}" role="button" tabindex="0" aria-pressed="${awake}" aria-label="${name}">
<path class="glow" d="M${x + 10} ${y + 64}h${w - 20}l34 ${h - 40}h-${w + 48}z"/>
<path class="roof" d="M${x - 10} ${y + 3}l22-30h${w - 24}l22 30z"/>
<rect class="wall" x="${x}" y="${y}" width="${w}" height="${h}" rx="4" fill="${color}"/><g class="ribs">${ribs}</g>
${win(x + 16)}${win(x + w - 46)}
<rect class="sign" x="${x + w / 2 - 34}" y="${y + h - 34}" width="68" height="22" rx="5"/><text x="${x + w / 2}" y="${y + h - 18}">${name}</text>
<g class="zz" aria-hidden="true"><text x="${x + w - 14}" y="${y - 36}">z</text><text x="${x + w + 2}" y="${y - 54}">z</text><text x="${x + w + 20}" y="${y - 76}">z</text></g></g>`
}
const stars = [[80, 60], [190, 130], [345, 30], [420, 110], [545, 40], [660, 95], [760, 38], [905, 70], [1120, 44], [1180, 150], [1010, 150], [245, 200], [610, 170], [40, 180]]
  .map(([x, y], i) => `<circle cx="${x}" cy="${160 + y}" r="${1.4 + (i % 3) * 0.7}"/>`).join('')
const crab = `<g class="rock"><g class="chair"><path d="M906 512q92 34 186 0"/><path d="M936 520 948 452M1062 520 1050 452M938 454h122M1052 456l26-108M1034 452l24-104M1056 348h26"/></g>
<g class="crab"><path class="leg" d="M950 446q-24 6-30 26M966 452q-18 10-20 30M1036 452q18 8 22 28"/>
<ellipse cx="1000" cy="420" rx="54" ry="37"/><path class="belly" d="M960 432q40 26 80 0-10 25-40 25t-40-25z"/>
<path class="arm" d="M952 410q-28-4-34-26"/><path class="claw" d="M918 390q-24-6-20-30 5-18 22-18-6 14 4 20 6-12 18-8 4 28-24 36z"/>
<path class="arm" d="M1048 410q20 4 26 22"/><path class="claw" d="M1068 428q18-14 32 2 8 16-4 28-4-12-14-10 2 12-8 14-16-14-6-34z"/>
<path class="lid" d="M976 408q8 8 16 0M1008 408q8 8 16 0"/><path class="lid" d="M992 424q8 6 16 0"/>
<path class="cap" d="M962 392q6-42 48-38 40 4 62 44-22-16-36-10-6-6-10-4 6 8 8 12-36-14-72-4z"/><circle class="pom" cx="1074" cy="400" r="9"/><path class="brim" d="M958 396q40-18 78 2"/></g></g>`
export const scene = (names) => `<svg class="scene" viewBox="0 150 1200 490" preserveAspectRatio="xMaxYMax slice" xmlns="http://www.w3.org/2000/svg">
<g class="stars" aria-hidden="true">${stars}</g><circle class="moon" cx="1000" cy="250" r="118" aria-hidden="true"/>
<path class="hill far" d="M0 400q160-90 330-30t330-40 290 20 250-50v340H0z"/>
<path class="hill mid" d="M0 470q220-70 420-14t400-10 380 6v188H0z"/>
<path class="hill near" d="M0 536q300-34 620-10t580-8v122H0z"/>
${house(74, 424, 128, 112, names[0], '#e9603d', true)}${house(244, 404, 150, 126, names[1], '#2f7f79', false)}${house(436, 430, 124, 104, names[2], '#d99a3a', false)}${house(604, 408, 144, 122, names[3], '#4f6d8f', true)}
<g aria-hidden="true">${crab}</g></svg>`
