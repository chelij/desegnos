!macro NSIS_HOOK_POSTINSTALL
  ; Match the CEF SDK's low-privilege renderer read/execute ACL.
  ClearErrors
  ExecWait '"$SYSDIR\icacls.exe" "$INSTDIR\cef" /grant "*S-1-15-2-2:(OI)(CI)(RX)"' $0
  IfErrors cef_acl_failed
  StrCmp $0 0 cef_acl_done
cef_acl_failed:
  MessageBox MB_ICONSTOP "Could not configure the sandbox permissions for Desegnos' live canvas." /SD IDOK
  SetErrorLevel 1
  Abort
cef_acl_done:
!macroend
