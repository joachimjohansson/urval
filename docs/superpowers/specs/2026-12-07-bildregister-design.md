# Bildregistret: design

Status: godkänd 2026-12-07. Etapp 1 byggd 2026-12-08, med inställningarna flyttade dit från etapp 3.

## Syfte

En samlad, sökbar översikt över alla bilder, också när disken med originalen inte är inkopplad. Registret
bevarar det arbete som lagts ned på metadata: det ska överleva avinstallation, rensad programdata och
flyttade mappar, och gå att läsa utan Urval.

## Mål

- Sök i all metadata över alla mappar på ett ställe.
- Skärmstora förhandsvisningar (samma storlek som i storbilden, 2560 px långsida) med länk till originalet,
  i första hand råfilen.
- En kopia i molnet.
- Inget inskrivet försvinner för att en fil eller disk gör det.

## Inte mål

- Registret säkerhetskopierar inte originalen. Fullstora kopior har valts bort.
- Ingen redigering i registret. Metadata ändras i mappen, som i dag, och registret följer efter.
- Ingen egen molntjänst, webbsida eller inloggning.

## Vägar som övervägdes

1. Lokalt register, kopia i en valfri synkmapp (OneDrive, Dropbox). Ingen server, inget konto utöver det
   man redan har. **Vald.**
2. Egen molntjänst. Går att söka i var man än är, men kräver inloggning, kostar per månad och gör Urval
   ansvarigt för personuppgifter på en server om programmet blir offentligt. Kan byggas senare på samma data.
3. Annat program som översikt (till exempel digiKam). Inget att bygga, men Urvals egna uppgifter (Vald,
   skärpa) följer inte med.

## Hur det hänger ihop

- **Filerna är facit.** XMP-filer och inbäddad metadata gäller medan originalen finns. Registret är ett index
  över dem och en kopia av det som inte ryms i dem.
- **Registrets plats** är en mapp utanför programdata, `%USERPROFILE%\Urval-register`, med den levande
  databasen (SQLite). Avinstallationen rör den inte.
- **Molnkopian** är en mapp som användaren väljer. Dit skrivs förhandsvisningarna (filer som aldrig ändras),
  en ögonblicksbild av databasen (`VACUUM INTO` till en temporär fil och sedan namnbyte) och samma uppgifter
  som textfil, en JSON-rad per bild. En levande SQLite-databas läggs aldrig i en synkad mapp.
- **Vad som kommer med:** mappar som användaren pekar ut, med undermappar, och varje mapp som öppnas i Urval.
  Bilder och video.
- **Vad som läses:** katalogen `.urval` om den finns, annars XMP-filen, annars metadata inbäddad i filen (det
  sista läser Urval inte i dag).
- **Vad som sparas per bild:** alla textfält, personnamn, betyg, färg, Vald/Avvisad, GPS, tid, kamera,
  filtyp, storlek och alla platser där filen finns.

## Länkar och identitet

En känd plats (volymens serienummer och sökvägen inom volymen) är alltid samma bild, så ett byte av
enhetsbokstav eller inbäddad metadata bryter inget. På en ny plats känns bilden igen på tagningstid, kamerans
serienummer och ursprungligt filnamn, inte på innehåll. Saknas tid eller serienummer blir det hellre två
poster än att två olika bilder slås ihop. En fil som inte hittas markeras som saknad; posten och
förhandsvisningen tas aldrig bort av sig själva.

En äldre kopia av en mapp kan bara fylla i tomma fält. Skrivs en text över sparas den gamla i en historik.
Molnkopian sparas daterad och per dator, de 30 senaste, så att ett fel inte skriver över den enda kopian.

Klick på en träff öppnar originalet i Urval (eller visar det i Utforskaren). Är disken inte inkopplad syns
förhandsvisningen och diskens namn.

## Ansikten och personuppgifter

- Personnamn är vanlig metadata och följer med registret och molnkopian.
- Ansiktsavtryck och urklipp är biometriska uppgifter. De flyttas från programdata till registrets lokala
  mapp, skrivs aldrig till molnkopian och finns bara i ansiktsbygget (`faces`), som egen kod som går att ta bort.
- Att ta bort en person eller all ansiktsdata fungerar som i dag.

## Inställningar

Kodersättningar, profiler, vattenmärke och mottagare kopieras till registret så att de överlever en
avinstallation. Lösenord ligger kvar i Windows autentiseringshanterare och kopieras inte.

## Etapper

1. Registret, inläsningen och molnkopian av metadata. Skyddar arbetet.
2. Förhandsvisningar och en sökvy i Urval med länkar till originalen.
3. Flytt av ansiktsdata och kopiering av inställningar.

## Lämnat till byggaren

Tabellernas utformning, hur ofta ögonblicksbilden skrivs, förhandsvisningarnas mappindelning och hur
inläsningen köas (bakgrundsprioritet, så att visningen inte blir långsammare).

## Att kontrollera innan bygget

- Hur ofta bilder saknar kamerans serienummer eller tagningstid, och vad som då skiljer dem åt.
- Hur lång tid inläsningen tar för stora mappar med förlustiga DNG (omkring en sekund per bild i dag).
