; Hooks into the NSIS installer that Tauri builds (bundle.windows.nsis.installerHooks in tauri.conf.json).
;
; In-place updates copy new files over the old installation. Remove only
; old driver files, retired speech bindings, Vayun sources, tests and build libraries
; omitted from the Windows bundle. Keep runtime dependencies and user data.
!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__init__.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__main__.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\_info.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\cli.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\display.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\keyword_spotter.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\offline_recognizer.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\online_recognizer.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\utils.py"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\__init__.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\__main__.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\_info.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\cli.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\display.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\keyword_spotter.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\offline_recognizer.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\online_recognizer.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\__pycache__\utils.cpython-312.pyc"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\_sherpa_onnx.cp312-win_amd64.pyd"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\sherpa-onnx-cxx-api.dll"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\sherpa-onnx-c-api.dll"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\onnxruntime.dll"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\backend.json"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\manifest.json"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\os_adapter\windows\.build\computer-use-driver.exe"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\os_adapter\windows\.build\computer-use-child-session.exe"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\os_adapter\windows\.build\computer-use-capture.exe"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\computer_use\_resources\os_adapter\windows\.build\Interop.NativeUIA.dll"
  Delete "$INSTDIR\bridge\openskydive_bridge\app_link.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\remote_control.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\remote_state.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_forms.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_plan.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mcp_server.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\decision_model.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\running_apps.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_models.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\x11.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\gui_actor_mlx.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\doctor.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\textedit_save.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\shell_ui.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\screen_text.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\appearance.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\color_block.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\region_guard.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_overlap.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_ledger.py"
  Delete "$INSTDIR\bridge\runtime\DLLs\_ctypes_test.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testbuffer.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testcapi.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testclinic.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testconsole.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testimportmultiple.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testinternalcapi.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testmultiphase.pyd"
  Delete "$INSTDIR\bridge\runtime\DLLs\_testsinglephase.pyd"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\numpy\_core\lib\npymath.lib"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\numpy\random\lib\npyrandom.lib"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\sherpa-onnx-c-api.lib"
  Delete "$INSTDIR\bridge\runtime\Lib\site-packages\sherpa_onnx\lib\sherpa-onnx-cxx-api.lib"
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
