"""Plockar ut svenska strängar ur gränssnittet (index.html och app.js) till tools/i18n-keys.json.
Mallsträngar får {0}, {1}, ... i stället för ${...}. Översättningarna ligger i app/ui/i18n/*.js."""
import re, json, html

ui = 'C:/dev/urval/app/ui/'
BS = chr(92)


def js_strings(src):
    out = []
    n = len(src)

    def read_template(i):  # i pekar efter inledande backtick
        parts = ''
        k = 0
        while i < n:
            c = src[i]
            if c == BS:
                parts += src[i:i + 2]
                i += 2
                continue
            if c == '`':
                return parts, i + 1
            if c == '$' and src[i + 1:i + 2] == '{':
                depth = 1
                j = i + 2
                while j < n and depth:
                    d = src[j]
                    if d in '\'"':
                        q = d
                        j += 1
                        while src[j] != q:
                            if src[j] == BS:
                                j += 1
                            j += 1
                        j += 1
                        continue
                    if d == '`':
                        inner, j = read_template(j + 1)
                        out.append(inner)
                        continue
                    if d == '{':
                        depth += 1
                    elif d == '}':
                        depth -= 1
                    j += 1
                parts += '{%d}' % k
                k += 1
                i = j
                continue
            parts += c
            i += 1
        return parts, i

    i = 0
    while i < n:
        c = src[i]
        if src.startswith('//', i):
            while i < n and src[i] != '\n':
                i += 1
            continue
        if src.startswith('/*', i):
            i = src.index('*/', i) + 2
            continue
        if c in '\'"':
            q = c
            j = i + 1
            s = ''
            while j < n and src[j] != q:
                if src[j] == '\n':
                    break
                if src[j] == BS:
                    s += src[j:j + 2]
                    j += 2
                    continue
                s += src[j]
                j += 1
            out.append(s)
            i = j + 1
            continue
        if c == '`':
            s, i = read_template(i + 1)
            out.append(s)
            continue
        if c == '/' and re.search(r'[=(,:;!&|?{}\[]\s*$', src[max(0, i - 40):i]):
            j = i + 1
            while j < n and src[j] != '/':
                if src[j] == BS:
                    j += 1
                j += 1
            i = j + 1
            continue
        i += 1
    return out


def clean(s):
    return s.replace(BS + "'", "'").replace(BS + '"', '"').replace(BS + 'n', '\n').replace(BS + BS, BS)


keys = {}
h = open(ui + 'index.html', encoding='utf8').read()
h = re.sub(r'<script.*?</script>|<style.*?</style>', '', h, flags=re.S)
for m in re.finditer(r'>([^<>]+)<', h):
    t = ' '.join(html.unescape(m.group(1)).split())
    if re.search(r'[A-Za-zÅÄÖåäö]{2}', t):
        keys.setdefault(t, 'html')
for m in re.finditer(r'\s(title|placeholder|aria-label|data-label)="([^"]+)"', h):
    keys.setdefault(' '.join(html.unescape(m.group(2)).split()), 'attr')
for m in re.finditer(r'data-t="([^"]+)"', h):
    for p in m.group(1).split('|'):
        if p.strip():
            keys.setdefault(p, 'data-t')
a = open(ui + 'app.js', encoding='utf8').read()
for s in js_strings(a):
    s = clean(s)
    if len(s) < 2 or not re.search(r'[A-Za-zÅÄÖåäö]{2}', s):
        continue
    if re.fullmatch(r'[a-z0-9_\-:.#\[\]=>~ ,*/\\"\'()]+', s):
        continue
    if s.startswith(('http', '<', '.', '#', 'data:')):
        continue
    keys.setdefault(s, 'js')
json.dump(keys, open('C:/dev/urval/tools/i18n-keys.json', 'w', encoding='utf8'), ensure_ascii=False, indent=0)
print(len(keys), {k: sum(1 for v in keys.values() if v == k) for k in set(keys.values())})
