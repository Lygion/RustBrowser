; Rust Browser installer (Inno Setup 6).
;
; Installs per user into %LOCALAPPDATA%\Programs\Rust Browser, so no admin
; rights are needed and the browser's own updater can replace RustBrowser.exe
; in place when a new GitHub release comes out.
;
; Build (from the repo root, after `cargo build --release`):
;   iscc /DAppVersion=0.4.0 installer\RustBrowser.iss
; Output: dist\RustBrowser-Setup.exe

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
Name: "{autodesktop}\Rust Browser"; Filename: "{app}\RustBrowser.exe"; Comment: "Rust Browser by Lygion"; Tasks: desktopicon

[Run]
Filename: "{app}\RustBrowser.exe"; Description: "{cm:LaunchProgram,Rust Browser}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Things the browser creates next to its exe: the site cache, the log and
; leftovers from self-updates.
Type: filesandordirs; Name: "{app}\cache"
Type: files; Name: "{app}\RustBrowser.log"
Type: files; Name: "{app}\RustBrowser.exe.old"
Type: files; Name: "{app}\RustBrowser.download"
Type: dirifempty; Name: "{app}"

[Code]
const
  WebView2Key = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Key32 = 'SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  WebView2Download = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';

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
begin
  if CurUninstallStep = usPostUninstall then
  begin
    Profile := ExpandConstant('{userappdata}\RustBrowser');
    if DirExists(Profile) and not UninstallSilent() then
      if MsgBox('Also delete your Rust Browser data (tabs, history, settings, logins)?',
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Profile, True, True, True);
  end;
end;
