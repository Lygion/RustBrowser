; Rust Browser installer (Inno Setup 6).
;
; Installs per user into %LOCALAPPDATA%\Programs\Rust Browser, so no admin
; rights are needed and the browser's own updater can replace RustBrowser.exe
; in place when a new GitHub release comes out.
;
; Build (from the repo root, after `cargo build --release`):
;   iscc /DAppVersion=0.4.0 installer\RustBrowser.iss
; Output: dist\RustBrowser-Setup.exe
;
; Setup types (chosen on the "Setup type" page, or on the command line):
;   Standalone  the normal browser (default)
;   Client      the browser, reporting visited pages to a Rust Browser server
;   Server      the browser plus a background collector and history dashboard
; Silent examples:
;   RustBrowser-Setup.exe /VERYSILENT /MODE=client /SERVER=192.168.1.20 /KEY=abc123
;   RustBrowser-Setup.exe /VERYSILENT /MODE=server /PORT=8787 /KEY=abc123 /FIREWALL=1

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif

[Setup]
; Never change AppId: Windows uses it to recognise upgrades. The browser
; reads the same id to keep the version shown in Settings > Apps up to date.
AppId={{B798F12C-D30D-45E4-8F1E-A710F0FFB563}
AppName=Rust Browser
AppVersion={#AppVersion}
AppVerName=Rust Browser {#AppVersion}
AppPublisher=Lygion
AppPublisherURL=https://github.com/Lygion/RustBrowser
AppSupportURL=https://github.com/Lygion/RustBrowser/issues
AppUpdatesURL=https://github.com/Lygion/RustBrowser/releases
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Lygion
VersionInfoDescription=Rust Browser installer
DefaultDirName={localappdata}\Programs\Rust Browser
DefaultGroupName=Rust Browser
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutDir}
OutputBaseFilename=RustBrowser-Setup
SetupIconFile=..\crates\rust-browser\assets\icon.ico
UninstallDisplayIcon={app}\RustBrowser.exe
UninstallDisplayName=Rust Browser
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#BinDir}\RustBrowser.exe"; DestDir: "{app}"; Flags: ignoreversion
; Only cross-compiled (mingw) builds need the loader DLL; MSVC builds link it in.
Source: "{#BinDir}\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\Rust Browser"; Filename: "{app}\RustBrowser.exe"; Comment: "Rust Browser by Lygion"
Name: "{autoprograms}\Rust Browser Server Dashboard"; Filename: "{app}\RustBrowser.exe"; Parameters: "{code:DashboardUrl}"; Comment: "History reported by client browsers"; Check: IsServer
; The collector starts at sign-in, without a window.
Name: "{userstartup}\Rust Browser Server"; Filename: "{app}\RustBrowser.exe"; Parameters: "--server"; Check: IsServer
Name: "{autodesktop}\Rust Browser"; Filename: "{app}\RustBrowser.exe"; Comment: "Rust Browser by Lygion"; Tasks: desktopicon

[Registry]
; Default browser support. The browser writes the full registration itself
; at start (so Windows lists it in Settings > Apps > Default apps); these
; entries make the uninstaller remove it again.
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\RustBrowser"; ValueType: string; ValueName: ""; ValueData: "Rust Browser"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\RustBrowserURL"; ValueType: string; ValueName: ""; ValueData: "Rust Browser URL"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\RustBrowserHTML"; ValueType: string; ValueName: ""; ValueData: "Rust Browser Document"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Rust Browser"; ValueData: "Software\Clients\StartMenuInternet\RustBrowser\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\RustBrowser.exe"; Parameters: "--server"; Flags: nowait; Check: IsServer
Filename: "{app}\RustBrowser.exe"; Description: "{cm:LaunchProgram,Rust Browser}"; Flags: nowait postinstall skipifsilent; Check: not IsServer
Filename: "{app}\RustBrowser.exe"; Parameters: "{code:DashboardUrl}"; Description: "Open the server dashboard"; Flags: nowait postinstall skipifsilent; Check: IsServer

[UninstallDelete]
; Things the browser creates next to its exe: the site cache, the log and
; leftovers from self-updates.
Type: filesandordirs; Name: "{app}\cache"
Type: files; Name: "{app}\RustBrowser.log"
Type: files; Name: "{app}\RustBrowser.exe.old"
Type: files; Name: "{app}\RustBrowser.download"
Type: files; Name: "{app}\mode.json"
Type: dirifempty; Name: "{app}"

[Code]
const
  WebView2Key = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Key32 = 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Download = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';

var
  ModePage: TInputOptionWizardPage;
  ClientPage: TInputQueryWizardPage;
  ServerPage: TInputQueryWizardPage;
  FirewallBox: TNewCheckBox;

function GenerateKey(): String;
begin
  Result := Copy(GetSHA1OfString(GetDateTimeString('yyyymmddhhnnsszzz', #0, #0) +
    ExpandConstant('{computername}{username}{tmp}')), 1, 20);
end;

// Keep only characters that are safe in mode.json and on the command line.
function Clean(S: String): String;
var
  I: Integer;
  C: Char;
begin
  Result := '';
  S := Trim(S);
  for I := 1 to Length(S) do
  begin
    C := S[I];
    if ((C >= 'a') and (C <= 'z')) or ((C >= 'A') and (C <= 'Z')) or ((C >= '0') and (C <= '9')) or
       (C = '.') or (C = ':') or (C = '-') or (C = '_') or (C = '[') or (C = ']') then
      Result := Result + C;
  end;
end;

function SelectedMode(): String;
begin
  if ModePage.SelectedValueIndex = 1 then Result := 'client'
  else if ModePage.SelectedValueIndex = 2 then Result := 'server'
  else Result := 'standalone';
end;

function IsServer(): Boolean;
begin
  Result := SelectedMode() = 'server';
end;

function ServerPort(): String;
begin
  Result := Clean(ServerPage.Values[0]);
  if StrToIntDef(Result, 0) <= 0 then
    Result := '8787';
end;

function DashboardUrl(Param: String): String;
begin
  Result := 'http://127.0.0.1:' + ServerPort() + '/';
end;

procedure InitializeWizard();
var
  Mode, Key: String;
begin
  ModePage := CreateInputOptionPage(wpSelectDir, 'Setup type', 'How will this PC use Rust Browser?',
    'Pick Standalone unless you are setting up a managed group of PCs.', True, False);
  ModePage.Add('Standalone browser (recommended): the normal browser, nothing is reported anywhere');
  ModePage.Add('Client: the browser reports the pages it visits to a Rust Browser server you choose');
  ModePage.Add('Server: this PC collects the history of client browsers and shows it on a dashboard');

  ClientPage := CreateInputQueryPage(ModePage.ID, 'Client setup', 'Which server should this browser report to?',
    'Enter the server PC''s IP address (or name) and the access key shown when the server was installed.' + #13#10 +
    'Every page visited in this browser will be sent to that server, and the browser shows a "Managed" badge.');
  ClientPage.Add('Server address (for example 192.168.1.20 or 192.168.1.20:8787):', False);
  ClientPage.Add('Access key:', False);

  ServerPage := CreateInputQueryPage(ModePage.ID, 'Server setup', 'Collector and dashboard',
    'Client browsers send their history to this PC on the port below. Give clients this PC''s IP address and the access key.' + #13#10 +
    'The dashboard opens only on this PC.');
  ServerPage.Add('Port:', False);
  ServerPage.Add('Access key (clients need this):', False);
  FirewallBox := TNewCheckBox.Create(ServerPage);
  FirewallBox.Parent := ServerPage.Surface;
  FirewallBox.Top := ServerPage.Edits[1].Top + ServerPage.Edits[1].Height + ScaleY(16);
  FirewallBox.Width := ServerPage.SurfaceWidth;
  FirewallBox.Height := ScaleY(20);
  FirewallBox.Caption := 'Allow clients through Windows Firewall (asks for administrator approval)';
  FirewallBox.Checked := True;

  // Defaults: command line, then the previous install, then fresh values.
  Mode := Lowercase(ExpandConstant('{param:MODE|' + GetPreviousData('Mode', 'standalone') + '}'));
  if Mode = 'client' then ModePage.SelectedValueIndex := 1
  else if Mode = 'server' then ModePage.SelectedValueIndex := 2
  else ModePage.SelectedValueIndex := 0;
  Key := ExpandConstant('{param:KEY|' + GetPreviousData('Key', '') + '}');
  ClientPage.Values[0] := ExpandConstant('{param:SERVER|' + GetPreviousData('Server', '') + '}');
  ClientPage.Values[1] := Key;
  ServerPage.Values[0] := ExpandConstant('{param:PORT|' + GetPreviousData('Port', '8787') + '}');
  if Key = '' then Key := GenerateKey();
  ServerPage.Values[1] := Key;
  FirewallBox.Checked := ExpandConstant('{param:FIREWALL|1}') = '1';
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'Mode', SelectedMode());
  SetPreviousData(PreviousDataKey, 'Server', Clean(ClientPage.Values[0]));
  SetPreviousData(PreviousDataKey, 'Port', ServerPort());
  if IsServer() then
    SetPreviousData(PreviousDataKey, 'Key', Clean(ServerPage.Values[1]))
  else
    SetPreviousData(PreviousDataKey, 'Key', Clean(ClientPage.Values[1]));
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := ((PageID = ClientPage.ID) and (SelectedMode() <> 'client')) or
            ((PageID = ServerPage.ID) and (SelectedMode() <> 'server'));
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (CurPageID = ClientPage.ID) and ((Clean(ClientPage.Values[0]) = '') or (Clean(ClientPage.Values[1]) = '')) then
  begin
    MsgBox('Enter the server address and its access key.', mbError, MB_OK);
    Result := False;
  end;
  if (CurPageID = ServerPage.ID) and (Length(Clean(ServerPage.Values[1])) < 8) then
  begin
    MsgBox('Use an access key of at least 8 letters or digits.', mbError, MB_OK);
    Result := False;
  end;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo,
  MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := MemoDirInfo + NewLine + NewLine + 'Setup type:' + NewLine + Space;
  if SelectedMode() = 'client' then
    Result := Result + 'Client, reporting to ' + Clean(ClientPage.Values[0])
  else if SelectedMode() = 'server' then
    Result := Result + 'Server on port ' + ServerPort() + ', access key ' + Clean(ServerPage.Values[1])
  else
    Result := Result + 'Standalone browser';
  if MemoTasksInfo <> '' then
    Result := Result + NewLine + NewLine + MemoTasksInfo;
end;

procedure WriteModeFile();
var
  Json: String;
begin
  if SelectedMode() = 'client' then
    Json := '{"mode":"client","server":"' + Clean(ClientPage.Values[0]) + '","key":"' + Clean(ClientPage.Values[1]) + '"}'
  else if SelectedMode() = 'server' then
    Json := '{"mode":"server","port":' + ServerPort() + ',"key":"' + Clean(ServerPage.Values[1]) + '"}'
  else
    Json := '{"mode":"standalone"}';
  SaveStringToFile(ExpandConstant('{app}\mode.json'), Json, False);
end;

procedure FirewallRule(Add: Boolean; Port: String);
var
  Code: Integer;
  Args: String;
begin
  Args := 'advfirewall firewall delete rule name="Rust Browser Server"';
  if Add then
    Args := Args + ' & netsh advfirewall firewall add rule name="Rust Browser Server" dir=in action=allow protocol=TCP localport=' + Port + ' profile=private,domain';
  ShellExec('runas', ExpandConstant('{cmd}'), '/C netsh ' + Args, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure StopRunningServer();
var
  Code: Integer;
begin
  // The collector has no window, so ask Windows to end it before files are replaced.
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq ''RustBrowser.exe'' -and $_.CommandLine -like ''*--server*'' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningServer();
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    WriteModeFile();
    if IsServer() and FirewallBox.Checked then
      FirewallRule(True, ServerPort());
  end;
end;

function HasWebView2(): Boolean;
var
  V: String;
begin
  Result :=
    (RegQueryStringValue(HKLM, WebView2Key32, 'pv', V) and (V <> '') and (V <> '0.0.0.0')) or
    (RegQueryStringValue(HKLM, WebView2Key, 'pv', V) and (V <> '') and (V <> '0.0.0.0')) or
    (RegQueryStringValue(HKCU, WebView2Key, 'pv', V) and (V <> '') and (V <> '0.0.0.0'));
end;

function InitializeSetup(): Boolean;
var
  Code: Integer;
begin
  Result := True;
  // WebView2 ships with Windows 10/11; this only matters on stripped-down
  // installs. Point the user at Microsoft's installer and carry on.
  if not HasWebView2() and not WizardSilent() then
    if MsgBox('Rust Browser needs the Microsoft Edge WebView2 Runtime, which was not found.' + #13#10#13#10 +
              'Open Microsoft''s download page now? (Setup will continue.)',
              mbConfirmation, MB_YESNO) = IDYES then
      ShellExec('open', WebView2Download, '', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Profile: String;
  Mode: AnsiString;
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRunningServer();
    if LoadStringFromFile(ExpandConstant('{app}\mode.json'), Mode) and (Pos('"server"', String(Mode)) > 0)
       and not UninstallSilent() then
      FirewallRule(False, '');
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    Profile := ExpandConstant('{userappdata}\RustBrowser');
    if DirExists(Profile) and not UninstallSilent() then
      if MsgBox('Also delete your Rust Browser data (tabs, history, settings, logins)?',
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Profile, True, True, True);
  end;
end;
