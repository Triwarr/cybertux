; Inno Setup script for the CyberTux Windows installer.
; Build: iscc /DAppVersion=0.10.1 /DSourceExe=path\to\cybertux.exe packaging\windows\cybertux.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\..\target\release\cybertux.exe"
#endif

[Setup]
AppId={{6F3C2A51-8E1B-4C77-9D2A-C7B5E0A4F1D3}
AppName=CyberTux
AppVersion={#AppVersion}
AppVerName=CyberTux {#AppVersion}
AppPublisher=Triwar Design
AppPublisherURL=https://github.com/Triwarr/cybertux
AppSupportURL=https://github.com/Triwarr/cybertux/issues
AppUpdatesURL=https://github.com/Triwarr/cybertux/releases
DefaultDirName={autopf}\CyberTux
DefaultGroupName=CyberTux
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
OutputDir=..\..\dist
OutputBaseFilename=CyberTux-Setup
SetupIconFile=..\..\assets\icons\cybertux.ico
UninstallDisplayIcon={app}\CyberTux.exe
UninstallDisplayName=CyberTux
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Install for everyone (asks for admin) or just this user: the user chooses.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "CyberTux.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\CyberTux"; Filename: "{app}\CyberTux.exe"
Name: "{autodesktop}\CyberTux"; Filename: "{app}\CyberTux.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\CyberTux.exe"; Description: "{cm:LaunchProgram,CyberTux}"; Flags: nowait postinstall skipifsilent
; After an update from within CyberTux (it runs this installer with /SILENT /relaunch=1).
Filename: "{app}\CyberTux.exe"; Flags: nowait runasoriginaluser; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:relaunch|0}') = '1');
end;
