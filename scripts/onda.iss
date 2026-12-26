[Setup]
AppId=Kamaliev.Onda
AppName=Onda
AppVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Onda
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\release
OutputBaseFilename=Onda-Setup
SetupIconFile=..\ui\icons\onda.ico
UninstallDisplayIcon={app}\Onda.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "..\target\release\Onda-win64\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Onda"; Filename: "{app}\Onda.exe"; WorkingDir: "{app}"

[Run]
Filename: "{app}\Onda.exe"; Description: "{cm:LaunchProgram,Onda}"; Flags: nowait postinstall skipifsilent
