; Hooks into the NSIS installer that Tauri builds (bundle.windows.nsis.installerHooks in tauri.conf.json).
;
; In-place updates copy new files over the old installation, and neither an in-app update nor a silent install runs the
; old uninstaller. Earlier versions carried an embedded Python and a C# desktop driver, so the update removes them:
; bridge\runtime as a whole, with any package a person added to it, such as PyTorch (docs/privacy.md says so), and
; everywhere else only files Vayun shipped, by name, and folders left empty. Two libraries that the Python worker loaded
; go the same way.
; This runs after the running app was closed. A file still in use stays until the next update. Do not ask for a restart.

!include LogicLib.nsh

; Removes the folder on the stack and everything in it. RMDir /r follows junctions and links and empties the folders they
; lead to, which can be anywhere on the computer. Here only the link itself goes.
!macro VAYUN_REMOVE_TREE UN
Function ${UN}VayunRemoveTree
  Exch $0 ; The folder.
  Push $1 ; The search in it.
  Push $2 ; A name it found.
  Push $3 ; The folder's attributes: 0x400 is a link, -1 is no such folder.
  System::Call 'kernel32::GetFileAttributesW(w r0) i .r3'
  ${If} $3 <> -1
    IntOp $3 $3 & 0x400
    ${If} $3 = 0
      FindFirst $1 $2 "$0\*"
      ${DoWhile} $2 != ""
        ${If} $2 != "."
        ${AndIf} $2 != ".."
          ${If} ${FileExists} "$0\$2\*.*"
            Push "$0\$2"
            Call ${UN}VayunRemoveTree
          ${Else}
            Delete "$0\$2"
            RMDir "$0\$2" ; A link whose folder is gone.
          ${EndIf}
        ${EndIf}
        FindNext $1 $2
      ${Loop}
      FindClose $1
    ${EndIf}
    RMDir "$0"
  ${EndIf}
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd
!macroend
!insertmacro VAYUN_REMOVE_TREE ""
!insertmacro VAYUN_REMOVE_TREE "un."

!macro NSIS_HOOK_POSTINSTALL
  ; The Python runtime with every package in it.
  Push "$INSTDIR\bridge\runtime"
  Call VayunRemoveTree
  ; The C# driver and the screen stream helper.
  Delete "$INSTDIR\bridge\windows-driver\os_adapter\windows\.build\computer-use-driver.exe"
  Delete "$INSTDIR\bridge\windows-driver\os_adapter\windows\.build\computer-use-capture.exe"
  Delete "$INSTDIR\bridge\windows-driver\os_adapter\windows\.build\computer-use-child-session.exe"
  Delete "$INSTDIR\bridge\windows-driver\os_adapter\windows\.build\Interop.NativeUIA.dll"
  Delete "$INSTDIR\bridge\windows-driver\backend.json"
  Delete "$INSTDIR\bridge\windows-driver\manifest.json"
  Delete "$INSTDIR\bridge\screen-stream-win\vayun-screen-stream.exe"
  RMDir "$INSTDIR\bridge\windows-driver\os_adapter\windows\.build"
  RMDir "$INSTDIR\bridge\windows-driver\os_adapter\windows"
  RMDir "$INSTDIR\bridge\windows-driver\os_adapter"
  RMDir "$INSTDIR\bridge\windows-driver"
  RMDir "$INSTDIR\bridge\screen-stream-win"
  ; The two libraries of the Python worker. vayun.exe has their code itself.
  Delete "$INSTDIR\bridge\openskydive_bridge\vayun_speech.dll"
  Delete "$INSTDIR\bridge\openskydive_bridge\vayun_vision.dll"
  ; Vayun's own Python modules, by name. The provider list in this folder is a current file.
  Delete "$INSTDIR\bridge\openskydive_bridge\__init__.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\__main__.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\agent_choice.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\agent_port.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\app_notes.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\app_paths.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\app_selector.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\arbiter.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\area_stream.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\authorizer.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\brain_port.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\chat_wire.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\code_check.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\code_loop.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\confirmation.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\desk_input.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\drive_input.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\drive_notice.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\driver.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\driver_options.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\driver_patches.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\early_speech.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\element_labels.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\failure.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\fake_agent.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\first_look.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\foreground.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\frame_source.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\gate.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\gemini_client.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\gui_actor.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\gui_actor_torch.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\hands.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\hands_off.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\id_ledger.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\jiuwen_agent.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\jiuwen_local_tools.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\jiuwen_rails.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\jiuwen_tools.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\keys.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\languages.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_brain.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_gemini.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_openai.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_openai_realtime.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_openrouter.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_port.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_qwen.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_rtc.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\live_voice.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\local_status.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\local_words.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\locate.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\locate_model.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\locate_torch.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\locate_weights.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\mapping.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\model_config.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\one_session.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\open_first.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\opening.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\openjiuwen_shapes.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\path_redaction.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\pixel_check.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\pixel_types.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\pixels.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\plan_runner.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\plan_steps.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\point_check.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\pointer.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\preamble.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\protocol.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\real_agent.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\real_desktop.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\realtime_backend.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\redact.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\request_language.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\restart.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\run.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\run_log.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\runtime_probe.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\same_control.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\scope.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\screen_stream.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\screenshot_budget.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\server.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\session.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\speech_detect.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\stdio.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\steering.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\task_outcome.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\task_policy.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_decide.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_numbers.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\voice_screen.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\watch_area.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\watch_click.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\window_frames.py"
  Delete "$INSTDIR\bridge\openskydive_bridge\__pycache__\*.cpython-312.pyc"
  RMDir "$INSTDIR\bridge\openskydive_bridge\__pycache__"
  ; Modules that left the Windows app before the interpreter did.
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
!macroend

; Uninstalling removes the webview's own data (EBWebView, about 30 MB in %LOCALAPPDATA%\<bundle id>), which only
; this app uses. Tauri's uninstaller removes it only when "Delete the application data" is ticked, together with
; the run logs. The in-app update runs no uninstaller, and the uninstaller gets /UPDATE only from an update, so the
; check below keeps it there. Upgrading in the installer's window with "Uninstall before installing" (the default)
; runs the uninstaller without /UPDATE, so EBWebView goes then too; the app keeps nothing in web storage, so only the
; webview's cache is lost.
;
; It also removes bridge\runtime and the two libraries, if a file in use kept a part of them through the last update.
;
; What stays, as docs/privacy.md and docs/local-model.md say: the run logs in %APPDATA%\<bundle id> and the local
; model's files in the Hugging Face cache.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    Push "$INSTDIR\bridge\runtime"
    Call un.VayunRemoveTree
    Delete "$INSTDIR\bridge\openskydive_bridge\vayun_speech.dll"
    Delete "$INSTDIR\bridge\openskydive_bridge\vayun_vision.dll"
    RMDir "$INSTDIR\bridge\openskydive_bridge"
    RMDir "$INSTDIR\bridge"
    RMDir "$INSTDIR"
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}\EBWebView"
    RMDir "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
!macroend
