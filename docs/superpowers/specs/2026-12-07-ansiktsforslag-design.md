# Ansiktsförslag i Urval

Datum: 2026-12-07. Status: godkänd 2026-12-07, ändrad och åter godkänd samma dag efter dataskyddsgenomgång.

## Varför

Du vill senare kunna plocka fram bilder på en viss person, från en plats eller ett tillfälle. Själva registret får gärna vara ett annat program, men uppgifterna ska in i bilderna så nära efter fotograferingen som möjligt, alltså i Urval.

## Mål

- Namnge en person en gång och få namnet på alla bilder i jobbet där hen syns.
- Skriva namn, ansiktets plats i bilden och tillfälle i filernas metadata i standardfält, så att andra program kan bygga registret.
- Allt körs lokalt. Inga bilder eller ansiktsdata lämnar datorn.

## Inte mål

- Inget sökbart register över alla jobb och diskar i Urval.
- Ingen helautomatisk märkning. Urval föreslår, du bekräftar. Inget namn skrivs utan att du sagt ja.
- Ingen bedömning av ålder, kön, uttryck eller slutna ögon.

Detta misslyckas om fel namn hamnar i filer utan att du märkt det, eller om bläddringen blir långsammare.

## För vem, och två byggen

Funktionen är för eget bruk: att ordna, indexera och sortera det egna bildbiblioteket. Appen kan senare spridas till andra, så funktionen ska kunna tas bort helt, inte bara döljas.

- All ansiktskod ligger för sig (`core/src/faces/`, `app/faces/faces.js`) bakom Cargo-flaggan `faces`, som är **avstängd** om inget annat anges. Övrig kod anropar den på så få ställen som möjligt.
- **Offentliga releaser** byggs utan flaggan: ingen ansiktskod i programfilen, inga modeller, inget i gränssnittet, inga ansiktsdata skapas.
- **Eget bygge** byggs med flaggan, sparas bara lokalt och laddas aldrig upp. Det söker inte efter uppdateringar, eftersom den offentliga versionen annars skulle ersätta det och funktionen försvinna.
- Källkoden för funktionen syns i det offentliga repot. Att ta bort den är att radera de två platserna ovan och flaggan.
- Fältet Tillfälle och namnfältet är vanlig metadata och finns i båda byggena.

## Sätt att bygga det

| Väg | Innebär | Nackdel |
|---|---|---|
| A. Utan ansiktsanalys | Fält för tillfälle och snabb namngivning på markerade bilder | Du letar själv upp vem som är var |
| **B. Ansiktsförslag (vald)** | A, plus att Urval hittar ansikten, grupperar lika och låter dig namnge gruppen | Större bygge, felgrupper måste kunna rättas, biometriska data |
| C. Hela registret i Urval | B, plus sökning över alla jobb | I praktiken ett nytt program |

Du valde B den 2026-12-07.

## Så fungerar det

1. I det egna bygget slår du på **Ansikten** för ett jobb (avstängt från början, som skärpebedömningen).
2. Urval går igenom bilderna i bakgrunden med lägsta prioritet. RAW och JPEG från samma tagning analyseras en gång.
3. Du öppnar **Personer i jobbet**:

```text
[ansikte] 42 bilder   Namn: ________      [Visa bilderna]
[ansikte] 17 bilder   Namn: Anna Berg ?   [Ja] [Nej]
[ansikte]  3 bilder   [Hoppa över]
```

4. När du namnger en grupp skrivs namnet och ansiktsrutan in i gruppens bilder.
5. **Visa bilderna** filtrerar rutnätet till gruppen. Där kan du ta bort en felaktig träff eller flytta den till en annan person. Två grupper kan slås ihop.

Slår du på **Känn igen personer mellan jobb** (avstängt från början) föreslås en person som du namngett tidigare med frågetecken tills du svarat.

**Ändrat 2026-12-08:** igenkänningen mellan jobb och automatisk analys är ett och samma val, som Urval frågar om en gång. Är det på analyseras varje mapp som öppnas, utom mappar där funktionen stängts av och filer som bara finns i molnet. Minnet har ingen egen fil: det läses ur de namngivna ansiktena i mapparnas ansiktsfiler, så att det inte kan bli inaktuellt. **Glöm person** raderar avtrycken i alla mappar.

**Ändrat 2026-12-08:** i dialogen markerar klick ett ansikte, Ctrl-klick enskilda och Skift-klick en serie. **Hoppa över** heter **Dölj gruppen**, gäller hela gruppen, visas inte medan ansikten i den är markerade och går att ångra. Namnfälten ger förslag ur den öppna mappen och registret.

**Ändrat 2026-12-08:** ansikten som inte kommer med i någon grupp (en onamngiven grupp kräver tre) visas under **Övriga ansikten**, där de kan markeras och namnges. Förut syntes de inte alls.

**Ändrat 2026-12-08:** filnamnet visas när man håller musen över ett ansikte. TIFF-filer utan ansikten analyseras om en gång, eftersom vissa inte gick att avkoda före 0.4.58.

Tillfälle blir ett vanligt textfält bland nyhetsfälten, och kan fyllas i för många bilder på en gång. Plats finns redan (platsfält och GPS med ortnamn).

## Vad som skrivs i filerna

| Uppgift | Fält |
|---|---|
| Namn | `XMP-iptcExt:PersonInImage` (finns redan i Urval) |
| Ansiktets plats | `XMP-mwg-rs:RegionInfo` (nytt) |
| Tillfälle | `XMP-iptcExt:Event` (nytt) |

Samma regler som för övrig metadata: sidecar för RAW, även inbäddat i JPEG, HEIC, TIFF och DNG, och original-RAW ändras aldrig. Ansiktsrutor som ett annat program redan skrivit bevaras. Vid export följer namnen med; ansiktsrutorna utelämnas när bilden beskärs. Exporter för sociala medier tar bort all metadata, som i dag.

Ansiktsavtrycken (talserierna som jämförs) skrivs aldrig i bildfiler.

## Var uppgifterna sparas och hur de raderas

- Aldrig i jobbmappen, så att avtryck inte följer med säkerhetskopior, molnsynk eller mappar du lämnar ifrån dig.
- Per jobb, en egen fil i `%LOCALAPPDATA%\Urval\faces\`: rutor, avtryck och bekräftade namn.
- Mellan jobb (bara om påslaget), en fil i samma mapp: namn och några avtryck per namngiven person.
- Radering tar bort hela filen respektive skriver över borttagna rader (`secure_delete`), så att avtryck inte ligger kvar i databasen.
- Inställningar får **Glöm person** och **Radera alla ansiktsdata**. Det som redan står i bildfilerna rörs inte av det.

Ansiktsavtryck är biometriska uppgifter. GDPR undantar rent privat bruk, men inte uppdrag åt kunder, även om bilderna ligger i det egna biblioteket. Innan funktionen sprids till andra behöver en jurist bedöma den, särskilt igenkänningen mellan jobb mot AI-förordningen.

## Teknik (mitt val)

- Hitta ansikten: YuNet (MIT). Jämföra: SFace (Apache 2.0). Licenserna kontrollerade 2026-12-07 på sidorna för opencv_zoo.
- Körs i Rust. Först provas `tract` (ren Rust, inga extra DLL-filer). Klarar den inte modellerna används ONNX Runtime.
- Analysen görs på förhandsvisningen (2560 px). Mycket små ansikten, till exempel i publik, hoppas över.

## Ordning

1. **Prov:** kör båda modellerna på ett av dina riktiga jobb och mät hur bra grupperna blir och hur lång tid det tar. Är grupperna för dåliga stannar vi här och väljer bättre modell eller väg A.
2. Fältet Tillfälle. Kan släppas för sig.
3. Flaggan `faces` och de två byggena, sedan hitta, gruppera och namnge inom ett jobb; namnen skrivs i `PersonInImage`.
4. Ansiktsrutor i XMP. Testas mot Lightroom och digiKam, särskilt med roterade bilder.
5. Igenkänning mellan jobb och radering av ansiktsdata.

## Lämnat till byggandet

Tabellernas utformning, tröskelvärdet för "samma person" (kalibreras i provet), grupperingsmetod och minsta ansiktsstorlek.

## Mina antaganden att kontrollera

- Namnen läggs inte också bland nyckelorden. Det görs bara om provet med Lightroom visar att det behövs.
- Igenkänning mellan jobb ingår.
- Video analyseras inte.

## Provresultat 2026-12-07

Ett jobb: 1738 DNG-bilder, 3101 ansikten. Modellerna körs i `tract`.

- Tid: analys 0,11 s per bild, avkodning av DNG 0,99 s per bild (cirka en halvtimme för jobbet).
- Utan sortering blandade suddiga ansikten och profiler ihop flera grupper. Det räcker inte.
- Som fungerade: grupper bildas bara av säkra ansikten (SFace-avtryckets längd före normalisering ≥ 9, och näsan mellan 0,15 och 0,85 på linjen mellan ögonen), tröskel 0,363. Osäkra ansikten läggs till en grupp med minst 5 säkra om likheten är ≥ 0,45.
- Utfall: 45 grupper med 1955 ansikten; 1146 ansikten utanför (osäkra eller sällsynta personer). De två personer som syns mest hamnade i var sin grupp (410 och 295 ansikten).
- Svagast för små barn: enstaka grupper blandar dem, och i en av de fyra största var uppskattningsvis 1 av 16 fel.
- Felandelen är bedömd med ögat på stickprov, inte uppmätt mot facit.

Sorteringen gjordes i ett engångsskript utanför repot; provprogrammet skriver `ansikten.tsv` men inte längden.
