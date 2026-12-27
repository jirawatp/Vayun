; Hooks into the NSIS installer that Tauri builds (bundle.windows.nsis.installerHooks in tauri.conf.json).
;
; In-place updates copy new files over the old installation. Remove only
; former Vayun sources that are no longer distributed. Preserve runtime
; packages, models and user data.
!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\bridge\openskydive_bridge\app_link.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\remote_control.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\remote_state.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_forms.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_plan.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_server.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\decision_model.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\running_apps.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_models.py"
!macroend

; Uninstalling removes the webview's own data (EBWebView, about 30 MB in %LOCALAPPDATA%\<bundle id>), which only
; this app uses. Tauri's uninstaller removes it only when "Delete the application data" is ticked, together with
; the run logs. The in-app update runs no uninstaller, and the uninstaller gets /UPDATE only from an update, so the
; check below keeps it there. Upgrading in the installer's window with "Uninstall before installing" (the default)
; runs the uninstaller without /UPDATE, so EBWebView goes then too; the app keeps nothing in web storage, so only the
; webview's cache is lost.
;
; What stays, as docs/privacy.md and docs/local-model.md say: the run logs in %APPDATA%\<bundle id>, the PyTorch a person
; added to the app's bridge folder, and the local model's files in the Hugging Face cache.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}\EBWebView"
    RMDir "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
!macroend
