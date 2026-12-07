"""Bygger app/ui/i18n.js av tools/i18n-runtime.js och översättningarna i tools/tr/*.py.
Varje fil i tools/tr definierar T = [(svenska, engelska, tyska, franska, spanska, italienska, grekiska), ...].
Körs efter varje ändring av översättningarna:  python tools/build_i18n.py"""
import glob, json, os, runpy

root = os.path.dirname(os.path.abspath(__file__))
LANGS = ['en', 'de', 'fr', 'es', 'it', 'el']
tr = {l: {} for l in LANGS}
count = 0
for f in sorted(glob.glob(os.path.join(root, 'tr', '*.py'))):
    for row in runpy.run_path(f)['T']:
        assert len(row) == 7, f'{os.path.basename(f)}: fel antal kolumner i {row[0]!r}'
        sv = row[0]
        count += 1
        for l, t in zip(LANGS, row[1:]):
            if t and (t != sv or '{0}' in sv):
                tr[l][sv] = t
        # mallar: samma platshållare i alla språk
        for l, t in zip(LANGS, row[1:]):
            import re
            a, b = sorted(re.findall(r'\{\d\}', sv)), sorted(re.findall(r'\{\d\}', t))
            assert all(x in a for x in b), f'{os.path.basename(f)}: platshållare i {l} finns inte i svenskan: {sv!r}'
out = 'window.TR = ' + json.dumps(tr, ensure_ascii=False, separators=(',', ':')) + ';\n' + open(os.path.join(root, 'i18n-runtime.js'), encoding='utf8').read()
open(os.path.join(root, '..', 'app', 'ui', 'i18n.js'), 'w', encoding='utf8').write(out)
print(count, 'strängar,', {l: len(v) for l, v in tr.items()})
