; The installer for Windows: for the person who starts it, so it asks for no administrator.
; (build.sh beside this starts it: with the version, the folder with what goes in, and where to put it)
; Started by Photos itself for an update: /S /UPDATE waits until Photos is closed, and opens it again.
; (The compressor is zlib: its licence and NSIS' own are compatible with the GPL.)
Unicode true
SetCompressor /SOLID zlib
!include MUI2.nsh
!include FileFunc.nsh
!include TextFunc.nsh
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
; what Photos put into its folder, a name on each line (build.sh writes it): only those are ever deleted there
!define LIST "drivedeck-photos-files.txt"
!define GONE "Software\Microsoft\Windows\CurrentVersion\Uninstall\DriveDeckPhotos"
!define OPEN "Software\Classes\Applications\${EXE}"
; in Photos' folder, while it's installed: the new files are unpacked in "new" first, and the ones from before wait in "old"
!define BOTH "drivedeck-photos-update"
; 1 from when Photos is closed and something is done in its folder
Var TRIED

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

!macro TAKE_FOLDER un folder
  StrCpy $R8 "${folder}"
  Call ${un}IsLink
  ${If} $R9 = 0
    RMDir $R8
  ${EndIf}
!macroend
; $R9 is 1 when the folder $R8 is a link to another place: what's behind it isn't Photos'. (Windows marks those, and folders
; that OneDrive looks after, too, which have a number of their own)
!macro IS_LINK un
Function ${un}IsLink
  StrCpy $R9 0
  ; (a WIN32_FIND_DATAW: the marks are at its start, and the number behind them at 36)
  System::Alloc 592
  Pop $R5
  System::Call 'kernel32::FindFirstFileW(w R8, p R5) p.R6'
  ${If} $R6 <> -1
    System::Call 'kernel32::FindClose(p R6)'
    System::Call '*$R5(i .R3)'
    IntOp $R4 $R5 + 36
    System::Call '*$R4(i .R4)'
    IntOp $R3 $R3 & 0x400
    IntOp $R4 $R4 & 0xFFFF0FFF
    ${If} $R3 <> 0
    ${AndIf} $R4 <> 0x9000001A
      StrCpy $R9 1
    ${EndIf}
  ${EndIf}
  System::Free $R5
FunctionEnd
!macroend
!insertmacro IS_LINK ""
!insertmacro IS_LINK "un."

; Deletes what Photos put into its folder, one file after the other, and its folders when nothing else is in them.
Function un.TakeAway
  ClearErrors
  FileOpen $R0 "$INSTDIR\${LIST}" r
  ${IfNot} ${Errors}
    ${Do}
      ClearErrors
      FileRead $R0 $R1
      ${If} ${Errors}
        ${Break}
      ${EndIf}
      ${TrimNewLines} $R1 $R1
      ${If} $R1 != ""
        ${GetParent} "$INSTDIR\$R1" $R8
        StrCpy $R9 0
        ${If} $R8 != $INSTDIR
          Call un.IsLink
        ${EndIf}
        ${If} $R9 = 0
          Delete "$INSTDIR\$R1"
        ${EndIf}
        ; (from an update that was cut off)
        Delete "$INSTDIR\${BOTH}\new\$R1"
        Delete "$INSTDIR\${BOTH}\old\$R1"
      ${EndIf}
    ${Loop}
    FileClose $R0
  ${EndIf}
  !insertmacro TAKE_FOLDER "un." "$INSTDIR\lib"
  !insertmacro TAKE_FOLDER "un." "$INSTDIR\licences"
  Delete "$INSTDIR\${BOTH}\new\${LIST}"
  RMDir "$INSTDIR\${BOTH}\new\lib"
  RMDir "$INSTDIR\${BOTH}\new\licences"
  RMDir "$INSTDIR\${BOTH}\new"
  RMDir "$INSTDIR\${BOTH}\old\lib"
  RMDir "$INSTDIR\${BOTH}\old\licences"
  RMDir "$INSTDIR\${BOTH}\old"
  RMDir "$INSTDIR\${BOTH}"
FunctionEnd

; Goes through the list $R0 and does this with each name on it, which is in $R1.
!macro EACH do
  ClearErrors
  FileOpen $R7 $R0 r
  ${DoUntil} ${Errors}
    ClearErrors
    FileRead $R7 $R1
    ${If} ${Errors}
      ${Break}
    ${EndIf}
    ${TrimNewLines} $R1 $R1
    ${If} $R1 != ""
      !insertmacro ${do}
    ${EndIf}
    ClearErrors
  ${Loop}
  FileClose $R7
!macroend
; Moves what's on the list $R0 from $R2 to $R3, as far as it's there. $R9 is 1 when something couldn't be moved.
!macro MOVE_ONE
  ${If} ${FileExists} "$R2\$R1"
    ${GetParent} "$R3\$R1" $R8
    CreateDirectory $R8
    ClearErrors
    Rename "$R2\$R1" "$R3\$R1"
    ${If} ${Errors}
      StrCpy $R9 1
    ${EndIf}
  ${EndIf}
!macroend
Function Move
  StrCpy $R9 0
  !insertmacro EACH MOVE_ONE
FunctionEnd
; The same the other way, for what came from there: what's still in $R3 never left it.
!macro BACK_ONE
  ${IfNot} ${FileExists} "$R3\$R1"
  ${AndIf} ${FileExists} "$R2\$R1"
    Rename "$R2\$R1" "$R3\$R1"
  ${EndIf}
!macroend
Function MoveBack
  !insertmacro EACH BACK_ONE
FunctionEnd
; Deletes what's on the list $R0 in $R2, one file after the other, and the folders when nothing else is in them.
!macro CLEAR_ONE
  Delete "$R2\$R1"
!macroend
Function Clear
  !insertmacro EACH CLEAR_ONE
  RMDir "$R2\lib"
  RMDir "$R2\licences"
  RMDir $R2
  RMDir "$INSTDIR\${BOTH}"
FunctionEnd
; $R9 is 1 when something on the list $R0 isn't in $R2.
!macro MISS_ONE
  ${IfNot} ${FileExists} "$R2\$R1"
    StrCpy $R9 1
  ${EndIf}
!macroend
Function Misses
  StrCpy $R9 0
  !insertmacro EACH MISS_ONE
FunctionEnd

; Photos gets a folder of its own: one that's empty, new, or its own already. In any other it makes one, as "Browse" does.
Function OwnFolder
  StrCpy $R2 $INSTDIR
  StrCpy $R0 1
  ${Do}
    ${If} ${FileExists} "$INSTDIR\${LIST}"
    ${OrIfNot} ${FileExists} $INSTDIR
      ${Break}
    ${EndIf}
    ${DirState} $INSTDIR $R1
    ${If} $R1 = 0
      ${Break}
    ${EndIf}
    StrCpy $INSTDIR "$R2\${APP}"
    ${If} $R0 > 1
      StrCpy $INSTDIR "$R2\${APP} $R0"
    ${EndIf}
    IntOp $R0 $R0 + 1
  ${Loop}
FunctionEnd

; Moves $R1 in Photos' folder out of the way, for somebody's own file with the name of one of Photos'.
Function SetAside
  StrCpy $R3 "$INSTDIR\$R1.yours"
  StrCpy $R4 2
  ${While} ${FileExists} $R3
    StrCpy $R3 "$INSTDIR\$R1.yours-$R4"
    IntOp $R4 $R4 + 1
  ${EndWhile}
  ClearErrors
  Rename "$INSTDIR\$R1" $R3
  ${If} ${Errors}
    SetErrorLevel 4
    Abort
  ${EndIf}
FunctionEnd

!macro KEEP_FOLDER folder
  StrCpy $R1 "${folder}"
  StrCpy $R8 "$INSTDIR\${folder}"
  Call IsLink
  ${If} $R9 = 1
    Call SetAside
  ${EndIf}
!macroend
; What's there with a name that Photos is about to write, and that it didn't put there itself, is somebody's own.
Function KeepTheirs
  !insertmacro KEEP_FOLDER "lib"
  !insertmacro KEEP_FOLDER "licences"
  FileOpen $R0 "$PLUGINSDIR\${LIST}" r
  ${Do}
    ClearErrors
    FileRead $R0 $R1
    ${If} ${Errors}
      ${Break}
    ${EndIf}
    ${TrimNewLines} $R1 $R1
    ${If} ${FileExists} "$INSTDIR\$R1"
      Call IsOurs
      ${If} $R9 = 0
        Call SetAside
      ${EndIf}
    ${EndIf}
  ${Loop}
  FileClose $R0
FunctionEnd

; $R9 is 1 when $R1 is on the list of what's installed.
Function IsOurs
  StrCpy $R9 0
  ClearErrors
  FileOpen $R6 "$INSTDIR\${LIST}" r
  ${IfNot} ${Errors}
    ${Do}
      ClearErrors
      FileRead $R6 $R5
      ${If} ${Errors}
        ${Break}
      ${EndIf}
      ${TrimNewLines} $R5 $R5
      ${If} $R5 == $R1
        StrCpy $R9 1
        ${Break}
      ${EndIf}
    ${Loop}
    FileClose $R6
  ${EndIf}
FunctionEnd

; All of the new version is unpacked beside the one that's there, which stays as it is until that's done: a full disk, for example, costs
; nothing but the update.
Function Unpack
  StrCpy $TRIED 1
  InitPluginsDir
  File "/oname=$PLUGINSDIR\${LIST}" "${STAGE}\${LIST}"
  ; (from one that was cut off)
  Call ClearNew
  ClearErrors
  SetOutPath "$INSTDIR\${BOTH}\new"
  File /r "${STAGE}\*"
  WriteUninstaller "$INSTDIR\${BOTH}\new\uninstall.exe"
  ${If} ${Errors}
    Call Fail
  ${EndIf}
  StrCpy $R0 "$PLUGINSDIR\${LIST}"
  StrCpy $R2 "$INSTDIR\${BOTH}\new"
  Call Misses
  ${If} $R9 = 1
    Call Fail
  ${EndIf}
  ; (a folder that a program is in can't be taken away)
  SetOutPath $INSTDIR
FunctionEnd

; The files from before go out and the new ones in, and that only gives them other names: it takes no room, and next to no time. When
; one of them can't be moved, all go back to where they were.
Function Swap
  ${If} ${FileExists} "$INSTDIR\${LIST}"
    System::Call 'kernel32::CopyFileW(w "$INSTDIR\${LIST}", w "$PLUGINSDIR\old.txt", i 0) i.r0'
    ${If} $0 = 0
      Call Fail
    ${EndIf}
    Call ClearOld
    StrCpy $R0 "$PLUGINSDIR\old.txt"
    StrCpy $R2 $INSTDIR
    StrCpy $R3 "$INSTDIR\${BOTH}\old"
    Call Move
    ${If} $R9 = 1
      Call GoBack
    ${EndIf}
  ${EndIf}
  StrCpy $R0 "$PLUGINSDIR\${LIST}"
  StrCpy $R2 "$INSTDIR\${BOTH}\new"
  StrCpy $R3 $INSTDIR
  Call Move
  ${If} $R9 = 1
    Call GoBack
  ${EndIf}
  ; (the list last: from here on it's the new version)
  System::Call 'kernel32::CopyFileW(w "$PLUGINSDIR\${LIST}", w "$INSTDIR\${LIST}", i 0) i.r0'
  ${If} $0 = 0
    Call GoBack
  ${EndIf}
  Call ClearNew
  Call ClearOld
FunctionEnd

Function ClearNew
  StrCpy $R0 "$PLUGINSDIR\${LIST}"
  StrCpy $R2 "$INSTDIR\${BOTH}\new"
  Delete "$R2\${LIST}"
  Call Clear
FunctionEnd
Function ClearOld
  StrCpy $R0 "$PLUGINSDIR\old.txt"
  StrCpy $R2 "$INSTDIR\${BOTH}\old"
  Call Clear
FunctionEnd

Function GoBack
  StrCpy $R0 "$PLUGINSDIR\${LIST}"
  StrCpy $R2 $INSTDIR
  StrCpy $R3 "$INSTDIR\${BOTH}\new"
  Call MoveBack
  StrCpy $R0 "$PLUGINSDIR\old.txt"
  StrCpy $R2 "$INSTDIR\${BOTH}\old"
  StrCpy $R3 $INSTDIR
  Call MoveBack
  ; (only when they're empty: what couldn't go back is never deleted)
  RMDir "$R2\lib"
  RMDir "$R2\licences"
  RMDir $R2
  Call Fail
FunctionEnd

Function Fail
  SetErrorLevel 5
  Abort
FunctionEnd
; NSIS comes here when it's stopped, by "Fail", by itself on a full disk, or by somebody: what was installed before is there as it was,
; and is opened again when it was Photos that asked for the update.
Function .onInstFailed
  ${If} $TRIED = 1
    SetOutPath $TEMP
    Call ClearNew
    Call OpenAgain
  ${EndIf}
FunctionEnd

Function OpenAgain
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
  ${AndIf} ${FileExists} "$INSTDIR\${EXE}"
    Exec '"$INSTDIR\${EXE}"'
  ${EndIf}
FunctionEnd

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
  Call OwnFolder
  Call WaitTillClosed
  Call Unpack
  Call KeepTheirs
  ; (what an older version had in there and this one doesn't goes, too)
  Call Swap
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
  SectionGetSize 0 $0
  WriteRegDWORD HKCU "${GONE}" "EstimatedSize" $0

  ; "Open with": it's in the list for these, and takes over none of them
  WriteRegStr HKCU "${OPEN}" "FriendlyAppName" "${APP}"
  WriteRegStr HKCU "${OPEN}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
!macro KIND ext
  WriteRegStr HKCU "${OPEN}\SupportedTypes" ".${ext}" ""
!macroend
!include "${KINDS}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  Call OpenAgain
SectionEnd

; The photos, the library and the settings stay: they aren't in this folder.
Section Uninstall
  Call un.WaitTillClosed
  Call un.TakeAway
  Delete "$INSTDIR\${LIST}"
  ; (only when it's empty: whatever else somebody put there stays)
  !insertmacro TAKE_FOLDER "un." $INSTDIR
  Delete "$SMPROGRAMS\${APP}.lnk"
  DeleteRegKey HKCU "${GONE}"
  DeleteRegKey HKCU "${OPEN}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
