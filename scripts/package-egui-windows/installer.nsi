; The egui app's Windows setup. It takes over a Tauri current-user install:
; same folder, same uninstall key and file names, and the flags
; tauri-plugin-updater passes (/P passive, /R restart, /UPDATE, /ARGS).
; Values follow tauri-bundler 2.11.1's installer.nsi.
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include StrFunc.nsh
${StrStr}

!define PRODUCTNAME "Claudette"
!define MANUFACTURER "claudette"
!define MAINBINARY "claudette-app.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}"
!define MANUPRODUCTKEY "Software\${MANUFACTURER}\${PRODUCTNAME}"

Var Arguments
Var PassiveMode
Var UpdateMode
Var NoShortcutMode

Name "${PRODUCTNAME}"
OutFile "${OUTFILE}"
InstallDir ""
VIProductVersion "${VERSIONQUAD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" ""
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Create desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!define MUI_FINISHPAGE_RUN "$INSTDIR\${MAINBINARY}"
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Sets PassiveMode, UpdateMode and NoShortcutMode to 0 or 1.
!macro FLAG un name var
  StrCpy ${var} 0
  ClearErrors
  ${${un}GetOptions} $Arguments "${name}" $R0
  ${IfNot} ${Errors}
    StrCpy ${var} 1
  ${EndIf}
!macroend

; An app that is still shutting down keeps its file locked: wait, then stop it.
!macro REMOVE_RUNNING file
  StrCpy $R1 0
  ${Do}
    ClearErrors
    Delete "$INSTDIR\${file}"
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    IntOp $R1 $R1 + 1
    ${If} $R1 = 6
      nsExec::Exec 'taskkill /F /IM "${file}"'
      Pop $R2
    ${EndIf}
    ${If} $R1 > 20
      IfSilent +2
      MessageBox MB_OK|MB_ICONSTOP "Close ${PRODUCTNAME} and run the setup again."
      Abort "${file} is in use."
    ${EndIf}
    Sleep 500
  ${Loop}
!macroend

!insertmacro GetOptions
!insertmacro un.GetOptions

Function SkipIfPassive
  ${If} $PassiveMode = 1
    Abort
  ${EndIf}
FunctionEnd

Function .onInit
  ${GetParameters} $Arguments
  !insertmacro FLAG "" "/P" $PassiveMode
  !insertmacro FLAG "" "/UPDATE" $UpdateMode
  !insertmacro FLAG "" "/NS" $NoShortcutMode
  SetShellVarContext current
  SetRegView 64
  ; `/D=` wins, then the folder of the install being replaced.
  ${If} $INSTDIR == ""
    ReadRegStr $R0 HKCU "${UNINSTKEY}" "UninstallString"
    ${If} $R0 != ""
      ; Strip surrounding quotes when present, then the file name.
      StrCpy $0 $R0 1
      ${If} $0 == '"'
        StrCpy $R0 $R0 -1 1
      ${EndIf}
      ${GetParent} $R0 $INSTDIR
    ${EndIf}
  ${EndIf}
  ${If} $INSTDIR == ""
    StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
  ${EndIf}
FunctionEnd

Section Install
  SetOutPath $INSTDIR
  ; The old files go first, the sidecar CLI included.
  !insertmacro REMOVE_RUNNING "${MAINBINARY}"
  !insertmacro REMOVE_RUNNING "claudette.exe"
  !insertmacro REMOVE_RUNNING "claudette-voice.exe"
  ReadRegStr $R0 HKCU "${UNINSTKEY}" "MainBinaryName"
  ${If} $R0 != ""
  ${AndIf} $R0 != "${MAINBINARY}"
    Delete "$INSTDIR\$R0"
  ${EndIf}

  File "/oname=${MAINBINARY}" "${GUI}"
  File "/oname=claudette.exe" "${CLI}"
  File "/oname=claudette-voice.exe" "${VOICE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${MANUPRODUCTKEY}" "" $INSTDIR
  WriteRegStr HKCU "${UNINSTKEY}" "MainBinaryName" "${MAINBINARY}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARY}$\""
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $R0 $R1 $R2
  IntFmt $R0 "0x%08X" $R0
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" $R0

  ; An update keeps whatever shortcuts the user has.
  ${If} $UpdateMode = 0
  ${AndIf} $NoShortcutMode = 0
    CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARY}"
    ${If} $PassiveMode = 1
    ${OrIf} ${Silent}
      Call DesktopShortcut
    ${EndIf}
  ${EndIf}

  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

Function DesktopShortcut
  CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARY}"
FunctionEnd

; A passive or silent run restarts the app when asked to; the wizard has a
; checkbox instead. Everything after /ARGS goes to the app unchanged.
Function .onInstSuccess
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    ClearErrors
    ${GetOptions} $Arguments "/R" $R0
    ${IfNot} ${Errors}
      ${StrStr} $R0 $Arguments "/ARGS"
      StrCpy $R0 $R0 "" 6
      SetOutPath $INSTDIR
      Exec '"$INSTDIR\${MAINBINARY}" $R0'
    ${EndIf}
  ${EndIf}
FunctionEnd

Function un.onInit
  ${un.GetParameters} $Arguments
  !insertmacro FLAG "un." "/P" $PassiveMode
  !insertmacro FLAG "un." "/UPDATE" $UpdateMode
  SetShellVarContext current
  SetRegView 64
FunctionEnd

Section Uninstall
  !insertmacro REMOVE_RUNNING "${MAINBINARY}"
  !insertmacro REMOVE_RUNNING "claudette.exe"
  !insertmacro REMOVE_RUNNING "claudette-voice.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  ${If} $UpdateMode = 0
    Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "${MANUPRODUCTKEY}"
  DeleteRegKey /ifempty HKCU "Software\${MANUFACTURER}"
  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd
