; Instala só para o usuário atual: não pede senha de administrador.
; Uso: makensis -DVERSION=0.1.0 -DEXE=caminho\nexus.exe -DOUT=saida.exe packaging/nexus.nsi
; O próprio app se atualiza chamando este instalador com /S /UPDATE.
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
Name "NEXUS"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\NEXUS"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetDateSave off
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "NEXUS"
VIAddVersionKey "FileDescription" "Instalador do NEXUS"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "EliaxZen"
VIAddVersionKey "LegalCopyright" "Copyright (c) EliaxZen. GPL-3.0-or-later"
VIAddVersionKey "Comments" "https://github.com/EliaxZen/nexus"
!define UN "Software\Microsoft\Windows\CurrentVersion\Uninstall\NEXUS"
!define MUI_ICON "nexus.ico"
!define MUI_UNICON "nexus.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\nexus.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Abrir o NEXUS"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

Section
  SetOutPath "$INSTDIR"
  ; O app antigo pode levar alguns segundos para fechar.
  StrCpy $1 0
  espera:
    ClearErrors
    IfFileExists "$INSTDIR\nexus.exe" 0 livre
    Delete "$INSTDIR\nexus.exe"
    IfErrors 0 livre
    IntOp $1 $1 + 1
    IntCmp $1 40 0 +2 0
      Goto ocupado
    Sleep 500
    Goto espera
  ocupado:
    IfSilent +2
      MessageBox MB_OK|MB_ICONEXCLAMATION "Feche o NEXUS e abra o instalador de novo."
    Abort
  livre:
  File "/oname=nexus.exe" "${EXE}"
  File "/oname=LICENSE.txt" "..\LICENSE"
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\NEXUS.lnk" "$INSTDIR\nexus.exe"
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $2
  IfErrors 0 +2
    CreateShortcut "$DESKTOP\NEXUS.lnk" "$INSTDIR\nexus.exe"
  ; Links de convite: nexus://CODIGO
  WriteRegStr HKCU "Software\Classes\nexus" "" "URL:NEXUS"
  WriteRegStr HKCU "Software\Classes\nexus" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\nexus\DefaultIcon" "" "$INSTDIR\nexus.exe,0"
  WriteRegStr HKCU "Software\Classes\nexus\shell\open\command" "" '"$INSTDIR\nexus.exe" "%1"'
  WriteRegStr HKCU "${UN}" "DisplayName" "NEXUS"
  WriteRegStr HKCU "${UN}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UN}" "DisplayIcon" "$INSTDIR\nexus.exe"
  WriteRegStr HKCU "${UN}" "Publisher" "EliaxZen"
  WriteRegStr HKCU "${UN}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegDWORD HKCU "${UN}" "NoModify" 1
  WriteRegDWORD HKCU "${UN}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $3 $4 $5
  WriteRegDWORD HKCU "${UN}" "EstimatedSize" $3
SectionEnd

Function .onInstSuccess
  IfSilent 0 +2
    Exec '"$INSTDIR\nexus.exe"'
FunctionEnd

; As salas e o perfil ficam em %APPDATA%\nexus e não são apagados.
Section "Uninstall"
  Delete "$INSTDIR\nexus.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\desinstalar.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\NEXUS.lnk"
  Delete "$DESKTOP\NEXUS.lnk"
  DeleteRegKey HKCU "Software\Classes\nexus"
  DeleteRegKey HKCU "${UN}"
SectionEnd
