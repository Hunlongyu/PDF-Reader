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
