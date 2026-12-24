; Inno Setup script for the Nomus Windows installer.
;
; Nomus installs per user (no administrator prompt) into
; %LOCALAPPDATA%\Programs\Nomus, so the in-app updater can replace nomus.exe in place
; without elevation, exactly as it does for the portable zip.
;
; Build (from the repository root, after `cargo build --release -p nomus-app`):
;   iscc /DAppVersion=0.2.0 /DNumericVersion=0.2.0 packaging\windows\nomus.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0"
#endif

[Setup]
AppId={{6C1E6F2A-3B7D-4E8A-9D52-4E0B6F1C9A31}
AppName=Nomus
AppVersion={#AppVersion}
AppVerName=Nomus {#AppVersion}
AppPublisher=Nomus contributors
AppPublisherURL=https://github.com/devMathiuX/Nomus
AppSupportURL=https://github.com/devMathiuX/Nomus/issues
AppUpdatesURL=https://devmathiux.github.io/Nomus/
VersionInfoVersion={#NumericVersion}
DefaultDirName={localappdata}\Programs\Nomus
DefaultGroupName=Nomus
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\assets\brand\icons\nomus.ico
UninstallDisplayIcon={app}\nomus.ico
UninstallDisplayName=Nomus
OutputDir=..\..\dist
OutputBaseFilename=nomus-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate"; Description: "Open .nomus projects with Nomus"; GroupDescription: "File associations:"

[Files]
Source: "..\..\target\release\nomus.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\brand\icons\nomus.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

; The shortcuts and .nomus files use the .ico file, not nomus.exe: Windows caches icons per
; path, and releases up to 0.4.0 left a blank one cached for nomus.exe.
[Icons]
Name: "{autoprograms}\Nomus"; Filename: "{app}\nomus.exe"; IconFilename: "{app}\nomus.ico"
Name: "{autodesktop}\Nomus"; Filename: "{app}\nomus.exe"; IconFilename: "{app}\nomus.ico"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.nomus"; ValueType: string; ValueName: ""; ValueData: "Nomus.Project"; Flags: uninsdeletevalue; Tasks: associate
Root: HKA; Subkey: "Software\Classes\Nomus.Project"; ValueType: string; ValueName: ""; ValueData: "Nomus project"; Flags: uninsdeletekey; Tasks: associate
Root: HKA; Subkey: "Software\Classes\Nomus.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\nomus.ico"; Tasks: associate
Root: HKA; Subkey: "Software\Classes\Nomus.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\nomus.exe"" ""%1"""; Tasks: associate

[Run]
Filename: "{app}\nomus.exe"; Description: "{cm:LaunchProgram,Nomus}"; Flags: nowait postinstall skipifsilent
