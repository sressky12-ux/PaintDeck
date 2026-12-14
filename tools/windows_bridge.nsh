  ; The legacy and managed entries have the same name. Never take over another app's current/.
  StrCpy $R8 0
  ${If} ${FileExists} "$INSTDIR\.paintdeck-managed"
    FileOpen $R7 "$INSTDIR\.paintdeck-managed" r
    FileRead $R7 $R6
    FileClose $R7
    ${If} $R6 != "@CHANNEL@"
      Abort "PaintDeck: channel mismatch. Select a different folder."
    ${EndIf}
    StrCpy $R8 1
  ${Else}
    ${If} ${FileExists} "$INSTDIR\current"
    ${OrIf} ${FileExists} "$INSTDIR\current\*.*"
    ${OrIf} ${FileExists} "$INSTDIR\Update.exe"
    ${OrIf} ${FileExists} "$INSTDIR\paintdeck-packages\*.*"
      Abort "PaintDeck: this folder contains another application."
    ${EndIf}
  ${EndIf}
  ${If} ${FileExists} "$INSTDIR\.pd-stage\*.*"
  ${OrIf} ${FileExists} "$INSTDIR\.pd-previous\*.*"
    Abort "PaintDeck: an interrupted installation needs repair."
  ${EndIf}
  ${If} $R8 = 1
    !insertmacro CheckIfAppIsRunning "$INSTDIR\current\anima-app.exe" "${PRODUCTNAME}"
  ${EndIf}
  SetOutPath "$INSTDIR\.pd-stage"
  ClearErrors
  File /r "@LAYOUT@\*"
  SetOutPath "$INSTDIR"
  IfErrors pd_stage_error
  ${IfNot} ${FileExists} "$INSTDIR\.pd-stage\current\sq.version"
    Goto pd_stage_error
  ${EndIf}
  ${If} $R8 = 1
  ${AndIf} ${FileExists} "$INSTDIR\current\*.*"
    ClearErrors
    Rename "$INSTDIR\current" "$INSTDIR\.pd-previous"
    IfErrors pd_stage_error
  ${EndIf}
  ClearErrors
  Rename "$INSTDIR\.pd-stage\current" "$INSTDIR\current"
  IfErrors pd_restore
  CreateDirectory "$INSTDIR\paintdeck-packages"
  ClearErrors
  CopyFiles /SILENT /FILESONLY "$INSTDIR\.pd-stage\paintdeck-packages\*.json" "$INSTDIR\paintdeck-packages"
  CopyFiles /SILENT /FILESONLY "$INSTDIR\.pd-stage\*.*" "$INSTDIR"
  IfErrors pd_restore
  Delete "$INSTDIR\paintdeck-packages\expected"
  RMDir /r "$INSTDIR\.pd-stage"
  ${If} $R8 = 1
    RMDir /r "$INSTDIR\.pd-previous"
  ${EndIf}
  Goto pd_done
pd_restore:
  ${If} ${FileExists} "$INSTDIR\.pd-previous\*.*"
    Rename "$INSTDIR\current" "$INSTDIR\.pd-stage\current"
    Rename "$INSTDIR\.pd-previous" "$INSTDIR\current"
  ${EndIf}
pd_stage_error:
  RMDir /r "$INSTDIR\.pd-stage"
  Abort "PaintDeck: unable to switch versions. Please close PaintDeck and retry."
pd_done:
