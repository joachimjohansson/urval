import io
p = r'C:\dev\urval\app\ui\app.js'
s = io.open(p, encoding='utf-8').read()
R = [
 ("${n} fil${n > 1 ? 'er' : ''} i mappen finns", "${n} ${n > 1 ? 'filer' : 'fil'} i mappen finns"),
 ("avvisad${ids.length === 1 ? ' bild' : 'e bilder'} till", "${ids.length === 1 ? 'avvisad bild' : 'avvisade bilder'} till"),
 ("${p.photos} bild${p.photos === 1 ? '' : 'er'}, ${p.files} fil${p.files === 1 ? '' : 'er'}.", "${p.photos} ${p.photos === 1 ? 'bild' : 'bilder'}, ${p.files} ${p.files === 1 ? 'fil' : 'filer'}."),
 ("${n} RAW-fil${n > 1 ? 'er' : ''} bland", "${n} ${n > 1 ? 'RAW-filer' : 'RAW-fil'} bland"),
 ("${list.length} konflikt${list.length === 1 ? '' : 'er'}:", "${list.length} ${list.length === 1 ? 'konflikt' : 'konflikter'}:"),
 ("${s.conflicts} konflikt${s.conflicts > 1 ? 'er' : ''}`", "${s.conflicts} ${s.conflicts > 1 ? 'konflikter' : 'konflikt'}`"),
]
for a, b in R:
    assert s.count(a) == 1, a
    s = s.replace(a, b)
io.open(p, 'w', encoding='utf-8', newline='').write(s)
print('ok')
