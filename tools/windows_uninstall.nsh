  ${If} ${FileExists} "$INSTDIR\.paintdeck-managed"
    FileOpen $R7 "$INSTDIR\.paintdeck-managed" r
    FileRead $R7 $R6
    FileClose $R7
    ${If} $R6 == "@CHANNEL@"
      !insertmacro CheckIfAppIsRunning "$INSTDIR\current\anima-app.exe" "${PRODUCTNAME}"
      Delete "$INSTDIR\anima-app.exe"
      Delete "$INSTDIR\Update.exe"
      Delete "$INSTDIR\.portable"
      Delete "$INSTDIR\.paintdeck-managed"
      RMDir /r "$INSTDIR\current"
      RMDir /r "$INSTDIR\paintdeck-packages"
    ${EndIf}
  ${EndIf}
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
