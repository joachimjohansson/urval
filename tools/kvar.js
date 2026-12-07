// Listar strängar som fortfarande visas på svenska: kör varje källsträng genom översättningslagret.
// Användning: node tools/kvar.js [språk]   (grekiska som standard, då svenska rester syns lätt)
const fs = require('fs');
const path = require('path');
const lang = process.argv[2] || 'el';
const noop = () => {};
global.window = global;
global.localStorage = { getItem: () => lang };
Object.defineProperty(global, 'navigator', { value: { language: 'sv' }, configurable: true });
global.document = { documentElement: {}, body: null, addEventListener: noop, title: '' };
global.location = { reload: noop };
global.MutationObserver = class { observe() {} };
global.confirm = () => 0;
const root = path.join(__dirname, '..');
require(path.join(root, 'app/ui/i18n.js'));

const svensk = /[åäöÅÄÖ]|\b(och|att|det|som|för|med|inte|är|på|till|kunde|finns|saknas|välj|ange)\b/i;
// Platshållare och mallnamn är identifierare och räknas inte.
const kvar = (s) => svensk.test(s.replace(/\{[^}]*\}|löpnr|Göteborg|Malmö[^\n]*|Zlatan[^\n]*/g, ''));
const fyll = (s) => s.replace(/\{(\d|[a-z_]*(:[^}]*)?)\}/g, '7');
const out = [];

for (const k of Object.keys(JSON.parse(fs.readFileSync(path.join(root, 'tools/i18n-keys.json'), 'utf8')))) {
  if (kvar(trText(fyll(k)))) out.push(['gränssnitt', k]);
}
for (const line of fs.readFileSync(path.join(root, 'tools/rust-strings.txt'), 'utf8').split('\n')) {
  const [raw, where] = line.split('\t');
  if (!raw) continue;
  const s = raw.replace(/\{\{[^}]*\}\}\}?/g, 'x').replace(/\{[^}]*\}/g, '7').replace(/\\"/g, '"');
  if (kvar(trText(s))) out.push([where, raw]);
}
for (const [where, s] of out) console.log(`${where}\t${s}`);
console.log(`${out.length} kvar`);
