; Bộ cài cho người dùng hiện tại, không cần quyền quản trị. Được gọi từ scripts\package.ps1:
;   makensis /DVERSION=0.1.0 /DSOURCE=<thư mục dist> /DOUTPUT=<file setup.exe> setup.nsi

Unicode true
SetCompressor /SOLID lzma
SetCompressorDictSize 64
ManifestDPIAware true
RequestExecutionLevel user

!include MUI2.nsh
!include LogicLib.nsh
!include Sections.nsh
!include WinVer.nsh
!include x64.nsh
!include FileFunc.nsh

!define NAME "Ctrl-Alt-Kit"
; Ứng dụng từng tên là File Converter (tới 0.3.0) rồi RightKit (0.4.0 và 0.5.0). Khoá gỡ cài, thư mục thiết lập và
; mã COM giữ như cũ để cài đè được lên các bản đó.
!define TOOLBAR_030 '"$INSTDIR\FileConverter.exe" --capture --background'
!define TOOLBAR_050 '"$INSTDIR\RightKit.exe" --capture --background'
!define CLSID "{6B0E7D53-2C1A-4F7E-9D0B-8A54F1C3E2D7}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define RUN_NAME "FileConverterCapture"
!define TOOLBAR '"$INSTDIR\CtrlAltKit.exe" --capture --background'
; Chương trình nền đổi phím và giữ máy thức, do ứng dụng tự bật.
!define SERVICE_NAME "CtrlAltKitService"
!define SERVICE '"$INSTDIR\CtrlAltKit.exe" --service'
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FileConverterRust"

Name "${NAME}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\CtrlAltKit"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${NAME}"
VIAddVersionKey /LANG=0 "FileDescription" "${NAME} Setup"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "LegalCopyright" "GPL-3.0"

!define MUI_ICON "..\assets\ApplicationIcon.ico"
!define MUI_UNICON "..\assets\ApplicationIcon.ico"
!define MUI_ABORTWARNING
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "${UNINSTALL_KEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "InstallerLanguage"
!define MUI_FINISHPAGE_RUN "$INSTDIR\CtrlAltKit.exe"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Vietnamese"
!insertmacro MUI_LANGUAGE "TradChinese"
!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "Indonesian"
!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "Korean"
!insertmacro MUI_LANGUAGE "Japanese"
!insertmacro MUI_RESERVEFILE_LANGDLL

!include "languages.nsh"

; 1 khi ứng dụng tự cập nhật (/S /UPDATE): cài im lặng, nhưng vẫn hỏi nếu còn cửa sổ đang mở, và mở lại ứng dụng khi xong.
Var Update
Var Waited

; $R9 = 1 nếu menu chuột phải đang trỏ tới bản cài trong $INSTDIR (chứ không phải bản portable).
!macro MenuIsOurs
    ReadRegStr $R9 HKCU "Software\Classes\CLSID\${CLSID}\InprocServer32" ""
    ${If} $R9 == "$INSTDIR\FileConverterShell.dll"
        StrCpy $R9 1
    ${Else}
        StrCpy $R9 0
    ${EndIf}
!macroend

; Đóng chương trình nền nếu nó là của bản này. $R7 = 0 nếu vừa đóng, để cài xong thì mở lại.
!macro CloseService
    StrCpy $R7 1
    ReadRegStr $0 HKCU "${RUN_KEY}" "${SERVICE_NAME}"
    ${If} $0 == '${SERVICE}'
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --exit-service'
        Pop $R7
    ${EndIf}
!macroend

; VPN đang nối giữ file exe. Thư mục này chỉ có từ bản 0.21, bản cũ hơn không hiểu lệnh này.
!macro CloseVpn
    ${If} ${FileExists} "$PROGRAMFILES64\Ctrl-Alt-Kit VPN\*.*"
    ${AndIf} ${FileExists} "$INSTDIR\CtrlAltKit.exe"
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --exit-vpn'
        Pop $0
    ${EndIf}
!macroend

; File exe đang chạy thì không mở để ghi được.
!macro WaitUntilClosed un
; Đầu vào: $1 là đường dẫn file exe.
Function ${un}WaitUntilClosed
    ${DoWhile} ${FileExists} "$1"
        ClearErrors
        FileOpen $0 "$1" a
        ${IfNot} ${Errors}
            FileClose $0
            ${ExitDo}
        ${EndIf}
        ${If} $Update == 1
            ; Cửa sổ vừa bấm cập nhật còn đang đóng: đợi tới 20 giây rồi mới hỏi.
            IntOp $Waited $Waited + 1
            ${If} $Waited < 40
                Sleep 500
                ${Continue}
            ${EndIf}
            ; Không có /SD nên hiện cả khi cài im lặng.
            MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION|MB_SETFOREGROUND "$(StillRunning)" IDRETRY retry
            ${If} $R8 == 0
                Exec '${TOOLBAR}'
            ${EndIf}
            ${If} $R7 == 0
                Exec '${SERVICE}'
            ${EndIf}
            SetErrorLevel 2
            Quit
        ${EndIf}
        MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(StillRunning)" /SD IDCANCEL IDRETRY retry
        SetErrorLevel 2
        Quit
        retry:
    ${Loop}
FunctionEnd
!macroend
!insertmacro WaitUntilClosed ""
!insertmacro WaitUntilClosed "un."

; Explorer thường giữ DLL đang nạp: không xoá được nhưng đổi tên được. Dời nó sang thư mục tạm để
; không phải khởi động lại Explorer; nếu khác ổ đĩa thì đổi tên tại chỗ và lần cài sau dọn.
!macro RemoveDll
    Delete "$INSTDIR\FileConverterShell.*.old"
    Delete "$TEMP\FileConverterShell.*.old"
    ClearErrors
    Delete "$INSTDIR\FileConverterShell.dll"
    ${If} ${FileExists} "$INSTDIR\FileConverterShell.dll"
        System::Call 'kernel32::GetTickCount() i .r1'
        ; Cờ 0: chỉ đổi tên, không sao chép qua ổ khác.
        System::Call 'kernel32::MoveFileExW(w "$INSTDIR\FileConverterShell.dll", w "$TEMP\FileConverterShell.$1.old", i 0) i .r2'
        ${If} $2 == 0
            Rename "$INSTDIR\FileConverterShell.dll" "$INSTDIR\FileConverterShell.$1.old"
        ${EndIf}
    ${EndIf}
    ClearErrors
!macroend

; Xoá file và lối tắt mang tên cũ; lối tắt ngoài Desktop thì thay bằng tên mới.
!macro ForgetName exe name
    Delete "$INSTDIR\${exe}"
    Delete "$SMPROGRAMS\${name}.lnk"
    Delete "$SMPROGRAMS\${name} - Screen capture.lnk"
    Delete "$SMPROGRAMS\${name} - Chụp màn hình.lnk"
    ${If} ${FileExists} "$DESKTOP\${name}.lnk"
        Delete "$DESKTOP\${name}.lnk"
        CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\CtrlAltKit.exe"
    ${EndIf}
!macroend

Section "$(NameMain)" SecMain
    SectionIn RO
    ; Thanh chụp màn hình thường trú giữ file exe: đóng nó, cài xong mở lại.
    StrCpy $R8 1
    ${If} ${FileExists} "$INSTDIR\CtrlAltKit.exe"
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --exit-capture'
        Pop $R8
    ${ElseIf} ${FileExists} "$INSTDIR\RightKit.exe"
        nsExec::Exec '"$INSTDIR\RightKit.exe" --exit-capture'
        Pop $R8
    ${ElseIf} ${FileExists} "$INSTDIR\FileConverter.exe"
        nsExec::Exec '"$INSTDIR\FileConverter.exe" --exit-capture'
        Pop $R8
    ${EndIf}
    !insertmacro CloseService
    !insertmacro CloseVpn
    StrCpy $1 "$INSTDIR\FileConverter.exe"
    Call WaitUntilClosed
    StrCpy $1 "$INSTDIR\RightKit.exe"
    Call WaitUntilClosed
    StrCpy $1 "$INSTDIR\CtrlAltKit.exe"
    Call WaitUntilClosed
    SetOutPath "$INSTDIR"
    !insertmacro RemoveDll
    SetOverwrite on
    File "${SOURCE}\CtrlAltKit.exe"
    File "${SOURCE}\FileConverterShell.dll"
    File "${SOURCE}\ffmpeg.exe"
    File "${SOURCE}\FileConverterMenu.msix"
    File "${SOURCE}\LICENSE.md"
    File /nonfatal "${SOURCE}\ffmpeg-LICENSE.txt"
    File /nonfatal "${SOURCE}\ffmpeg-README.txt"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    !insertmacro ForgetName "FileConverter.exe" "File Converter (Rust)"
    !insertmacro ForgetName "RightKit.exe" "RightKit"

    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\CtrlAltKit.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    ${GetSize} "$INSTDIR" "/S=0K /G=0" $0 $1 $2
    IntFmt $0 "0x%08X" $0
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "$(NameMenu)" SecMenu
    ; Menu cấp đầu của Windows 11 cần UAC một lần; cài im lặng thì bỏ qua và người dùng bật sau trong ứng dụng.
    ${If} ${Silent}
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --register-shell-extension'
    ${Else}
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --register-shell-extension --top-level'
    ${EndIf}
    Pop $0
    ${If} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "$(RegisterFailed)" /SD IDOK
    ${EndIf}
SectionEnd

Section "$(NameStart)" SecStart
    ; Tên lối tắt chụp màn hình theo ngôn ngữ của bộ cài: cài lại bằng ngôn ngữ khác thì bỏ cái cũ.
    Delete "$SMPROGRAMS\${NAME} - *.lnk"
    CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\CtrlAltKit.exe"
    CreateShortcut "$SMPROGRAMS\${NAME} - $(ShortcutCapture).lnk" "$INSTDIR\CtrlAltKit.exe" "--capture"
SectionEnd

Section /o "$(NameDesktop)" SecDesktop
    CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\CtrlAltKit.exe"
SectionEnd

Section "$(NameStartup)" SecStartup
    WriteRegStr HKCU "${RUN_KEY}" "${RUN_NAME}" '${TOOLBAR}'
SectionEnd

; Chỉ mở trang chọn: loại file nào mở bằng trình xem là do người dùng quyết định.
Section /o "$(NameDefault)" SecDefault
    ${IfNot} ${Silent}
        Exec '"$INSTDIR\CtrlAltKit.exe" --default-apps'
    ${EndIf}
SectionEnd

; Mở lại thanh chụp màn hình đã đóng ở đầu quá trình cài. Nếu nó chưa chạy thì mở luôn để người dùng thấy nó ở đâu.
Section "-Toolbar"
    ${If} $R8 == 0
        Exec '${TOOLBAR}'
    ${ElseIf} ${SectionIsSelected} ${SecStartup}
    ${AndIfNot} ${Silent}
        Exec '"$INSTDIR\CtrlAltKit.exe" --capture'
    ${EndIf}
    ${IfNot} ${SectionIsSelected} ${SecStartup}
        ReadRegStr $0 HKCU "${RUN_KEY}" "${RUN_NAME}"
        ${If} $0 == '${TOOLBAR}'
        ${OrIf} $0 == '${TOOLBAR_050}'
        ${OrIf} $0 == '${TOOLBAR_030}'
            DeleteRegValue HKCU "${RUN_KEY}" "${RUN_NAME}"
        ${EndIf}
    ${EndIf}
SectionEnd

Section "-Service"
    ${If} $R7 == 0
        Exec '${SERVICE}'
    ${EndIf}
SectionEnd

Section "-Reopen"
    ${If} $Update == 1
        Exec '"$INSTDIR\CtrlAltKit.exe" --updated'
    ${EndIf}
SectionEnd

; Cài đè mà bỏ chọn menu thì tắt menu đang bật.
Section "-MenuOff"
    ${IfNot} ${SectionIsSelected} ${SecMenu}
        nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --unregister-shell-extension'
        Pop $0
    ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
    !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "$(DescMain)"
    !insertmacro MUI_DESCRIPTION_TEXT ${SecMenu} "$(DescMenu)"
    !insertmacro MUI_DESCRIPTION_TEXT ${SecStart} "$(DescStart)"
    !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "$(DescDesktop)"
    !insertmacro MUI_DESCRIPTION_TEXT ${SecStartup} "$(DescStartup)"
    !insertmacro MUI_DESCRIPTION_TEXT ${SecDefault} "$(DescDefault)"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function .onInit
    ; Bộ cài là chương trình 32 bit; menu của Explorer 64 bit nằm ở nhánh Registry 64 bit.
    SetRegView 64
    StrCpy $Waited 0
    StrCpy $Update 0
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/UPDATE" $1
    ${IfNot} ${Errors}
    ${AndIf} ${Silent}
        StrCpy $Update 1
        ; Người dùng đã xoá lối tắt thì cập nhật không tạo lại.
        ${IfNot} ${FileExists} "$SMPROGRAMS\${NAME}.lnk"
            !insertmacro UnselectSection ${SecStart}
        ${EndIf}
    ${EndIf}
    !insertmacro MUI_LANGDLL_DISPLAY
    ${IfNot} ${IsNativeAMD64}
    ${OrIfNot} ${AtLeastWin10}
        MessageBox MB_OK|MB_ICONSTOP "$(NeedWindows)" /SD IDOK
        SetErrorLevel 3
        Quit
    ${EndIf}

    ; Nâng cấp: giữ lựa chọn "không dùng menu" của lần trước.
    ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
    ${If} $0 == $INSTDIR
        !insertmacro MenuIsOurs
        ${If} $R9 == 0
            !insertmacro UnselectSection ${SecMenu}
        ${EndIf}
        ReadRegStr $1 HKCU "${UNINSTALL_KEY}" "DisplayVersion"
    ${Else}
        StrCpy $1 ""
    ${EndIf}

    ; Thanh chụp màn hình: giữ lựa chọn của lần trước. Bản 0.1.0 chưa có, 0.2.0 bỏ chọn sẵn nên không tính là đã chọn.
    ; Cài im lặng lần đầu thì không tự thêm chương trình chạy cùng Windows.
    ReadRegStr $0 HKCU "${RUN_KEY}" "${RUN_NAME}"
    ${If} $0 != '${TOOLBAR}'
    ${AndIf} $0 != '${TOOLBAR_050}'
    ${AndIf} $0 != '${TOOLBAR_030}'
        ${If} ${Silent}
            !insertmacro UnselectSection ${SecStartup}
        ${ElseIf} $1 != ""
        ${AndIf} $1 != "0.1.0"
        ${AndIf} $1 != "0.2.0"
            !insertmacro UnselectSection ${SecStartup}
        ${EndIf}
    ${EndIf}
FunctionEnd

Function un.onInit
    SetRegView 64
    !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Section "Uninstall"
    nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --exit-capture'
    Pop $0
    !insertmacro CloseService
    !insertmacro CloseVpn
    ; Phần VPN nằm trong Program Files nên gỡ phải xin quyền quản trị; gỡ im lặng thì để lại.
    ${If} ${FileExists} "$PROGRAMFILES64\Ctrl-Alt-Kit VPN\*.*"
    ${AndIfNot} ${Silent}
        ExecShellWait "runas" "$INSTDIR\CtrlAltKit.exe" "--vpn-remove" SW_HIDE
    ${EndIf}
    StrCpy $1 "$INSTDIR\CtrlAltKit.exe"
    Call un.WaitUntilClosed
    ReadRegStr $0 HKCU "${RUN_KEY}" "${SERVICE_NAME}"
    ${If} $0 == '${SERVICE}'
        DeleteRegValue HKCU "${RUN_KEY}" "${SERVICE_NAME}"
    ${EndIf}
    ReadRegStr $0 HKCU "${RUN_KEY}" "${RUN_NAME}"
    ${If} $0 == '${TOOLBAR}'
        DeleteRegValue HKCU "${RUN_KEY}" "${RUN_NAME}"
    ${EndIf}
    ; Trả các loại file về chương trình trước đó, trừ khi bản portable đang giữ chúng.
    nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --forget-file-types'
    Pop $0
    ; Lệnh này chỉ gỡ menu của chính bản này, không đụng tới bản portable.
    nsExec::Exec '"$INSTDIR\CtrlAltKit.exe" --unregister-shell-extension'
    Pop $0

    !insertmacro RemoveDll
    ; Chỉ xoá đúng những file đã cài, phòng khi người dùng chọn thư mục có sẵn file khác.
    Delete "$INSTDIR\CtrlAltKit.exe"
    Delete "$INSTDIR\ffmpeg.exe"
    Delete "$INSTDIR\FileConverterMenu.msix"
    Delete "$INSTDIR\LICENSE.md"
    Delete "$INSTDIR\ffmpeg-LICENSE.txt"
    Delete "$INSTDIR\ffmpeg-README.txt"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    Delete "$SMPROGRAMS\${NAME}.lnk"
    Delete "$SMPROGRAMS\${NAME} - *.lnk"
    Delete "$DESKTOP\${NAME}.lnk"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    ; Mô hình AI tải trong Cài đặt > Thành phần: chiếm nhiều chỗ, không phải dữ liệu của người dùng, và tải lại được.
    RMDir /r "$LOCALAPPDATA\FileConverterRust\Components"
    RMDir "$LOCALAPPDATA\FileConverterRust"

    ${If} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Settings.user.xml"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Capture.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Cut.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Tools.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\View.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Files.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Watch.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Commands.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Keys.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Rename.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Servers.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Terminal.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Notepad.json"
    ${OrIf} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Vpn.json"
        MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(DeleteSettings)" /SD IDNO IDNO keep
        Delete "$LOCALAPPDATA\FileConverterRust\Settings.user.xml"
        Delete "$LOCALAPPDATA\FileConverterRust\Capture.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Cut.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Tools.json"
        Delete "$LOCALAPPDATA\FileConverterRust\View.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Files.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Watch.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Commands.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Keys.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Typing-japanese.txt"
        Delete "$LOCALAPPDATA\FileConverterRust\Typing-pinyin.txt"
        Delete "$LOCALAPPDATA\FileConverterRust\Typing-zhuyin.txt"
        Delete "$LOCALAPPDATA\FileConverterRust\Rename.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Servers.json"
        Delete "$LOCALAPPDATA\FileConverterRust\KnownServers.txt"
        Delete "$LOCALAPPDATA\FileConverterRust\Terminal.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Notepad.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Vpn.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Vpn\Surfshark.json"
        Delete "$LOCALAPPDATA\FileConverterRust\Vpn\Surfshark.zip"
        RMDir "$LOCALAPPDATA\FileConverterRust\Vpn"
        ; Còn chữ chưa lưu thì thư mục này được giữ lại.
        ${IfNot} ${FileExists} "$LOCALAPPDATA\FileConverterRust\Notepad\Unsaved-*.txt"
            Delete "$LOCALAPPDATA\FileConverterRust\Notepad\Session.json"
            RMDir "$LOCALAPPDATA\FileConverterRust\Notepad"
        ${EndIf}
        Delete "$LOCALAPPDATA\FileConverterRust\Update.json"
        ; Bản giữ lại của file thiết lập từng bị hỏng, và file khoá lúc ghi.
        Delete "$LOCALAPPDATA\FileConverterRust\*.json.bad"
        Delete "$LOCALAPPDATA\FileConverterRust\Settings.user.xml.bad"
        Delete "$LOCALAPPDATA\FileConverterRust\Settings.lock"
        ; Bản quay dở (nếu có) được giữ lại: RMDir chỉ xoá thư mục rỗng.
        RMDir "$LOCALAPPDATA\FileConverterRust\Recordings"
        RMDir "$LOCALAPPDATA\FileConverterRust"
        keep:
    ${EndIf}
SectionEnd
