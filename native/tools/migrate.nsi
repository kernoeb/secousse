; The last update of the Tauri app on Windows: it puts the native app in its
; place. The Tauri updater runs it with no window as the old app quits.
; makensis -DSETUP=<native installer> -DOUT=<file> migrate.nsi
Unicode true
Name "Secousse"
OutFile "${OUT}"
RequestExecutionLevel user
SilentInstall silent
SetCompress off ; the installer inside already is
!include LogicLib.nsh
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall"
Var old
Var new

; The folder an app gave the list of installed apps, without its quotes.
!macro Folder out app
  ReadRegStr ${out} HKCU "${UNINSTALL}\${app}" "InstallLocation"
  StrCpy $R0 ${out} 1
  ${If} $R0 == '"'
    StrCpy ${out} ${out} -1 1
  ${EndIf}
  StrCpy $R0 ${out} 1 -1
  ${If} $R0 == "\"
    StrCpy ${out} ${out} -1
  ${EndIf}
!macroend

Section
  !insertmacro Folder $old "Secousse"
  ${If} $old == ""
    StrCpy $old "$LOCALAPPDATA\Secousse"
  ${EndIf}
  ; Windows opens a program for writing only once it has quit.
  ${If} ${FileExists} "$old\Secousse.exe"
    StrCpy $1 0
    ${Do}
      ClearErrors
      FileOpen $0 "$old\Secousse.exe" a
      ${IfNot} ${Errors}
        FileClose $0
        ${ExitDo}
      ${EndIf}
      IntOp $1 $1 + 1
      ${If} $1 > 120
        SetErrorLevel 2
        Quit
      ${EndIf}
      Sleep 500
    ${Loop}
  ${EndIf}

  ; A native app installed by hand keeps itself up to date.
  !insertmacro Folder $new "com.kernoeb.secousse_is1"
  ${If} $new == ""
  ${OrIfNot} ${FileExists} "$new\Secousse.exe"
    InitPluginsDir
    File "/oname=$PLUGINSDIR\setup.exe" "${SETUP}"
    ClearErrors
    ExecWait '"$PLUGINSDIR\setup.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART' $0
    !insertmacro Folder $new "com.kernoeb.secousse_is1"
    ${If} ${Errors}
    ${OrIf} $0 <> 0
    ${OrIf} $new == ""
    ${OrIfNot} ${FileExists} "$new\Secousse.exe"
      ; The Tauri app stays, and tries again at its next start.
      SetErrorLevel 3
      Quit
    ${EndIf}
  ${EndIf}

  ; Before the old uninstaller, which deletes the shortcuts that open it.
  ExecWait '"$new\Secousse.exe" --fix-pin "$old\Secousse.exe"'
  ${If} ${FileExists} "$DESKTOP\Secousse.lnk"
    SetOutPath "$new" ; the folder the shortcut starts in
    CreateShortcut "$DESKTOP\Secousse.lnk" "$new\Secousse.exe"
  ${EndIf}

  ${If} ${FileExists} "$old\uninstall.exe"
    ; `_?=` makes it wait, and then it cannot delete itself.
    SetOutPath "$TEMP"
    ExecWait '"$old\uninstall.exe" /S _?=$old'
    Delete "$old\uninstall.exe"
    RMDir "$old"
  ${EndIf}
SectionEnd
