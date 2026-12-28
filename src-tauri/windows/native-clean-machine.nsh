; Test on a fresh VM only. Tauri creates the destination before invoking
; this hook. Refuse any pre-existing file or directory, including hidden
; files. Never remove an older runtime or personal data.
!macro NSIS_HOOK_PREINSTALL
  Push $0
  Push $1
  ClearErrors
  FindFirst $0 $1 "$INSTDIR\*"
  IfErrors vayun_cannot_check
  vayun_check_entry:
    StrCmp $1 "." vayun_next_entry
    StrCmp $1 ".." vayun_next_entry
    StrCmp $1 "" vayun_empty
    FindClose $0
    Goto vayun_cannot_check
  vayun_next_entry:
    FindNext $0 $1
    IfErrors vayun_empty vayun_check_entry
  vayun_cannot_check:
    Pop $1
    Pop $0
    Abort "The native test package requires an empty Vayun installation directory."
  vayun_empty:
    FindClose $0
    ClearErrors
    Pop $1
    Pop $0
!macroend
