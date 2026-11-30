; The setup's hooks (tauri.public.conf.json, inserted into Tauri's NSIS template).
;
; A newer setup run over an installed overlay offers to uninstall it first, and does by default:
; it runs the old uninstall.exe in place, from the install folder. That uninstaller removes the
; "Start with Windows" value (the user's Run key, named after the product, as tray.rs writes it),
; so the upgrade would turn the setting off. Run in place, $EXEDIR is the install folder, and the
; value is put back. From Settings > Apps the uninstaller runs from a copy in %TEMP%: a real
; uninstall, and the value stays removed. The files the overlay writes in its folder (the sign-in,
; the panel's settings, logs, captures) are not the setup's, so no uninstall deletes them.

Var RunAtStart

!macro NSIS_HOOK_PREUNINSTALL
  ReadRegStr $RunAtStart HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $RunAtStart != ""
  ${AndIf} $EXEDIR == $INSTDIR
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}" $RunAtStart
  ${EndIf}
!macroend
