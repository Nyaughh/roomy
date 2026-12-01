; Roomy installer hooks: put roomy-cli on the user's PATH.
; The CLI itself edits HKCU\Environment\Path (idempotent) and notifies
; running programs, so no NSIS plugin is needed.

!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec '"$INSTDIR\roomy-cli.exe" install-path add "$INSTDIR"'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$INSTDIR\roomy-cli.exe" install-path remove "$INSTDIR"'
  Pop $0
!macroend
