; Registers Tantou as a capable PDF handler, so it is listed in Settings > Apps >
; Default apps and in "Open with", shows it everywhere under its Japanese name, and
; removes all of it again on uninstall. The program file, install folder and registry
; keys keep the romaji "tantou": that is how Windows search still finds the app.
; Saved as UTF-8 with a byte order mark, so NSIS reads the kanji as kanji.

!define TANTOU_DISPLAY_NAME "短刀"

; The installer names its shortcuts after the product (Tantou.lnk); show them as 短刀.
!macro TantouRenameShortcut FOLDER
  ${If} ${FileExists} "${FOLDER}\${PRODUCTNAME}.lnk"
    Delete "${FOLDER}\${TANTOU_DISPLAY_NAME}.lnk"
    Rename "${FOLDER}\${PRODUCTNAME}.lnk" "${FOLDER}\${TANTOU_DISPLAY_NAME}.lnk"
  ${EndIf}
!macroend

!macro TantouRemoveShortcut FOLDER
  ${If} ${FileExists} "${FOLDER}\${TANTOU_DISPLAY_NAME}.lnk"
    !insertmacro UnpinShortcut "${FOLDER}\${TANTOU_DISPLAY_NAME}.lnk"
    Delete "${FOLDER}\${TANTOU_DISPLAY_NAME}.lnk"
  ${EndIf}
!macroend

; The finish page's "Create desktop shortcut" box makes Tantou.lnk after the install
; hooks have run, so its action is wrapped to rename that shortcut too. The function
; lives in this hook because PRODUCTNAME is only defined after this file is included.
!macro NSIS_HOOK_PREFINISHPAGE
  !undef MUI_FINISHPAGE_SHOWREADME_FUNCTION
  !define MUI_FINISHPAGE_SHOWREADME_FUNCTION TantouCreateDesktopShortcut
  Function TantouCreateDesktopShortcut
    Call CreateOrUpdateDesktopShortcut
    !insertmacro TantouRenameShortcut "$DESKTOP"
  FunctionEnd
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "Software\Tantou\Capabilities" "ApplicationName" "${TANTOU_DISPLAY_NAME}"
  WriteRegStr SHCTX "Software\Tantou\Capabilities" "ApplicationDescription" "Fast, minimal PDF viewer"
  WriteRegStr SHCTX "Software\Tantou\Capabilities\FileAssociations" ".pdf" "Tantou.Document"
  WriteRegStr SHCTX "Software\RegisteredApplications" "Tantou" "Software\Tantou\Capabilities"
  WriteRegStr SHCTX "Software\Classes\.pdf\OpenWithProgids" "Tantou.Document" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe" "FriendlyAppName" "${TANTOU_DISPLAY_NAME}"
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\SupportedTypes" ".pdf" ""
  WriteRegStr SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe\shell\open\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayName" "${TANTOU_DISPLAY_NAME}"
  !insertmacro TantouRenameShortcut "$SMPROGRAMS"
  !insertmacro TantouRenameShortcut "$DESKTOP"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey SHCTX "Software\Tantou"
  DeleteRegValue SHCTX "Software\RegisteredApplications" "Tantou"
  DeleteRegValue SHCTX "Software\Classes\.pdf\OpenWithProgids" "Tantou.Document"
  DeleteRegKey SHCTX "Software\Classes\Applications\${MAINBINARYNAME}.exe"
  ; An update runs the old uninstaller first; the shortcuts stay, as the installer's own do.
  ${If} $UpdateMode <> 1
    !insertmacro TantouRemoveShortcut "$SMPROGRAMS"
    !insertmacro TantouRemoveShortcut "$DESKTOP"
  ${EndIf}
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
