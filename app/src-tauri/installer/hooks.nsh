; Dubbelklick installerar direkt: bara en förloppsstapel, sedan startar Urval. Det görs genom att installationsprogrammet
; startar om sig självt i Tauris passiva läge, så att deras mall inte behöver kopieras.
!define MUI_CUSTOMFUNCTION_GUIINIT UrvalDirekt
Function UrvalDirekt
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/P" $R1
  ${IfNot} ${Errors}
    Return
  ${EndIf}
  StrCpy $R2 "/P /R"
  ${If} ${FileExists} "$INSTDIR\urval.exe"
    ; Går filen inte att öppna så körs Urval. Då visas det vanliga installationsprogrammet, som frågar innan det stänger.
    ClearErrors
    FileOpen $R1 "$INSTDIR\urval.exe" a
    ${If} ${Errors}
      Return
    ${EndIf}
    FileClose $R1
    ; /UPDATE: skriv över utan att avinstallera, så att genvägar och fästa ikoner ligger kvar.
    StrCpy $R2 "/P /R /UPDATE"
  ${EndIf}
  Exec '"$EXEPATH" $R2'
  Quit
FunctionEnd
