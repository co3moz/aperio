; Up to 0.14.7 the client was a program of its own beside the app, and an
; installer only takes away what it has put there itself.
!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\aperio-client.exe"
!macroend
