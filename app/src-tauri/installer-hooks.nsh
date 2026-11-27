; Reelwright's NSIS installer hooks (tauri.conf.json bundle.windows.nsis.installerHooks).
;
; Ported from RTXBridge v0.6.4 (NVIDIALink dbc1e2c, src-tauri/installer-hooks.nsh):
; only its product-neutral part. RTXBridge's rename handling (the old DGXBridge
; folder, Apps entry and shortcuts) and its result-delivery process do not
; exist in Reelwright and were not copied. See docs/UPDATER.md.
;
; The in-app updater runs this setup interactively with the existing install
; folder as the final raw /D= argument; nothing here changes that.

!macro NSIS_HOOK_POSTINSTALL
  ; Write the package version into the Apps entry on every install and
  ; upgrade, then read it back. Setup's own same/older/newer comparison (and so
  ; the next update) reads this value, and a failed read-back means the write
  ; did not reach this user's real registry (for example a packaged host's
  ; virtualized one).
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  ReadRegStr $0 HKCU "${UNINSTKEY}" "DisplayVersion"
  ${If} $0 != "${VERSION}"
    MessageBox MB_ICONSTOP "Windows could not record ${PRODUCTNAME} ${VERSION}. Run this installer again as your ordinary Windows user."
    Abort
  ${EndIf}
!macroend
