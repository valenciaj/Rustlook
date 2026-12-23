; SPDX-License-Identifier: GPL-3.0-or-later
; Windows installer (NSIS). Built by scripts/windows-installer.sh, which passes VERSION, SOURCE
; (the folder of scripts/windows-bundle.sh) and OUTPUT.
;
; It installs for the current user only, so it does not ask for administrator rights.
; The user's mail and settings live elsewhere and are never touched.

Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustlook"

Name "Rustlook"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Rustlook"
BrandingText "Rustlook ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Rustlook"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "Rustlook installer"
VIAddVersionKey "LegalCopyright" "Rustlook Project, GPL-3.0-or-later"

!define MUI_ICON "rustlook.ico"
!define MUI_UNICON "rustlook.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\bin\rustlook.exe"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; The first one is used when Windows is in another language.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

LangString RUNNING ${LANG_ENGLISH} "Rustlook is open. Close it and try again."
LangString RUNNING ${LANG_SPANISH} "Rustlook está abierto. Ciérralo y vuelve a intentarlo."

; Windows does not let a running program be replaced.
!macro WAIT_UNTIL_CLOSED
    retry:
    IfFileExists "$INSTDIR\bin\rustlook.exe" 0 closed
    ClearErrors
    FileOpen $0 "$INSTDIR\bin\rustlook.exe" a
    IfErrors 0 close_file
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(RUNNING)" /SD IDCANCEL IDRETRY retry
    SetErrorLevel 2
    Quit
    close_file:
    FileClose $0
    closed:
!macroend

; Only what the installer put there, not the whole folder.
!macro REMOVE_FILES
    RMDir /r "$INSTDIR\bin"
    RMDir /r "$INSTDIR\lib"
    RMDir /r "$INSTDIR\share"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\README.md"
    Delete "$INSTDIR\README.ES.md"
!macroend

Section
    !insertmacro WAIT_UNTIL_CLOSED
    ; An update must not leave libraries of the previous version behind.
    !insertmacro REMOVE_FILES
    SetOutPath "$INSTDIR"
    File /r "${SOURCE}\*.*"
    WriteUninstaller "$INSTDIR\uninstall.exe"

    ; Shortcuts start in the current output folder.
    SetOutPath "$INSTDIR\bin"
    CreateShortcut "$SMPROGRAMS\Rustlook.lnk" "$INSTDIR\bin\rustlook.exe"

    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Rustlook"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\bin\rustlook.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Rustlook Project"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/valenciaj/Rustlook"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    SectionGetSize 0 $0
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
    !insertmacro WAIT_UNTIL_CLOSED
    SetOutPath "$TEMP"
    !insertmacro REMOVE_FILES
    Delete "$SMPROGRAMS\Rustlook.lnk"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
