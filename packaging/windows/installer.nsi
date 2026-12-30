; The installer for Windows: for the person who starts it, so it asks for no administrator.
; (build.sh beside this starts it: with the version, the folder with what goes in, and where to put it)
; Started by Photos itself for an update: /S /UPDATE waits until Photos is closed, and opens it again.
; (The compressor is zlib: its licence and NSIS' own are compatible with the GPL.)
Unicode true
SetCompressor /SOLID zlib
!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include x64.nsh
!include WinVer.nsh

!define APP "DriveDeck Photos"
!if "${ARCH}" == "aarch64"
  !define CHIP "ARM64"
!else
  !define CHIP "x64"
!endif
!define EXE "drivedeck-photos.exe"
!define GONE "Software\Microsoft\Windows\CurrentVersion\Uninstall\DriveDeckPhotos"
!define OPEN "Software\Classes\Applications\${EXE}"

Name "${APP}"
OutFile "${OUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${APP}"
InstallDirRegKey HKCU "${GONE}" "InstallLocation"
ManifestDPIAware true
VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "${APP}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Installs ${APP}"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_NOREBOOTSUPPORT
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
; (in the language of Windows; NSIS brings all of its own texts for these)
!insertmacro MUI_LANGUAGE English
!insertmacro MUI_LANGUAGE Czech
!insertmacro MUI_LANGUAGE German
!insertmacro MUI_LANGUAGE Spanish
!insertmacro MUI_LANGUAGE French
!insertmacro MUI_LANGUAGE Italian
!insertmacro MUI_LANGUAGE Japanese
!insertmacro MUI_LANGUAGE Korean
!insertmacro MUI_LANGUAGE Dutch
!insertmacro MUI_LANGUAGE Polish
!insertmacro MUI_LANGUAGE PortugueseBR
!insertmacro MUI_LANGUAGE Russian
!insertmacro MUI_LANGUAGE Swedish
!insertmacro MUI_LANGUAGE Turkish
!insertmacro MUI_LANGUAGE Ukrainian
!insertmacro MUI_LANGUAGE SimpChinese

LangString CLOSE_IT ${LANG_ENGLISH} "${APP} is open. Close it, then choose Retry."
LangString CLOSE_IT ${LANG_CZECH} "${APP} je spuštěn. Zavřete ho a pak zvolte Opakovat."
LangString CLOSE_IT ${LANG_GERMAN} "${APP} ist geöffnet. Schließe es und wähle dann Wiederholen."
LangString CLOSE_IT ${LANG_SPANISH} "${APP} está abierto. Ciérralo y elige Reintentar."
LangString CLOSE_IT ${LANG_FRENCH} "${APP} est ouvert. Fermez-le, puis choisissez Réessayer."
LangString CLOSE_IT ${LANG_ITALIAN} "${APP} è aperto. Chiudilo, poi scegli Riprova."
LangString CLOSE_IT ${LANG_JAPANESE} "${APP} が開いています。閉じてから「再試行」を選んでください。"
LangString CLOSE_IT ${LANG_KOREAN} "${APP}이(가) 열려 있습니다. 닫은 다음 다시 시도를 선택하세요."
LangString CLOSE_IT ${LANG_DUTCH} "${APP} is geopend. Sluit het en kies dan Opnieuw."
LangString CLOSE_IT ${LANG_POLISH} "${APP} jest otwarty. Zamknij go, a potem wybierz Ponów."
LangString CLOSE_IT ${LANG_PORTUGUESEBR} "O ${APP} está aberto. Feche-o e escolha Repetir."
LangString CLOSE_IT ${LANG_RUSSIAN} "${APP} открыт. Закройте его и выберите «Повтор»."
LangString CLOSE_IT ${LANG_SWEDISH} "${APP} är öppet. Stäng det och välj sedan Försök igen."
LangString CLOSE_IT ${LANG_TURKISH} "${APP} açık. Kapatın, sonra Yeniden Dene’yi seçin."
LangString CLOSE_IT ${LANG_UKRAINIAN} "${APP} відкрито. Закрийте його й виберіть «Повторити»."
LangString CLOSE_IT ${LANG_SIMPCHINESE} "${APP} 正在运行。请关闭它，然后选择“重试”。"
LangString TOO_OLD ${LANG_ENGLISH} "${APP} needs Windows 10 or 11, 64-bit; this file is for ${CHIP}."
LangString TOO_OLD ${LANG_CZECH} "${APP} potřebuje 64bitový systém Windows 10 nebo 11; tento soubor je pro ${CHIP}."
LangString TOO_OLD ${LANG_DUTCH} "${APP} heeft Windows 10 of 11 (64-bits) nodig; dit bestand is voor ${CHIP}."
LangString TOO_OLD ${LANG_FRENCH} "${APP} nécessite Windows 10 ou 11, 64 bits ; ce fichier est pour ${CHIP}."
LangString TOO_OLD ${LANG_GERMAN} "${APP} braucht Windows 10 oder 11 mit 64 Bit; diese Datei ist für ${CHIP}."
LangString TOO_OLD ${LANG_ITALIAN} "${APP} richiede Windows 10 o 11 a 64 bit; questo file è per ${CHIP}."
LangString TOO_OLD ${LANG_JAPANESE} "${APP} には 64 ビット版の Windows 10 または 11 が必要です。このファイルは ${CHIP} 用です。"
LangString TOO_OLD ${LANG_KOREAN} "${APP}에는 64비트 Windows 10 또는 11이 필요합니다. 이 파일은 ${CHIP}용입니다."
LangString TOO_OLD ${LANG_POLISH} "${APP} wymaga 64-bitowego systemu Windows 10 lub 11; ten plik jest dla ${CHIP}."
LangString TOO_OLD ${LANG_PORTUGUESEBR} "O ${APP} precisa do Windows 10 ou 11 de 64 bits; este arquivo é para ${CHIP}."
LangString TOO_OLD ${LANG_RUSSIAN} "Для ${APP} нужна 64-разрядная версия Windows 10 или 11; этот файл — для ${CHIP}."
LangString TOO_OLD ${LANG_SIMPCHINESE} "${APP} 需要 64 位的 Windows 10 或 11。此文件适用于 ${CHIP}。"
LangString TOO_OLD ${LANG_SPANISH} "${APP} necesita Windows 10 u 11 de 64 bits; este archivo es para ${CHIP}."
LangString TOO_OLD ${LANG_SWEDISH} "${APP} behöver Windows 10 eller 11, 64-bitars; den här filen är för ${CHIP}."
LangString TOO_OLD ${LANG_TURKISH} "${APP} için 64 bit Windows 10 veya 11 gerekir; bu dosya ${CHIP} içindir."
LangString TOO_OLD ${LANG_UKRAINIAN} "Для ${APP} потрібна 64-розрядна Windows 10 або 11; цей файл — для ${CHIP}."

; Waits until nobody uses the program file: a program that runs can't be written over. Asked, or for a minute when it's silent.
!macro WAIT un
Function ${un}WaitTillClosed
  StrCpy $1 0
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\${EXE}"
      ${Break}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\${EXE}" a
    ${IfNot} ${Errors}
      FileClose $0
      ${Break}
    ${EndIf}
    ${If} ${Silent}
      IntOp $1 $1 + 1
      ${If} $1 > 240
        SetErrorLevel 3
        Abort
      ${EndIf}
      Sleep 250
    ${Else}
      MessageBox MB_RETRYCANCEL|MB_ICONINFORMATION "$(CLOSE_IT)" IDRETRY +2
      Abort
    ${EndIf}
  ${Loop}
FunctionEnd
!macroend
!insertmacro WAIT ""
!insertmacro WAIT "un."

Function .onInit
  ; (Windows 11 on an ARM processor runs what's made for x64, too; Windows 10 there doesn't)
  StrCpy $0 0
!if "${ARCH}" == "aarch64"
  ${If} ${IsNativeARM64}
  ${AndIf} ${AtLeastWin10}
    StrCpy $0 1
  ${EndIf}
!else
  ${If} ${IsNativeAMD64}
  ${AndIf} ${AtLeastWin10}
    StrCpy $0 1
  ${EndIf}
  ${If} ${IsNativeARM64}
  ${AndIf} ${AtLeastBuild} 22000
    StrCpy $0 1
  ${EndIf}
!endif
  ${If} $0 == 0
    MessageBox MB_OK|MB_ICONSTOP "$(TOO_OLD)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
FunctionEnd

Section
  Call WaitTillClosed
  ; (what an older version had in there and this one doesn't: only the folders that are Photos' own)
  RMDir /r "$INSTDIR\lib"
  RMDir /r "$INSTDIR\licences"
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}"

  WriteRegStr HKCU "${GONE}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${GONE}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${GONE}" "DisplayIcon" "$INSTDIR\${EXE}"
  WriteRegStr HKCU "${GONE}" "Publisher" "DriveDeck Photos"
  WriteRegStr HKCU "${GONE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${GONE}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${GONE}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${GONE}" "NoModify" 1
  WriteRegDWORD HKCU "${GONE}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${GONE}" "EstimatedSize" $0

  ; "Open with": it's in the list for these, and takes over none of them
  WriteRegStr HKCU "${OPEN}" "FriendlyAppName" "${APP}"
  WriteRegStr HKCU "${OPEN}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
!macro KIND ext
  WriteRegStr HKCU "${OPEN}\SupportedTypes" ".${ext}" ""
!macroend
!include "${KINDS}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
SectionEnd

; The photos, the library and the settings stay: they aren't in this folder.
Section Uninstall
  Call un.WaitTillClosed
  RMDir /r "$INSTDIR\lib"
  RMDir /r "$INSTDIR\licences"
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY.md"
  Delete "$INSTDIR\uninstall.exe"
  ; (only when it's empty: whatever else somebody put there stays)
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP}.lnk"
  DeleteRegKey HKCU "${GONE}"
  DeleteRegKey HKCU "${OPEN}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
