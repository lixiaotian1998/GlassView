; Embedded engine. Only the WPF entry point owns the interactive wizard.
#ifndef MyAppVersion
  #define MyAppVersion "0.0.0"
#endif
#ifndef MyAppId
  #define MyAppId "{{8D6E49F1-4E53-4E2A-9B3C-6F9C4A0188B2}"
#endif

#define MyAppName "琉璃看图"
#define MyAppExeName "glassview.exe"
#define MyAppProgId "GlassView.Image"

[Setup]
AppId={#MyAppId}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=GlassView
SetupIconFile=..\assets\icons\glassview.ico
DefaultDirName={localappdata}\Programs\GlassView
DefaultGroupName={#MyAppName}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\installer-ui\build
OutputBaseFilename=GlassViewEngine
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
DisableWelcomePage=no
DisableDirPage=no
DisableProgramGroupPage=yes
DisableReadyPage=yes
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no
UsePreviousTasks=yes
SetupLogging=yes
UninstallDisplayIcon={app}\{#MyAppExeName}
ChangesAssociations=yes

[Languages]
Name: "chinesesimplified"; MessagesFile: "Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "快捷方式"
Name: "contextmenu"; Description: "添加资源管理器右键菜单「使用琉璃看图打开」"; GroupDescription: "系统集成"
Name: "fileassoc"; Description: "注册为 Windows 图片查看器候选应用（全格式支持）"; GroupDescription: "系统集成"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; 1. Windows "Open with" candidate and standard ProgID.
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}"; ValueType: string; ValueName: "ApplicationName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".png"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".jpg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".jpeg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".webp"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".gif"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".svg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".svgz"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".bmp"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".ico"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".psd"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".tif"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".tiff"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".tga"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".qoi"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".ppm"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".heic"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".heif"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".avif"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".dng"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".cr2"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".nef"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".arw"; ValueData: ""; Tasks: fileassoc

; Standard ProgID: Capabilities\FileAssociations point at this key, so it must
; exist for Windows Settings and Open With to show GlassView as an image handler.
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}"; ValueType: string; ValueName: ""; ValueData: "琉璃看图 图像文件"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}"; ValueType: string; ValueName: "FriendlyTypeName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: fileassoc

; 2. Registered application + Capabilities -> Default Apps and Open with.
Root: HKCU; Subkey: "Software\GlassView"; ValueType: none; Flags: uninsdeletekeyifempty; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "琉璃看图"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "液态玻璃质感极速图片查看与矢量化编辑工具"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "GlassView"; ValueData: "Software\GlassView\Capabilities"; Flags: uninsdeletevalue; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".png"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jpg"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jpeg"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".webp"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gif"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".svg"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".svgz"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bmp"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tif"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tiff"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ico"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".psd"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tga"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".qoi"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ppm"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".heic"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".heif"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".avif"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dng"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cr2"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".nef"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities\FileAssociations"; ValueType: string; ValueName: ".arw"; ValueData: "{#MyAppProgId}"; Tasks: fileassoc

; 3. Explorer right-click menu for image files.
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView"; ValueType: string; ValueName: ""; ValueData: "使用琉璃看图打开"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView"; ValueType: string; ValueName: "MultiSelectModel"; ValueData: "Player"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: contextmenu

[Run]
; The interactive WPF UI opens the selected app after the final screen.
; Only true silent updates reach this relaunch entry; {param} preserves the
; existing in-app RESTORE_IMAGE contract.
Filename: "{app}\{#MyAppExeName}"; Parameters: "{code:GetRestoreImageParam}"; Flags: nowait runasoriginaluser skipifnotsilent; Check: IsBackgroundUpdate

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
function GetRestoreImageParam(Param: string): string;
var
  ImgPath: string;
begin
  ImgPath := ExpandConstant('{param:RESTORE_IMAGE|}');
  if ImgPath <> '' then
    Result := '"' + ImgPath + '"'
  else
    Result := '';
end;

var
  UiWindow: HWND;

function InitializeSetup(): Boolean;
begin
  UiWindow := StrToIntDef(ExpandConstant('{param:GLASSVIEW_HWND|0}'), 0);
  Result := WizardSilent;
end;

function IsBackgroundUpdate(): Boolean;
begin
  Result := (UiWindow = 0) and (ExpandConstant('{param:NO_LAUNCH|0}') <> '1');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  { Serialize cancellation with the UI before Inno writes to the target.
    A very silent wizard has no interactive Cancel button. }
  if (CurStep = ssInstall) and (UiWindow <> 0) then begin
    if SendMessage(UiWindow, $8002, 0, 0) <> 1 then Abort;
  end;
end;

procedure CurInstallProgressChanged(CurProgress, MaxProgress: Integer);
var
  Percent: Integer;
begin
  if UiWindow = 0 then Exit;
  if MaxProgress > 0 then begin
    Percent := Round(100.0 * CurProgress / MaxProgress);
    PostMessage(UiWindow, $8001, Percent, 0);
  end;
end;
