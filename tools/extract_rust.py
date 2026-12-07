import re, glob, io
BS = chr(92)
lit = re.compile('"((?:[^"' + BS + BS + ']|' + BS + BS + '.)*)"')
sv = re.compile('[åäöÅÄÖ]|' + BS + 'b(kunde|inte|saknas|fel|finns|Välj|Ange|filen|mappen)' + BS + 'b')
out = {}
files = glob.glob('app/src-tauri/src/*.rs') + glob.glob('core/src/**/*.rs', recursive=True)
for f in files:
    txt = io.open(f, encoding='utf-8').read()
    i = txt.find('#[cfg(test)]')
    if i >= 0:
        txt = txt[:i]
    for ln, l in enumerate(txt.split('\n'), 1):
        if l.strip().startswith('//'):
            continue
        for m in lit.finditer(l):
            t = m.group(1)
            if sv.search(t):
                out.setdefault(t, f.replace(BS, '/').split('/')[-1] + ':' + str(ln))
io.open('tools/rust-strings.txt', 'w', encoding='utf-8').write('\n'.join(k + '\t' + v for k, v in out.items()))
print(len(out))
