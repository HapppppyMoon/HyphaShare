; Built by .github/workflows/build.yml:
;   ISCC /DArch=x64 /DAllowed=x64compatible /DTarget=x86_64-pc-windows-msvc packaging\windows.iss
;   ISCC /DArch=arm64 /DAllowed=arm64 /DTarget=aarch64-pc-windows-msvc packaging\windows.iss
[Setup]
AppName=HyphaShare
AppId=HyphaShare
AppVersion=1.2.0
AppPublisher=HyphaShare
DefaultDirName={autopf}\HyphaShare
DefaultGroupName=HyphaShare
DisableProgramGroupPage=yes
OutputBaseFilename=HyphaShare-Setup-{#Arch}
ArchitecturesAllowed={#Allowed}
ArchitecturesInstallIn64BitMode={#Allowed}
PrivilegesRequired=admin
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\icon.ico
Compression=lzma2
SolidCompression=yes
CloseApplications=force

[Tasks]
Name: "service"; Description: "Run as a Windows service (also controls the lock screen and administrator windows)"; Flags: unchecked

[Files]
Source: "..\target\{#Target}\release\hyphashare.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion
; service mode runs as SYSTEM, which keeps its settings in its own profile: carry over the
; pairings once; kept on uninstall so a reinstall does not lose pairings made in service mode
Source: "{userappdata}\hyphashare\config.json"; DestDir: "{sys}\config\systemprofile\AppData\Roaming\hyphashare"; Flags: external skipifsourcedoesntexist onlyifdoesntexist uninsneveruninstall; Tasks: service

[Icons]
; explicit icon file: the Start menu must not depend on the icon inside the exe
Name: "{group}\HyphaShare"; Filename: "{app}\hyphashare.exe"; IconFilename: "{app}\icon.ico"

[Registry]
; start at login by default (switchable from the tray menu); removed on uninstall
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "HyphaShare"; ValueData: """{app}\hyphashare.exe"""; Flags: uninsdeletevalue; Tasks: not service

[Run]
; peers must reach TCP 47821 / UDP 47820 without a firewall prompt
Filename: "netsh"; Parameters: "advfirewall firewall add rule name=HyphaShare dir=in action=allow program=""{app}\hyphashare.exe"" enable=yes profile=any"; Flags: runhidden
Filename: "{app}\hyphashare.exe"; Description: "Start HyphaShare"; Flags: nowait postinstall runasoriginaluser; Tasks: not service
Filename: "sc.exe"; Parameters: "create HyphaShare binPath= ""\""{app}\hyphashare.exe\"" --service"" start= auto DisplayName= HyphaShare"; Flags: runhidden; Tasks: service
Filename: "sc.exe"; Parameters: "start HyphaShare"; Flags: runhidden; Tasks: service

[UninstallRun]
Filename: "sc.exe"; Parameters: "stop HyphaShare"; Flags: runhidden; RunOnceId: "svcstop"
Filename: "sc.exe"; Parameters: "delete HyphaShare"; Flags: runhidden; RunOnceId: "svcdel"
Filename: "taskkill"; Parameters: "/IM hyphashare.exe /F"; Flags: runhidden; RunOnceId: "kill"
Filename: "netsh"; Parameters: "advfirewall firewall delete rule name=HyphaShare"; Flags: runhidden; RunOnceId: "fw"

[Code]
// Reinstall mode: stop the running copy and remove the old version first, so an update
// never fails on a locked file or leaves stale shortcuts/registry entries behind.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Uninst: String;
begin
  // the service would start the program again right after taskkill
  Exec('sc.exe', 'stop HyphaShare', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(2000);
  Exec('taskkill', '/IM hyphashare.exe /F', '', SW_HIDE, ewWaitUntilTerminated, Code);
  if RegQueryStringValue(HKLM, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\HyphaShare_is1', 'UninstallString', Uninst) then
    Exec(RemoveQuotes(Uninst), '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
