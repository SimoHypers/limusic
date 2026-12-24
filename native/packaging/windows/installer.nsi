; Limusic's Windows setup (native/DECISIONS.md D87): installs for the current user only, so
; no admin prompt, into %LOCALAPPDATA%\Programs\Limusic Native, with a Start menu entry and an
; uninstaller. Built on Linux by native.yml's windows-setup job:
;
;   makensis -DVERSION=<version> -DSRC=<the build's folder> -DICON=<icon.ico> -DOUT=<setup.exe> installer.nsi
;
; The app updates itself by running the next setup with /S /UPDATE and quitting (native/src/update.rs):
; the setup waits until the app has exited, installs over it, and starts it again.
;
; It never touches the profile, which the classic Limusic app shares, nor the classic app itself: this
; app uninstalls that one once it has proved it runs (native/src/takeover.rs, D140).

Unicode true
ManifestDPIAware true
RequestExecutionLevel user
SetCompressor /SOLID lzma

; What users read. The folder, the exe and the uninstall key keep the alphas' names, so a setup
; finds and updates a copy installed before the rename (D121). The Start menu entry has the classic
; app's file name (limusic.lnk, Windows ignores case), so it replaces that one and a pinned tile
; stays (D141).
!define NAME "Limusic"
!define DIR "Limusic Native"
!define EXE "limusic-native.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\LimusicNative"
!define LINK_KEY "Software\Classes\limusic"

Name "${NAME}"
OutFile "${OUT}"
BrandingText "${NAME} ${VERSION}"
InstallDir "$LOCALAPPDATA\Programs\${DIR}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Update

; The running app's exe cannot be opened for writing. An update starts the setup just before the
; app quits, so a silent run waits up to 30 s for it; run by hand with the app open, it asks.
!macro WAIT_FOR_APP un
Function ${un}WaitForApp
  StrCpy $R0 0
  loop:
    IfFileExists "$INSTDIR\${EXE}" 0 free
    ClearErrors
    FileOpen $R1 "$INSTDIR\${EXE}" a
    IfErrors busy
    FileClose $R1
    Goto free
  busy:
    IfSilent wait
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Close ${NAME}, then press Retry." IDRETRY loop
    Quit
  wait:
    IntOp $R0 $R0 + 1
    ; Still running: leave everything as it was.
    IntCmp $R0 60 0 +3 0
      SetErrorLevel 2
      Quit
    Sleep 500
    Goto loop
  free:
FunctionEnd
!macroend
!insertmacro WAIT_FOR_APP ""
!insertmacro WAIT_FOR_APP "un."

; `limusic://`, which a Listen Together invite's page opens: the same key the classic setup writes. The
; classic uninstaller deletes it only while it names the classic exe, so the takeover leaves ours.
!macro OPEN_LINKS_WITH exe
  WriteRegStr HKCU "${LINK_KEY}" "" "URL:${NAME}"
  WriteRegStr HKCU "${LINK_KEY}" "URL Protocol" ""
  WriteRegStr HKCU "${LINK_KEY}\DefaultIcon" "" '"${exe}",0'
  WriteRegStr HKCU "${LINK_KEY}\shell\open\command" "" '"${exe}" "%1"'
!macroend

Function .onInit
  StrCpy $Update 0
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/UPDATE" $R1
  ${IfNot} ${Errors}
    StrCpy $Update 1
  ${EndIf}
FunctionEnd

; Every file of the build, here and in the uninstaller below: a new one goes in both lists.
Section
  Call WaitForApp
  SetOutPath "$INSTDIR"
  File "${SRC}\limusic-native.exe"
  File "${SRC}\limusic-login.exe"
  File "${SRC}\libmpv-2.dll"
  ; Both exes need the Visual C++ runtime, which a clean Windows lacks: app-local, as Microsoft allows.
  ; The msvcp140 two are for karaoke's ONNX Runtime (crates/karaoke/src/runtime.rs).
  File "${SRC}\vcruntime140.dll"
  File "${SRC}\vcruntime140_1.dll"
  File "${SRC}\msvcp140.dll"
  File "${SRC}\msvcp140_1.dll"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE}"
  ; The alphas' and betas' entries, which pointed at the same exe.
  Delete "$SMPROGRAMS\${DIR}.lnk"
  Delete "$SMPROGRAMS\Limusic Beta.lnk"
  !insertmacro OPEN_LINKS_WITH "$INSTDIR\${EXE}"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Limusic"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "https://github.com/SimoHypers/limusic"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" $0

  ${If} $Update == 1
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
SectionEnd

Section "Uninstall"
  Call un.WaitForApp
  Delete "$INSTDIR\limusic-native.exe"
  Delete "$INSTDIR\limusic-login.exe"
  Delete "$INSTDIR\libmpv-2.dll"
  Delete "$INSTDIR\vcruntime140.dll"
  Delete "$INSTDIR\vcruntime140_1.dll"
  Delete "$INSTDIR\msvcp140.dll"
  Delete "$INSTDIR\msvcp140_1.dll"
  Delete "$INSTDIR\uninstall.exe"
  ; Only when empty: never a folder the user put something in.
  RMDir "$INSTDIR"
  ; A classic app still here (Back to the classic app) gets its Start menu entry back, ours has its
  ; name, and the links. Its uninstall entry names the exe in quotes. Links that another program has
  ; taken since stay with it.
  ReadRegStr $1 HKCU "${LINK_KEY}\shell\open\command" ""
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\limusic" "DisplayIcon"
  StrCpy $0 $0 -1 1
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0"
    CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$0"
    ${If} $1 == '"$INSTDIR\${EXE}" "%1"'
      !insertmacro OPEN_LINKS_WITH "$0"
    ${EndIf}
  ${Else}
    Delete "$SMPROGRAMS\${NAME}.lnk"
    ${If} $1 == '"$INSTDIR\${EXE}" "%1"'
      DeleteRegKey HKCU "${LINK_KEY}"
    ${EndIf}
  ${EndIf}
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
