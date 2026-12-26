; GlassView (琉璃看图) - Per-User Zero-UAC Overwrite Installer (Inno Setup 6)
#ifndef MyAppVersion
  #define MyAppVersion "0.1.2"
#endif

#define MyAppName "琉璃看图"
#define MyAppExeName "glassview.exe"
#define MyAppProgId "GlassView.Image"

[Setup]
AppId={{8D6E49F1-4E53-4E2A-9B3C-6F9C4A0188B2}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=GlassView
SetupIconFile=..\assets\icons\glassview.ico
DefaultDirName={localappdata}\Programs\GlassView
DefaultGroupName={#MyAppName}
; Per-User install: ZERO UAC prompt during installation and silent in-app overwrite updates!
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=GlassViewSetup-{#MyAppVersion}-x64
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; ---- Light theme visual upgrade (assets under installer\assets\; see DESIGN-NOTES) ----
WizardSizePercent=130
WizardImageFile=assets\wizard-side.png
WizardSmallImageFile=assets\wizard-small.png
WizardBackImageFile=assets\wizard-back.png
WizardBackColor=white
; Show the branded Welcome page (Inno 6.7 hides it by default)
DisableWelcomePage=no
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no
UninstallDisplayIcon={app}\{#MyAppExeName}
ChangesAssociations=yes

[Languages]
; Official community translation (jrsoftware.org/inno-setup/translations -> issrc Files/Languages/ChineseSimplified.isl)
Name: "chinesesimplified"; MessagesFile: "Languages\ChineseSimplified.isl"

[Messages]
; Brand copy for the Chinese UI (overrides the .isl defaults for this installer only)
WelcomeLabel2=版本 {#MyAppVersion} · Windows 10 / 11 x64 · 仅当前用户%n%n此向导将引导你完成 琉璃看图 的安装。琉璃看图是一款具有液态玻璃质感的极速图片查看与矢量化编辑工具。%n%n✓ 无需管理员权限，仅安装到当前用户目录%n✓ 支持 PNG、JPG、WebP、PSD、HEIC、AVIF 等 20+ 种图片格式%n✓ 覆盖安装时自动关闭正在运行的琉璃看图%n%n建议在继续之前关闭其他正在运行的应用。
WizardInstalling=正在安装
InstallingLabel=请稍候，安装程序正在你的计算机上安装 琉璃看图。
FinishedHeadingLabel=正在完成 琉璃看图 安装向导
FinishedLabel=琉璃看图 {#MyAppVersion} 已成功安装到你的计算机。
FinishedLabelNoIcons=琉璃看图 {#MyAppVersion} 已成功安装到你的计算机。
ClickFinish=单击「完成」退出安装向导。

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "快捷方式"
Name: "contextmenu"; Description: "添加资源管理器右键菜单「使用琉璃看图打开」"; GroupDescription: "系统集成"
Name: "fileassoc"; Description: "注册为 Windows 默认图片查看器候选应用（全格式支持）"; GroupDescription: "系统集成"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; 1. ProgID & Applications\glassview.exe FriendlyAppName (so Windows "打开方式" shows "琉璃看图" + icon!)
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".png"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".jpg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".jpeg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".webp"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".gif"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".svg"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".bmp"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".ico"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".psd"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".heic"; ValueData: ""; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".avif"; ValueData: ""; Tasks: fileassoc

Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}"; ValueType: string; ValueName: ""; ValueData: "琉璃看图 图像文件"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}"; ValueType: string; ValueName: "FriendlyTypeName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "琉璃看图"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\Classes\{#MyAppProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: fileassoc

; 2. Register in Windows "Default Apps" -> RegisteredApplications
Root: HKCU; Subkey: "Software\GlassView\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "琉璃看图"; Flags: uninsdeletekey; Tasks: fileassoc
Root: HKCU; Subkey: "Software\GlassView\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "液态玻璃质感极速图片查看与矢量化编辑工具"; Tasks: fileassoc
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "GlassView"; ValueData: "Software\GlassView\Capabilities"; Flags: uninsdeletevalue; Tasks: fileassoc

; Supported image extensions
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

; 3. Explorer right-click menu on image files
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView"; ValueType: string; ValueName: ""; ValueData: "使用琉璃看图打开"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#MyAppExeName}"",0"; Tasks: contextmenu
Root: HKCU; Subkey: "Software\Classes\SystemFileAssociations\image\shell\OpenWithGlassView\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: contextmenu

[Run]
; Open Windows 11 Default Apps directly to "琉璃看图" so user can click "Set default" in 1 click (Windows 10/11 blocks silent UserChoice hijack by design)
Filename: "ms-settings:defaultapps?registeredAppUser=GlassView"; Description: "打开系统「默认应用 → 琉璃看图」页面，一键设为默认看图器"; Flags: shellexec nowait postinstall skipifsilent; Tasks: fileassoc
; Relaunch after interactive install
Filename: "{app}\{#MyAppExeName}"; Description: "启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent
; Relaunch automatically after silent in-app overwrite update, restoring the previously viewed image!
Filename: "{app}\{#MyAppExeName}"; Parameters: "{code:GetRestoreImageParam}"; Flags: nowait runasoriginaluser skipifnotsilent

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

{ ============================================================================
  Light theme polish only -- does NOT change any install logic:
    * bottom-bar step indicator (dots + "步骤 n / N · 页面名")
    * percent text on the Installing page next to StatusLabel
  Colors: primary #0284c7, muted #64748b, faint #cbd5e1, bar #f1f5f9, page #ffffff
  ============================================================================ }
const
  STEP_MAX    = 8;
  CLR_PRIMARY = $00C78402;   { #0284c7 }
  CLR_MUTED   = $008B7464;   { #64748b }
  CLR_FAINT   = $00E1D5CB;   { #cbd5e1 }
  CLR_BAR     = $00F9F5F1;   { #f1f5f9 -- bottom bar tint matches wizard-back.png band }
  CLR_PAGE    = $00FFFFFF;   { #ffffff }

var
  StepDots: array of TNewStaticText;
  StepIds: array of Integer;
  StepNames: array of String;
  StepCount: Integer;
  StepText: TNewStaticText;
  PctLabel: TNewStaticText;

procedure AddStep(const AId: Integer; const AName: String);
begin
  StepIds[StepCount] := AId;
  StepNames[StepCount] := AName;
  StepCount := StepCount + 1;
end;

procedure BuildStepList;
var
  PrevDir, PrevGroup: String;
begin
  StepCount := 0;
  SetArrayLength(StepIds, STEP_MAX);
  SetArrayLength(StepNames, STEP_MAX);

  { Wizard order for this script; mirrors Inno's own page-skip rules:
      - Welcome page: shown because DisableWelcomePage=no
      - SelectDir / SelectProgramGroup: DisableDirPage/DisableProgramGroupPage=auto
        -> hidden when the previous install recorded a dir / icon group in the
           uninstall key (i.e. on overwrite updates) }
  AddStep(wpWelcome, '欢迎');
  RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8D6E49F1-4E53-4E2A-9B3C-6F9C4A0188B2}_is1', 'Inno Setup: App Path', PrevDir);
  if PrevDir = '' then
    AddStep(wpSelectDir, '安装位置');
  RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{8D6E49F1-4E53-4E2A-9B3C-6F9C4A0188B2}_is1', 'Inno Setup: Icon Group', PrevGroup);
  if PrevGroup = '' then
    AddStep(wpSelectProgramGroup, '开始菜单');
  AddStep(wpSelectTasks, '附加任务');
  AddStep(wpReady, '准备安装');
  AddStep(wpInstalling, '正在安装');
  AddStep(wpFinished, '完成');
end;

procedure InitializeWizard;
var
  I, X, Top, RefH: Integer;
begin
  BuildStepList;
  SetArrayLength(StepDots, STEP_MAX);

  { ---- bottom-bar step indicator (anchored to NextButton row, left side) ---- }
  RefH := WizardForm.BeveledLabel.Height;
  Top  := WizardForm.NextButton.Top + (WizardForm.NextButton.Height - RefH) div 2;
  X    := WizardForm.BeveledLabel.Left + ScaleX(18);

  for I := 0 to STEP_MAX - 1 do
  begin
    StepDots[I] := TNewStaticText.Create(WizardForm);
    StepDots[I].Parent := WizardForm;
    StepDots[I].ShowAccelChar := False;
    StepDots[I].Color := CLR_BAR;
    StepDots[I].Font.Name := WizardForm.BeveledLabel.Font.Name;
    StepDots[I].Font.Size := WizardForm.BeveledLabel.Font.Size;
    StepDots[I].Font.Color := CLR_FAINT;
    StepDots[I].AutoSize := True;
    StepDots[I].Caption := '○';   { widest glyph first so left positions stay even }
    StepDots[I].Left := X;
    StepDots[I].Top := Top;
    StepDots[I].Visible := False;
    X := X + StepDots[I].Width + ScaleX(4);
  end;

  StepText := TNewStaticText.Create(WizardForm);
  StepText.Parent := WizardForm;
  StepText.ShowAccelChar := False;
  StepText.Color := CLR_BAR;
  StepText.Font.Name := WizardForm.BeveledLabel.Font.Name;
  StepText.Font.Size := WizardForm.BeveledLabel.Font.Size;
  StepText.Font.Color := CLR_MUTED;
  StepText.AutoSize := True;
  StepText.Caption := '步骤';
  StepText.Left := X + ScaleX(6);
  StepText.Top := Top;
  StepText.Visible := False;

  { ---- percent text on the Installing page, right-aligned on StatusLabel row ---- }
  PctLabel := TNewStaticText.Create(WizardForm);
  PctLabel.Parent := WizardForm.InstallingPage;
  PctLabel.ShowAccelChar := False;
  PctLabel.Color := CLR_PAGE;
  PctLabel.Alignment := taRightJustify;
  PctLabel.AutoSize := False;
  PctLabel.Font.Name := WizardForm.StatusLabel.Font.Name;
  PctLabel.Font.Size := WizardForm.StatusLabel.Font.Size;
  PctLabel.Font.Color := CLR_PRIMARY;
  PctLabel.Font.Style := [fsBold];
  PctLabel.Left := WizardForm.StatusLabel.Left + WizardForm.StatusLabel.Width - ScaleX(70);
  PctLabel.Top := WizardForm.StatusLabel.Top;
  PctLabel.Width := ScaleX(70);
  PctLabel.Height := WizardForm.StatusLabel.Height;
  PctLabel.Caption := '0%';
end;

procedure CurPageChanged(CurPageID: Integer);
var
  I, D, Idx: Integer;
begin
  Idx := -1;
  for I := 0 to StepCount - 1 do
    if StepIds[I] = CurPageID then
      Idx := I;

  for D := 0 to STEP_MAX - 1 do
  begin
    if (Idx >= 0) and (D < StepCount) then
    begin
      StepDots[D].Visible := True;
      if D > Idx then
      begin
        StepDots[D].Caption := '○';
        StepDots[D].Font.Color := CLR_FAINT;
      end
      else
      begin
        StepDots[D].Caption := '●';
        StepDots[D].Font.Color := CLR_PRIMARY;
      end;
    end
    else
      StepDots[D].Visible := False;
  end;

  if Idx >= 0 then
  begin
    StepText.Caption := Format('步骤 %d / %d · %s', [Idx + 1, StepCount, StepNames[Idx]]);
    StepText.Visible := True;
  end
  else
    StepText.Visible := False;
end;

procedure CurInstallProgressChanged(CurProgress, MaxProgress: Integer);
begin
  if MaxProgress > 0 then
    PctLabel.Caption := Format('%d%%', [Round(CurProgress * 100 / MaxProgress)]);
end;
