; Builds the Windows installer with Inno Setup from a signed `Graphite.exe`:
; ISCC.exe /DVersion=1.0.0 /DSourceFolder=<folder with Graphite.exe> /O<output folder> windows.iss

#define Branding "..\..\..\branding"

[Setup]
; NOTICE: keep in sync with `UNINSTALL_KEY` in `desktop/update/src/installation.rs`. Changing it would install a second copy beside existing ones.
AppId=art.graphite.Graphite
AppName=Graphite
AppVersion={#Version}
AppPublisher=Graphite Labs
AppPublisherURL=https://graphite.art
AppSupportURL=https://graphite.art
UninstallDisplayName=Graphite
UninstallDisplayIcon={app}\Graphite.exe
VersionInfoVersion={#Version}
OutputBaseFilename=Graphite_Windows_Setup
SetupIconFile={#Branding}\app-icons\graphite.ico
WizardStyle=modern
; The app updates itself, so it has to be installed where the user can write without administrator access
; NOTICE: keep in sync with `in_home_folder` in `desktop/update/src/installation.rs`
PrivilegesRequired=lowest
DefaultDirName={autopf}\Graphite
; Protects installers run as an administrator, but Graphite would inherit it when opened by this one, which blocks some redirected folders
RedirectionGuard=no
DisableProgramGroupPage=yes
SetupArchitecture=x64
MinVersion=10.0
ChangesAssociations=yes
Compression=lzma2/max
SolidCompression=yes
; Stops the first build after writing out the uninstaller, which has to be signed before the second one includes it
SignedUninstaller=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; Without `ignoreversion`, reinstalling to repair a broken copy would skip it when the versions match
Source: "{#SourceFolder}\Graphite.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Graphite"; Filename: "{app}\Graphite.exe"; AppUserModelID: "art.graphite.Graphite"
Name: "{autodesktop}\Graphite"; Filename: "{app}\Graphite.exe"; AppUserModelID: "art.graphite.Graphite"; Tasks: desktopicon

[Registry]
; The app registers its file types itself at each launch, so these and the code below only remove them when it is uninstalled
Root: HKCU; Subkey: "Software\Classes\Graphite.Document"; ValueType: none; Flags: dontcreatekey uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Applications\Graphite.exe"; ValueType: none; Flags: dontcreatekey uninsdeletekey

[Run]
; Lets a document be opened before the app has been
Filename: "{app}\Graphite.exe"; Parameters: "--register-file-types"; Flags: runhidden
Filename: "{app}\Graphite.exe"; Description: "{cm:LaunchProgram,Graphite}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\.Graphite.exe.update"

[Code]
{ Other programs may have entries for the same extension, so only what the app wrote is removed. }
procedure RemoveFileType(Extension: String);
var
  Key, OpenWithKey, ProgID: String;
begin
  Key := 'Software\Classes\' + Extension;
  OpenWithKey := Key + '\OpenWithProgids';

  if RegQueryStringValue(HKCU, Key, '', ProgID) and (ProgID = 'Graphite.Document') then
  begin
    RegDeleteValue(HKCU, Key, '');
    RegDeleteValue(HKCU, Key, 'Content Type');
  end;

  RegDeleteValue(HKCU, OpenWithKey, 'Graphite.Document');
  RegDeleteKeyIfEmpty(HKCU, OpenWithKey);
  RegDeleteKeyIfEmpty(HKCU, Key);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RemoveFileType('.gsd');
    RemoveFileType('.graphite');
  end;
end;
