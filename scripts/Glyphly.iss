; Compile with scripts/release.ps1. NSH replaces the app files in this dedicated
; per-user folder and leaves the Inno Setup uninsNNN files in place.
[Setup]
AppId=org.hunlongyu.leafreader
AppName=Glyphly
AppVersion={#ReaderVersion}
VersionInfoVersion={#ReaderVersion}.0
DefaultDirName={localappdata}\Programs\Glyphly
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\glyphly.ico
UninstallDisplayIcon={app}\Glyphly.exe
OutputBaseFilename=Glyphly-{#ReaderVersion}-setup
WizardStyle=modern
Compression=lzma2/fast
SolidCompression=yes
RestartApplications=no
ChangesAssociations=yes

[InstallDelete]
; A previous per-user installation uses the same AppId. Remove only its
; obsolete executable and Start menu entry when upgrading in that folder.
Type: files; Name: "{userprograms}\Leaf PDF.lnk"; Check: UpgradingLeaf
Type: files; Name: "{app}\leaf-reader.exe"; Check: UpgradingLeaf

[Files]
Source: "{#PackageDir}\Glyphly.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\pdfium.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#PackageDir}\nsh\*"; DestDir: "{app}\nsh"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\Glyphly"; Filename: "{app}\Glyphly.exe"; WorkingDir: "{app}"

[Registry]
; Version-independent classes keep working when NSH replaces Glyphly.exe in place.
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF"; ValueType: string; ValueName: ""; ValueData: "Glyphly PDF Document"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\Glyphly.exe"",0"
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\Glyphly.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "Glyphly"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe\SupportedTypes"; ValueType: string; ValueName: ".pdf"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\Glyphly.exe"" ""%1"""

; Advertise the handler in Open With and Settings. Windows owns the user's choice.
; On shared keys remove only our named values during uninstall.
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "Glyphly.PDF"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Glyphly"; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Glyphly\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Glyphly"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Glyphly\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Read, search and navigate local PDF documents."
Root: HKCU; Subkey: "Software\Glyphly\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: """{app}\Glyphly.exe"",0"
Root: HKCU; Subkey: "Software\Glyphly\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "Glyphly.PDF"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Glyphly"; ValueData: "Software\Glyphly\Capabilities"; Flags: uninsdeletevalue

[Code]
function UpgradingLeaf: Boolean;
var
  PreviousIcon: String;
begin
  Result := RegQueryStringValue(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\org.hunlongyu.leafreader_is1',
    'DisplayIcon', PreviousIcon) and
    (CompareText(RemoveQuotes(PreviousIcon), ExpandConstant('{app}\leaf-reader.exe')) = 0);
end;
